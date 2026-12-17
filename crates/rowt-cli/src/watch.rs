//! `rowt watch` — the LaunchAgent, and the tick it fires.
//!
//! The DECISIONS are not here: `rowt_core::watch` holds the state machine, in
//! two phases (`guard`, then `netcheck` after a settle), and 17 unit tests
//! replay DESIGN.md §11 against it. What lives here is the half that cannot be
//! pure — building the observation the FSM judges, and carrying out the Actions
//! it returns.
//!
//! That split is the whole point of Phase 3. Before it, testing "does a captive
//! portal drop the proxy" meant toggling the real system proxy.

use crate::lifecycle::{self, Ctx};
use crate::{die, env_or, read, PROG};
use rowt_core::watch::{guard, netcheck, spin_reason, spin_step, Action, CaptiveState, Config, CpuSample, Hold, Next, Observation, Rec, SpinKnobs, State};
use rowt_platform::{Mac, Platform};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const LABEL: &str = "club.annaslife.rowt.watch";
/// Generation of the plist this rowt writes — the shell's WATCH_PLIST_VERSION.
/// BUMP IT whenever the generated plist changes, so an agent installed by an
/// older rowt is recognised as stale and re-synced. A marker beats diffing the
/// body, which legitimately varies with the installing shell's ROWT_* env.
///   v2 = adds AbandonProcessGroup.
///   v4 = names ROWT_IMPL=bash as well as rust (rowt #s92). A watchdog put
///        back on the shell under 3.8 has no key, which now means rowt-rs; the
///        bump makes its first tick after the upgrade write the key.
///
/// Since 3.12.0 the plist names no implementation (rowt #s125: the shell is
/// gone), and that change is NOT a bump: a v4 agent that still carries
/// ROWT_IMPL=bash runs the front door, which runs rowt-rs whatever the key
/// says, so a bump would re-bootstrap every agent on every Mac to remove a
/// key that does nothing. It goes at the next `watch install|refresh`.
pub const PLIST_MARK: &str = "rowt-watch-plist v4";

/// Was the installed agent written by an older rowt (different plist shape)?
pub fn plist_stale(plist: &Path) -> bool {
    plist.is_file() && !crate::read(plist).contains(PLIST_MARK)
}
pub const SUDOERS: &str = "/etc/sudoers.d/rowt";

/// The `watchdog:` line of `rowt status` — the shell's, word for word. Loaded
/// is the floor and the plist's generation the second word; a status that
/// said nothing here looked healthy through an hour with no agent at all
/// (2026-09-21). The `launchctl print` is the caller's LAST effectful call so it
/// sits at the same point in both implementations' argv.
pub fn status_line() -> String {
    let plist = plist_path();
    if loaded() {
        if plist.is_file() && plist_stale(&plist) {
            format!("watchdog:     loaded \u{2014} plist from an older rowt; a tick re-syncs it ({PROG} watch status)")
        } else {
            "watchdog:     loaded".to_string()
        }
    } else if plist.is_file() {
        format!("watchdog:     NOT loaded \u{2014} installed, but launchd is not running it; fix: {PROG} watch refresh")
    } else {
        format!("watchdog:     not installed \u{2014} {PROG} watch install")
    }
}

pub(crate) fn plist_path() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
        .join(format!("Library/LaunchAgents/{LABEL}.plist"))
}

fn out(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd).args(args).stderr(Stdio::null()).output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn quiet(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd).args(args).stdout(Stdio::null()).stderr(Stdio::null())
        .status().map(|s| s.success()).unwrap_or(false)
}

/// `verr="$(cmd 2>&1 >/dev/null)"` — quiet, but the failure keeps its words.
fn stderr_of(cmd: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(cmd).args(args).stdout(Stdio::null()).stderr(Stdio::piped())
        .output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).into_owned()) }
}

fn cfg_of(ctx: &Ctx) -> Config {
    Config {
        port: ctx.port,
        health_fails: env_or("ROWT_HEALTH_FAILS", "3").parse().unwrap_or(3),
        health_cooldown: env_or("ROWT_HEALTH_COOLDOWN", "600").parse().unwrap_or(600),
        health_timeout: env_or("ROWT_HEALTH_TIMEOUT", "8").parse().unwrap_or(8),
    }
}

fn watch_log_path(ctx: &Ctx) -> PathBuf {
    ctx.logdir().join("watch.log")
}

/// The spin detector's knobs, as the shell reads them (`CPU_SPIN_PCT` …).
fn spin_knobs() -> SpinKnobs {
    let d = SpinKnobs::default();
    SpinKnobs {
        pct: env_or("ROWT_CPU_SPIN_PCT", "80").parse().unwrap_or(d.pct),
        bytes: env_or("ROWT_CPU_SPIN_BYTES", "65536").parse().unwrap_or(d.bytes),
        ticks: env_or("ROWT_CPU_SPIN_TICKS", "2").parse().unwrap_or(d.ticks),
        cooldown: env_or("ROWT_CPU_HEAL_COOLDOWN", "86400").parse().unwrap_or(d.cooldown),
    }
}

/// `_proc_cpu_secs`: a process's cumulative CPU seconds from `ps -o time=`
/// (`[dd-][hh:]mm:ss.ss`), truncated as the shell's awk `%d` does. None when
/// `ps` has no such process.
fn proc_cpu_secs(pid: &str) -> Option<i64> {
    let o = out("ps", &["-p", pid, "-o", "time="]);
    let t = o.lines().find_map(|l| l.split_whitespace().next())?;
    let (d, t) = match t.split_once('-') {
        Some((d, r)) => (d.parse::<f64>().unwrap_or(0.0), r),
        None => (0.0, t),
    };
    let b: Vec<f64> = t.split(':').map(|x| x.parse().unwrap_or(0.0)).collect();
    let s = if b.len() == 3 { b[0] * 3600.0 + b[1] * 60.0 + b[2] } else { b[0] * 60.0 + b.get(1).copied().unwrap_or(0.0) };
    Some((d * 86400.0 + s) as i64)
}

/// `_router_bytes_total`: the router's byte counter, up plus down, from the
/// clash API (`(.downloadTotal // 0) + (.uploadTotal // 0) | floor`). None
/// when the API did not answer.
pub(crate) fn router_bytes_total(ctx: &Ctx) -> Option<u64> {
    let v: serde_json::Value = serde_json::from_str(&lifecycle::clash_curl(ctx, "GET", "/connections", None)?).ok()?;
    if !(v.is_object() || v.is_null()) {
        return None;
    }
    let n = |k: &str| v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
    Some((n("downloadTotal") + n("uploadTotal")).max(0.0).floor() as u64)
}

/// `_watch_spin` (rowt #s105): on a healthy tick, sample the router's CPU and
/// traffic, keep `watch.cpu`, `watch.cpustreak` and `watch.cpuheal` as the
/// shell does, and let `rowt_core::watch::spin_step` decide. On a heal the
/// evidence is written first (`_watch_capture_spin`), since the reload
/// destroys it. Returns the line for the log and the heal's recovery reason,
/// both for the planner. In the shell's order: `ps`, then the clash API, then
/// the check that `ps` answered. `held` is whether the recovery cooldown would
/// hold a heal back (`recovery_hold`, #s106), from the planner's own numbers.
fn spin_check(ctx: &Ctx, held: Option<(i64, i64)>) -> (Option<String>, Option<String>) {
    let pid = read(&ctx.pidfile()).trim().to_string();
    if pid.is_empty() {
        return (None, None);
    }
    let now: i64 = crate::sh_date("+%s").parse().unwrap_or(0);
    let cpu = proc_cpu_secs(&pid);
    let bytes = router_bytes_total(ctx).unwrap_or(0) as i64;
    let Some(cpu) = cpu else { return (None, None) };
    let f = |n: &str| ctx.cfg.join(n);
    let prev = CpuSample::parse(&read(&f("watch.cpu")));
    let _ = std::fs::write(f("watch.cpu"), CpuSample { epoch: now, cpu, pid: pid.clone(), bytes }.line());
    let num = |n: &str| read(&f(n)).trim().parse::<i64>().unwrap_or(0);
    let k = spin_knobs();
    let st = spin_step(now, &pid, cpu, bytes, prev.as_ref(), num("watch.cpustreak"), num("watch.cpuheal"), held, &k);
    for (name, r) in [("watch.cpustreak", st.streak), ("watch.cpuheal", st.healed)] {
        match r {
            Rec::Keep => {}
            Rec::Remove => { let _ = std::fs::remove_file(f(name)); }
            Rec::Write(v) => { let _ = std::fs::write(f(name), format!("{v}\n")); }
        }
    }
    let Some((pct, bps, dt)) = st.heal else { return (st.log, None) };
    let cap = capture_spin(ctx, &pid, pct, &k);
    let sbv = crate::fetch::sb_version(&ctx.sb());
    let line = spin_heal_line(pct, bps, dt, &sbv, crate::fetch::sb_known_bad(&sbv), &cap);
    (Some(line), Some(spin_reason(pct)))
}

/// The heal's line in the watch log, the shell's `_spin_say "router spinning:
/// …"`: an unknown sing-box version reads `?`, and the known-bad reason is
/// there only when there is one (`${why:+ — KNOWN BAD: $why}`).
fn spin_heal_line(pct: i64, bps: i64, dt: i64, sbv: &str, why: Option<&str>, cap: &Path) -> String {
    let why = why.filter(|w| !w.is_empty()).map(|w| format!(" — KNOWN BAD: {w}")).unwrap_or_default();
    format!("router spinning: {pct}% cpu with {bps} B/s over {dt}s (sing-box {}{why}) — evidence in {}",
            if sbv.is_empty() { "?" } else { sbv }, cap.display())
}

/// `_watch_capture_spin`: everything worth having about a spinning router,
/// written before the heal restarts it, or the self-heal destroys the only
/// evidence and the bug stays unreportable. `sample` needs no configuration;
/// the goroutine dump is far more useful but exists only when `ROWT_PPROF` was
/// set at render time. Keeps the newest five.
fn capture_spin(ctx: &Ctx, pid: &str, pct: i64, k: &SpinKnobs) -> PathBuf {
    let dir = ctx.logdir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("spin-{}.txt", crate::sh_date("+%Y%m%d-%H%M%S")));
    let head = |s: &str, n: usize| s.lines().take(n).map(|l| format!("{l}\n")).collect::<String>();
    let mut s = format!("rowt {} — router spin capture {}\n", env!("ROWT_SHELL_VERSION"), crate::sh_date("+%F %T %z"));
    s += &format!("pid={pid}  interval-average cpu={pct}%  threshold={}%\n", k.pct);
    s += "\n== ps ==\n";
    s += &out("ps", &["-p", pid, "-o", "pid,pcpu,etime,time,rss,command"]);
    s += "\n== clash connections ==\n";
    if let Some(v) = lifecycle::clash_curl(ctx, "GET", "/connections", None)
        .and_then(|b| serde_json::from_str::<serde_json::Value>(&b).ok()) {
        let j = |k: &str| serde_json::to_string(v.get(k).unwrap_or(&serde_json::Value::Null)).unwrap_or_default();
        let n = v.get("connections").map(|c| c.as_array().map(|a| a.len()).or(c.as_object().map(|o| o.len())).unwrap_or(0)).unwrap_or(0);
        s += &format!("{{\"downloadTotal\":{},\"uploadTotal\":{},\"n\":{n}}}\n", j("downloadTotal"), j("uploadTotal"));
    }
    let pprof = env_or("ROWT_PPROF", "");
    if pprof.is_empty() {
        s += "\n== pprof: not enabled (render with ROWT_PPROF=<port> to name the spinning goroutine) ==\n";
    } else {
        s += "\n== pprof goroutine dump ==\n";
        let o = Command::new("curl").args(["--noproxy", "*", "-sS", "-m", "10", &format!("http://127.0.0.1:{pprof}/debug/pprof/goroutine?debug=2")])
            .output().map(|o| format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))).unwrap_or_default();
        s += &head(&o, 400);
    }
    s += "\n== sample (native frames; Go stacks are invisible to it) ==\n";
    s += &head(&out("sample", &[pid, "5", "-file", "/dev/stdout"]), 250);
    let _ = std::fs::write(&path, s);
    // The latch makes these rare, but a diagnostic dump must never grow the
    // config tree without bound.
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let mut caps: Vec<(std::time::SystemTime, PathBuf)> = rd.flatten()
            .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("spin-") && n.ends_with(".txt")))
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .collect();
        caps.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, p) in caps.into_iter().skip(5) {
            let _ = std::fs::remove_file(p);
        }
    }
    path
}

/// WHY a probe came back the way it did — the shell's `_captive_log`.
///
/// Its own file on purpose, and the reasons are structural rather than
/// stylistic: `watch.log` is what watch-diff reconstructs bash's ACTIONS from,
/// so a line there would have to be modelled in the planner for what is pure
/// telemetry; and the discovery journal's line is hashed into `discovery_sig`,
/// so changing that schema re-journals every tick. `log/` is pruned from the
/// parity snapshot, so this file is outside every compared surface.
fn captive_log(logdir: &Path, msg: &str) {
    use std::io::Write;
    let line = format!("{}  {msg}\n", crate::sh_date("+%Y-%m-%d %H:%M:%S"));
    let _ = std::fs::create_dir_all(logdir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(logdir.join("captive.log")) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// curl's exit status is the discriminator worth keeping; the same few names
/// the shell gives them, so the two files read identically.
pub(crate) fn curl_why(rc: i32) -> String {
    match rc {
        6 => "could not resolve host".into(),
        7 => "could not connect".into(),
        28 => "timed out".into(),
        35 => "TLS handshake failed".into(),
        _ => format!("curl exit {rc}"),
    }
}

pub(crate) fn watch_log(ctx: &Ctx, msg: &str) {
    use std::io::Write;
    let line = format!("{}  {msg}\n", crate::sh_date("+%Y-%m-%d %H:%M:%S"));
    // The quiet half of the shell's bug: `create(true)` creates the FILE, not
    // its directory, and the `if let Ok` then swallowed the failure — so on a
    // config tree with no log/ yet the shell shouted and this side silently
    // dropped the line. Both now make the directory first.
    let _ = std::fs::create_dir_all(ctx.logdir());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(watch_log_path(ctx)) {
        let _ = f.write_all(line.as_bytes());
    }
}

// ------------------------------------------------------------------ install

/// The agent inherits none of your shell environment, so PATH is baked in and
/// the config-location + tuning variables THIS rowt was configured with are
/// passed through — otherwise the agent would render something different from
/// what you get at the prompt.
fn plist_body(ctx: &Ctx, self_bin: &Path) -> String {
    let rowt_ver = env!("ROWT_SHELL_VERSION");
    let mut path = self_bin.parent().unwrap_or(Path::new("/usr/bin")).display().to_string();
    let brew = out("brew", &["--prefix"]).trim().to_string();
    for d in [format!("{brew}/bin"), "/opt/homebrew/bin".into(), "/usr/local/bin".into(),
              "/usr/bin".into(), "/bin".into(), "/usr/sbin".into(), "/sbin".into()] {
        if d.is_empty() || d == "/bin" && brew.is_empty() && false {
            continue;
        }
        if !path.split(':').any(|p| p == d) {
            path.push(':');
            path.push_str(&d);
        }
    }
    let mut envxml = format!("    <key>PATH</key><string>{path}</string>");
    for v in ["XDG_CONFIG_HOME", "ROWT_PORT", "ROWT_CLASH_PORT", "ROWT_FINAL", "ROWT_IFACE",
              "ROWT_DNS_DIRECT", "ROWT_DNS_LOCAL", "ROWT_GFW_CANARIES", "ROWT_GFW_TIMEOUT",
              "SINGBOX_VERSION", "ROWT_LOG_LEVEL", "ROWT_WATCH_INTERVAL", "ROWT_HEALTH_FAILS",
              "ROWT_HEALTH_COOLDOWN", "ROWT_HEALTH_TIMEOUT", "ROWT_HEALTH_URL",
              // The captive knobs reach the agent too. They did not until
              // 3.5.0, so `ROWT_CAPTIVE_CHECK=0` — which DESIGN.md §11 offers
              // as the way to switch portal handling off — did nothing unless
              // you hand-edited the plist.
              "ROWT_CAPTIVE_CHECK", "ROWT_CAPTIVE_URL", "ROWT_CAPTIVE_TIMEOUT", "ROWT_CAPTIVE_RETRY",
              "ROWT_CAPTIVE_FALLBACK",
              // The spin knobs. Missing here until 2026-09-27 (#51): a
              // bash-written plist passed them to the agent and a rowt-rs one
              // did not, so tuning the spin detector had no effect on the
              // watchdog that actually acts on it. Nothing compared the plist,
              // so nothing said so.
              "ROWT_PPROF", "ROWT_CPU_SPIN_PCT", "ROWT_CPU_SPIN_BYTES",
              "ROWT_CPU_SPIN_TICKS", "ROWT_CPU_HEAL_COOLDOWN",
              // auto's follower and the escape-server name check: a reload or
              // refresh the watchdog makes must see the same knobs.
              "ROWT_AUTO_FOLLOW", "ROWT_AUTO_FOLLOW_EVERY", "ROWT_ESCAPE_DNS_MAX_AGE",
              // the live apply of a lane edit or corp sync on a watchdog tick,
              // so it honours ROWT_LANES_HOT=0 (ROWT_CORP_HOT: its first name).
              "ROWT_LANES_HOT", "ROWT_CORP_HOT",
              "ROWT_AUTO_INTERVAL", "ROWT_AUTO_TOLERANCE", "ROWT_AUTO_INTERRUPT",
              // rowt #s104: the quiet threshold of an upgrade's reload.
              "ROWT_RELOAD_QUIET_BPS"] {
        // The plist ALWAYS carries the pin (as the shell's did, which defaulted
        // it into a variable of its own); reading only the environment left it
        // out whenever the user had not exported one. fetch::pinned_version.
        let val = if v == "SINGBOX_VERSION" {
            Some(crate::fetch::pinned_version())
        } else {
            std::env::var(v).ok()
        };
        if let Some(val) = val {
            if !val.is_empty() {
                envxml.push_str(&format!("\n    <key>{v}</key><string>{val}</string>"));
            }
        }
    }
    // No ROWT_IMPL (rowt #s125). Until 3.12.0 the plist named the
    // implementation state remembered as watch_impl, so a watchdog put back on
    // the shell stayed there; with the shell gone there is one, and a
    // watch_impl=bash left in state is read by nothing.
    let interval = env_or("ROWT_WATCH_INTERVAL", "120");
    format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<!-- {PLIST_MARK} — generated by rowt {rowt_ver}; 'rowt watch install' rewrites it.
     The marker is how a tick spots an agent written by an older rowt and re-syncs it. -->
<dict>
  <key>Label</key><string>{LABEL}</string>
  <!-- Program is /bin/sh, not rowt itself. Background Task Management pins the
       program's CODE-SIGNING IDENTITY at login (an LWCR); when that identity
       stops matching, launchd refuses the job with EX_CONFIG and logs nothing.
       /bin/sh is a platform binary whose identity never moves, so the agent
       survives any rowt upgrade — including a future where this Program would
       otherwise be the ad-hoc-signed rowt-rs. PORTING.md §2.1. -->
  <key>ProgramArguments</key>
  <array>
    <string>/bin/sh</string>
    <string>-c</string>
    <string>exec "$0" "$@"</string>
    <string>{}</string>
    <string>watch</string>
    <string>tick</string>
  </array>
  <key>WatchPaths</key>
  <array>
    <string>/etc/resolv.conf</string>
    <string>/var/run/resolv.conf</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
{envxml}
  </dict>
  <!-- CRITICAL: a watchdog tick that reloads launches sing-box as its child.
       Without this, launchd SIGKILLs the tick's whole process group when the tick
       exits — killing the router the reload just started (network switch / corp
       VPN up → router silently down). Abandon the group so sing-box outlives the tick. -->
  <key>AbandonProcessGroup</key><true/>
  <key>RunAtLoad</key><true/>  <!-- also fire once at login: clear a stale proxy rowt left set -->
  <key>StartInterval</key><integer>{interval}</integer>  <!-- periodic liveness poll (network changes come via WatchPaths, instantly) -->

  <key>ThrottleInterval</key><integer>5</integer>
  <key>StandardOutPath</key><string>{}</string>
  <key>StandardErrorPath</key><string>{}</string>
</dict>
</plist>
"#, self_bin.display(), watch_log_path(ctx).display(), watch_log_path(ctx).display())
}

/// The scoped passwordless rule: only the three proxy-state toggles, only for
/// this user. Broad NOPASSWD would be a far bigger grant than the watchdog needs.
fn sudoers_body() -> String {
    sudoers_for(out("id", &["-un"]).trim())
}

/// Split from the `id` call so the GRANT can be asserted without running as
/// somebody. This is a passwordless-root rule: the seven verbs it names, and
/// the fact that it names verbs rather than a whole binary, are the whole of
/// what keeps it narrow.
fn sudoers_for(user: &str) -> String {
    // One line, all seven verbs, exactly as the shell emits it — `visudo -cf`
    // validates this before it is installed, and a rule that differs from the
    // shell's is a rule that grants something different.
    format!("# Installed by 'rowt watch install'. Lets the rowt auto-reload LaunchAgent\n\
             # re-apply the macOS system proxy on a network change without a password prompt.\n\
             # Remove with:  rowt watch uninstall\n\
             {user} ALL=(root) NOPASSWD: /usr/sbin/networksetup -setsocksfirewallproxy *, /usr/sbin/networksetup -setsocksfirewallproxystate *, /usr/sbin/networksetup -setwebproxy *, /usr/sbin/networksetup -setwebproxystate *, /usr/sbin/networksetup -setsecurewebproxy *, /usr/sbin/networksetup -setsecurewebproxystate *, /usr/sbin/networksetup -setproxybypassdomains *\n")
}

fn uid() -> String {
    out("id", &["-u"]).trim().to_string()
}

/// Where launchd keeps the agent: `rowt watch install` bootstraps it into the
/// user's gui domain, so that is the domain to ask about it.
pub(crate) fn agent_target(uid: &str) -> String {
    format!("gui/{uid}/{LABEL}")
}

/// Is the agent loaded? Asked of the gui domain by name, `launchctl print
/// gui/<uid>/<label>`, which answers from any session. `launchctl list <label>`
/// answers for the caller's own session only: over SSH the login is not in the
/// gui domain where the agent lives, so a box checked remotely read "NOT
/// loaded" while launchd was running its ticks, and the fix it printed invited
/// a needless refresh (rowt #s77, 2026-11-03). Exit 0 when the domain holds
/// the label, 113 when it does not, and a failure when there is no gui session
/// at all, which is when the agent cannot run either.
pub(crate) fn loaded() -> bool {
    quiet("launchctl", &["print", &agent_target(&uid())])
}

// ------------------------------------------------------------------ observing

/// `_captive_state` — is a walled garden in the way, and where is its page?
///
/// Apple's probe answers 200 with a body containing "Success". A 200 with
/// anything ELSE is a portal serving its login page under the real URL, a
/// 3xx is a portal redirecting, and a 511 is one saying so in as many words
/// (RFC 6585). Anything else — including no answer at all — is `unknown`, and
/// unknown means hands-off: acting on a guess here would drop the proxy on a
/// flaky network. A 403 is deliberately unknown: a corp web filter answers the
/// probe with one too, and acting on it would hold the proxy off all day.
///
/// With `captive`, the second half is the portal's page: the redirect target
/// when there was one, else the probe URL (a portal serving its page under
/// that URL answers the browser the same way).
///
/// `iface` is the physical interface (None: offline); `moved` says the network
/// just changed (net_id differs from the one netcheck last wrote).
///
/// The probe host is resolved at the NIC's DHCP resolver — the hotspot's own
/// DNS, where the hijack lives; the system resolver is not that server once a
/// VPN is up or the user pinned one, and a probe resolved elsewhere sails past
/// the hijack and reads "clear" from inside a walled garden — and pinned with
/// `--resolve` (macOS curl has no --dns-servers). No resolver, no answer, or an
/// IP-literal probe URL means the plain probe, exactly as before.
///
/// Right after a network change an `unknown` — the link still settling, the
/// portal's DNS not yet answering — is re-probed after `ROWT_CAPTIVE_RETRY`
/// seconds each, so the drop lands on THIS tick and not on the next timer tick
/// two minutes later. Only then: mid-episode and in steady state one probe per
/// tick is the budget, and `unknown` there is the hands-off answer it always
/// was. Silent on purpose — a log line here would be an action the planner
/// never took.
fn captive_state(log: &Path, iface: Option<&str>, moved: bool) -> (CaptiveState, Option<String>, Option<String>) {
    if env_or("ROWT_CAPTIVE_CHECK", "1") != "1" {
        // Deliberately unlogged: this is a configuration fact, not a probe
        // outcome, and a line per tick would bury the ones that matter.
        return (CaptiveState::Unknown, None, None);
    }
    let url = env_or("ROWT_CAPTIVE_URL", "http://captive.apple.com/hotspot-detect.html");
    let t = env_or("ROWT_CAPTIVE_TIMEOUT", "6");
    let named = probe_host_port(&url);
    let pin = || -> Option<String> {
        let (host, port) = named.as_ref()?;
        let ns = Mac.dhcp_dns(iface.unwrap_or(""))?;
        let ip = Mac.resolve_at(&ns, host)?;
        Some(format!("{host}:{port}:{ip}"))
    };
    let mut resolve = pin();
    // `${ROWT_CAPTIVE_RETRY-5,10}`: unset means the default, set-but-empty
    // means no retry (the parity sandbox says so, or every unknown would cost
    // it fifteen seconds).
    let delays = if moved {
        retry_delays(&std::env::var("ROWT_CAPTIVE_RETRY").unwrap_or_else(|_| "5,10".into()))
    } else {
        Vec::new()
    };
    let mut r = probe_once(log, "first", &url, &t, resolve.as_deref());
    for d in delays {
        if r.0 != CaptiveState::Unknown {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(d));
        // The resolver may be what was not answering yet: a probe that could
        // not be pinned tries again to pin itself, or the burst would re-probe
        // via the system resolver — the case the pin exists for.
        if resolve.is_none() {
            resolve = pin();
        }
        r = probe_once(log, &format!("retry+{d}s"), &url, &t, resolve.as_deref());
    }
    // Still nothing, and the probe needed a name to get anywhere: ask again
    // without DNS. Only reached when the named probe failed, so a network where
    // names resolve pays nothing for this.
    if r.0 == CaptiveState::Unknown {
        if let Some((host, _)) = named.as_ref() {
            if let Some(fb) = probe_ip_fallback(log, host, &t) {
                r = fb;
            }
        }
    }
    r
}

/// curl's `--write-out` format, and it is a LITERAL backslash-n, not a newline.
///
/// The shell writes it inside single quotes (bin/rowt, `_captive_probe_once`),
/// so curl receives `\` `n` and expands the escape itself. Passing a real
/// newline here produces byte-identical OUTPUT — curl expands one and passes
/// the other through — but a different argv, and the parity harness compares
/// the argv the two implementations produce. Keep the bytes the shell sends.
const PROBE_W: &str = "\\n%{http_code}\\nredirect=%{redirect_url}";

/// The exact argv for one probe, so it can be asserted in a test rather than
/// only observed through the harness. `resolve` is curl's `host:port:ip`.
fn probe_args<'a>(url: &'a str, timeout: &'a str, resolve: Option<&'a str>) -> Vec<&'a str> {
    let mut args: Vec<&str> = vec!["-s", "--noproxy", "*", "--max-time", timeout];
    if let Some(r) = resolve {
        args.extend(["--resolve", r]);
    }
    args.extend(["-w", PROBE_W, url]);
    args
}

/// Follow the hop ONCE, unproxied, on the same budget and the same `--resolve`
/// pin as the probe — the hop is on the probe's host, which is exactly the name
/// that pin was for. Not `-L`: one request, and the portal names itself in this
/// response's redirect. Advisory only; what gets OPENED is still the probe URL.
///
/// Nothing from the answer is logged but the HOST: the hop's query carries the
/// client's MAC, IP and SSID, and `arubalp` is a session token.
/// `_captive_follow_hop`.
fn follow_hop(log: &Path, hop: &str, timeout: &str, resolve: Option<&str>) -> Option<String> {
    let args = probe_args(hop, timeout, resolve);
    let o = Command::new("curl").args(&args).stderr(Stdio::null()).output().ok()?;
    if !o.status.success() {
        let rc = o.status.code().unwrap_or(-1);
        // The query is the session token and the client's identifiers; the log
        // keeps the address. Same `split('?')` the announce uses.
        let bare = hop.split('?').next().unwrap_or(hop);
        captive_log(log, &format!("hop       {} (rc={rc}) url={bare}", curl_why(rc)));
        return None;
    }
    let out = String::from_utf8_lossy(&o.stdout);
    let (_code, redir) = split_probe(&out);
    let ph = url_host(hop)?;
    url_host(&redir)
        .filter(|h| *h != ph)
        .or_else(|| body_url(probe_payload(&out), Some(&ph)).and_then(|u| url_host(&u)))
}

/// One probe. `resolve` is curl's `host:port:ip`, placed right before `-w`.
fn probe_once(log: &Path, label: &str, url: &str, timeout: &str, resolve: Option<&str>) -> (CaptiveState, Option<String>, Option<String>) {
    let args = probe_args(url, timeout, resolve);
    let rsv = resolve.map(|r| format!(" resolve={r}")).unwrap_or_default();
    let o = Command::new("curl").args(&args).stderr(Stdio::null()).output();
    let Ok(o) = o else {
        captive_log(log, &format!("unknown   {label}: could not run curl url={url}{rsv}"));
        return (CaptiveState::Unknown, None, None);
    };
    if !o.status.success() {
        // The status is the whole point: 6 is DNS, 7 a black hole, 28 a
        // timeout, and the shell used to throw all three away as `unknown`.
        let rc = o.status.code().unwrap_or(-1);
        captive_log(log, &format!("unknown   {label}: {} (rc={rc}) url={url}{rsv}", curl_why(rc)));
        return (CaptiveState::Unknown, None, None);
    }
    let out = String::from_utf8_lossy(&o.stdout);
    let mut v = probe_verdict(&out, url);
    // Still nothing: the body may only carry the portal's own redirect hop.
    if v.0 == CaptiveState::Captive && v.2.is_none() {
        if let Some(hop) = url_host(url).and_then(|ph| body_hop(probe_payload(&out), &ph, url)) {
            v.2 = follow_hop(log, &hop, timeout, resolve);
        }
    }
    // A clear verdict needs no explaining; everything else is what a later
    // reader is trying to account for.
    if v.0 != CaptiveState::Clear {
        let (code, _) = split_probe(&out);
        let portal = v.2.as_ref().map(|h| format!(" portal={h}")).unwrap_or_default();
        captive_log(log, &format!("{}   {label}: HTTP {code} url={url}{rsv}{portal}", v.0.as_str()));
    }
    v
}

/// The probe URL's `host` and `port` for `--resolve` — None when there is
/// nothing to resolve: no host, an IPv6 literal, or a dotted-quad literal
/// (the sandbox's `127.0.0.1:8099`, and any `ROWT_CAPTIVE_URL` pinned by IP).
/// The shell: `${url#*://}` up to the first `/`, split at the colon, else
/// 443 for https and 80 otherwise; a name is `*[!0-9.]*`.
fn probe_host_port(url: &str) -> Option<(String, String)> {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let hp = rest.split('/').next().unwrap_or("");
    let (host, port) = match hp.split_once(':') {
        Some((h, p)) => (h.to_string(), p.rsplit(':').next().unwrap_or("").to_string()),
        None => (hp.to_string(), if url.starts_with("https://") { "443" } else { "80" }.to_string()),
    };
    if host.is_empty() || host.starts_with('[') || host.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    Some((host, port))
}

/// The DNS-free probe, for the garden that will not resolve anything until you
/// log in. A portal's gateway intercepts port 80 for an unauthenticated client
/// WHATEVER the destination, so this needs no name lookup at all — which is the
/// entire point. Observed 2026-09-14: a hotel refused every lookup pre-login,
/// so the named probe never sent a request and the verdict sat at `unknown` for
/// six minutes while the portal was ready to redirect.
///
/// The target is TEST-NET-1 (RFC 5737), reserved for documentation and never
/// routed, so on a healthy network NOTHING can answer it — that is what makes
/// it safe to act on. And only a REDIRECT counts: without DNS a 200 from an
/// unidentified box is evidence of nothing, and acting on it would drop the
/// system proxy on a network that was merely slow.
fn probe_ip_fallback(log: &Path, host: &str, timeout: &str) -> Option<(CaptiveState, Option<String>, Option<String>)> {
    let url = env_or("ROWT_CAPTIVE_FALLBACK", "http://192.0.2.1/");
    let hostarg = format!("Host: {host}");
    let mut args: Vec<&str> = vec!["-s", "--noproxy", "*", "--max-time", timeout];
    if !host.is_empty() {
        args.extend(["-H", hostarg.as_str()]);
    }
    args.extend(["-w", PROBE_W, &url]);
    let o = Command::new("curl").args(&args).stderr(Stdio::null()).output().ok()?;
    if !o.status.success() {
        let rc = o.status.code().unwrap_or(-1);
        captive_log(log, &format!("unknown   dns-free: {} (rc={rc}) url={url}", curl_why(rc)));
        return None;
    }
    let (code, redir) = split_probe(&String::from_utf8_lossy(&o.stdout));
    let portal = code == "511" || (code.len() == 3 && code.starts_with("30"));
    if !portal {
        // "the fallback ran and declined" and "the fallback never ran" look the
        // same from the outside and mean very different things.
        captive_log(log, &format!("unknown   dns-free: HTTP {code} — not a redirect, verdict unchanged url={url}"));
        return None;
    }
    // Only a real redirect target is worth opening: the fallback URL itself is
    // an address nobody can reach, so the browser would get a blank tab.
    // Line 3 is the portal host, as in `probe_once`.
    let host = url_host(&redir);
    Some((CaptiveState::Captive, (!redir.is_empty()).then(|| redir), host))
}

/// `ROWT_CAPTIVE_RETRY`: seconds, comma- (or space-) separated. A token that
/// is not a whole number is skipped, as the shell's `case` skips it — never
/// a `sleep` that fails and takes the tick with it.
fn retry_delays(spec: &str) -> Vec<u64> {
    spec.split(|c: char| c == ',' || c.is_whitespace()).filter_map(|t| t.parse().ok()).collect()
}

/// `jq -e '.delay // empty'` on the clash delay-test's answer.
///
/// `//` falls through on `null` and `false` ONLY, and `-e` fails on those two
/// and on no output at all. A delay of 0 is a number jq is perfectly happy
/// with, so it counts as answering — which matters, because the alternative
/// reading (0 is falsy, as in C or Python) would call a perfectly live tunnel
/// wedged and trigger a recovery every tick.
fn delay_answered(out: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(out).ok()
        .and_then(|v| v.get("delay").cloned())
        .is_some_and(|d| !matches!(d, serde_json::Value::Null | serde_json::Value::Bool(false)))
}

/// `_probe_delay` — the delay a test answered with, in whole milliseconds
/// (the shell's `${_SH_DELAY%%.*}`); None when it did not answer.
fn delay_of(out: &str) -> Option<u32> {
    if !delay_answered(out) {
        return None;
    }
    let d = serde_json::from_str::<serde_json::Value>(out).ok()?.get("delay")?.clone();
    match d {
        serde_json::Value::Number(n) => n.as_u64().or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)).map(|v| v as u32),
        serde_json::Value::String(s) => s.split('.').next()?.parse().ok(),
        _ => None,
    }
}

/// The verdict and the page, given what `curl -w '\n%{http_code}\nredirect=%{redirect_url}'`
/// wrote for `url`.
///
/// Split from the call so it can be tested: this is the decision that drops
/// the system proxy, and the alternative to a test is toggling a real portal.
/// Peel curl's `-w` tail off the body: the redirect line, then the code. Shared
/// so the fallback cannot drift from the main probe's parsing.
fn split_probe(body: &str) -> (String, String) {
    let body = body.trim_end_matches('\n');
    let split = |s: &str| -> (String, String) {
        match s.rfind('\n') {
            Some(i) => (s[..i].to_string(), s[i + 1..].to_string()),
            None => (String::new(), s.to_string()),
        }
    };
    let (rest, redir) = split(body);
    let redir = redir.strip_prefix("redirect=").map(str::to_string).unwrap_or(redir);
    let (_payload, code) = split(&rest);
    (code.trim().to_string(), redir)
}

fn probe_verdict(body: &str, url: &str) -> (CaptiveState, Option<String>, Option<String>) {
    // `$(…)` strips trailing newlines, then `${out##*$'\n'}` / `${out%$'\n'*}`
    // peel the LAST line twice — the redirect, then the code — because the
    // body itself contains plenty of newlines. The redirect line carries a
    // prefix so that an empty redirect is still a line and not a trailing
    // newline the substitution would have eaten.
    let (code, redir) = split_probe(body);
    // The body matters only for the 200 case, and only to tell Apple's Success
    // page from a portal serving its own under the same URL.
    let payload = body;
    let code = code.as_str();
    let verdict = match code {
        "200" if payload.contains("Success") => CaptiveState::Clear,
        "200" => CaptiveState::Captive,
        c if c.len() == 3 && c.starts_with("30") => CaptiveState::Captive,
        "511" => CaptiveState::Captive,
        _ => CaptiveState::Unknown,
    };
    let page = (verdict == CaptiveState::Captive)
        .then(|| if redir.is_empty() { url.to_string() } else { redir.clone() });
    // The portal's OWN host, which is what `hotspot add` takes: from the
    // redirect when there was one, else out of the body of a page that
    // answered 200 inline. `_captive_body_url` in the shell.
    let probe_h = url_host(url);
    let host = (verdict == CaptiveState::Captive)
        .then(|| {
            url_host(&redir)
                .filter(|h| Some(h.as_str()) != probe_h.as_deref())
                .or_else(|| body_url(payload, probe_h.as_deref()).and_then(|u| url_host(&u)))
        })
        .flatten();
    (verdict, page, host)
}

/// The host of a URL — no port, no query, no fragment. `_url_host`.
pub(crate) fn url_host(url: &str) -> Option<String> {
    // A scheme is required: without one there is no authority to read, and
    // `javascript:alert(1)` would otherwise yield a "host" of `javascript`.
    let rest = url.split_once("://").map(|(_, r)| r)?;
    let h = rest.split(['/', '?', '#']).next().unwrap_or("");
    let h = h.split(':').next().unwrap_or("");
    (!h.is_empty()).then(|| h.to_string())
}

/// The first http(s) URL in a body that is not the probe host itself — a meta
/// refresh, a JS redirect or a plain link. `_captive_body_url`; advisory only,
/// it never changes which page is opened.
fn body_url(body: &str, skip: Option<&str>) -> Option<String> {
    let body = body.replace('\r', "");
    let mut rest = body.as_str();
    while let Some(i) = rest.find("http") {
        rest = &rest[i..];
        let scheme = if rest.starts_with("https://") { 8 } else if rest.starts_with("http://") { 7 } else { rest = &rest[4..]; continue };
        let end = rest[scheme..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .map(|n| scheme + n)
            .unwrap_or(rest.len());
        let candidate = &rest[..end];
        if let Some(h) = url_host(candidate) {
            if Some(h.as_str()) != skip {
                return Some(candidate.to_string());
            }
        }
        rest = &rest[end.max(scheme)..];
    }
    None
}

/// The portal's redirect HOP: the first body URL that points back AT the probe
/// host and carries a query. Aruba ClearPass/Instant answers the probe 200 with
/// a refresh to `…?cmd=redirect&arubalp=<n>` on the probe's OWN host and only
/// names itself on the hop after that, so `body_url` — which skips the probe
/// host, rightly — finds nothing. The query is what tells a hop from a plain
/// self-reference, and it must differ from the probe URL itself so a
/// `ROWT_CAPTIVE_URL` that already carries one cannot re-fetch itself.
/// `&amp;` is decoded because that is what a browser sends. `_captive_body_hop`.
fn body_hop(body: &str, host: &str, selfurl: &str) -> Option<String> {
    let body = body.replace('\r', "");
    let mut rest = body.as_str();
    while let Some(i) = rest.find("http") {
        rest = &rest[i..];
        let scheme = if rest.starts_with("https://") { 8 } else if rest.starts_with("http://") { 7 } else { rest = &rest[4..]; continue };
        let end = rest[scheme..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .map(|n| scheme + n)
            .unwrap_or(rest.len());
        let candidate = &rest[..end];
        if url_host(candidate).as_deref() == Some(host) && candidate.contains('?') && candidate != selfurl {
            return Some(candidate.replace("&amp;", "&"));
        }
        rest = &rest[end.max(scheme)..];
    }
    None
}

/// The probe's payload — stdout minus the `-w` code and redirect lines, which
/// is what the shell's `$body` holds. `body_url` is deliberately still handed
/// the whole of stdout, as it always was; `body_hop` matches only the probe's
/// own host, so feeding it the `redirect=` line would find a hop the shell
/// never sees.
fn probe_payload(out: &str) -> &str {
    let p = out.trim_end_matches('\n');
    let p = p.rsplit_once('\n').map(|(r, _)| r).unwrap_or(p);
    p.rsplit_once('\n').map(|(r, _)| r).unwrap_or(p)
}

/// `net_id` — a signature for "which network am I on", so a home→hotspot move
/// on the SAME interface still reads as a move.
/// The shell's `net_id`, word for word: `down` with no interface, `none` for an
/// address or router it does not have, and an SSID only where networksetup
/// names one. A Wi-Fi with no address used to read `ParityNet /192.0.2.1`
/// here and `ParityNet none/192.0.2.1` there, so this side saw a network move
/// the shell did not (rowt #s57); and "You are not associated with an AirPort
/// network." has no ": " to split on, so the whole sentence became the SSID.
fn net_id(iface: &str) -> String {
    if iface.is_empty() {
        return "down".into();
    }
    let addr = out("ipconfig", &["getifaddr", iface]).trim().to_string();
    let router = out("ipconfig", &["getoption", iface, "router"]).trim().to_string();
    let ssid = out("networksetup", &["-getairportnetwork", iface]);
    let ssid = ssid.lines().find_map(|l| l.strip_prefix("Current Wi-Fi Network: ")).unwrap_or("");
    let or_none = |s: &str| if s.is_empty() { "none".to_string() } else { s.to_string() };
    format!("{}{}/{}", if ssid.is_empty() { String::new() } else { format!("{ssid} ") }, or_none(&addr), or_none(&router))
}

fn observe(ctx: &Ctx, cap: Option<CaptiveState>, portal: Option<String>, portal_host: Option<String>, health_ok: bool, probe_offline: bool, health_slow: bool, health_flows: u32,
           pinned: Option<String>, pinned_addr: String, pinned_reach: Option<bool>) -> Observation {
    let p = Mac;
    let svc = p.active_service();
    let iface = p.detect_iface();
    // Read where the tick has always read it, after the proxy getters: the
    // trace is compared in order.
    let boot_once = std::cell::OnceCell::<String>::new();
    let boot = || boot_once.get_or_init(|| p.boot_id().unwrap_or_default()).clone();
    let bound = serde_json::from_str::<serde_json::Value>(&read(&ctx.host_cfg())).ok()
        .and_then(|v| v.get("outbounds").and_then(|o| o.as_array()).map(|a| a.iter()
            .find(|o| o.get("tag").and_then(|t| t.as_str()) == Some("direct"))
            .and_then(|o| o.get("bind_interface").and_then(|b| b.as_str()).map(|s| s.to_string()))))
        .flatten();
    Observation {
        proxy_intent: ctx.sget("proxy_intent"),
        captive: cap,
        // With the check off every verdict is `unknown` by construction, so the
        // planner must be told the difference between "we looked and could not
        // reach anything" and "we never looked".
        captive_check_disabled: env_or("ROWT_CAPTIVE_CHECK", "1") != "1",
        // Only probed when it could matter: `hold_for_network` short-circuits
        // on a clear verdict, so a healthy tick pays no ping for this. The
        // shell applies the same condition, or the two would disagree about
        // the argv a tick produces.
        gateway_ok: !health_ok
            && !probe_offline
            && cap != Some(CaptiveState::Clear)
            && iface.as_deref().and_then(|i| p.gateway(i)).map(|gw| p.gateway_alive(&gw)).unwrap_or(false),
        portal_url: portal,
        portal_host,
        proxy_any_on: svc.as_ref().map(|s| p.proxy_any_on(s)).unwrap_or(false),
        proxy_pointing_ok: svc.as_ref().map(|s| p.proxy_pointing_ok(s, ctx.port)).unwrap_or(false),
        proxy_bypass_ok: svc.as_ref().map(|s| rowt_platform::bypass_ok(s, &crate::hotspot_bypass(&ctx.cfg))).unwrap_or(false),
        active_service: svc,
        // rowt #s139: a pidfile from the last boot is no router, whatever
        // its pid now names.
        host_running: lifecycle::router_this_boot(ctx, &boot()).is_some(),
        intent: ctx.sget("intent"),
        boot_matches: ctx.sget("boot") == boot(),
        boot_time: boot().parse().unwrap_or(0),
        net_id: net_id(iface.as_deref().unwrap_or("")),
        iface,
        bound_iface: bound,
        mode: ctx.mode(),
        health_ok,
        probe_offline,
        health_slow,
        health_flows,
        pinned,
        pinned_addr,
        pinned_reach,
        failover: ctx.sget("failover") == "1",
        // Only a hold that begins now is stamped, and the shell runs `date -u`
        // at that moment and not otherwise.
        hold_stamp: if pinned_reach == Some(false) { crate::best::utc(None) } else { String::new() },
        now: crate::sh_date("+%s").parse().unwrap_or(0),
        upgrade: None,
        // Taken by the tick itself, where the shell takes it (`spin_check`).
        spin_log: None,
        spin: None,
    }
}

/// rowt #s36: the escape selection when it is ONE concrete server (`use <tag>`)
/// in host mode. `auto` and `best` re-pick by themselves; local and vm mode
/// have no selector here. Mirrors `_watch_pinned_tag`.
fn pinned_tag(ctx: &Ctx) -> Option<String> {
    if ctx.mode() != "host" {
        return None;
    }
    let sel = ctx.sget("selected");
    if sel.is_empty() || sel == "auto" || sel == "best" { None } else { Some(sel) }
}

/// rowt #s36: the pinned server as the NIC would dial it, `ip:port` — an IPv4
/// literal, or for a name ONLY the escape-hosts answer (what sing-box dials;
/// names keyed lowercased with the trailing dot off, as escape-dns keys them).
/// None for a server a TCP connect says nothing about (hysteria2, tuic), one
/// with no usable port, or a name rowt has not checked: the system resolver
/// could answer differently from dns-direct, and a hold on an address the
/// router never dials would withhold a reload that might have helped. Asked
/// only at the recovery decision. Mirrors `_watch_pinned_addr`.
fn pinned_addr(ctx: &Ctx, tag: &str) -> Option<String> {
    let servers: Vec<serde_json::Value> = serde_json::from_str(&read(&ctx.cfg.join("servers.json"))).unwrap_or_default();
    let s = servers.iter().find(|s| s.get("tag").and_then(|t| t.as_str()) == Some(tag))?;
    if !matches!(s.get("type").and_then(|t| t.as_str()).unwrap_or(""), "vless" | "vmess" | "trojan" | "shadowsocks" | "anytls") {
        return None;
    }
    let host = s.get("server").and_then(|h| h.as_str()).unwrap_or("").to_string();
    let port = match s.get("server_port") {
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(serde_json::Value::String(p)) => p.clone(),
        _ => String::new(),
    };
    if host.is_empty() || port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // The shell's test: digits and dots only is an address literal.
    let ip = if host.chars().all(|c| c.is_ascii_digit() || c == '.') {
        host
    } else {
        let name = host.strip_suffix('.').unwrap_or(&host).to_ascii_lowercase();
        read(&ctx.cfg.join("escape-hosts")).lines()
            .filter(|l| !l.starts_with('#'))
            .find_map(|l| { let mut f = l.split_whitespace(); let a = f.next()?; (f.next()? == name).then(|| a.to_string()) })
            .unwrap_or_default()
    };
    if ip.is_empty() { None } else { Some(format!("{ip}:{port}")) }
}

/// rowt #s36: `watch.hold` exists but is not "<stamp>\t<tag>" — a hand edit.
/// The shell's `_watch_hold_retire` removes such a file wherever it reaches
/// `_watch_health`; `load_state` reads it as no hold, so the tick removes it at
/// that same point rather than leaving a file the shell would not.
fn hold_file_malformed(ctx: &Ctx) -> bool {
    let p = hold_file(ctx);
    p.exists() && !matches!(read(&p).trim_end_matches('\n').split_once('\t'), Some((_, t)) if !t.is_empty())
}

/// rowt #s36: the `rowt status` row while the watchdog holds instead of
/// reloading onto a dead pinned server — when `watch.hold` names the server
/// still pinned. Mirrors `_watch_hold_row` word for word.
pub fn hold_row(ctx: &Ctx) -> Option<String> {
    let body = read(&hold_file(ctx));
    let (since, tag) = body.trim_end_matches('\n').split_once('\t')?;
    if tag.is_empty() || ctx.sget("selected") != tag {
        return None;
    }
    let rem = if ctx.sget("failover") == "1" {
        format!("with --failover the follower moves off {tag} as soon as another server answers, and back when {tag} does")
    } else {
        format!("'{PROG} use auto' fails over by itself, or pin another server with '{PROG} use <other>'")
    };
    Some(format!("{:<14}{tag} is dead since {since} UTC — the watchdog holds instead of reloading; {rem}", "escape:"))
}

/// The recovery-cooldown stamp. `watch.restart` is the name the SHELL uses
/// (`WATCH_RESTART`); this read `watch.recovery` for three releases, a file
/// bin/rowt never writes — so a native tick always loaded 0 and the
/// `ROWT_HEALTH_COOLDOWN` gate could never hold it back.
/// (c)'s timestamp, beside `watch.restart` and for the same reason: "recent"
/// has to outlive the tick that observed it.
fn netchange_file(ctx: &Ctx) -> PathBuf {
    ctx.cfg.join("watch.netchange")
}

fn restart_file(ctx: &Ctx) -> PathBuf {
    ctx.cfg.join("watch.restart")
}
fn health_file(ctx: &Ctx) -> PathBuf {
    ctx.cfg.join("watch.health")
}
/// rowt #s36: "<utc stamp>\t<tag>\n" while the watchdog holds instead of
/// reloading onto a dead pinned server. `WATCH_HOLD` in bin/rowt.
fn hold_file(ctx: &Ctx) -> PathBuf {
    ctx.cfg.join("watch.hold")
}

fn load_state(ctx: &Ctx) -> State {
    State {
        captive_flag: ctx.sget("captive") == "1",
        health_fails: read(&health_file(ctx)).trim().parse().unwrap_or(0),
        last_net_id: {
            let n = read(&ctx.cfg.join("watch.net")).trim().to_string();
            if n.is_empty() { None } else { Some(n) }
        },
        last_recovery: read(&restart_file(ctx)).trim().parse().unwrap_or(0),
        last_net_change: read(&netchange_file(ctx)).trim().parse().unwrap_or(0),
        hold: {
            let body = read(&hold_file(ctx));
            match body.trim_end_matches('\n').split_once('\t') {
                Some((since, tag)) if !tag.is_empty() => Some(Hold { since: since.to_string(), tag: tag.to_string() }),
                _ => None,
            }
        },
    }
}

/// Persist the two counters and the captive flag — but only where they CHANGED
/// since `disk` was read, because that is what the shell does and the config
/// tree is compared byte for byte.
///
/// The shell has no `save_state`: it writes each value at the site that changes
/// it, so a tick that changes nothing leaves no trace. Writing unconditionally
/// looks harmless and is not. `sset` appends the key at the end of `state`, so
/// re-writing an unchanged value MOVES it and the file differs; a `0` streak
/// written where the shell `rm`s the file leaves a file the shell never
/// creates; and, worst, `Action::Reload` deletes `watch.health` to clear the
/// streak — an unconditional save immediately wrote the pre-reload count back,
/// so the next single failure re-entered recovery instead of counting 1/3.
///
/// Lossless by construction: `load_state` rebuilds every field from disk at the
/// top of each tick, so a field that matches what is already there has nothing
/// to save. `disk` tracks what this tick has written, since the tick saves
/// twice (after the guard, then after netcheck).
fn save_state(ctx: &Ctx, disk: &mut State, new: &State) {
    if new.captive_flag != disk.captive_flag {
        lifecycle::sset(ctx, "captive", if new.captive_flag { "1" } else { "" });
        disk.captive_flag = new.captive_flag;
    }
    if new.health_fails != disk.health_fails {
        // `rm -f "$WATCH_HEALTH"` (bin/rowt) — a cleared streak is an ABSENT
        // file, not a zero.
        if new.health_fails == 0 {
            let _ = std::fs::remove_file(health_file(ctx));
        } else {
            let _ = std::fs::write(health_file(ctx), format!("{}\n", new.health_fails));
        }
        disk.health_fails = new.health_fails;
    }
    if new.last_net_change != disk.last_net_change {
        let _ = std::fs::write(netchange_file(ctx), format!("{}\n", new.last_net_change));
        disk.last_net_change = new.last_net_change;
    }
    if new.last_recovery != disk.last_recovery {
        let _ = std::fs::write(restart_file(ctx), format!("{}\n", new.last_recovery));
        disk.last_recovery = new.last_recovery;
    }
    if new.hold != disk.hold {
        // An ended hold is an ABSENT file, like a cleared streak.
        match &new.hold {
            Some(h) => { let _ = std::fs::write(hold_file(ctx), format!("{}\t{}\n", h.since, h.tag)); }
            None => { let _ = std::fs::remove_file(hold_file(ctx)); }
        }
        disk.hold = new.hold.clone();
    }
}

// ------------------------------------------------------------------ effects

/// `perform`, minus the two actions the tick has already carried out at the
/// instant the shell carries them out: the discovery journal (before the
/// observation) and corp_sync (before the netcheck observation). Both stay in
/// the plan — the shadow compares plans — so the skip lives here rather than
/// in the FSM.
fn perform_planned(ctx: &Ctx, actions: &[Action]) {
    for a in actions {
        if matches!(a, Action::Journal(_) | Action::CorpSync) {
            continue;
        }
        perform(ctx, std::slice::from_ref(a));
    }
}

fn perform(ctx: &Ctx, actions: &[Action]) {
    for a in actions {
        match a {
            Action::Log(m) => watch_log(ctx, m),
            Action::Audit(m) => crate::shell::audit(&ctx.cfg, m),
            Action::Journal(cap) => journal(ctx, *cap),
            Action::CaptiveProxyOff(svc) => {
                if Mac.proxy_states_off(svc, true).is_err() {
                    watch_log(ctx, &format!("captive: could not drop the proxy (sudoers missing?) — log in after a manual '{PROG} proxy off'"));
                }
            }
            Action::CaptiveProxyOn(svc) => {
                let _ = Mac.proxy_states_on(svc, true);
            }
            // `open` lands in the user's session (the LaunchAgent is an Aqua
            // agent), so the browser gets the page the OS never got to ask for.
            Action::OpenPortal(u) => {
                let ok = Command::new("open").arg(u).stdout(Stdio::null()).stderr(Stdio::null())
                    .status().map(|s| s.success()).unwrap_or(false);
                if !ok {
                    watch_log(ctx, &format!("captive: could not open the browser for {u}"));
                }
            }
            Action::ClearStaleProxy(svc) => {
                let _ = Mac.proxy_states_off(svc, true);
            }
            // Both of these are the real `cmd_reload`, with its output
            // appended to the watch log the way the shell redirects it. Not an
            // inlined render-stop-start: the watchdog's whole job is to leave
            // the machine in the state a hands-on reload would, and that
            // includes the guard it refuses on, the vm branch, and the three
            // state stamps (`proxy_intent`, `intent`, `boot`) the NEXT tick
            // reads to decide whether any of this was deliberate.
            Action::Recover(reason) => {
                // The audit lines bracket the reload and name the watchdog as
                // the actor: "what changed the system, when, and who did it" is
                // the question the audit log exists to answer, and a recovery
                // that looks like a hands-on reload is the exact ambiguity that
                // made the last incident hard to read.
                crate::shell::audit(&ctx.cfg, &format!("BEGIN watchdog recover: cmd_reload — {reason}"));
                let _ = crate::redirected(&watch_log_path(ctx), || lifecycle::cmd_reload(ctx, &crate::here_dir()));
                // Then ASK, rather than believe the return value: a reload can
                // report success and still leave a tunnel that does not carry
                // traffic, which is the failure this whole path exists for.
                std::thread::sleep(std::time::Duration::from_secs(2));
                let up = lifecycle::host_running(ctx).is_some();
                if up && health_ok(ctx).is_some() {
                    watch_log(ctx, "recovery ok — escape tunnel answering");
                    crate::shell::audit(&ctx.cfg, "END   watchdog recover: cmd_reload — ok (tunnel answering)");
                } else {
                    let cool = env_or("ROWT_HEALTH_COOLDOWN", "600");
                    watch_log(ctx, &format!(
                        "recovery INCOMPLETE — router {}, tunnel still not answering (retry after {cool}s)",
                        if up { "up" } else { "DOWN" }));
                    crate::shell::audit(&ctx.cfg, &format!(
                        "END   watchdog recover: cmd_reload — INCOMPLETE (router {})",
                        if up { "up" } else { "down" }));
                }
            }
            // rowt #s139: the reboot restore, bracketed and then checked like
            // a recovery. Its output goes to the watch log, as a reload's does.
            Action::Restore(reason) => {
                crate::shell::audit(&ctx.cfg, &format!("BEGIN watchdog restore after a reboot: cmd_restore — {reason}"));
                let r = crate::redirected(&watch_log_path(ctx), || lifecycle::cmd_restore(ctx));
                let up = lifecycle::host_running(ctx).is_some();
                // A tunnel to ask about only in host mode; local has none.
                let answering = up && (ctx.mode() != "host" || {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    health_ok(ctx).is_some()
                });
                if r.is_ok() && answering {
                    watch_log(ctx, "restore ok — rowt is back as it was before the reboot");
                    crate::shell::audit(&ctx.cfg, "END   watchdog restore: cmd_restore — ok");
                } else if r.is_ok() {
                    // Up and stamped, so the next ticks look after the tunnel
                    // as they would after any start.
                    watch_log(ctx, "restore done — router up, but the escape tunnel is not answering yet");
                    crate::shell::audit(&ctx.cfg, "END   watchdog restore: cmd_restore — router up, tunnel not answering");
                } else {
                    let cool = env_or("ROWT_HEALTH_COOLDOWN", "600");
                    watch_log(ctx, &format!("restore FAILED — router {} (retry after {cool}s)", if up { "up" } else { "DOWN" }));
                    crate::shell::audit(&ctx.cfg, &format!("END   watchdog restore: cmd_restore — FAILED (router {})", if up { "up" } else { "down" }));
                }
            }
            Action::Reload(_) => {
                // No BEGIN here: the planner already emitted it as its own
                // `Action::Audit`, so writing one would log the line twice — and
                // this copy hardcoded "network change", which is now not even the
                // only reason a reload happens.
                let r = crate::redirected(&watch_log_path(ctx), || lifecycle::cmd_reload(ctx, &crate::here_dir()));
                if r.is_ok() {
                    watch_log(ctx, "reload ok");
                    let _ = std::fs::remove_file(ctx.cfg.join("watch.health"));
                    let _ = std::fs::remove_file(hold_file(ctx));
                    crate::shell::audit(&ctx.cfg, "END   watchdog reload — ok");
                } else {
                    watch_log(ctx, "reload FAILED");
                    crate::shell::audit(&ctx.cfg, "END   watchdog reload — FAILED");
                }
            }
            Action::CorpSync => {
                crate::lanelog::begin(&ctx.cfg);
                let _ = crate::corp::sync(ctx, true);
                crate::lanelog::end(&ctx.cfg, "watchdog corp sync: ");
            }
            Action::WriteNetId(n) => {
                let _ = std::fs::write(ctx.cfg.join("watch.net"), format!("{n}\n"));
            }
            Action::MarkUpgrade(v) => crate::upgrade::mark_reloaded(ctx, v),
        }
    }
}

/// The discovery journal (`_discovery_journal`): one JSONL line in
/// log/discovery.log each time what the network and VPN advertise CHANGES.
/// In steady state it writes nothing, which is what makes it readable months
/// later.
///
/// This used to be a different journal rather than a port of that one — a
/// pipe-separated line built from raw `scutil --dns` greps, timestamped
/// without the zone, deduped against the last line of the file instead of the
/// `discovery_sig` state key, and with no `vpn_iface` field at all. Two
/// implementations were writing one log in two schemas, and nothing could read
/// the result. The shape below is the shell's, field for field:
///
///   {"net":…,"vpn_iface":…,"captive":…,"dhcp":[…],"scoped":[…],"ns":[…]}
///
/// `dhcp` is what DHCP advertised (`physical_search`), `scoped` is the internal
/// domains that did NOT come from DHCP — jq's `(.internal_domains // []) -
/// (.physical_search // [])`, which preserves the left order — and `ns` is the
/// corp nameservers. Dedupe is a POSIX `cksum` of those bytes, compared against
/// `discovery_sig` in `state`, so a rotated or truncated log does not make the
/// next tick re-journal a network that has not changed.
fn journal(ctx: &Ctx, cap: CaptiveState) {
    if env_or("ROWT_DISCOVERY_LOG", "1") != "1" {
        return;
    }
    let d = rowt_core::netdetect::parse(&out("scutil", &["--dns"]));
    let nid = net_id(&Mac.detect_iface().unwrap_or_default());
    let vpn = crate::corp::vpn_iface();
    let scoped: Vec<&String> = d.internal_domains.iter().filter(|x| !d.physical_search.contains(x)).collect();
    let line = serde_json::json!({
        "net": nid,
        "vpn_iface": vpn,
        "captive": cap.as_str(),
        "dhcp": d.physical_search,
        "scoped": scoped,
        "ns": d.corp_nameservers,
    })
    .to_string();
    let sig = rowt_core::cksum::posix(line.as_bytes()).to_string();
    if ctx.sget("discovery_sig") == sig {
        return;
    }
    lifecycle::sset(ctx, "discovery_sig", &sig);
    let dir = ctx.logdir();
    let _ = std::fs::create_dir_all(&dir);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("discovery.log")) {
        let _ = writeln!(f, "{} {line}", crate::sh_date("+%Y-%m-%dT%H:%M:%S%z"));
    }
}

/// `_watch_probe` — is the ESCAPE tunnel actually carrying traffic? The
/// self-heal for a wedge that does not move the network: a server-side
/// connection death, a stuck UDP socket. A change-triggered reload cannot see
/// those.
///
/// Through the clash API's delay test (local → selected escape server →
/// target), NOT an HTTP request through the mixed proxy. The mixed-proxy probe
/// is the obvious implementation and the wrong one: its target is routed by the
/// normal rules, so on a censored network it usually goes DIRECT, and a flaky
/// direct-to-CDN path then reads as a wedged tunnel and triggers a recovery
/// that fixes nothing. The delay test forces the traffic through the escape
/// server regardless of routing. Two tries, so one dropped packet is not a
/// verdict.
fn health_ok(ctx: &Ctx) -> Option<u32> {
    health_ok_within(ctx, env_or("ROWT_HEALTH_TIMEOUT", "8").parse().unwrap_or(8))
}

/// `_watch_probe_target` — what the watchdog probes: a concrete server,
/// 'auto' (urltest), or in `best` mode the pick — the selector itself before
/// the first one. Probing `best` by name would ask about an outbound that
/// does not exist: every tick fails, and the streak reloads a router that was
/// fine. Under `use <tag> --failover` the selector may be on a stand-in, and
/// that is health: the selector itself (rowt #s36).
pub fn probe_target(ctx: &Ctx) -> String {
    let sel = { let s = crate::best::escape_sel(ctx); if s.is_empty() { "escape".into() } else { s } };
    if ctx.sget("failover") == "1" { "escape".to_string() } else { sel }
}

/// rowt #s41: `_obs_write` — record what a probe of the escape lane found, in
/// `watch.last` (the tick) or `follow.last` (the follower), for `rowt status`
/// to report without probing again. The bookkeeping is `Obs::next`; the stamp
/// is the shell's `date -u` form.
pub fn obs_write(ctx: &Ctx, file: &str, source: &str, target: &str, result: &str, delay_ms: Option<u32>) {
    use rowt_core::status::Obs;
    let path = ctx.cfg.join(file);
    let prev = Obs::parse(&read(&path));
    let next = Obs::next(prev.as_ref(), &crate::best::utc(None), source, target, result, delay_ms);
    let _ = std::fs::write(path, next.format());
}

/// `_watch_probe <seconds>` — the same probe with an explicit delay timeout, so
/// the confirming probe above can ask with far more patience.
/// The answer is the delay in whole milliseconds (rowt #s41 records it), or
/// None when the test did not answer.
fn health_ok_within(ctx: &Ctx, t: u32) -> Option<u32> {
    let ep = lifecycle::controller(ctx)?;   // API gone = wedged
    let secret = lifecycle::clash_secret(ctx);
    let sel = probe_target(ctx);
    let url = env_or("ROWT_HEALTH_URL", "https://www.gstatic.com/generate_204");
    // `python3 -c 'urllib.parse.quote(u, safe="")'` — in-process, same rules.
    let enc = rowt_core::pyurl::quote(&url, "");
    for try_n in 1..=2 {
        // curl's max-time must exceed the clash delay timeout or it cuts the
        // test short and a slow-but-live tunnel reads as dead.
        let out = Command::new("curl")
            .args(["--noproxy", "*", "-sS", "-m", &(t + 3).to_string(),
                   "-H", &format!("Authorization: Bearer {secret}"),
                   &format!("http://{ep}/proxies/{sel}/delay?timeout={}000&url={enc}", t)])
            .stderr(Stdio::null()).output().ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        if let Some(d) = delay_of(&out) {
            return Some(d);
        }
        if try_n == 1 {
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    }
    None
}

/// `_watch_fresh_flows` — escape-lane connections opened in the last
/// `FLOW_WINDOW_SECS` that have received bytes through the tunnel. Download,
/// not upload: sing-box counts a client's bytes while the dial is still
/// pending, so upload alone would let a wedged tunnel read as flowing. `start`
/// is RFC3339 in the system zone, as is the stamp it is compared with, so a
/// plain prefix compare works. 0 when the API cannot be read.
fn fresh_escape_flows(ctx: &Ctx) -> u32 {
    let Some(body) = lifecycle::clash_curl(ctx, "GET", "/connections", None).filter(|b| !b.is_empty()) else { return 0 };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) else { return 0 };
    let since = crate::sh_date_v(&format!("-{}S", rowt_core::watch::FLOW_WINDOW_SECS), "+%Y-%m-%dT%H:%M:%S");
    if since.len() != 19 {
        return 0;
    }
    count_fresh_flows(&v, &since)
}

/// The filter behind `fresh_escape_flows`, over the clash API's `/connections`
/// body: escape lane (no block/direct/corp outbound in the chain, as `rowt
/// connections` classifies it), opened at or after `since` (a 19-character
/// `YYYY-MM-DDTHH:MM:SS` stamp in the same zone as `start`), bytes received.
fn count_fresh_flows(v: &serde_json::Value, since: &str) -> u32 {
    let Some(conns) = v.get("connections").and_then(|c| c.as_array()) else { return 0 };
    conns.iter().filter(|c| {
        let chains: Vec<&str> = c.get("chains").and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(|t| t.as_str()).collect()).unwrap_or_default();
        let escape = !chains.iter().any(|t| matches!(*t, "block" | "direct" | "corp"));
        let start = c.get("start").and_then(|s| s.as_str()).unwrap_or("");
        let fresh = start.len() >= 19 && start.is_char_boundary(19) && &start[..19] >= since;
        let received = c.get("download").and_then(|d| d.as_u64()).unwrap_or(0) > 0;
        escape && fresh && received
    }).count() as u32
}

// ------------------------------------------------------------------ follow

/// `_follow_has_figure` — does the server have a figure in sing-box's urltest
/// history? Read from `GET /proxies/<tag>`.
fn follow_look(ctx: &Ctx, tag: &str) -> rowt_core::follow::Look {
    let path = format!("/proxies/{}", rowt_core::pyurl::quote(tag, ""));
    match lifecycle::clash_curl(ctx, "GET", &path, None) {
        Some(body) => rowt_core::follow::look(&body),
        None => rowt_core::follow::Look::Unknown,
    }
}

/// `_follow_retest` — ask the group to re-test now. True when it left a live
/// pick in place: moved to another server, or the same one answered again.
fn follow_retest(ctx: &Ctx, pick: &str) -> bool {
    let Some(ep) = lifecycle::controller(ctx) else { return false };
    let secret = lifecycle::clash_secret(ctx);
    let url = env_or("ROWT_HEALTH_URL", "https://www.gstatic.com/generate_204");
    // The group tests each server for at most 15 s (sing-box's TCPTimeout),
    // ten at a time; give the request a little more than that.
    let _ = Command::new("curl")
        .args(["--noproxy", "*", "-sS", "-m", "20",
               "-H", &format!("Authorization: Bearer {secret}"),
               &format!("http://{ep}/group/auto/delay?timeout=15000&url={}", rowt_core::pyurl::quote(&url, ""))])
        .stdout(Stdio::null()).stderr(Stdio::null()).status();
    let new = lifecycle::clash_auto_pick(ctx);
    if let Some(n) = new.as_deref().filter(|n| *n != pick) {
        let m = format!("auto: {pick} stopped answering — re-tested now and moved to {n}");
        watch_log(ctx, &m);
        crate::shell::audit(&ctx.cfg, &format!("watchdog {m}"));
        lifecycle::sset(ctx, "auto_switch", &format!("{} {pick} -> {n}", crate::best::utc(None)));
        return true;
    }
    let now_on = new.unwrap_or_else(|| pick.to_string());
    if follow_look(ctx, &now_on) == rowt_core::follow::Look::Fresh {
        watch_log(ctx, &format!("auto: {pick} lost its figure but answered the re-test — staying on it"));
        return true;
    }
    watch_log(ctx, &format!("auto: {pick} stopped answering and no other server answered the re-test — still on {now_on}"));
    false
}

/// `_follow_delay_ok` — one delay test through `tag` (the watchdog's probe,
/// one try): the follower's own test of a pinned server, since a plain
/// selector never refreshes a member's figure.
fn delay_ok(ctx: &Ctx, tag: &str) -> bool {
    delay_of_tag(ctx, tag).is_some()
}

/// `_follow_delay_ok` with its answer: the delay, or None. One try, the quick
/// timeout — also what `rowt status` makes when nothing fresh was observed.
pub fn delay_of_tag(ctx: &Ctx, tag: &str) -> Option<u32> {
    let ep = lifecycle::controller(ctx)?;
    let secret = lifecycle::clash_secret(ctx);
    let t: u32 = env_or("ROWT_HEALTH_TIMEOUT", "8").parse().unwrap_or(8);
    let url = env_or("ROWT_HEALTH_URL", "https://www.gstatic.com/generate_204");
    let out = Command::new("curl")
        .args(["--noproxy", "*", "-sS", "-m", &(t + 3).to_string(),
               "-H", &format!("Authorization: Bearer {secret}"),
               &format!("http://{ep}/proxies/{}/delay?timeout={t}000&url={}",
                        rowt_core::pyurl::quote(tag, ""), rowt_core::pyurl::quote(&url, ""))])
        .stderr(Stdio::null()).output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    delay_of(&out)
}

/// `_follow_pin_sweep` — the server in use does not answer: the others in
/// servers.json order, the first that answers taken live. That server's tag
/// when one was; None when none answered.
fn pin_sweep(ctx: &Ctx, pin: &str, now: &str) -> Option<String> {
    let servers: Vec<serde_json::Value> = serde_json::from_str(&read(&ctx.cfg.join("servers.json"))).unwrap_or_default();
    for tag in servers.iter().filter_map(|s| s.get("tag").and_then(|t| t.as_str())) {
        if tag == pin || tag == now || !delay_ok(ctx, tag) {
            continue;
        }
        if lifecycle::clash_curl(ctx, "PUT", "/proxies/escape", Some(&format!("{{\"name\":\"{tag}\"}}"))).is_none() {
            continue;
        }
        let m = if now == pin {
            format!("failover: {pin} stopped answering — moved to {tag}")
        } else {
            format!("failover: {now} stopped answering too ({pin} still not answering) — moved to {tag}")
        };
        watch_log(ctx, &m);
        crate::shell::audit(&ctx.cfg, &format!("watchdog {m}"));
        lifecycle::sset(ctx, "failover_switch", &format!("{} {now} -> {tag}", crate::best::utc(None)));
        return Some(tag.to_string());
    }
    watch_log(ctx, &format!("failover: {pin} stopped answering and no other server answered — staying on {now}"));
    None
}

/// `watch follow` — the failover follower; see `rowt_core::follow` for why it
/// exists and when it asks. In `auto` it watches sing-box's pick; for a pin
/// with `--failover` (rowt #s36) it tests the pin itself and the stand-in,
/// `rowt_core::follow::pin_step` deciding each round. Exits when the router
/// stops, when neither selection holds any more, or when the config
/// directory is gone.
fn follow(ctx: &Ctx) {
    let every: u64 = match env_or("ROWT_AUTO_FOLLOW_EVERY", "15").parse() {
        Ok(n) if n >= 1 => n,
        _ => die(&ctx.cfg, "ROWT_AUTO_FOLLOW_EVERY wants whole seconds, at least 1"),
    };
    let mut st = rowt_core::follow::Follow::new(every);
    loop {
        if !ctx.cfg.is_dir() || lifecycle::host_running(ctx).is_none() {
            return;
        }
        let pin = ctx.selection();
        if ctx.sget("failover") == "1" && !pin.is_empty() && pin != "auto" && pin != "best" {
            if let Some(now) = lifecycle::clash_selected(ctx) {
                use rowt_core::follow::{pin_step, Look, PinStep};
                let pin_delay = delay_of_tag(ctx, &pin);
                let pin_alive = pin_delay.is_some();
                let on_pin = now == pin;
                let now_delay = if !on_pin && !pin_alive { Some(delay_of_tag(ctx, &now)) } else { None };
                let now_alive = now_delay.map(|d| d.is_some());
                // rowt #s41: each round's finding, for `rowt status`.
                if pin_alive {
                    obs_write(ctx, "follow.last", "follower", &pin, "ok", pin_delay);
                } else if now_alive == Some(true) {
                    obs_write(ctx, "follow.last", "follower", &now, "ok", now_delay.flatten());
                }
                let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs()).unwrap_or(0);
                match pin_step(on_pin, pin_alive, now_alive) {
                    PinStep::Return => {
                        st = rowt_core::follow::Follow::new(every);
                        if lifecycle::clash_curl(ctx, "PUT", "/proxies/escape", Some(&format!("{{\"name\":\"{pin}\"}}"))).is_some() {
                            let m = format!("failover: {pin} answers again — back on it (was on {now})");
                            watch_log(ctx, &m);
                            crate::shell::audit(&ctx.cfg, &format!("watchdog {m}"));
                            lifecycle::sset(ctx, "failover_switch", &format!("{} {now} -> {pin}", crate::best::utc(None)));
                        }
                    }
                    PinStep::Stay => {
                        if pin_alive {
                            st = rowt_core::follow::Follow::new(every);
                        }
                    }
                    PinStep::Sweep => {
                        if st.should_retest(Look::Lost, t, every) {
                            let found = pin_sweep(ctx, &pin, &now);
                            match found.as_deref() {
                                Some(tag) => obs_write(ctx, "follow.last", "follower", tag, "ok", None),
                                None => obs_write(ctx, "follow.last", "follower", &pin, "fail", None),
                            }
                            st.after_retest(found.is_some(), t, every);
                        } else {
                            // Nothing answers, and the next sweep is not due yet.
                            obs_write(ctx, "follow.last", "follower", &pin, "fail", None);
                        }
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(every));
            continue;
        }
        if pin != "auto" {
            return;
        }
        if let Some(pick) = lifecycle::clash_auto_pick(ctx) {
            let look = follow_look(ctx, &pick);
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs()).unwrap_or(0);
            // rowt #s41: only a test the follower made is a record — a figure
            // is sing-box's last urltest, up to an `auto` interval old, and a
            // record of it every round would outrank the watchdog's streak.
            if st.should_retest(look, now, every) {
                let live = follow_retest(ctx, &pick);
                // The group was tested, not one server: a live pick anywhere is ok.
                obs_write(ctx, "follow.last", "follower", "auto", if live { "ok" } else { "fail" }, None);
                st.after_retest(live, now, every);
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(every));
    }
}

// ------------------------------------------------------------------ command

pub fn cmd(ctx: &Ctx, self_bin: &Path, action: &str) -> Result<String, String> {
    let cfg = &ctx.cfg;
    let plist = plist_path();
    match action {
        "install" | "refresh" => {
            let refresh = action == "refresh";
            // Until 3.12.0 this also remembered ROWT_IMPL (watch_impl) and the
            // shell's shadow switches (shadow_watch, shadow_render) in state.
            // They chose between the shell and rowt-rs, and the shell is gone
            // (rowt #s125), so nothing records or reads them.
            if refresh && !plist.is_file() {
                eprintln!("==> watch not installed — nothing to refresh");
                return Ok(String::new());
            }
            // The admin step comes FIRST, before anything is written: a shell that
            // cannot be asked for a password (an agent's has no terminal) stops
            // here and says why, instead of installing a watcher with no sudoers
            // rule — one that looks installed and fails every proxy repair.
            if !refresh {
                let tmp = std::env::temp_dir().join(format!("rowt-sudoers-{}", std::process::id()));
                std::fs::write(&tmp, sudoers_body()).map_err(|e| e.to_string())?;
                match stderr_of("sudo", &["visudo", "-cf", &tmp.to_string_lossy()]) {
                    Ok(()) => {
                        eprintln!("==> installing scoped passwordless-sudo rule ({SUDOERS}; needs admin once)");
                        if !quiet("sudo", &["install", "-m", "440", "-o", "root", "-g", "wheel",
                                            &tmp.to_string_lossy(), SUDOERS]) {
                            eprintln!("error: could not install {SUDOERS} — a Wi-Fi<->Ethernet switch may prompt for a password");
                        }
                    }
                    Err(verr) => {
                        if verr.contains("terminal is required") || verr.contains("password is required") {
                            let _ = std::fs::remove_file(&tmp);
                            die(cfg, &format!("'{PROG} watch install' needs an admin password once (for {SUDOERS}), and this shell has no terminal to ask for one — run it in your own terminal"));
                        }
                        eprintln!("error: generated sudoers failed validation — skipping it (service-change reloads may prompt)");
                    }
                }
                let _ = std::fs::remove_file(&tmp);
            }
            if let Some(d) = plist.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            std::fs::write(&plist, plist_body(ctx, self_bin)).map_err(|e| e.to_string())?;
            let u = uid();
            let _ = quiet("launchctl", &["bootout", &format!("gui/{u}/{LABEL}")]);
            if !quiet("launchctl", &["bootstrap", &format!("gui/{u}"), &plist.to_string_lossy()])
                && !quiet("launchctl", &["load", "-w", &plist.to_string_lossy()])
            {
                die(cfg, &format!("could not load the LaunchAgent — try: launchctl bootstrap gui/{u} {}", plist.display()));
            }
            if refresh {
                eprintln!("==> watch refreshed for rowt {} (agent reloaded).", env!("ROWT_SHELL_VERSION"));
                return Ok(String::new());
            }
            eprintln!("==> watch installed — auto-reload on network changes + liveness watchdog (recovers a wedged OR crashed tunnel).");
            let c = cfg_of(ctx);
            Ok(format!("  agent:  {}\n  probe:  escape delay-test every {}s; auto-recover after {} failures (>= {}s apart)\n  log:    {}\n  status: {PROG} watch status   ·   remove: {PROG} watch uninstall",
                plist.display(), env_or("ROWT_WATCH_INTERVAL", "120"), c.health_fails, c.health_cooldown,
                watch_log_path(ctx).display()))
        }
        "uninstall" => {
            let u = uid();
            if !quiet("launchctl", &["bootout", &format!("gui/{u}/{LABEL}")]) {
                let _ = quiet("launchctl", &["unload", &plist.to_string_lossy()]);
            }
            let _ = std::fs::remove_file(&plist);
            // rowt #s36: no watchdog, no hold for `status` to report.
            let _ = std::fs::remove_file(hold_file(ctx));
            if Path::new(SUDOERS).is_file() {
                eprintln!("==> removing {SUDOERS} (needs admin)");
                if !quiet("sudo", &["rm", "-f", SUDOERS]) {
                    eprintln!("error: could not remove {SUDOERS} — delete it by hand");
                }
            }
            eprintln!("==> watch uninstalled.");
            Ok(String::new())
        }
        "status" => {
            let mut o = Vec::new();
            o.push(if loaded() {
                format!("watch: LOADED ({LABEL})")
            } else if plist.is_file() {
                format!("watch: installed but NOT loaded — '{PROG} watch install' to (re)load")
            } else {
                format!("watch: not installed — '{PROG} watch install' to enable auto-reload")
            });
            o.push(format!("  agent:   {}", if plist.is_file() { plist.display().to_string() } else { "(none)".into() }));
            // A plist from an older rowt is the failure that hides: the agent
            // loads and reports LOADED while missing settings this version needs.
            if plist_stale(&plist) {
                o.push(format!("  version: STALE — written by an older rowt (no '{PLIST_MARK}')."));
                o.push(format!("           A tick re-syncs it automatically; to do it now: {PROG} watch install"));
            }
            o.push(format!("  sudoers: {}", if Path::new(SUDOERS).is_file() {
                format!("{SUDOERS} (passwordless proxy toggles)")
            } else { "(none — service-change reloads may prompt)".into() }));
            let wl = watch_log_path(ctx);
            if wl.is_file() {
                o.push("  recent:".into());
                let b = read(&wl);
                let lines: Vec<&str> = b.lines().collect();
                for l in &lines[lines.len().saturating_sub(5)..] {
                    o.push(format!("    {l}"));
                }
                return Ok(o.join("\n"));
            }
            // The shell's last statement is `[ -f "$WATCH_LOG" ] && { … }`, so
            // with no log yet the TEST becomes the function's return value and
            // `watch status` exits 1 — on a machine where nothing is wrong. A
            // reporting command that fails for having nothing to report is a
            // bug, but it is the shell's behavior; §6.7 says the fix lands
            // separately, on the shell side, with the gate updated in that commit.
            println!("{}", o.join("\n"));
            std::process::exit(1);
        }
        "tick" => {
            tick(ctx, self_bin);
            Ok(String::new())
        }
        // Internal: the router starts this in `auto` (lifecycle::start_follow).
        "follow" => {
            follow(ctx);
            Ok(String::new())
        }
        _ => die(cfg, &format!("usage: {PROG} watch [install | uninstall | status]")),
    }
}

/// A tick that FINISHED, whatever it did. Stamps `watch.tick` and releases the
/// debounce lock — the shell does both in its EXIT trap, so this is the one
/// place every exit path must go through. `rowt monitor` reads the file's mtime
/// for the watch cell's age: `launchctl list` only says the job is registered,
/// a quiet tick logs nothing, and `watch.lock` does not exist between ticks.
/// Stamped on the way out rather than at entry so "stalled" means exactly one
/// thing: ticks are not completing.
fn finish_tick(ctx: &Ctx, lock: &Path) {
    let _ = std::fs::File::create(ctx.cfg.join("watch.tick"));
    let _ = std::fs::remove_dir(lock);
}

/// The detached half of the plist self-heal, word for word the shell's in
/// `_watch_selfheal_plist`: wait for the old job to be GONE (bootout is
/// asynchronous; a bootstrap issued while launchd still tears the job down
/// fails), with a ceiling, then bootstrap the rewritten plist and write the
/// VERIFIED outcome to watch.log — the tick that spawned it is gone by then, so
/// nothing else can. A job that will not leave is reported and left alone.
const SELFHEAL_RELOAD_SH: &str = r#"
    uid="$1"; label="$2"; plist="$3"; log="$4"; ver="$5"
    say() { printf "%s  %s\n" "$(date "+%Y-%m-%d %H:%M:%S")" "$*" >> "$log" 2>/dev/null || true; }
    sleep 2
    launchctl bootout "gui/$uid/$label" >/dev/null 2>&1 || true
    n=0
    while launchctl print "gui/$uid/$label" >/dev/null 2>&1; do
      n=$((n + 1))
      if [ "$n" -ge 20 ]; then
        say "self-heal: agent $label did not unload within 10s — NOT bootstrapping over it. Watchdog state unknown; fix: rowt watch refresh"
        exit 0
      fi
      sleep 0.5
    done
    out="$(launchctl bootstrap "gui/$uid" "$plist" 2>&1)"; rc=$?
    if launchctl print "gui/$uid/$label" >/dev/null 2>&1; then
      say "self-heal: agent re-bootstrapped for rowt $ver — loaded"
    else
      say "self-heal FAILED: bootstrap rc=$rc${out:+ ($out)} — WATCHDOG NOT LOADED. Fix: rowt watch refresh"
    fi
  "#;

/// Rewrite an agent an older rowt wrote — the shell's `_watch_selfheal_plist`.
/// The marker bump (PLIST_MARK) is the only way a plist change reaches an
/// agent already on disk: brew's post_install never refreshes the agent, so a
/// tick noticing its own marker is out of date is the whole delivery
/// mechanism. rowt-rs's tick lacked it until 3.9.0 (#s92), when rowt-rs became
/// the front door's default and so the tick nearly every agent runs: without
/// it the v4 plist, and every later fix to the plist, would never arrive.
///
/// Rate-limited to once an hour (watch.plistheal) so a plist that somehow never
/// takes cannot loop. The reload is handed to `reload`, the detached launchctl
/// dance in the field and a recorder in tests: no parity case can run it, since
/// the child outlives the case and would reach the real launchctl, and the real
/// agent's label, once the sandbox's shims are cleaned up.
fn selfheal_plist(ctx: &Ctx, self_bin: &Path, plist: &Path, reload: impl FnOnce(&Path)) -> bool {
    if !plist_stale(plist) {
        return false;
    }
    let stamp = ctx.cfg.join("watch.plistheal");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let last: i64 = crate::read(&stamp).trim().parse().unwrap_or(0);
    if now - last < 3600 {
        return false;
    }
    let _ = std::fs::write(&stamp, format!("{now}\n"));
    let body = plist_body(ctx, self_bin);
    if !body.contains(PLIST_MARK) {
        return false;
    }
    let tmp = PathBuf::from(format!("{}.new.{}", plist.display(), std::process::id()));
    if std::fs::write(&tmp, &body).is_err() || std::fs::rename(&tmp, plist).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    watch_log(ctx, &format!("agent plist was written by an older rowt — rewrote it for {}; re-bootstrapping the agent out-of-band (outcome follows)", env!("ROWT_SHELL_VERSION")));
    reload(plist);
    true
}

/// The reload, detached: `launchctl bootout` kills this tick's process group,
/// so done inline it would unload the agent and never reach `bootstrap`. A new
/// session (perl, as the shell does it: macOS ships no setsid binary) outlives
/// the tick. Waits only for perl's parent, which exits as soon as it forks.
fn selfheal_reload_detached(ctx: &Ctx, plist: &Path) {
    let _ = Command::new("perl")
        .args(["-e", "use POSIX (); my $p = fork(); exit 0 if $p; POSIX::setsid(); exec @ARGV",
               "/bin/sh", "-c", SELFHEAL_RELOAD_SH, "_",
               &uid(), LABEL, &plist.to_string_lossy(), &watch_log_path(ctx).to_string_lossy(),
               env!("ROWT_SHELL_VERSION")])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status();
}

/// rowt #s139: the guard's `restore_pending`, asked of the machine before
/// there is an observation, so a tick with the proxy off can tell whether it
/// has a restore to run.
fn reboot_restore_due(ctx: &Ctx) -> bool {
    if ctx.sget("intent") != "up" || ctx.mode() == "vm" {
        return false;
    }
    let boot = lifecycle::boot_id();
    ctx.sget("boot") != boot && lifecycle::router_this_boot(ctx, &boot).is_none()
}

fn tick(ctx: &Ctx, self_bin: &Path) {
    if crate::pool::subscription_update_busy(&ctx.cfg) { return; }
    // The debounce lock is taken UP FRONT, so the crash-recovery, stale-proxy
    // and reload paths can never overlap a concurrent tick — a StartInterval
    // timer tick and a WatchPaths network tick can fire moments apart.
    let lock = ctx.cfg.join("watch.lock");
    if std::fs::create_dir(&lock).is_err() {
        // …unless it is stale. A tick finishes in seconds, so a lock older than
        // a minute means a previous one died without cleaning up. Reclaim it: a
        // leaked lock must never brick the watchdog permanently. (It did once.)
        let stale = std::fs::metadata(&lock).ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .map(|e| e.as_secs() > 60)
            .unwrap_or(false);
        if !stale {
            return;
        }
        let _ = std::fs::remove_dir(&lock);
        if std::fs::create_dir(&lock).is_err() {
            return;
        }
    }
    if crate::pool::subscription_update_busy(&ctx.cfg) {
        finish_tick(ctx, &lock);
        return;
    }
    // Before anything else, as the shell does: if this agent predates the
    // current plist shape, rewrite it. Costs a read on a healthy tick.
    selfheal_plist(ctx, self_bin, &plist_path(), |p| selfheal_reload_detached(ctx, p));
    let cfg = cfg_of(ctx);
    let mut st = load_state(ctx);
    let mut disk = st.clone();

    // A deliberately-off proxy is a normal running state, and the shell exits
    // here — before it reads anything about the machine. Read it first, or the
    // tick probes a captive portal and resolves a hostname on behalf of a user
    // who asked rowt to keep its hands off. The FSM agrees (guard returns an
    // empty plan for this), so exiting early changes no decision.
    //
    // rowt #s139: except after a reboot, when rowt was up before it and the
    // router is not up now. The tick goes on then, to the restore. Asked in
    // this order so a tick with the proxy off reads the boot only when rowt
    // was up, and the router only when the boot has changed.
    if ctx.sget("proxy_intent") == "off" && !reboot_restore_due(ctx) {
        finish_tick(ctx, &lock);
        return;
    }

    // The interface and whether the network MOVED (net_id vs watch.net, which
    // netcheck wrote on the last tick that got that far) are read here, before
    // the probe: the resolver comes from the interface, and the re-probe burst
    // is only for a network that just changed.
    let iface = Mac.detect_iface();
    let moved = iface.as_deref().is_some_and(|i| st.last_net_id.as_deref() != Some(net_id(i).as_str()));
    let (cap, portal, portal_host) = captive_state(&ctx.logdir(), iface.as_deref(), moved);
    // The re-probe burst is the one place a healthy tick spends tens of
    // seconds (≈33 s worst case). Restart the stale-lock clock after it, so
    // "older than a minute" keeps measuring the tick the reclaim comment
    // describes and a concurrent tick cannot reclaim a lock that is merely
    // busy.
    if let Ok(f) = std::fs::File::open(&lock) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
    // Journal HERE, where the shell journals — right after the verdict and
    // before anything is read about the proxy. It stays in the plan as
    // `Action::Journal` because that is what the shadow comparison matches
    // against; `perform` skips it below rather than running it twice.
    journal(ctx, cap);
    let obs = observe(ctx, Some(cap), portal.clone(), portal_host.clone(), true, false, false, 0, None, String::new(), None);
    let g = guard(&obs, &st, &cfg);
    perform_planned(ctx, &g.actions);
    st = g.state;
    save_state(ctx, &mut disk, &st);
    if g.next == Next::Stop {
        finish_tick(ctx, &lock);
        return;
    }

    // Settle, then re-observe: corp_sync and the settle itself can both take the
    // router down, so a single snapshot would be judging a machine that no
    // longer exists.
    std::thread::sleep(std::time::Duration::from_secs(2));
    if lifecycle::host_running(ctx).is_none() {
        finish_tick(ctx, &lock);
        return;
    }
    // Run corp_sync where the shell runs it: BEFORE the netcheck observation,
    // because it can take the router down and the observation has to judge the
    // machine that exists afterwards. netcheck emits `Action::CorpSync` to
    // record that it happened — `perform_planned` skips it, or every tick
    // would sync twice. Bracketed for the lane audit like the shell's, since
    // a tick is not a bracketed command.
    crate::lanelog::begin(&ctx.cfg);
    let _ = crate::corp::sync(ctx, true);
    crate::lanelog::end(&ctx.cfg, "watchdog corp sync: ");
    if lifecycle::host_running(ctx).is_none() {
        finish_tick(ctx, &lock);
        return;
    }
    // `best` re-picks here, where the shell does — but not on a tick where the
    // network just moved: a reload is coming, and measuring over a half-moved
    // interface is noise. The health streak as the LAST tick left it decides
    // whether to measure everyone now (its first failure: the pick may be dead).
    let ifc = Mac.detect_iface().unwrap_or_default();
    {
        let host: serde_json::Value = serde_json::from_str(&read(&ctx.cfg.join("host.json"))).unwrap_or(serde_json::Value::Null);
        let cur = host.get("outbounds").and_then(|o| o.as_array())
            .and_then(|a| a.iter().find(|o| o.get("tag").and_then(|t| t.as_str()) == Some("direct")))
            .and_then(|o| o.get("bind_interface").and_then(|b| b.as_str()))
            .unwrap_or("").to_string();
        if !ifc.is_empty() && ifc == cur {
            crate::pool::watch_subscriptions(ctx, &ifc);
            crate::best::watch_best(ctx, &ifc, &read(&health_file(ctx)));
            // The escape servers' names, re-checked when stale: a provider's
            // new entry addresses reach sing-box through escape-hosts, live.
            if ctx.mode() == "host" {
                crate::escape_dns::refresh(&ctx.cfg, crate::escape_dns::max_age());
            }
        }
    }
    // Offline is the shell's test, `ipconfig getifaddr "$ifc"` empty
    // (ROWT_IFACE can name an interface without an address). `_watch_health`
    // returns before its probe then, so nothing below is asked either, and the
    // planner is told why the probe never ran rather than that it failed.
    let online = !ifc.is_empty() && !String::from_utf8_lossy(&Command::new("ipconfig").args(["getifaddr", &ifc])
        .stderr(Stdio::null()).output().map(|o| o.stdout).unwrap_or_default()).trim().is_empty();
    let offline = ctx.mode() != "local" && !online;
    let hb_delay = if ctx.mode() == "local" || offline { None } else { health_ok(ctx) };
    let hb = ctx.mode() == "local" || hb_delay.is_some();
    // SLOW is not DEAD: only when the quick probe failed, and only when this
    // tick would cross the streak, ask once more with real patience. Recovery
    // is expensive and rare, so one slow probe is cheap insurance against
    // restarting a tunnel that was carrying traffic all along. Deliberately not
    // keyed on curl's error kind — a genuinely wedged tunnel times out too.
    let slow_delay = if !hb && !offline && st.health_fails + 1 >= cfg.health_fails { health_ok_within(ctx, cfg.health_timeout * 3) } else { None };
    let slow = slow_delay.is_some();
    // FLOWING is not WEDGED: only when the patient probe failed as well, ask
    // the router whether connections opened in the last two minutes are still
    // receiving bytes through the tunnel. Mirrors the shell's `_watch_fresh_flows`.
    let flows = if !hb && !offline && st.health_fails + 1 >= cfg.health_fails && !slow { fresh_escape_flows(ctx) } else { 0 };
    // rowt #s36: is the pinned server ITSELF dead? One more question, asked
    // only where the answer could change the decision — the streak crossing,
    // neither the patient probe nor a fresh flow speaking for the tunnel, and
    // the network not the story — and only about a pinned server: a direct TCP
    // connect from the NIC, which never passes through sing-box. Resolving the
    // name and the connect are network calls, so the shell asks under exactly
    // this condition (`_watch_health`), or the two traces would differ.
    let pinned = pinned_tag(ctx);
    // Offline (`_watch_health` returns before its probe when the NIC has no
    // address) there is nothing to ask either.
    let at_decision = online && !hb && st.health_fails + 1 >= cfg.health_fails && !slow && flows == 0
        && !rowt_core::watch::would_hold_for_network(env_or("ROWT_CAPTIVE_CHECK", "1") != "1", Some(cap), st.health_fails + 1, &cfg);
    let paddr = if at_decision { pinned.as_deref().and_then(|t| pinned_addr(ctx, t)) } else { None };
    let reach = paddr.as_deref().map(|a| {
        let (ip, port) = a.rsplit_once(':').unwrap_or((a, ""));
        crate::diag::tcp_reaches(&ifc, ip, port)
    });
    let mut obs2 = observe(ctx, Some(cap), portal, portal_host, hb, offline, slow, flows, pinned, paddr.unwrap_or_default(), reach);
    // Where the shell enters `_watch_health` (phase two, nothing to reload for
    // the network's sake, a tunnel to probe), it also throws away a malformed
    // `watch.hold`; see `hold_file_malformed`.
    {
        let iface_moved = matches!((&obs2.iface, &obs2.bound_iface), (Some(i), b) if Some(i) != b.as_ref());
        let proxy_wrong = obs2.active_service.is_some() && !(obs2.proxy_pointing_ok && obs2.proxy_bypass_ok);
        if !iface_moved && !proxy_wrong && obs2.mode != "local" && st.hold.is_none() && hold_file_malformed(ctx) {
            let _ = std::fs::remove_file(hold_file(ctx));
        }
        // rowt #s41: what this tick observed of the lane, for `rowt status` —
        // recorded where the shell enters `_watch_health` and has its verdict:
        // the network unchanged and the proxy right (a tick that reloads for
        // the network's sake probes nothing there), never in local mode.
        // Offline (no interface) is recorded as such.
        if !iface_moved && !proxy_wrong && obs2.mode != "local" {
            let (result, delay) = if !online { ("offline", None) }
                else if hb { ("ok", hb_delay) }
                else if slow { ("slow", slow_delay) }
                else { ("fail", None) };
            obs_write(ctx, "watch.last", "watchdog", &probe_target(ctx), result, delay);
        }
        // rowt #s105: the spin heal's sample, where `_watch_health` takes it:
        // the probe answered, so the network and the tunnel both work. The
        // cooldown is asked with netcheck's clock and state, so a heal it lets
        // through is never held by `recover_or_hold` (#s106).
        if !iface_moved && !proxy_wrong && obs2.mode != "local" && online && hb {
            let held = rowt_core::watch::recovery_hold(obs2.now, st.last_recovery, cfg.health_cooldown);
            let (log, heal) = spin_check(ctx, held);
            obs2.spin_log = log;
            obs2.spin = heal;
        }
    }
    // rowt #s104: does an upgrade wait for a reload? Asked only where the
    // planner could act on it, as the shell asks right after `_watch_health`
    // answered: nothing reloads for the network's sake and the tunnel answers
    // (or local mode). The dry render, `sysctl` and the clash API are argv the
    // shell runs under exactly this condition. Not on a tick that heals a
    // spin (#s105): its recovery reloads, and the shell's hook skips it too.
    if !rowt_core::watch::reload_needed(&obs2) && rowt_core::watch::healthy(&obs2) && obs2.spin.is_none() {
        obs2.upgrade = crate::upgrade::observe(ctx, obs2.now);
    }
    let n = netcheck(&obs2, &st, &cfg);
    perform_planned(ctx, &n.actions);
    save_state(ctx, &mut disk, &n.state);
    finish_tick(ctx, &lock);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The heal's log line, word for word the shell's (#s105): no gate
    /// compares rowt-rs's own watch log with the shell's, so this does.
    #[test]
    fn the_spin_heal_line_reads_as_the_shells() {
        let cap = Path::new("/c/log/spin-20261118-101500.txt");
        assert_eq!(spin_heal_line(97, 120, 300, "1.13.14", None, cap),
                   "router spinning: 97% cpu with 120 B/s over 300s (sing-box 1.13.14) — evidence in /c/log/spin-20261118-101500.txt");
        assert_eq!(spin_heal_line(97, 0, 300, "", None, cap),
                   "router spinning: 97% cpu with 0 B/s over 300s (sing-box ?) — evidence in /c/log/spin-20261118-101500.txt");
        assert_eq!(spin_heal_line(150, 0, 60, "1.14.2", Some("why"), cap),
                   "router spinning: 150% cpu with 0 B/s over 60s (sing-box 1.14.2 — KNOWN BAD: why) — evidence in /c/log/spin-20261118-101500.txt");
        assert_eq!(spin_heal_line(150, 0, 60, "1.14.2", Some(""), cap), spin_heal_line(150, 0, 60, "1.14.2", None, cap));
    }

    /// `_watch_fresh_flows`'s filter: escape lane, opened at or after the stamp,
    /// and bytes RECEIVED — a connection still dialing can already count the
    /// client's upload, so upload alone must not count.
    #[test]
    fn fresh_flows_count_escape_connections_that_received_bytes_since_the_stamp() {
        let body = serde_json::json!({"connections": [
            {"chains": ["Hong-Server", "escape"], "start": "2026-10-19T20:30:10.5-07:00", "upload": 500, "download": 2000},
            {"chains": ["Hong-Server", "escape"], "start": "2026-10-19T20:31:00.1-07:00", "upload": 517, "download": 0},
            {"chains": ["direct"],                "start": "2026-10-19T20:31:30.0-07:00", "upload": 100, "download": 900},
            {"chains": ["corp"],                  "start": "2026-10-19T20:31:30.0-07:00", "upload": 100, "download": 900},
            {"chains": ["Hong-Server", "escape"], "start": "2026-10-19T20:20:00.0-07:00", "upload": 900, "download": 9000},
            {"chains": ["Hong-Server", "escape"], "start": "2026-10-19T20:29:50.0-07:00", "upload": 10, "download": 1}
        ]});
        // Two: the first (fresh, received) and the last (opened exactly at the stamp).
        assert_eq!(count_fresh_flows(&body, "2026-10-19T20:29:50"), 2);
        assert_eq!(count_fresh_flows(&body, "2026-10-19T20:30:00"), 1, "the one at the stamp drops out");
        assert_eq!(count_fresh_flows(&serde_json::json!({}), "2026-10-19T20:29:50"), 0, "no list, no flows");
        assert_eq!(count_fresh_flows(&serde_json::json!({"connections": [{"chains": ["escape"], "start": "", "download": 5}]}), "2026-10-19T20:29:50"), 0, "no start, not fresh");
    }

    /// The captive verdict decides whether the watchdog DROPS the system
    /// proxy. Getting it wrong on a flaky network strands the machine, and
    /// the only other way to exercise it is a real portal.
    #[test]
    fn a_portal_is_told_apart_from_a_working_network() {
        let v = |s: &str| format!("{:?}", probe_verdict(s, "http://probe.example/x").0);
        // Apple's probe: 200 with "Success" in the body and nothing else.
        assert_eq!(v("<HTML><HEAD><TITLE>Success</TITLE></HEAD></HTML>\n\n200\nredirect="), "Clear");
        // A portal serving its login page under the real URL — 200, wrong body.
        assert_eq!(v("<html>Please sign in to the hotel wifi</html>\n302 moved\n200\nredirect="), "Captive");
        // …one that redirects instead, and one that says so (RFC 6585).
        assert_eq!(v("\n302\nredirect=http://portal.fake/login"), "Captive");
        assert_eq!(v("\n307\nredirect="), "Captive");
        assert_eq!(v("<html>Network Authentication Required</html>\n511\nredirect="), "Captive");
        // Anything else is UNKNOWN, and unknown means hands off. A 404 or a
        // timeout is not evidence of a portal, and acting on it would drop the
        // proxy because the network was briefly unreachable. 403 is a corp web
        // filter as often as a portal, so it stays here on purpose.
        assert_eq!(v("\n404\nredirect="), "Unknown");
        assert_eq!(v("\n403\nredirect="), "Unknown");
        assert_eq!(v("\n500\nredirect="), "Unknown");
        assert_eq!(v(""), "Unknown");
        assert_eq!(v("\n"), "Unknown");
        // `3` alone is not `30x`: the shell tests three characters.
        assert_eq!(v("\n3\nredirect="), "Unknown");
    }

    /// The body is split at the LAST newline, not the first — Apple's page is
    /// multi-line, and splitting at the first would read HTML as a status code.
    /// And a trailing newline (the fixtures have one; `$()` eats it) is not a line.
    #[test]
    fn the_status_code_is_the_last_line_not_the_first() {
        assert_eq!(format!("{:?}", probe_verdict("line one\nline two\nSuccess\n200\nredirect=", "u").0), "Clear");
        assert_eq!(format!("{:?}", probe_verdict("line one\nline two\nSuccess\n200\nredirect=\n", "u").0), "Clear");
    }

    /// The page to open: the redirect when the portal named one, else the
    /// probe URL a portal answered under — and nothing when there is no portal.
    #[test]
    fn the_portal_page_is_the_redirect_or_else_the_probe_url() {
        let p = |s: &str| probe_verdict(s, "http://probe.example/x").1;
        assert_eq!(p("\n302\nredirect=http://portal.fake/login"), Some("http://portal.fake/login".into()));
        assert_eq!(p("<html>sign in</html>\n200\nredirect="), Some("http://probe.example/x".into()));
        assert_eq!(p("<html>Success</html>\n200\nredirect="), None);
        assert_eq!(p("\n404\nredirect="), None);
    }

    /// What `--resolve` pins: the probe URL's host and port — and nothing for
    /// an IP-literal URL, which is every sandbox case and any user pin by
    /// address. Resolving those would add a lookup to every trace for a
    /// hostname that is not one.
    #[test]
    fn only_a_named_probe_host_gets_resolved() {
        let hp = |u: &str| probe_host_port(u).map(|(h, p)| format!("{h}:{p}"));
        assert_eq!(hp("http://captive.apple.com/hotspot-detect.html").as_deref(), Some("captive.apple.com:80"));
        assert_eq!(hp("https://connectivitycheck.example/generate_204").as_deref(), Some("connectivitycheck.example:443"));
        assert_eq!(hp("http://portal.example:8080/x").as_deref(), Some("portal.example:8080"));
        assert_eq!(hp("http://portal.example").as_deref(), Some("portal.example:80"));
        assert_eq!(hp("http://127.0.0.1:8099/portal"), None);
        assert_eq!(hp("http://203.0.113.9/"), None);
        assert_eq!(hp("http://[::1]:8099/x"), None);
        assert_eq!(hp("http:///x"), None);
        assert_eq!(hp(""), None);
    }

    /// The probe's argv, byte for byte — because the harness compares argv and
    /// because the `-w` value is a LITERAL backslash-n, the way the shell's
    /// single quotes deliver it. curl expands the escape itself, so a real
    /// newline here produces the same OUTPUT and a different command line; that
    /// mismatch is what kept a `watch tick` case out of cli-cases.txt.
    #[test]
    fn the_probe_command_line_is_the_one_the_shell_writes() {
        assert_eq!(PROBE_W.as_bytes()[0], b'\\', "the -w format starts with a literal backslash");
        assert!(!PROBE_W.contains('\n'), "a real newline here is a different argv than the shell's");
        assert_eq!(PROBE_W, "\\n%{http_code}\\nredirect=%{redirect_url}");
        assert_eq!(
            probe_args("http://127.0.0.1:8099/portal", "6", None),
            ["-s", "--noproxy", "*", "--max-time", "6", "-w", PROBE_W, "http://127.0.0.1:8099/portal"]
        );
        // `--resolve` sits immediately before `-w`, as it does in the shell.
        assert_eq!(
            probe_args("http://captive.apple.com/x", "6", Some("captive.apple.com:80:203.0.113.5")),
            ["-s", "--noproxy", "*", "--max-time", "6", "--resolve", "captive.apple.com:80:203.0.113.5",
             "-w", PROBE_W, "http://captive.apple.com/x"]
        );
        // The hop rides the SAME pin and the same budget — it is on the probe's
        // own host, which is exactly the name that pin was taken out for.
        let hop = "http://captive.apple.com/x?cmd=redirect&arubalp=7";
        assert_eq!(
            probe_args(hop, "6", Some("captive.apple.com:80:203.0.113.5")),
            ["-s", "--noproxy", "*", "--max-time", "6", "--resolve", "captive.apple.com:80:203.0.113.5",
             "-w", PROBE_W, hop]
        );
    }

    /// The DNS-free fallback's rule, which is deliberately stricter than the
    /// named probe's: ONLY a redirect counts. Without DNS a 200 could be a
    /// router admin page or a hotel TV, and treating that as a portal would
    /// drop the system proxy on a network that was merely slow. The page to
    /// open is the redirect target or nothing — never the fallback URL, which
    /// is an address nobody can reach.
    /// `log/captive.log` is written by BOTH implementations and read by one
    /// person grepping one file, so the vocabulary has to be the same on both
    /// sides — these are the words `_curl_why` prints in bin/rowt. The numbers
    /// are the ones that actually separate one dead network from another: a
    /// name that would not resolve, a SYN into a black hole, and a timeout.
    #[test]
    fn the_probe_log_names_a_failure_the_way_the_shell_names_it() {
        assert_eq!(curl_why(6), "could not resolve host");
        assert_eq!(curl_why(7), "could not connect");
        assert_eq!(curl_why(28), "timed out");
        assert_eq!(curl_why(35), "TLS handshake failed");
        // Anything else still says which status it was, rather than swallowing it.
        assert_eq!(curl_why(52), "curl exit 52");
    }

    /// A portal that answers 200 INLINE names itself only in its body. Without
    /// this the sole address ever learned is the probe's own, which is what the
    /// 2026-09-27 lounge episode logged and opened (task #46).
    #[test]
    fn a_200_inline_portal_is_named_from_its_body() {
        let probe = "http://captive.apple.com/hotspot-detect.html";
        let body = "<META http-equiv=\"refresh\" content=\"0;url=http://portal.lounge.example/login?mac=aa-bb\">\n200\nredirect=";
        let (v, page, host) = probe_verdict(body, probe);
        assert_eq!(v, CaptiveState::Captive);
        // What gets OPENED is unchanged: the probe URL, which the portal intercepts.
        assert_eq!(page.as_deref(), Some(probe));
        assert_eq!(host.as_deref(), Some("portal.lounge.example"));

        // A redirect names itself directly, and its own host wins.
        let (_, page, host) = probe_verdict("\n302\nredirect=http://portal.fake/login?ip=1.2.3.4", probe);
        assert_eq!(page.as_deref(), Some("http://portal.fake/login?ip=1.2.3.4"));
        assert_eq!(host.as_deref(), Some("portal.fake"));

        // A body naming only the probe host teaches nothing, so: no host.
        let (_, _, host) = probe_verdict("<a href=\"http://captive.apple.com/x\">\n200\nredirect=", probe);
        assert_eq!(host, None);

        // Apple's own page is still clear, and a clear verdict names nothing.
        let (v, page, host) = probe_verdict("<HTML>Success</HTML>\n200\nredirect=", probe);
        assert_eq!((v, page, host), (CaptiveState::Clear, None, None));
    }

    #[test]
    fn a_url_host_is_the_authority_without_port_query_or_fragment() {
        assert_eq!(url_host("http://a.example:8080/p?q=1#f").as_deref(), Some("a.example"));
        assert_eq!(url_host("https://b.example").as_deref(), Some("b.example"));
        assert_eq!(url_host("javascript:alert(1)"), None);
        assert_eq!(url_host(""), None);
        // Only http(s) URLs are candidates out of a body.
        assert_eq!(body_url("see javascript:void(0) and data:text/html,x", None), None);
        assert_eq!(body_url("x http://h.example/a\" y", None).as_deref(), Some("http://h.example/a"));
    }

    /// SFO, 2026-09-27: the probe came back 200 with a body whose ONLY URL was
    /// a refresh back to the probe's own host carrying `?cmd=redirect&arubalp=`.
    /// `body_url` skips the probe host, so nothing was named and the host had to
    /// be dug out of browser history — which is the thing the feature exists to
    /// prevent. The query is what tells a hop from a self-reference.
    #[test]
    fn a_portal_that_redirects_via_the_probe_host_is_still_a_hop() {
        let probe = "http://captive.apple.com/hotspot-detect.html";
        let hop = "http://captive.apple.com/hotspot-detect.html?cmd=redirect&arubalp=7";
        let body = |u: &str| format!("<META http-equiv=\"refresh\" content=\"0;url={u}\">");

        assert_eq!(body_hop(&body(hop), "captive.apple.com", probe).as_deref(), Some(hop));
        // A bare self-reference is not a hop — following it would re-probe.
        assert_eq!(body_hop(&body(probe), "captive.apple.com", probe), None);
        // Nor is the probe URL itself, when ROWT_CAPTIVE_URL already has a query.
        assert_eq!(body_hop(&body(hop), "captive.apple.com", hop), None);
        // A foreign host is body_url's job, not this one's.
        assert_eq!(body_hop("x http://portal.example/login?a=1 y", "captive.apple.com", probe), None);
        // Why probe_payload exists: `-w` appends a `redirect=` line, and it is
        // on the probe's host too. Matched against raw stdout it reads as a hop
        // the shell — whose `$body` never holds those lines — would never see.
        let raw = format!("x\n302\nredirect={hop}");
        assert!(body_hop(&raw, "captive.apple.com", probe).is_some(), "raw stdout wrongly yields a hop");
        assert_eq!(body_hop(probe_payload(&raw), "captive.apple.com", probe), None);
        // `&amp;` is what an HTML attribute actually carries; the portal reads
        // these as real parameters, so it is decoded exactly as a browser would.
        let amp = "http://captive.apple.com/h?cmd=redirect&amp;arubalp=7";
        assert_eq!(body_hop(&body(amp), "captive.apple.com", probe).as_deref(),
                   Some("http://captive.apple.com/h?cmd=redirect&arubalp=7"));
    }

    /// The hop is matched against the probe's own host, so it must not be shown
    /// the `redirect=` line that `-w` appends — the shell's `$body` never has it.
    #[test]
    fn the_probe_payload_drops_the_two_w_lines() {
        assert_eq!(probe_payload("<html>hi</html>\n200\nredirect="), "<html>hi</html>");
        assert_eq!(probe_payload("a\nb\n302\nredirect=http://x.example/"), "a\nb");
        // A body of its own with no -w lines is left alone rather than emptied.
        assert_eq!(probe_payload("just-a-line"), "just-a-line");
    }

    #[test]
    fn the_dns_free_fallback_acts_only_on_a_redirect() {
        let v = |body: &str| {
            let (code, redir) = split_probe(body);
            let portal = code == "511" || (code.len() == 3 && code.starts_with("30"));
            portal.then(|| (!redir.is_empty()).then(|| redir))
        };
        // A portal redirecting an intercepted request: act, and open its target.
        assert_eq!(v("\n302\nredirect=http://portal.example/login"), Some(Some("http://portal.example/login".into())));
        assert_eq!(v("\n511\nredirect="), Some(None));
        // Everything else is NOT evidence without a name behind it.
        assert_eq!(v("<html>router admin</html>\n200\nredirect="), None);
        assert_eq!(v("<html>Success</html>\n200\nredirect="), None);
        assert_eq!(v("\n404\nredirect="), None);
        assert_eq!(v("\n403\nredirect="), None);
        assert_eq!(v(""), None);
    }

    /// One parser for both probes: a drift here would let the fallback read a
    /// code the main probe would not.
    #[test]
    fn both_probes_peel_the_write_out_tail_the_same_way() {
        assert_eq!(split_probe("body\n200\nredirect="), ("200".into(), "".into()));
        assert_eq!(split_probe("a\nb\n302\nredirect=http://x/y"), ("302".into(), "http://x/y".into()));
        // A trailing newline is not a line.
        assert_eq!(split_probe("body\n200\nredirect=\n"), ("200".into(), "".into()));
    }

    /// The burst schedule, read the way the shell reads it: `tr ',' ' '`
    /// then word-split, non-numbers skipped. Empty means no retry — that is
    /// what the sandbox sets, and a default there would cost every unknown
    /// tick fifteen seconds.
    #[test]
    fn the_retry_schedule_is_seconds_and_junk_is_skipped() {
        assert_eq!(retry_delays("5,10"), vec![5, 10]);
        assert_eq!(retry_delays("0,0"), vec![0, 0]);
        assert_eq!(retry_delays("3 6 9"), vec![3, 6, 9]);
        assert_eq!(retry_delays("5,,10, x ,2"), vec![5, 10, 2]);
        assert_eq!(retry_delays(""), Vec::<u64>::new());
        assert_eq!(retry_delays("soon"), Vec::<u64>::new());
    }

    /// `jq -e '.delay // empty'`, which is not the same as "delay is truthy".
    #[test]
    fn a_zero_delay_still_counts_as_an_answer() {
        // The one that matters: jq's `//` falls through on null and false
        // ONLY. Reading 0 as falsy would call a live tunnel wedged and fire a
        // recovery on every tick.
        assert!(delay_answered(r#"{"delay":0}"#));
        assert!(delay_answered(r#"{"delay":142}"#));
        assert!(!delay_answered(r#"{"delay":null}"#));
        assert!(!delay_answered(r#"{"delay":false}"#));
        // The clash API's shape when the outbound cannot be reached.
        assert!(!delay_answered(r#"{"message":"An error occurred in the delay test"}"#));
        assert!(!delay_answered("{}"));
        assert!(!delay_answered(""));
        assert!(!delay_answered("not json at all"));
    }

    /// A passwordless-root grant. What keeps it narrow is that it names seven
    /// VERBS rather than the binary — `networksetup *` would let the watchdog
    /// rename network services or read every stored password-protected setting.
    #[test]
    fn the_sudoers_rule_grants_exactly_the_seven_proxy_verbs() {
        let body = sudoers_for("someone");
        let rule = body.lines().find(|l| l.contains("NOPASSWD")).expect("a NOPASSWD line");
        assert!(rule.starts_with("someone ALL=(root) NOPASSWD: "), "scoped to the user: {rule}");
        for verb in ["-setsocksfirewallproxy", "-setsocksfirewallproxystate",
                     "-setwebproxy", "-setwebproxystate",
                     "-setsecurewebproxy", "-setsecurewebproxystate",
                     "-setproxybypassdomains"] {
            assert!(rule.contains(&format!("/usr/sbin/networksetup {verb} *")),
                    "missing {verb} in: {rule}");
        }
        // Seven commas' worth of verbs and no bare binary.
        assert_eq!(rule.matches("/usr/sbin/networksetup").count(), 7);
        assert!(!rule.contains("networksetup *"), "a bare wildcard would grant everything");
        // And it says how to remove itself, since it outlives the process.
        assert!(body.contains("rowt watch uninstall"));
    }

    /// The loaded check names the gui domain, the one `watch install`
    /// bootstraps into, so the answer is the same from a terminal and over SSH.
    #[test]
    fn the_loaded_check_asks_the_gui_domain_by_uid() {
        assert_eq!(agent_target("502"), "gui/502/club.annaslife.rowt.watch");
    }

    /// The LaunchAgent. `AbandonProcessGroup` is the load-bearing key: without
    /// it launchd SIGKILLs the tick's whole process group when the tick exits,
    /// which kills the sing-box a reload just started — the router silently
    /// going down on a network switch.
    /// `plist_stale` is the ONLY path that reaches an agent already on disk:
    /// the formula's post_install `watch refresh` never rewrites the plist under
    /// brew, so a tick noticing its own marker is out of date is the whole
    /// delivery mechanism. The v2 -> v3 bump that moved Program to /bin/sh is
    /// delivered by exactly this returning true — and it had no test at all.
    #[test]
    fn an_agent_from_an_older_rowt_reads_stale_and_the_current_one_does_not() {
        let dir = std::env::temp_dir().join(format!("rowt-plist-stale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("agent.plist");

        let ctx = Ctx::new(std::path::PathBuf::from("/tmp/rowt-test-cfg"));
        std::fs::write(&p, plist_body(&ctx, Path::new("/opt/homebrew/bin/rowt"))).unwrap();
        assert!(!plist_stale(&p), "what this rowt just wrote must not read stale");

        std::fs::write(&p, "<!-- rowt-watch-plist v2 --><plist/>").unwrap();
        assert!(plist_stale(&p), "an older marker must read stale, or nobody gets the fix");

        // Nothing on disk is not stale — there is no agent to re-sync.
        std::fs::remove_file(&p).unwrap();
        assert!(!plist_stale(&p));
        let _ = std::fs::remove_dir(&dir);
    }

    /// rowt #s125. The shell is gone, so the plist names no implementation,
    /// whatever state remembers from before 3.12.0: a watch_impl=bash that
    /// still put ROWT_IMPL=bash in the agent would be harmless (the front door
    /// runs rowt-rs regardless) but would say something untrue.
    #[test]
    fn the_plist_names_no_implementation() {
        let dir = std::env::temp_dir().join(format!("rowt-plist-impl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = Ctx::new(dir.clone());
        for state in ["watch_impl=rust\n", "watch_impl=bash\n", "mode=host\n",
                      "shadow_watch=1\nshadow_render=1\n"] {
            std::fs::write(dir.join("state"), state).unwrap();
            let body = plist_body(&ctx, Path::new("/opt/homebrew/bin/rowt"));
            for k in ["ROWT_IMPL", "ROWT_WATCH_SHADOW", "ROWT_RENDER_SHADOW"] {
                assert!(!body.contains(&format!("<key>{k}</key>")), "{state:?} must write no {k}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// rowt #s92. The tick's self-heal, now on rowt-rs's side too: a plist from
    /// an older rowt is rewritten with this rowt's marker, logged, and handed
    /// to the reload once; within the hour, or for a current plist or none,
    /// nothing happens. Since 3.12.0 (rowt #s125) the rewrite drops the
    /// ROWT_IMPL a watchdog put back on the shell once carried.
    #[test]
    fn a_tick_rewrites_an_agent_from_an_older_rowt_once_an_hour() {
        let dir = std::env::temp_dir().join(format!("rowt-selfheal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = Ctx::new(dir.clone());
        std::fs::write(dir.join("state"), "watch_impl=bash\n").unwrap();
        let plist = dir.join("agent.plist");
        let me = Path::new("/opt/homebrew/bin/rowt");
        let mut reloads = Vec::new();

        // No agent at all: nothing to heal, and no stamp taken.
        assert!(!selfheal_plist(&ctx, me, &plist, |p| reloads.push(p.to_path_buf())));
        assert!(!dir.join("watch.plistheal").exists());

        // An agent from 3.8 that the shell ran: rewritten, with no ROWT_IMPL.
        std::fs::write(&plist, "<!-- rowt-watch-plist v3 --><key>ROWT_IMPL</key><string>bash</string><plist/>").unwrap();
        assert!(selfheal_plist(&ctx, me, &plist, |p| reloads.push(p.to_path_buf())));
        let body = std::fs::read_to_string(&plist).unwrap();
        assert!(body.contains(PLIST_MARK) && !plist_stale(&plist));
        assert!(!body.contains("<key>ROWT_IMPL</key>"));
        assert_eq!(reloads, vec![plist.clone()], "the reload runs once, on the rewritten plist");
        let log = std::fs::read_to_string(dir.join("log/watch.log")).unwrap();
        assert!(log.contains("agent plist was written by an older rowt — rewrote it for"), "{log}");
        assert!(std::fs::read_dir(&dir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains(".new.")),
                "no temp file left behind");

        // Current now: a healthy tick changes nothing.
        assert!(!selfheal_plist(&ctx, me, &plist, |p| reloads.push(p.to_path_buf())));
        // Stale again within the hour (a plist that never takes): left alone.
        std::fs::write(&plist, "<!-- rowt-watch-plist v3 --><plist/>").unwrap();
        assert!(!selfheal_plist(&ctx, me, &plist, |p| reloads.push(p.to_path_buf())));
        // …and healed again once the hour has passed.
        std::fs::write(dir.join("watch.plistheal"), "1000\n").unwrap();
        assert!(selfheal_plist(&ctx, me, &plist, |p| reloads.push(p.to_path_buf())));
        assert_eq!(reloads.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_launch_agent_abandons_the_process_group_it_starts() {
        let ctx = Ctx::new(std::path::PathBuf::from("/tmp/rowt-test-cfg"));
        let body = plist_body(&ctx, Path::new("/opt/homebrew/bin/rowt"));
        assert!(body.contains("<key>AbandonProcessGroup</key><true/>"));
        // The two triggers: a resolver rewrite (every network transition) and
        // the periodic liveness poll.
        assert!(body.contains("/etc/resolv.conf"));
        assert!(body.contains("/var/run/resolv.conf"));
        assert!(body.contains("<key>StartInterval</key>"));
        // It must invoke `watch tick`, not `watch`, and name the front door it
        // was installed from.
        assert!(body.contains("<string>/opt/homebrew/bin/rowt</string>"));
        assert!(body.contains("<string>watch</string>\n    <string>tick</string>"));
        // Program is /bin/sh with rowt as $0, so the LWCR launchd attaches at
        // login pins an OS binary that never changes rather than rowt's own
        // file, which every upgrade replaces. PORTING.md §2.1.
        assert!(body.contains("<string>/bin/sh</string>\n    <string>-c</string>"));
        assert!(body.contains(r#"<string>exec "$0" "$@"</string>"#));
        assert!(body.contains(&format!("<key>Label</key><string>{LABEL}</string>")));
        // Both streams land in watch.log, which is where a recovery's story is.
        assert!(body.contains("/tmp/rowt-test-cfg/log/watch.log"));
    }
}
