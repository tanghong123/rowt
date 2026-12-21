//! Rendering, supervising sing-box, and the up/down/reload path.
//!
//! This is the half of rowt that is not a pure function: it writes files, spawns
//! a long-lived process, and waits for it to answer. Every system-proxy write
//! still goes through `rowt_platform`, which honours ROWT_NO_SYSPROXY — so this
//! whole path can be exercised on a machine that is using rowt for real.

use rowt_core::render::{case_twins, geosites_of, group, lane_sets, overflow_pairs, parse_list, render_host, render_vm,
                        rule_set_json, Filter, Geo, HostInput, Lists, BANDS, CORP_SET_CIDR, RULE_SETS_DIR};
use rowt_platform::{Mac, Platform};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Ctx {
    pub cfg: PathBuf,
    pub port: u16,
    pub clash_port: u16,
}

impl Ctx {
    pub fn new(cfg: PathBuf) -> Self {
        let port = env_num("ROWT_PORT", 7890);
        Ctx { cfg, port, clash_port: env_num("ROWT_CLASH_PORT", 9090) }
    }
    pub fn sb(&self) -> PathBuf { self.cfg.join("bin/sing-box") }
    pub fn host_cfg(&self) -> PathBuf { self.cfg.join("host.json") }
    pub fn vm_cfg(&self) -> PathBuf { self.cfg.join("vm.json") }
    pub fn pidfile(&self) -> PathBuf { self.cfg.join("host.pid") }
    pub fn logdir(&self) -> PathBuf { self.cfg.join("log") }
    pub fn host_log(&self) -> PathBuf { self.logdir().join("host.log") }
    pub fn state(&self) -> String { read(&self.cfg.join("state")) }
    pub fn sget(&self, k: &str) -> String { sget(&self.state(), k) }
    /// `selected` as the render reads it: none is `auto`, which is what runs
    /// (rowt #s137 — a Mac that took a pool and never chose a server).
    pub fn selection(&self) -> String {
        let s = self.sget("selected");
        if s.is_empty() { "auto".into() } else { s }
    }
    pub fn mode(&self) -> String {
        let m = self.sget("mode");
        if m.is_empty() { "host".into() } else { m }
    }
    /// Empty when mode=vm and no vm_ip is known — the shell's `controller`
    /// returns non-zero there, and every caller reads that as "no API".
    pub fn controller(&self) -> String { controller(self).unwrap_or_default() }
}

/// `controller` — where the clash API lives, which in vm mode is the GUEST's.
///
/// The API answers on the machine sing-box runs on: 127.0.0.1 for host and
/// local mode, but the VM's bridged IP on CLASH_PORT+1 when the tunnel lives in
/// the guest. Reading 127.0.0.1 there talks to nothing, which is how `use`,
/// `status` and the collector would all quietly stop working in vm mode.
pub fn controller(ctx: &Ctx) -> Option<String> {
    if ctx.mode() == "vm" {
        let ip = ctx.sget("vm_ip");
        if ip.is_empty() { return None; }
        return Some(format!("{ip}:{}", ctx.clash_port + 1));
    }
    Some(format!("127.0.0.1:{}", ctx.clash_port))
}

/// `clash_secret` — read it, or mint one and remember it.
///
/// Generate-on-first-use, exactly as the shell does. Reading the key without
/// the mint looks equivalent because every config that has ever been rendered
/// already carries one — but on a FRESH config it renders a clash API with an
/// empty secret, which is an unauthenticated control plane that can switch
/// outbounds and list every live connection. No gate can see this: the parity
/// fixtures pin `clash_secret` precisely because minting is nondeterministic
/// (tests/parity/README.md), so both sides read the pinned value and agree.
pub fn clash_secret(ctx: &Ctx) -> String {
    let s = ctx.sget("clash_secret");
    if !s.is_empty() {
        return s;
    }
    // `head -c 24 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | cut -c1-24`
    let mut raw = [0u8; 24];
    if fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut raw))
        .is_err()
    {
        return String::new();
    }
    let s: String = b64(&raw).chars().filter(|c| c.is_ascii_alphanumeric()).take(24).collect();
    sset(ctx, "clash_secret", &s);
    s
}

fn b64(data: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `_boot_id` — through the platform seam, not around it.
///
/// Paired with `intent`, this is what lets the watchdog tell a mid-session
/// crash (same boot, recover it) from a reboot (different boot, restore it as
/// it was, rowt #s139). It
/// is also the most platform-specific thing on this path — `kern.boottime` on
/// a Mac, `/proc/stat`'s `btime` on Linux — so it belongs behind `Platform`
/// with the rest of Phase 5's seam, and a second reader here would be one more
/// place for the two to disagree about what boot it is.
pub fn boot_id() -> String {
    Mac.boot_id().unwrap_or_default()
}

pub fn env_num(k: &str, d: u16) -> u16 {
    std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}
pub fn env_or(k: &str, d: &str) -> String {
    std::env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| d.to_string())
}
/// A file as a string, or "" when it is not there — and a file that is not
/// valid UTF-8 as the shell sees it: `jq -R` turns each invalid byte into
/// U+FFFD and keeps the line, and `read_to_string` would have returned an
/// error that `unwrap_or_default` turned into an EMPTY file. For a lane file
/// that emptied the whole lane on this side, and with the lane rules as live
/// rule-sets the empty lane reached the running router on the next render.
pub fn read(p: &Path) -> String {
    fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}
pub fn sget(state: &str, key: &str) -> String {
    state.lines().filter_map(|l| l.strip_prefix(&format!("{key}="))).next_back().unwrap_or("").into()
}

/// 0600 on a file the shell writes through `mktemp` + `mv`.
///
/// `mktemp` creates its file 0600 and `mv` carries that mode onto the
/// destination, so every file the shell renders this way is owner-only whether
/// or not it also chmods. Rust's `fs::write` creates 0666 & ~umask — 0644 on a
/// normal Mac. For `state` that is a cosmetic difference; for `host.json` and
/// `vm.json`, which carry the escape server's uuid/password, it is the file
/// permission that keeps the credentials off every other account on the
/// machine. Same idiom, same mode.
pub fn private(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o600));
}

/// `reload_if_running` — re-render and restart, but only if the router is up.
///
/// Every edit that changes what gets routed ends here: a lane change, a corp
/// sync, an import. With the router down there is nothing to reload and the
/// next `up` renders anyway, so this is silent; with it up, the `==>` lines are
/// deliberately NOT swallowed, because a watchdog-triggered reload is only
/// legible in watch.log if the restart said whether it worked — and that goes
/// for `router up`'s own `✓ running (pid N)` line, which the shell's
/// `cmd_router restart` prints on stdout. It is returned here, for the caller
/// to print where the shell would: after whatever the arm printed before the
/// reload. A restart that did not come back has reported itself (`SILENT`);
/// whether the arm steps over that or ends on it is the caller's — see
/// `stepped_over`.
pub fn reload_if_running(ctx: &Ctx) -> Result<String, String> {
    if host_running(ctx).is_none() {
        return Ok(String::new());
    }
    eprintln!("==> reloading router");
    // `cmd_render >/dev/null` — the rendered paths are noise here; its `==>`
    // line still shows, and a render that fails ends the command, because the
    // shell's cmd_render dies rather than returning.
    cmd_render(ctx)?;
    router_stop(ctx);
    router_up(ctx)
}

/// A restart that did not come back, stepped over: the arm goes on to its own
/// lines and exits 0, as the shell does where it says `return 0` past one on
/// purpose (`server import --apply`) or runs it as a bare statement under the
/// `set -e` that `main`'s `run_command … || _rc=$?` switches off (the vm arm).
/// The router's no-limbo step has already turned the proxy off, so the machine
/// is not stranded; the exit status is what lies (PORTING.md §6.7). `use`,
/// `use best`, a lane edit and `corp sync` did this too until 3.8.14, and now
/// exit 1 instead (PORTING.md 6.7.3). A `die` on the way — a render that
/// failed validation, no sing-box to run — still ends the command, which is
/// every error here that is not `SILENT`.
pub fn stepped_over<T>(r: Result<T, String>) -> Result<Option<T>, String> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e == crate::SILENT => Ok(None),
        Err(e) => Err(e),
    }
}

/// The cksum of the host.json the running router was started from (`router
/// up`, or the shell's in-place SIGHUP reload of `port`): `ROUTER_CFG_SUM`.
pub fn router_cfg_sum(ctx: &Ctx) -> PathBuf { ctx.cfg.join("host.running") }

/// `cksum < host.json` — "<crc> <bytes>", empty when there is no file (the
/// shell's `|| true`).
pub(crate) fn host_cfg_cksum(ctx: &Ctx) -> String {
    match fs::read(ctx.host_cfg()) {
        Ok(b) => format!("{} {}", rowt_core::cksum::posix(&b), b.len()),
        Err(_) => String::new(),
    }
}

/// `_lanes_apply` — a lane change reaches the running router through the
/// rule-sets it watches (`render::RULE_SETS_DIR`): render, which rewrites the
/// sets, then nothing more when the router was started from exactly the
/// host.json this render produced. Otherwise the restart `reload_if_running`
/// always did, saying why: an older rowt started the router (once, after the
/// upgrade), or host.json differs — a `geosite:` entry came or went, another
/// change was pending. Every lane edit and corp sync end here; `config import`
/// brings servers and keeps restarting. ROWT_LANES_HOT=0 (or ROWT_CORP_HOT=0,
/// the knob's unreleased first name) restores the old always-restart.
pub fn lanes_apply(ctx: &Ctx) -> Result<(), String> {
    if host_running(ctx).is_none() {
        return Ok(());
    }
    cmd_render(ctx)?;
    let pid = read(&ctx.pidfile()).trim_end_matches('\n').to_string();
    let run = read(&router_cfg_sum(ctx)).trim_end_matches('\n').to_string();
    let now = host_cfg_cksum(ctx);
    let hot = lanes_hot();
    if hot == "1" && !run.is_empty() && run == now {
        eprintln!("==> applied live through the lane rule-sets — router not restarted (pid {pid}), no connection dropped");
        return Ok(());
    }
    if hot != "1" {
        eprintln!("==> reloading router (ROWT_LANES_HOT={hot})");
    } else if run.is_empty() {
        eprintln!("==> reloading router (the running router predates live lane updates — once)");
    } else {
        eprintln!("==> reloading router (host.json differs from the one the router runs — a geosite: came or went, or another change was pending)");
    }
    // `cmd_router restart`, whose `up` prints its ✓ line.
    router_stop(ctx);
    say(&router_up(ctx)?);
    Ok(())
}

/// `${ROWT_LANES_HOT:-${ROWT_CORP_HOT:-1}}`.
fn lanes_hot() -> String {
    match std::env::var("ROWT_LANES_HOT") {
        Ok(v) if !v.is_empty() => v,
        _ => env_or("ROWT_CORP_HOT", "1"),
    }
}

/// The four lane files, parsed as the render reads them (`list_json`).
pub fn read_lists(ctx: &Ctx) -> Lists {
    let esc = read(&ctx.cfg.join("escape-domains.txt"));
    let corp = read(&ctx.cfg.join("corp-domains.txt"));
    let blk = read(&ctx.cfg.join("block-domains.txt"));
    let dir = read(&ctx.cfg.join("direct-domains.txt"));
    Lists {
        escape_domains: parse_list(&esc, Filter::Domain),
        corp_domains: parse_list(&corp, Filter::Domain),
        corp_cidrs: parse_list(&corp, Filter::Cidr),
        block_domains: parse_list(&blk, Filter::Domain),
        direct_domains: parse_list(&dir, Filter::Domain),
        escape_exact: parse_list(&esc, Filter::Exact),
        corp_exact: parse_list(&corp, Filter::Exact),
        block_exact: parse_list(&blk, Filter::Exact),
        direct_exact: parse_list(&dir, Filter::Exact),
    }
}

/// Every rule-set file the render owns, `(tag, bytes)`: the 64 lane sets and
/// the corp CIDR set (`render::RULE_SETS_DIR`).
fn rule_set_files(ctx: &Ctx) -> Vec<(String, String)> {
    let lists = read_lists(ctx);
    let mut sets = lane_sets(&lists);
    sets.push((CORP_SET_CIDR.to_string(), rule_set_json("ip_cidr", &lists.corp_cidrs)));
    sets
}

/// `rule-sets/<tag>/<tag>.json` — a directory per set (`render::RULE_SETS_DIR`).
fn set_path(ctx: &Ctx, tag: &str) -> PathBuf { ctx.cfg.join(RULE_SETS_DIR).join(tag).join(format!("{tag}.json")) }

/// `_lane_sets_write` — the rule-set files under `rule-sets/`, from the lane
/// files, as host.json points at them. Unchanged bytes are left alone (a
/// rewrite would make sing-box reload the set for nothing); a change goes to a
/// temp file in the same directory and is renamed over it, so sing-box's
/// watcher only ever reads a whole file. The file it replaces is kept as
/// `<file>.prev` until the render validates (`lanes_restore`).
///
/// Sets that GAINED entries are written before sets that lost them. A lane move
/// touches two files, sing-box watches each on its own, and between the two
/// renames both lanes hold the entry — the band's lane order decides for that
/// instant — rather than neither, which would send it down the default route
/// for the same instant.
fn lanes_write(ctx: &Ctx) -> Result<(), String> {
    let dir = ctx.cfg.join(RULE_SETS_DIR);
    let oops = |p: &Path, e: std::io::Error| format!("could not write the lane rule-sets ({}: {e})", p.display());
    fs::create_dir_all(&dir).map_err(|e| oops(&dir, e))?;
    // The two files contributor PR #5 kept beside host.json (never released)
    // are gone with the move under rule-sets/.
    for stale in ["corp-cidr.json", "corp-sync-domains.json"] {
        let _ = fs::remove_file(ctx.cfg.join(stale));
        let _ = fs::remove_file(ctx.cfg.join(format!("{stale}.prev")));
    }
    let sets = rule_set_files(ctx);
    let (mut grew, mut rest): (Vec<(PathBuf, &String)>, Vec<(PathBuf, &String)>) = (Vec::new(), Vec::new());
    for (tag, bytes) in &sets {
        let p = set_path(ctx, tag);
        let _ = fs::remove_file(prev_of(&p));
        let old = fs::read(&p).ok();
        if old.as_deref() == Some(bytes.as_bytes()) {
            continue;
        }
        let was = old.as_deref().map(entry_count).unwrap_or(0);
        if entry_count(bytes.as_bytes()) > was { grew.push((p, bytes)) } else { rest.push((p, bytes)) }
    }
    for (p, bytes) in grew.into_iter().chain(rest) {
        if let Some(d) = p.parent() {
            fs::create_dir_all(d).map_err(|e| oops(d, e))?;
        }
        if p.is_file() {
            let _ = fs::copy(&p, prev_of(&p));
        }
        // Created 0600, as the shell's mktemp makes its temp file: these hold
        // corp names, and a 0644 file chmod'ed afterwards is a window.
        let tmp = PathBuf::from(format!("{}.tmp", p.display()));
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600)
                .open(&tmp).map_err(|e| oops(&p, e))?;
            f.write_all(bytes.as_bytes()).map_err(|e| oops(&p, e))?;
        }
        private(&tmp);
        fs::rename(&tmp, &p).map_err(|e| oops(&p, e))?;
    }
    Ok(())
}

/// `_lane_sets_warn` — what the bands cannot rank, said once per render on
/// stderr: a twin a hand edit or a bundle left in two lanes (one entry to the router,
/// which takes the first lane's rule), and a band-8 pair the band ranks by
/// lane order where inline ranked by length (`render::overflow_pairs`).
fn lanes_warn(ctx: &Ctx) {
    let lists = read_lists(ctx);
    for (e, la, lb) in case_twins(&lists) {
        eprintln!("warning: {e} is in both the {la} and {lb} lanes — one entry to the router, which takes the {la} lane; remove one");
    }
    for (a, la, b, lb) in overflow_pairs(&lists) {
        eprintln!("warning: {a} ({la}) ranks below {b} ({lb}): both have {BANDS} labels or more, and the deepest band ranks by lane order, not length — move one, or expect names under {a} to take the {lb} lane");
    }
}

/// How many entries a set file holds: its rules' lists, summed. 0 for a file
/// that does not parse, which then counts as having lost everything.
fn entry_count(bytes: &[u8]) -> usize {
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else { return 0 };
    v.get("rules").and_then(Value::as_array).map_or(0, |rules| {
        rules.iter().map(|r| r.as_object().map_or(0, |o| o.values().map(|x| x.as_array().map_or(0, Vec::len)).sum::<usize>())).sum()
    })
}

fn prev_of(p: &Path) -> PathBuf { PathBuf::from(format!("{}.prev", p.display())) }

/// A host render that failed validation puts the previous sets back.
fn lanes_restore(ctx: &Ctx) {
    for (tag, _) in rule_set_files(ctx) {
        let p = set_path(ctx, &tag);
        if prev_of(&p).is_file() {
            let _ = fs::rename(prev_of(&p), &p);
        }
    }
}

/// A render that validated is done with the previous sets.
fn lanes_prev_clear(ctx: &Ctx) {
    for (tag, _) in rule_set_files(ctx) {
        let _ = fs::remove_file(prev_of(&set_path(ctx, &tag)));
    }
}

/// `sset` — replace the last value or append, preserving the rest.
pub fn sset(ctx: &Ctx, key: &str, val: &str) {
    let p = ctx.cfg.join("state");
    let body = read(&p);
    let mut out: Vec<String> = body
        .lines()
        .filter(|l| !l.starts_with(&format!("{key}=")))
        .map(|s| s.to_string())
        .collect();
    out.push(format!("{key}={val}"));
    if fs::write(&p, out.join("\n") + "\n").is_ok() {
        private(&p);
    }
}

/// What a new selection does to `state` before `selected=` itself (rowt #s36):
/// it ends the watchdog's hold on the old pin, and the failover flag follows
/// it, a new failover episode forgetting the last move of the one before.
/// `use` and `config import --replace` (#s137) both come through here.
pub fn begin_selection(ctx: &Ctx, failover: bool) {
    let _ = fs::remove_file(ctx.cfg.join("watch.hold"));
    let fo_was = ctx.sget("failover");
    if failover {
        sset(ctx, "failover", "1");
        if fo_was != "1" && !ctx.sget("failover_switch").is_empty() {
            sset(ctx, "failover_switch", "");
        }
    } else if fo_was == "1" {
        sset(ctx, "failover", "");
    }
}

pub fn host_running(ctx: &Ctx) -> Option<i32> {
    let pid: i32 = read(&ctx.pidfile()).trim().parse().ok()?;
    if pid > 0 && unsafe { libc::kill(pid, 0) } == 0 { Some(pid) } else { None }
}

/// rowt #s139: was the pidfile written before this boot began? A reboot
/// leaves it behind, and the pid it names may since belong to any process,
/// which `host_running` would take for the router. `boot` is `boot_id()`, the
/// boot's start in epoch seconds; unknown, or no pidfile, is not stale.
pub fn pidfile_from_last_boot(ctx: &Ctx, boot: &str) -> bool {
    let Ok(boot) = boot.parse::<u64>() else { return false };
    fs::metadata(ctx.pidfile()).ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|d| d.as_secs() < boot)
}

/// `host_running`, believing no pidfile from an earlier boot.
pub fn router_this_boot(ctx: &Ctx, boot: &str) -> Option<i32> {
    if pidfile_from_last_boot(ctx, boot) { None } else { host_running(ctx) }
}

// ---------------------------------------------------------------- render

/// `_auto_interval`: ROWT_AUTO_INTERVAL, else the saved `use auto --every`, else 20m.
pub fn auto_interval(ctx: &Ctx) -> String {
    rowt_core::render::auto_interval(std::env::var("ROWT_AUTO_INTERVAL").ok().as_deref(),
                                     &ctx.sget("auto_interval"))
}

/// The urltest's settings: the interval above, ROWT_AUTO_TOLERANCE and
/// ROWT_AUTO_INTERRUPT (the shell's group_jq reads the same three).
pub fn urltest(ctx: &Ctx) -> rowt_core::render::UrlTest {
    rowt_core::render::UrlTest::new(auto_interval(ctx), std::env::var("ROWT_AUTO_TOLERANCE").ok().as_deref(),
                                    std::env::var("ROWT_AUTO_INTERRUPT").ok().as_deref())
}

fn escape_outbounds(ctx: &Ctx) -> Result<(Value, String), String> {
    let servers: Vec<Value> =
        serde_json::from_str(&read(&ctx.cfg.join("servers.json"))).unwrap_or_default();
    // `best` renders as a selector defaulting to its pick (`_escape_sel`).
    let selected = crate::best::escape_sel(ctx);
    let auto = urltest(ctx);
    match ctx.mode().as_str() {
        // No tunnel at all: the escape lane's rules point at `direct` instead.
        "local" => Ok((json!([]), format!("127.0.0.1:{}", ctx.clash_port))),
        "vm" => {
            let ip = ctx.sget("vm_ip");
            if ip.is_empty() {
                return Err("vm ip unknown (run: rowt vm up)".into());
            }
            Ok((json!([{"type":"socks","tag":"escape","server":ip,
                        "server_port":ctx.port + 1,"version":"5"}]), String::new()))
        }
        // Detected HERE rather than passed in, because `build_escape_outbounds
        // host` runs its own `detect_iface` and `assemble_host` runs another —
        // two probes of the network per render. Wasteful, and reproduced
        // anyway: `cli-diff` compares the argv trace, and collapsing the two
        // would be a behavior change smuggled in as a tidy-up. Listed in
        // PORTING.md §6.7 to fix on the shell side, where it belongs.
        // Members whose server name rowt checked resolve through dns-escape.
        _ => Ok((rowt_core::escapedns::guard_members(
                     &group(&servers, &Mac.detect_iface().unwrap_or_default(), &selected, &auto),
                     &crate::escape_dns::guarded(&ctx.cfg)),
                 format!("127.0.0.1:{}", ctx.clash_port))),
    }
}

pub fn build_host(ctx: &Ctx) -> Result<Value, String> {
    build_host_with(ctx, true)
}

/// `warn` false: the watchdog's dry render (`upgrade::observe`), which would
/// otherwise repeat the geosite warnings on every tick an upgrade waits.
pub fn build_host_with(ctx: &Ctx, warn: bool) -> Result<Value, String> {
    // Order matters to the argv trace: `assemble_host "$(build_escape_outbounds
    // …)"` runs the substitution first, so the outbound builder's probe lands
    // before assemble's own.
    let (escapes, clash) = escape_outbounds(ctx)?;
    let iface = Mac.detect_iface().unwrap_or_default();
    let cache = ctx.cfg.join("cache");
    let esc_src = read(&ctx.cfg.join("escape-domains.txt"));
    let corp_src = read(&ctx.cfg.join("corp-domains.txt"));
    let blk_src = read(&ctx.cfg.join("block-domains.txt"));
    let cached = |n: &str| cache.join(format!("geosite-{n}.srs")).is_file();
    let all: BTreeSet<String> =
        geosites_of(&esc_src).into_iter().chain(geosites_of(&blk_src)).collect();
    // `_warn_uncached_geosites`, then the corp-lane check: the shell says on
    // stderr which referenced categories this render skips. stderr only, so no
    // gate compares it; whoever runs `rowt reload` reads it.
    for n in all.iter().filter(|_| warn) {
        if !cached(n) {
            eprintln!("error: geosite:{n} not cached — run '{} fetch host' (skipping it in this render)", crate::PROG);
        }
    }
    if warn && !geosites_of(&corp_src).is_empty() {
        eprintln!("error: geosite: in corp-domains.txt is ignored — only the escape and block lanes support geosite:");
    }
    if warn && !geosites_of(&read(&ctx.cfg.join("direct-domains.txt"))).is_empty() {
        eprintln!("error: geosite: in direct-domains.txt is ignored — only the escape and block lanes support geosite:");
    }
    let ads = cache.join("geosite-category-ads-all.srs");
    let local = ctx.mode() == "local";
    Ok(render_host(&HostInput {
        escapes,
        listen: "127.0.0.1".into(),
        port: ctx.port as u64,
        iface: iface.to_string(),
        clash,
        secret: clash_secret(ctx),
        log_level: env_or("ROWT_LOG_LEVEL", "warn"),
        final_route: env_or("ROWT_FINAL", "direct"),
        dns_direct: if local { env_or("ROWT_DNS_LOCAL", "1.1.1.1") } else { env_or("ROWT_DNS_DIRECT", "223.5.5.5") },
        private_default: env_or("ROWT_PRIVATE_DEFAULT", "corp"),
        private_cidrs: ["10.0.0.0/8","172.16.0.0/12","192.168.0.0/16","100.64.0.0/10","169.254.0.0/16"]
            .iter().map(|s| s.to_string()).collect(),
        lists: read_lists(ctx),
        escape_outbound: if local { "direct".into() } else { "escape".into() },
        escape_hosts: ctx.cfg.join("escape-hosts").to_string_lossy().into_owned(),
        ports: rowt_core::ports::rows(&read(&ctx.cfg.join("ports.tsv"))),
        sets_dir: ctx.cfg.join(RULE_SETS_DIR).to_string_lossy().into_owned(),
        geo: Geo {
            escape: geosites_of(&esc_src).into_iter().filter(|n| cached(n)).collect(),
            block: geosites_of(&blk_src).into_iter().filter(|n| cached(n)).collect(),
            sets: all.iter().filter(|n| cached(n))
                .map(|n| (format!("geosite-{n}"),
                          cache.join(format!("geosite-{n}.srs")).to_string_lossy().into_owned()))
                .collect(),
            ads_path: if ads.is_file() { ads.to_string_lossy().into_owned() } else { String::new() },
        },
    }))
}

pub fn cmd_render(ctx: &Ctx) -> Result<String, String> {
    let mode = ctx.mode();
    let servers_n = serde_json::from_str::<Vec<Value>>(&read(&ctx.cfg.join("servers.json")))
        .map(|v| v.len()).unwrap_or(0);
    // `[ "$mode" = local ] || [ -s "$SERVERS" ]` — the shell asks whether the
    // FILE has bytes in it, not whether it holds any servers. `[]` passes, and
    // the render goes on to emit an `auto` selector with nothing under it.
    // Counting the array instead is the better check and still the wrong one to
    // make here (PORTING.md §6.7): `render` succeeding is what `up`, `reload`
    // and `config import` branch on, so tightening it changes three other
    // commands' behavior in a commit that is not about them.
    let has_servers = std::fs::metadata(ctx.cfg.join("servers.json"))
        .map(|m| m.is_file() && m.len() > 0).unwrap_or(false);
    if mode != "local" && !has_servers {
        return Err("no servers — run: rowt server add '<vless://...>' or rowt sub add <url>".into());
    }
    // `die`, as the shell's cmd_render does: an ABORT line in the audit log.
    let tolerance = std::env::var("ROWT_AUTO_TOLERANCE").ok();
    if rowt_core::render::auto_tolerance(tolerance.as_deref()).is_none() {
        crate::die(&ctx.cfg, &format!("ROWT_AUTO_TOLERANCE wants whole milliseconds from 0 to 99999 (got '{}')",
                                      tolerance.unwrap_or_default()));
    }
    // Before the render, not after: the render VALIDATES what it produced by
    // running `sing-box check` on it, so a missing binary would surface as
    // "generated host.json failed validation" — a config problem, on a machine
    // whose only problem is that it has not downloaded the router yet.
    crate::fetch::ensure_singbox(&ctx.cfg, &crate::here_dir(), false)?;
    eprintln!("==> rendering configs (mode={mode}, port={}, servers={servers_n})", ctx.port);
    // The escape servers' names, re-checked over DoH when stale, so this
    // render guards what it can (escape_dns; the shell's cmd_render, same spot).
    crate::escape_dns::before_render(ctx);
    lanes_write(ctx)?;
    lanes_warn(ctx);
    let host = build_host(ctx)?;

    let servers: Vec<Value> =
        serde_json::from_str(&read(&ctx.cfg.join("servers.json"))).unwrap_or_default();
    // rowt #s117: the VM guest's whole config is the escape group, and with no
    // server that group is a selector over nothing, which `sing-box check`
    // refuses ("missing tags"). Local mode promises no server is needed, and the
    // guest is only ever run in vm mode, so there it is simply not rendered —
    // "no servers" meaning servers.json holds no array of them: missing, `[]`
    // (what removing the last one leaves) or unreadable. Host and vm mode still
    // render it and still fail, as they did.
    let guest_wanted = mode != "local" || !servers.is_empty();
    let mut out = vec![(ctx.host_cfg(), host)];
    if guest_wanted {
        let selected = crate::best::escape_sel(ctx);
        let guest = group(&servers, "", &selected, &urltest(ctx));
        out.push((ctx.vm_cfg(), render_vm(&guest, "0.0.0.0", (ctx.port + 1) as u64,
                                          &format!("0.0.0.0:{}", ctx.clash_port + 1),
                                          &clash_secret(ctx), &env_or("ROWT_LOG_LEVEL", "warn"))));
    }

    // Written to a temp file and moved into place: a plain truncate-then-write
    // lets a concurrent reader — sing-box starting while this re-renders — see
    // an empty file and die on "decode config EOF".
    for (path, val) in out {
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(&val).unwrap() + "\n")
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        // Before the check, not after the rename: these hold the escape
        // server's credentials, and the window where they are world-readable
        // is the window `sing-box check` spends on them.
        private(&tmp);
        let ok = Command::new(ctx.sb()).arg("check").arg("-c").arg(&tmp)
            .stdout(Stdio::null()).stderr(Stdio::inherit()).status()
            .map(|s| s.success()).unwrap_or(false);
        if !ok {
            let _ = fs::remove_file(&tmp);
            // A host config that failed puts the lane sets back as they were.
            if path == ctx.host_cfg() {
                lanes_restore(ctx);
            }
            return Err(format!("generated {} failed validation", path.display()));
        }
        fs::rename(&tmp, &path).map_err(|e| format!("mv: {e}"))?;
        // rowt #s104: which rowt rendered this host.json, for the router
        // that starts from it (`upgrade::mark`).
        if path == ctx.host_cfg() {
            crate::upgrade::stamp_render(ctx);
        }
    }
    lanes_prev_clear(ctx);
    if !guest_wanted {
        // Only now, with host.json validated and in place: a render that fails
        // leaves both files as they were. A guest config left from before the
        // last server went would hold that server's credentials, and `diag`
        // would call it OK.
        let _ = fs::remove_file(ctx.vm_cfg());
        return Ok(format!("  host: {}\n  vm:   not rendered (local mode, no servers)", ctx.host_cfg().display()));
    }
    Ok(format!("  host: {}\n  vm:   {}", ctx.host_cfg().display(), ctx.vm_cfg().display()))
}

// ---------------------------------------------------------------- supervision

/// Split sing-box's output the way the shell's python splitter does: per-lane
/// connection failures into lane-*.log, everything else into host.log, with the
/// block flood kept out of host.log entirely.
/// Read by BYTES, not by `.lines()`, and the difference is the whole promise of
/// this function: a line it does not understand goes to host.log VERBATIM.
/// `.lines()` cannot keep that promise — it eats the terminator, so
/// `writeln!` had to put one back, which silently rewrote `\r\n` as `\n` and
/// appended a newline to a final line that never had one. Both showed up the
/// moment `splitter-diff` existed to look.
///
/// `for line in sys.stdin` splits on `\n` ALONE and hands back the terminator
/// as part of the line — verified, because the obvious guess is wrong: this is
/// a TextIOWrapper and universal-newline translation would have turned `\r\n`
/// into `\n`, and it does not. A lone `\r` is not a line break either.
///
/// One divergence left standing: an undecodable byte raises inside Python's
/// `for` — outside the per-line `try` — so the splitter dies and sing-box's
/// output stops being recorded at all. `from_utf8_lossy` keeps going here.
/// Not gated, because sing-box writes UTF-8 and staging a bad byte would be
/// testing the harness; named because "the port is more robust" is still a
/// difference.
///
/// `level` is the configured `ROWT_LOG_LEVEL`, which `up` passes. The router
/// runs at `info` while a named port exists (`render::router_log_level`), and
/// a line below the configured level then reaches neither host.log nor a lane
/// log: both hold what they held at that level. What such a line is good for
/// is read first: the port each connection came in on, which a lane-log line
/// then carries as a fourth field (rowt #s132). Without `level` nothing is
/// filtered, as before.
pub fn run_splitter(host_log: &Path, logdir: &Path, level: Option<&str>) {
    let stdin = std::io::stdin();
    split_stream(BufReader::new(stdin.lock()), host_log, logdir, level);
}

fn split_stream(mut reader: impl BufRead, host_log: &Path, logdir: &Path, level: Option<&str>) {
    let mut h = fs::OpenOptions::new().create(true).append(true).open(host_log).ok();
    let mut lanes: std::collections::HashMap<String, fs::File> = Default::default();
    let floor = level.and_then(rowt_core::render::log_rank);
    let mut ports = ConnPorts::new();
    let mut raw: Vec<u8> = Vec::new();
    loop {
        raw.clear();
        match reader.read_until(b'\n', &mut raw) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&raw);
        let clean = strip_ansi(&line);
        if let Some((id, port)) = parse_inbound(&clean) {
            ports.learn(id, port);
        }
        // A line whose level is below the configured one is one sing-box would
        // not have printed at it. A line with no level we can read is kept, as
        // any line this does not understand is.
        if let (Some(floor), Some(r)) = (floor, line_level(&clean).and_then(rowt_core::render::log_rank)) {
            if r < floor {
                continue;
            }
        }
        if let Some((dom, tag, reason)) = parse_conn(&clean).or_else(|| parse_router_lookup(&clean)) {
            let lane = match tag.as_str() {
                "block" | "direct" | "corp" => tag.clone(),
                _ => "escape".to_string(),
            };
            let ts = find_ts(&clean).unwrap_or_default();
            let f = lanes.entry(lane.clone()).or_insert_with(|| {
                fs::OpenOptions::new().create(true).append(true)
                    .open(logdir.join(format!("lane-{lane}.log"))).unwrap()
            });
            // `m.group(3).rstrip("\n")` — `\n` only. With CRLF input the reason
            // keeps its `\r`, and so does the lane log.
            let reason = reason.trim_end_matches('\n');
            match conn_id(&clean).and_then(|id| ports.port(id)) {
                Some(port) => { let _ = writeln!(f, "{ts}\t{dom}\t{reason}\t{port}"); }
                None => { let _ = writeln!(f, "{ts}\t{dom}\t{reason}"); }
            }
            if lane != "block" {
                if let Some(h) = h.as_mut() { let _ = h.write_all(&raw); }
            }
        } else if let Some(h) = h.as_mut() {
            let _ = h.write_all(&raw);
        }
    }
}

/// The port each recent connection came in on, by sing-box's connection id.
/// A failure is logged within a dial's timeout of its `inbound connection`
/// line (5 s for a direct dial; a tunnel's dial or a slow lookup can take
/// longer), so an id is kept two to four minutes: two generations, the older
/// dropped every two minutes, or sooner past a cap that bounds the memory on
/// a box opening thousands of connections a minute.
struct ConnPorts {
    cur: std::collections::HashMap<String, String>,
    old: std::collections::HashMap<String, String>,
    since: std::time::Instant,
}

impl ConnPorts {
    const SPAN: std::time::Duration = std::time::Duration::from_secs(120);
    const CAP: usize = 100_000;

    fn new() -> Self {
        ConnPorts { cur: Default::default(), old: Default::default(), since: std::time::Instant::now() }
    }

    fn learn(&mut self, id: &str, port: String) {
        if self.since.elapsed() >= Self::SPAN || self.cur.len() >= Self::CAP {
            self.old = std::mem::take(&mut self.cur);
            self.since = std::time::Instant::now();
        }
        self.cur.insert(id.to_string(), port);
    }

    fn port(&self, id: &str) -> Option<&str> {
        self.cur.get(id).or_else(|| self.old.get(id)).map(String::as_str)
    }
}

/// The level word of a sing-box line, `-0800 2026-12-01 16:29:29 INFO [id 0ms] …`
/// (the router renders `timestamp: true`), or of one without the timestamp.
/// `None` for anything else, which is then never filtered.
fn line_level(s: &str) -> Option<&str> {
    let mut t = s.split_whitespace();
    let first = t.next()?;
    let zone = first.len() == 5 && first.starts_with(['+', '-']) && first[1..].bytes().all(|b| b.is_ascii_digit());
    let word = if zone { t.nth(2)? } else { first };
    rowt_core::render::log_rank(word).map(|_| word).filter(|w| w.bytes().all(|b| b.is_ascii_uppercase()))
}

/// The connection id of a line: the digits in `[<id> <elapsed>]`, the first
/// bracket on the line. A line with no id (`inbound/mixed[in]: tcp server
/// started`) has letters there and gives `None`.
fn conn_id(s: &str) -> Option<&str> {
    let rest = &s[s.find('[')? + 1..];
    let id = &rest[..rest.find(' ')?];
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

/// `[<id> …] inbound/<type>[<tag>]: inbound connection from …` → the id and
/// the rowt port the tag stands for: `in` is main, `<name>-in` a named port's
/// (`render`'s inbound tags). Any other inbound names no port.
fn parse_inbound(s: &str) -> Option<(&str, String)> {
    let id = conn_id(s)?;
    let rest = &s[s.find("] inbound/")? + "] inbound/".len()..];
    let lb = rest.find('[')?;
    let rb = lb + 1 + rest[lb + 1..].find(']')?;
    if !rest[rb + 1..].starts_with(": inbound connection from ") {
        return None;
    }
    let port = match &rest[lb + 1..rb] {
        "in" => "main".to_string(),
        tag => tag.strip_suffix("-in").filter(|n| !n.is_empty())?.to_string(),
    };
    Some((id, port))
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c2 in chars.by_ref() {
                if c2 == 'm' { break; }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `open connection to (.+?):\d+ using outbound/\w+\[([^\]]+)\]: (.*)`
///
/// Every guard below is one of the regex's own, and each was missing: a line
/// this declines to parse is written to host.log verbatim, which is the
/// fail-safe. Inventing a lane entry out of a line that is not a connection
/// failure is worse than passing it through.
fn parse_conn(s: &str) -> Option<(String, String, String)> {
    let i = s.find("open connection to ")? + "open connection to ".len();
    let rest = &s[i..];
    let marker = rest.find(" using outbound/")?;
    // `:\d+` — the port is DIGITS. Splitting on the last colon regardless
    // turns `host:abc using outbound/…` into a lane entry the shell never
    // writes.
    let (dom, port) = rest[..marker].rsplit_once(':')?;
    if dom.is_empty() || port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let after = &rest[marker + " using outbound/".len()..];
    // `\w+\[` — the outbound TYPE, then the tag. Finding `[` and `]`
    // independently finds them in the wrong ORDER on a line like
    // `outbound/x]weird[tag]`, and slicing between them then PANICS. The
    // splitter is a separate long-lived process, so that death is silent: the
    // router keeps running and every lane log simply stops.
    let lb = after.find('[')?;
    if lb == 0 || !after[..lb].chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let rb = lb + 1 + after[lb + 1..].find(']')?;
    let tag = after[lb + 1..rb].to_string();
    if tag.is_empty() {
        return None;                       // `[^\]]+` — at least one character
    }
    // `(.*)` then `.rstrip("\n")` — NEWLINES only. A trailing space is part of
    // what sing-box said, and the lane log is tab-separated, so it cannot run
    // into the next field.
    let reason = after[rb + 1..].strip_prefix(": ")?.trim_end_matches('\n').to_string();
    Some((dom.to_string(), tag, reason))
}

/// `router: lookup ([A-Za-z0-9._-]+): (.*)` — a name the ROUTER failed to resolve
/// (the `resolve` rule before the address rules). Only names headed for the
/// direct lane are resolved there, so it files under `direct`, with the reason in
/// the outbound failure's old shape: `lookup <name>: <why>`.
///
/// `re.search` tries every start, so a first occurrence that does not parse must
/// not end the search — hence the loop.
fn parse_router_lookup(s: &str) -> Option<(String, String, String)> {
    const PAT: &str = "router: lookup ";
    let mut from = 0;
    while let Some(off) = s[from..].find(PAT) {
        let start = from + off + PAT.len();
        let rest = &s[start..];
        let n = rest.bytes().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')).count();
        if n > 0 {
            if let Some(why) = rest[n..].strip_prefix(": ") {
                let why = why.split('\n').next().unwrap_or("");
                let dom = &rest[..n];
                return Some((dom.to_string(), "direct".into(), format!("lookup {dom}: {why}")));
            }
        }
        from = from + off + 1;
    }
    None
}

fn find_ts(s: &str) -> Option<String> {
    for i in 0..s.len() {
        // `s.get()` rather than `&s[..]`: a byte offset that lands inside a
        // multibyte character makes the slice panic, and an IDN domain earlier
        // in the line is enough to put it there. Returning None just moves on.
        let Some(w) = s.get(i..i + 19) else { continue };
        let ok = w.as_bytes().iter().enumerate().all(|(j, c)| match j {
            4 | 7 => *c == b'-',
            10 => *c == b' ',
            13 | 16 => *c == b':',
            _ => c.is_ascii_digit(),
        });
        if ok { return Some(w.to_string()); }
    }
    None
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// `nohup` for the daemons (sing-box, the splitter, the collector): each outlives
/// the process that started it, so a hangup on that process's terminal must not
/// reach it. A spawned child stays in its parent's process group — reparenting
/// to launchd changes nothing about that — so a long-running foreground caller
/// (rowt-monitor, whose lane reloads and auto toggles restart the router) would
/// hand a closed terminal's SIGHUP straight to the router. An ignored signal
/// stays ignored across `exec`.
fn ignore_hangup(cmd: &mut Command) {
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }
}

/// `setsid` for the daemons: each starts in a session — and so a process
/// group — of its own, where no signal aimed at the caller's group can land.
/// Ignoring SIGHUP was not enough. On 2026-10-18 a lane edit run over Tailscale
/// SSH had started sing-box, the splitter and the collector inside tailscaled's
/// process group (tailscaled runs an SSH command as its own child, in its own
/// group); when a Tailscale update SIGTERMed tailscaled, launchd's cleanup of
/// that group killed the three with it — no log line, and nothing to bring
/// them back for the 95 s to the next watchdog tick. The shell does the same
/// through perl (`_detach` in bin/rowt). Reparenting to launchd never changes a
/// process group; only setsid does.
///
/// Each also starts from `/`, as daemon(3) does, rather than from the folder
/// the command that started it was typed in (rowt #s142). A daemon lives for
/// days, and as long as one runs its working directory is held: on 2026-12-21
/// sing-box, the splitter and the collector held a git clone, so the box's sync,
/// which leaves alone a clone a process is in, kept it 15 commits behind. Every
/// path a daemon is given is absolute (the config dir, host.json, the logs), so
/// nothing it reads depends on where it starts.
fn own_session(cmd: &mut Command) {
    cmd.current_dir("/");
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            // Fails only for a process-group leader, which a fresh child never is.
            libc::setsid();
            Ok(())
        });
    }
}

/// Returns the live `Child`, not just its pid, and the caller must keep it.
///
/// A spawned process this process never reaps becomes a ZOMBIE when it exits —
/// and `kill(pid, 0)` SUCCEEDS on a zombie. So a sing-box that dies on startup
/// (bad config, port already bound) would read as "running" for as long as
/// rowt-rs lives. bash does not have this problem: it reaps its own background
/// jobs, so its `kill -0` reports the truth. Found by the parity sandbox, whose
/// fake sing-box exits immediately — the shell said "could not start router"
/// and rowt-rs said "✓ running".
pub fn start_router(ctx: &Ctx, split: bool) -> Result<std::process::Child, String> {
    fs::create_dir_all(ctx.logdir()).ok();
    // sing-box logs to STDERR. The shell merges the streams (`2>&1`) before the
    // splitter sees them; piping them separately and reading only one deadlocks
    // the process the moment the unread pipe fills — which looks like a tunnel
    // that stops working. `exec` keeps the pid as sing-box's, not the shell's.
    let merged = format!("exec {} run -c {} 2>&1",
                         shell_quote(&ctx.sb().to_string_lossy()),
                         shell_quote(&ctx.host_cfg().to_string_lossy()));
    let mut cmd = Command::new("sh");
    // stdin is /dev/null, as the shell's `&` job gets in a non-interactive
    // script: a daemon that inherited the caller's stdin would hold that pipe.
    cmd.arg("-c").arg(&merged).stdin(Stdio::null());
    ignore_hangup(&mut cmd);
    own_session(&mut cmd);
    let child = if split {
        // The splitter is its own process, so both outlive this CLI — the shell
        // gets the same shape from process substitution.
        cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());
        let mut child = cmd.spawn().map_err(|e| format!("spawn sing-box: {e}"))?;
        let out = child.stdout.take().ok_or("no stdout")?;
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut splitter = Command::new(me);
        // The configured level, which the render may have raised (see
        // `run_splitter`): the splitter takes it back down for the logs.
        splitter.arg("_splitter").arg(ctx.host_log()).arg(ctx.logdir()).arg(env_or("ROWT_LOG_LEVEL", "warn"))
            .stdin(Stdio::from(out))
            .stdout(Stdio::null()).stderr(Stdio::null());
        ignore_hangup(&mut splitter);
        own_session(&mut splitter);
        splitter.spawn().map_err(|e| format!("spawn splitter: {e}"))?;
        child
    } else {
        let log = fs::OpenOptions::new().create(true).append(true).open(ctx.host_log())
            .map_err(|e| format!("open host.log: {e}"))?;
        let log2 = log.try_clone().map_err(|e| e.to_string())?;
        cmd.stdout(Stdio::from(log)).stderr(Stdio::from(log2));
        cmd.spawn().map_err(|e| format!("spawn sing-box: {e}"))?
    };
    fs::write(ctx.pidfile(), format!("{}\n", child.id())).ok();
    Ok(child)
}

/// `clash_curl` — the one shape every clash API call takes. Reproduced argv for
/// argv (including the `-X GET` the shell always passes and curl would otherwise
/// imply) because `cli-diff` compares the trace: a call that behaves the same but
/// is spelled differently is still a difference, and the next one might not be.
pub fn clash_curl(ctx: &Ctx, method: &str, path: &str, body: Option<&str>) -> Option<String> {
    let secret = clash_secret(ctx);
    let auth = format!("Authorization: Bearer {secret}");
    let url = format!("http://{}{path}", ctx.controller());
    let mut c = Command::new("curl");
    c.args(["--noproxy", "*", "-sS", "-m", "6", "-X", method, "-H", &auth]);
    if let Some(b) = body {
        c.args(["-H", "Content-Type: application/json", "-d", b]);
    }
    let o = c.arg(&url).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

pub(crate) fn clash_ok(ctx: &Ctx) -> bool {
    let secret = clash_secret(ctx);
    Command::new("curl")
        .args(["--noproxy", "*", "-sS", "-m", "2", "-H", &format!("Authorization: Bearer {secret}"),
               &format!("http://{}/version", ctx.controller())])
        .stdout(Stdio::null()).stderr(Stdio::null())
        .status().map(|s| s.success()).unwrap_or(false)
}

pub fn router_ready(ctx: &Ctx, tries: u32, child: &mut std::process::Child) -> bool {
    let mut seen = false;
    for _ in 0..tries {
        std::thread::sleep(std::time::Duration::from_secs(1));
        // Reap first. Without this the exited child stays a zombie, `kill(pid,
        // 0)` keeps succeeding, and `host_running` below would never notice.
        if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) { return false; }
        if host_running(ctx).is_none() { return false; }
        if clash_ok(ctx) { seen = true; }
    }
    seen
}

/// The metrics collector is located the way the monitor is: next to the shell,
/// or in a local cargo build. Its lifetime is tied to the router's — a collector
/// left polling a clash API that is gone spins on connection refusals.
///
/// `_collector_bin` in the shell: `$HERE/bin`, the two cargo builds, then PATH.
/// `$HERE` is `crate::here_dir()`. Until 3.8.34 this used the executable's
/// grandparent instead, which is the checkout for a cargo build but
/// `Cellar/rowt/X` for brew. That folder's `bin/` holds only the three links,
/// so a brew install on ROWT_IMPL=rust never found the collector: each reload
/// stopped the running one and started none. The parity sandbox runs from the
/// checkout, where both answers agree, so it could not see this.
pub fn collector_bin(ctx: &Ctx) -> Option<PathBuf> {
    collector_in(&crate::here_dir(), &ctx.cfg, std::env::var("PATH").ok().as_deref())
}

pub(crate) fn collector_in(here: &Path, cfg: &Path, path: Option<&str>) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let mut cands: Vec<PathBuf> = vec![
        here.join("bin/rowt-collector"),
        here.join("rowt-monitor/target/release/rowt-collector"),
        here.join("rowt-monitor/target/debug/rowt-collector"),
    ];
    // `command -v rowt-collector`.
    if let Some(p) = path {
        cands.extend(p.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("rowt-collector")));
    }
    // rowt-rs only, kept from before: a collector copied into the config tree.
    cands.push(cfg.join("bin/rowt-collector"));
    // `[ -x … ]`, as the shell tests each one.
    cands.into_iter().find(|c| fs::metadata(c).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false))
}

fn collector_running(ctx: &Ctx) -> bool {
    match read(&ctx.cfg.join("collector.pid")).trim().parse::<i32>() {
        Ok(p) => p > 0 && unsafe { libc::kill(p, 0) } == 0,
        Err(_) => false,
    }
}

/// `_start_collector` — the metrics sidecar, tied to the router's lifetime.
///
/// Best-effort at every step: metrics turned off, no collector built, no clash
/// API to poll — each is a reason to do nothing, never a reason to fail the
/// `up` that called it. Without this the router comes up and `rowt mon` stays
/// empty forever, which reads as a broken monitor rather than an absent feed.
pub fn start_collector(ctx: &Ctx) {
    if env_or("ROWT_METRICS", "on") == "off" || collector_running(ctx) {
        return;
    }
    let (Some(bin), Some(ep)) = (collector_bin(ctx), controller(ctx)) else { return };
    let sec = clash_secret(ctx);
    fs::create_dir_all(ctx.logdir()).ok();
    let Ok(log) = fs::OpenOptions::new().create(true).append(true)
        .open(ctx.logdir().join("collector.log")) else { return };
    let Ok(log2) = log.try_clone() else { return };
    let mut cmd = Command::new(&bin);
    cmd.env("ROWT_COLLECT_EP", &ep).env("ROWT_COLLECT_SECRET", &sec).env("ROWT_CFG", &ctx.cfg)
        .stdin(Stdio::null()).stdout(Stdio::from(log)).stderr(Stdio::from(log2));
    // `nohup` — the collector outlives the shell that started it, so a hangup
    // on the terminal `rowt up` was typed into must not reach it.
    ignore_hangup(&mut cmd);
    own_session(&mut cmd);
    if let Ok(c) = cmd.spawn() {
        let _ = fs::write(ctx.cfg.join("collector.pid"), format!("{}\n", c.id()));
    }
}

pub fn stop_collector(ctx: &Ctx) {
    let pf = ctx.cfg.join("collector.pid");
    if let Ok(p) = read(&pf).trim().parse::<i32>() {
        if p > 0 { unsafe { libc::kill(p, libc::SIGTERM) }; }
    }
    let _ = fs::remove_file(&pf);
    if let Some(b) = collector_bin(ctx) {
        let _ = Command::new("pkill").arg("-f").arg(b)
            .stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

fn follow_running(ctx: &Ctx) -> bool {
    match read(&ctx.cfg.join("follow.pid")).trim().parse::<i32>() {
        Ok(p) => p > 0 && unsafe { libc::kill(p, 0) } == 0,
        Err(_) => false,
    }
}

/// `_follow_running`, for `status`.
pub fn follower_running(ctx: &Ctx) -> bool {
    follow_running(ctx)
}

/// `_start_follow` — the failover follower (`watch follow`), tied to the
/// router like the collector: started once the router is healthy, in `auto`
/// or for a pin with `use <tag> --failover`. It is this binary, never a
/// `rowt` found on PATH.
pub fn start_follow(ctx: &Ctx) {
    // In `auto`, and for a pin with `--failover` (rowt #s36): both are the
    // follower's to watch.
    if env_or("ROWT_AUTO_FOLLOW", "1") != "1"
        || (ctx.selection() != "auto" && ctx.sget("failover") != "1")
        || ctx.mode() == "local" || follow_running(ctx) {
        return;
    }
    let Ok(me) = std::env::current_exe() else { return };
    fs::create_dir_all(ctx.logdir()).ok();
    let Ok(log) = fs::OpenOptions::new().create(true).append(true)
        .open(ctx.logdir().join("watch.log")) else { return };
    let Ok(log2) = log.try_clone() else { return };
    let mut cmd = Command::new(me);
    cmd.arg("watch").arg("follow")
        .stdin(Stdio::null()).stdout(Stdio::from(log)).stderr(Stdio::from(log2));
    ignore_hangup(&mut cmd);
    own_session(&mut cmd);
    if let Ok(c) = cmd.spawn() {
        let _ = fs::write(ctx.cfg.join("follow.pid"), format!("{}\n", c.id()));
    }
}

/// `_stop_follow` — only the pid it recorded, never a pattern.
pub fn stop_follow(ctx: &Ctx) {
    let pf = ctx.cfg.join("follow.pid");
    if let Ok(p) = read(&pf).trim().parse::<i32>() {
        if p > 0 { unsafe { libc::kill(p, libc::SIGTERM) }; }
    }
    let _ = fs::remove_file(&pf);
}

pub fn router_stop(ctx: &Ctx) {
    stop_collector(ctx);
    stop_follow(ctx);
    if let Some(pid) = host_running(ctx) {
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    let _ = fs::remove_file(ctx.pidfile());
    // strays: the shell pkills the exact command line, so this does too
    let _ = Command::new("pkill")
        .arg("-f").arg(format!("{} run -c {}", ctx.sb().display(), ctx.host_cfg().display()))
        .stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// The router must never be left down with the system proxy still pointing at
/// it — that strands the network.
/// Prints, because the shell's `( cmd_proxy off )` prints: this fires in the
/// MIDDLE of `router down`'s output, and a caller that swallowed the line would
/// leave "  router stopped" as the only trace of a system proxy that was just
/// switched off underneath it.
pub fn ensure_no_limbo(ctx: &Ctx) {
    if host_running(ctx).is_some() { return; }
    say(&cmd_proxy_off(ctx));
}

/// `cmd_proxy off` — the stamp, then the write.
///
/// The shell has no un-stamped proxy-off on this path: `cmd_revert`,
/// `cmd_restart`, `cmd_uninstall` and `_ensure_no_limbo` all go through
/// `cmd_proxy`, which records the intent before it touches anything. Stamping
/// only at the CLI arm and calling the raw `proxy_off` everywhere else leaves
/// `proxy_intent=on` behind a `rowt down` — and that flag is exactly what the
/// watchdog reads to decide whether an off proxy was deliberate, so the next
/// tick would helpfully turn it back on.
///
/// The one deliberate exception stays raw: the captive-portal drop, which the
/// shell spells `_captive_proxy_off` and documents as "intent stays on".
pub fn cmd_proxy_off(ctx: &Ctx) -> String {
    sset(ctx, "proxy_intent", "off");
    proxy_off(ctx)
}

/// `cmd_proxy on` — the stamp, then the write.
///
/// Stamped BEFORE the router-running guard, like the shell: `rowt proxy on`
/// with the router down still records that you asked for it, and the no-op
/// path that prints "router not running" leaves `proxy_intent=on` behind.
pub fn cmd_proxy_on(ctx: &Ctx, force: bool) -> String {
    sset(ctx, "proxy_intent", "on");
    proxy_on(ctx, force)
}

fn guarded() -> bool {
    std::env::var("ROWT_NO_SYSPROXY").as_deref() == Ok("1")
}

pub fn proxy_off(_ctx: &Ctx) -> String {
    let p = Mac;
    let Some(svc) = p.active_service() else {
        return "  no active network service — proxy already effectively off".into();
    };
    if p.proxy_any_on(&svc) {
        let _ = p.proxy_states_off(&svc, false);
        // Say what happened, not what would have happened: reporting "proxy off"
        // while the guard silently blocked it is how a test convinces you it
        // broke something, or worse, that it didn't.
        if guarded() {
            return format!("  system proxy left alone for '{svc}' — ROWT_NO_SYSPROXY=1");
        }
        format!("  proxy off for '{svc}'")
    } else {
        format!("  proxy already off for '{svc}' — no change (no sudo)")
    }
}

pub fn proxy_on(ctx: &Ctx, force: bool) -> String {
    let p = Mac;
    // Resolved BEFORE the router-running guard, because the shell resolves it
    // before its own — `svc` is computed once at the top of cmd_proxy for every
    // action. Short-circuiting would skip four probes the shell makes, and
    // cli-diff compares the argv trace.
    let svc = p.active_service();
    if !force && host_running(ctx).is_none() {
        return format!(
            "  router not running — nothing is listening on 127.0.0.1:{} yet.\n  start it first:  rowt up      (that renders, starts the router, and sets the proxy)\n  override anyway: rowt proxy on --force",
            ctx.port
        );
    }
    let Some(svc) = svc else {
        return "no active network service — connect a network first".into();
    };
    let pointing = p.proxy_pointing_ok(&svc, ctx.port);
    let extra = crate::hotspot_bypass(&ctx.cfg);
    let bypass = rowt_platform::bypass_ok(&svc, &extra);
    if pointing && bypass {
        return format!("  ✓ '{svc}' already proxied to 127.0.0.1:{} with local bypass — no change (no sudo)", ctx.port);
    }
    let mut out = String::new();
    if !pointing {
        if guarded() {
            eprintln!("==> system proxy left alone — ROWT_NO_SYSPROXY=1");
        } else {
            eprintln!("==> pointing '{svc}' system proxy at 127.0.0.1:{} (SOCKS + HTTP; needs admin)", ctx.port);
        }
        // `|| _proxy_admin_die`. This used to drop the error on the floor and
        // carry on to the bypass list, where the shell dies — invisible to the
        // gate until a scenario could make sudo refuse (ROWT_PARITY_SUDO).
        if let Err(e) = p.proxy_set(&svc, ctx.port) {
            // `_ns_write` shows sudo's own words before the chain gives up.
            if !e.is_empty() && !e.starts_with("sudo networksetup") {
                eprintln!("{e}");
            }
            // One cause has a different answer: a shell with no terminal can
            // never be asked for the password, so "sudo -v" is no advice there.
            if e.contains("terminal is required") || e.contains("password is required") {
                crate::die(&ctx.cfg, &format!("setting the system proxy needs an admin password, and this shell has no terminal to ask for one — run '{p}' in your own terminal, or install the passwordless rule once, also there: '{w}'",
                    p = format!("{} proxy on", crate::PROG), w = format!("{} watch install", crate::PROG)));
            }
            crate::die(&ctx.cfg, &format!("could not set system proxy (admin required). Run: sudo -v, then '{} proxy on'", crate::PROG));
        }
    } else {
        out.push_str(&format!("  proxy already pointing at 127.0.0.1:{} — left as is\n", ctx.port));
    }
    if !bypass {
        let _ = p.proxy_set_bypass(&svc, &rowt_platform::bypass_want(&extra));
        if guarded() {
            out.push_str("  (system proxy left alone — ROWT_NO_SYSPROXY=1)");
        } else {
            out.push_str("  ✓ proxy bypass set (*.local / private ranges / captive-probe hosts)");
        }
    } else {
        out.push_str("  ✓ local/mDNS bypass already set — left as is");
    }
    out
}

/// `_hotspot_apply` — after a hotspot-lane change, refresh the live bypass
/// list, but only where rowt already owns the proxy. With the proxy off or
/// pointed elsewhere the list is picked up by the next `proxy on` — writing it
/// now would be editing a proxy configuration that is not rowt's.
pub fn hotspot_apply(ctx: &Ctx) -> String {
    let p = Mac;
    let svc = p.active_service().filter(|s| p.proxy_pointing_ok(s, ctx.port));
    let Some(svc) = svc else {
        return format!("  (system proxy not pointing at rowt — the bypass list is applied by the next '{} proxy on')", crate::PROG);
    };
    let extra = crate::hotspot_bypass(&ctx.cfg);
    if rowt_platform::bypass_ok(&svc, &extra) {
        return format!("  ✓ proxy bypass already current for '{svc}'");
    }
    let _ = p.proxy_set_bypass(&svc, &rowt_platform::bypass_want(&extra));
    if guarded() {
        "  (system proxy left alone — ROWT_NO_SYSPROXY=1)".into()
    } else {
        format!("  ✓ proxy bypass refreshed for '{svc}' (hotspot lane)")
    }
}

/// The escape selector's current pick, via the clash API. None when the router
/// is down or the API does not answer — the shell omits the line entirely then.
pub fn clash_selected(ctx: &Ctx) -> Option<String> {
    let body = clash_curl(ctx, "GET", "/proxies/escape", None)?;
    let v: Value = serde_json::from_str(&body).ok()?;
    v.get("now")?.as_str().filter(|s| !s.is_empty()).map(|s| s.to_string())
}

/// `clash_auto_pick` — the server sing-box's urltest `auto` is on, live.
pub fn clash_auto_pick(ctx: &Ctx) -> Option<String> {
    let body = clash_curl(ctx, "GET", "/proxies/auto", None)?;
    let v: Value = serde_json::from_str(&body).ok()?;
    v.get("now")?.as_str().filter(|s| !s.is_empty()).map(|s| s.to_string())
}

/// An HTTP status through a proxy, "000" when it never answered.
pub fn curl_code(proxy: &str, url: &str) -> String {
    curl_code_rc(proxy, url).0
}

/// `curl_code` and curl's exit status, whose 28 is its own `-m 8` running out:
/// the one way to tell a slow link from a dead one when both read 000.
pub fn curl_code_rc(proxy: &str, url: &str) -> (String, Option<i32>) {
    let out = Command::new("curl")
        .args(["-sS", "-m", "8", "-x", proxy, "-o", "/dev/null", "-w", "%{http_code}", url])
        .stderr(Stdio::null()).output();
    match out {
        Ok(o) if !o.stdout.is_empty() => (String::from_utf8_lossy(&o.stdout).trim().to_string(), o.status.code()),
        Ok(o) => ("000".into(), o.status.code()),
        Err(_) => ("000".into(), None),
    }
}

/// `curl -sS -m 8 --noproxy '*' …` — the same probe with the proxy left OUT.
///
/// For a hotspot-lane name, which the OS keeps off the proxy: the path worth
/// probing is the one the OS takes, so here `--noproxy` is the point rather
/// than the mistake it would be alongside `-x`.
pub fn curl_code_direct(url: &str) -> String {
    let out = Command::new("curl")
        .args(["-sS", "-m", "8", "--noproxy", "*", "-o", "/dev/null", "-w", "%{http_code}", url])
        .stderr(Stdio::null()).output();
    match out {
        Ok(o) if !o.stdout.is_empty() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => "000".into(),
    }
}

/// `tail -8 "$HOST_LOG" >&2` — the last thing sing-box said before it gave up,
/// on STDERR like the shell's: `use`/`use best` drop the restart's stdout, and
/// this is the one thing on it a user would want to see.
fn tail_host_log(ctx: &Ctx) {
    if let Ok(o) = Command::new("tail").arg("-8").arg(ctx.host_log()).stderr(Stdio::inherit()).output() {
        eprint!("{}", String::from_utf8_lossy(&o.stdout));
    }
}

pub fn router_up(ctx: &Ctx) -> Result<String, String> {
    if let Some(pid) = host_running(ctx) {
        return Ok(format!("  router already running (pid {pid})"));
    }
    if !ctx.host_cfg().is_file() {
        // Printed, not swallowed: `cmd_router up` renders inline when there is
        // no config yet and the shell shows where it put it. Only the caller
        // that spells it `cmd_render >/dev/null` gets to be quiet.
        say(&cmd_render(ctx)?);
    }
    // A missing or too-old sing-box is the single most common reason a fresh
    // machine cannot come up, and it is fixable here: fetch it before the start
    // rather than reporting a spawn failure the user cannot act on.
    crate::fetch::ensure_singbox(&ctx.cfg, &crate::here_dir(), false)?;
    eprintln!("==> starting rule-router on 127.0.0.1:{}", ctx.port);
    // What this router runs, for `corp_apply` — recorded only once it is up.
    let cfgsum = host_cfg_cksum(ctx);
    let _ = fs::remove_file(router_cfg_sum(ctx));
    crate::upgrade::clear(ctx);
    let mut child = start_router(ctx, true)?;
    let pid = child.id();
    if router_ready(ctx, 5, &mut child) {
        let _ = fs::write(router_cfg_sum(ctx), format!("{cfgsum}\n"));
        crate::upgrade::mark(ctx);
        start_collector(ctx);
        start_follow(ctx);
        return Ok(format!("  ✓ running (pid {pid})"));
    }
    eprintln!("error: router did not come up healthy within 5s (exited or API wedged) — see {}",
              ctx.host_log().display());
    tail_host_log(ctx);
    eprintln!("==> retrying once (plain log, after a short settle)…");
    router_stop(ctx);
    let _ = child.try_wait();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let mut child = start_router(ctx, false)?;
    let pid = child.id();
    if router_ready(ctx, 5, &mut child) {
        let _ = fs::write(router_cfg_sum(ctx), format!("{cfgsum}\n"));
        crate::upgrade::mark(ctx);
        start_collector(ctx);
        start_follow(ctx);
        return Ok(format!("  ✓ running (pid {pid})  [plain log]"));
    }
    let _ = child.try_wait();
    // Reported here rather than through the error string, because the shell
    // prints the message, THEN the log tail, THEN clears the proxy — and an
    // error that surfaces only at the top level would land after all of it.
    eprintln!("error: router failed to come up healthy — see {}", ctx.host_log().display());
    tail_host_log(ctx);
    ensure_no_limbo(ctx);
    Err(crate::SILENT.into())
}

pub fn router_down(ctx: &Ctx) -> String {
    router_stop(ctx);
    ensure_no_limbo(ctx);
    "  router stopped".into()
}

// ---------------------------------------------------------------- the arms
//
// `up`, `down`, `reload` and `restart` are COMPOSITIONS: each one drives the
// same handful of steps — render, router, proxy, VM — in a particular order,
// and the order is the behaviour. They print as they go rather than returning
// one assembled string, because that is what the shell does and what the
// interleaving has to match: `router down` clears a stranded proxy in the
// middle of its own output, so a caller that buffered its pieces would report
// them in an order that never happened.
//
// `[ -s "$SERVERS" ]` is the shell's guard and stays byte-shaped (PORTING.md
// §6.7): `[]` is two bytes, so a config whose server list is an empty array
// passes it and then renders a selector with nothing under it.
/// `echo` only when there is something to echo. An arm that already printed as
/// it went returns an empty string, and a blank line where the shell emits
/// nothing is a difference like any other.
fn say(s: &str) {
    if !s.is_empty() {
        println!("{s}");
    }
}

fn has_servers(ctx: &Ctx) -> bool {
    fs::metadata(ctx.cfg.join("servers.json")).map(|m| m.is_file() && m.len() > 0).unwrap_or(false)
}

/// Whether `reload` and `restart` have a router to bring back: servers, or
/// local mode, which needs none (rowt #s117). The watchdog recovers through
/// `cmd_reload`, so without the second half a local-mode router with an empty
/// pool could never be recovered. `port`'s apply step asks the same.
fn has_router_to_bounce(ctx: &Ctx) -> bool {
    ctx.sget("mode") == "local" || has_servers(ctx)
}

fn pkill(pattern: &str) {
    let _ = Command::new("pkill").arg("-f").arg(pattern)
        .stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// `cmd_revert` — what `rowt down` runs.
///
/// Every step is best-effort and the order is defensive: intent goes down FIRST
/// so a watchdog tick landing mid-teardown treats this as deliberate instead of
/// resurrecting what is being torn down, and each step is isolated so a failure
/// with no active network service (a plane, a captive portal) cannot abort the
/// teardown before sing-box is actually killed.
pub fn cmd_revert(ctx: &Ctx, here: &Path) -> Result<String, String> {
    sset(ctx, "intent", "down");
    say(&cmd_proxy_off(ctx));
    say(&router_down(ctx));
    match crate::vm::cmd(ctx, here, "down") {
        Ok(s) => say(&s),
        Err(e) => eprintln!("error: {e}"),
    }
    // Last resort, and deliberately broader than `router_stop`'s: that one
    // pkills the exact `<sb> run -c <host.json>` line, which misses a stray
    // started against some other config — the high-CPU orphan this is for.
    pkill(&format!("{} run", ctx.sb().display()));
    let _ = fs::remove_file(ctx.pidfile());
    // rowt #s36: nothing is holding while nothing runs.
    let _ = fs::remove_file(ctx.cfg.join("watch.hold"));
    eprintln!("==> stopped — system proxy off, sing-box down (servers kept at {}).",
              ctx.cfg.join("servers.json").display());
    Ok(String::new())
}

/// `cmd_reload` — re-detect the network, re-render, bounce, re-apply the proxy.
pub fn cmd_reload(ctx: &Ctx, here: &Path) -> Result<String, String> {
    if !has_router_to_bounce(ctx) {
        return Err(format!("nothing to reload — run '{} up' first", crate::PROG));
    }
    eprintln!("==> reloading for the current network…");
    // rowt #s36: any reload is a fresh start for the watchdog's hold.
    let _ = fs::remove_file(ctx.cfg.join("watch.hold"));
    if ctx.sget("mode") == "vm" && crate::vm::vm_running() {
        // re-detects the VM's bridged IP, re-renders, re-pushes the guest
        say(&crate::vm::cmd(ctx, here, "up")?);
    } else {
        say(&cmd_render(ctx)?);   // re-detects the physical NIC
    }
    // Require the router to be HEALTHY (clash API answering, not merely a live
    // process) before touching the proxy: a wedged start must fail honestly
    // rather than report "reloaded" over a dead tunnel.
    let mode = ctx.mode();
    let up_ok = if host_running(ctx).is_some() {
        router_stop(ctx);
        router_up(ctx)
    } else {
        // No stop when nothing is running — the shell calls plain `router up`
        // here, and a `pkill` for a router that was never started is a step
        // that did not happen.
        router_up(ctx)
    };
    let healthy = match up_ok {
        Ok(s) => { say(&s); true }
        Err(e) => { if e != crate::SILENT { eprintln!("error: {e}"); } false }
    };
    // host: the router's own API-readiness gate decides. vm: health is the VM's
    // business, so fall back to the process check.
    if mode == "host" {
        if !healthy {
            eprintln!("error: reload: router did not come up healthy — proxy left OFF (no limbo). See '{} router log'.",
                      crate::PROG);
            ensure_no_limbo(ctx);
            return Err(crate::SILENT.into());
        }
    } else if host_running(ctx).is_none() {
        eprintln!("error: reload: router did not come up — proxy left OFF (no limbo).");
        ensure_no_limbo(ctx);
        return Err(crate::SILENT.into());
    }
    say(&cmd_proxy_on(ctx, false));
    sset(ctx, "intent", "up");
    sset(ctx, "boot", &boot_id());
    eprintln!("==> reloaded (mode={mode}).");
    Ok(String::new())
}

/// rowt #s139: what the watchdog runs at the first tick after a reboot that
/// finds rowt was up before it — `cmd_reload`, with two differences.
///
/// - The system proxy comes back as it was: on when `proxy_intent` says on,
///   left alone when the user had turned it off (a Mac that uses only its
///   named ports). `cmd_reload` always turns it on.
/// - A start that fails leaves the proxy off (no limbo) but keeps
///   `proxy_intent` as it was, so the next try restores the same thing.
///   `router_up`'s own no-limbo step stamps it `off`, which would otherwise
///   turn every later try into a proxy-off restore.
///
/// `intent` and `boot` are stamped only on success, so a restore that fails is
/// still pending and the watchdog tries again after its cooldown. The mode and
/// the selection are state's, so the render brings them back as they were;
/// the named ports are the config's. vm mode is not restored (see
/// `rowt_core::watch::restore_pending`).
pub fn cmd_restore(ctx: &Ctx) -> Result<String, String> {
    let mode = ctx.mode();
    let proxy = ctx.sget("proxy_intent");
    let proxy_on = proxy != "off";
    eprintln!("==> restoring rowt as it was before the reboot (mode={mode}, system proxy {})…",
              if proxy_on { "on" } else { "off" });
    let _ = fs::remove_file(ctx.cfg.join("watch.hold"));
    let tried = (|| -> Result<bool, String> {
        if !has_router_to_bounce(ctx) {
            return Err(format!("nothing to restore — run '{} up' first", crate::PROG));
        }
        if mode == "vm" {
            return Err(format!("vm mode is not restored after a reboot — run '{} up vm'", crate::PROG));
        }
        // The last boot's pidfile names a pid that may now be anything:
        // never signal it (`router_stop` would).
        if pidfile_from_last_boot(ctx, &boot_id()) {
            let _ = fs::remove_file(ctx.pidfile());
        }
        say(&cmd_render(ctx)?);
        if host_running(ctx).is_some() {
            router_stop(ctx);
        }
        let healthy = match router_up(ctx) {
            Ok(s) => { say(&s); true }
            Err(e) => { if e != crate::SILENT { eprintln!("error: {e}"); } false }
        };
        // As `cmd_reload`: host gates on the router's own readiness check,
        // local on the process.
        Ok(if mode == "host" { healthy } else { host_running(ctx).is_some() })
    })();
    if !matches!(tried, Ok(true)) {
        if let Err(e) = &tried {
            if e != crate::SILENT { eprintln!("error: {e}"); }
        }
        eprintln!("error: restore: router did not come up — system proxy left OFF (no limbo); the watchdog tries again. See '{} router log'.",
                  crate::PROG);
        // Raw, not `cmd_proxy_off`: the proxy goes off, the wish stays.
        if host_running(ctx).is_none() {
            say(&proxy_off(ctx));
        }
        if ctx.sget("proxy_intent") != proxy {
            sset(ctx, "proxy_intent", &proxy);
        }
        return Err(crate::SILENT.into());
    }
    if proxy_on {
        say(&cmd_proxy_on(ctx, false));
    }
    sset(ctx, "intent", "up");
    sset(ctx, "boot", &boot_id());
    eprintln!("==> restored (mode={mode}, system proxy {}).", if proxy_on { "on" } else { "left off, as it was" });
    Ok(String::new())
}

/// `cmd_setup` — what `rowt up` runs: choose a mode, render, start, proxy.
pub fn cmd_setup(ctx: &Ctx, here: &Path, args: &[String]) -> Result<String, String> {
    let (mut forced, mut force) = (String::new(), false);
    for a in args {
        match a.as_str() {
            "--force" | "-f" => force = true,
            "host" | "vm" | "local" => forced = a.clone(),
            "" => {}
            _ => return Err(format!("usage: {} up [host|vm|local] [--force]", crate::PROG)),
        }
    }
    // No target named: ask the network whether the escape lane is needed at
    // all. Only here — an explicit `up host` must never be second-guessed.
    if forced.is_empty() {
        let canaries: Vec<String> = env_or("ROWT_GFW_CANARIES",
            "https://www.google.com/generate_204 https://www.youtube.com/generate_204")
            .split_whitespace().map(str::to_string).collect();
        if Mac.direct_reaches_escape(&canaries, env_or("ROWT_GFW_TIMEOUT", "3").parse().unwrap_or(3)) {
            forced = "local".into();
            eprintln!("==> escape-lane hosts answer directly on this network — choosing local mode (no tunnel)");
        }
    }
    if forced != "local" && !has_servers(ctx) {
        return Err(format!("first import servers: {p} server add '<vless://...>' or {p} sub add <url>",
                           p = crate::PROG));
    }
    // Recorded BEFORE the work, so a setup that FAILS still reads as "wanted
    // up" and the watchdog keeps trying — which is the point of the flag.
    sset(ctx, "intent", "up");
    sset(ctx, "boot", &boot_id());
    // Already fully set up in the requested mode? Then nothing to do — except
    // in vm mode, where the bridged DHCP lease can move under us (reboot, new
    // lease, network switch), so re-detect and re-wire before saying so.
    if !force && !forced.is_empty() && ctx.sget("mode") == forced && host_running(ctx).is_some()
        && (forced != "vm" || crate::vm::vm_running())
    {
        if forced == "vm" {
            let cur = crate::vm::vm_ip_detect();
            if !cur.is_empty() && cur != ctx.sget("vm_ip") {
                eprintln!("==> VM bridged IP changed ({} -> {cur}) — re-wiring", ctx.sget("vm_ip"));
                say(&crate::vm::cmd(ctx, here, "up")?);
                say(&cmd_render(ctx)?);
                router_stop(ctx);
                // `cmd_router restart` as a bare statement: stepped over.
                if let Some(s) = stepped_over(router_up(ctx))? {
                    say(&s);
                }
                say(&cmd_proxy_on(ctx, false));
                eprintln!("==> re-wired to {cur}.");
                return Ok(String::new());
            }
        }
        eprintln!("==> already set up in '{forced}' mode (router running) — nothing to do.");
        return Ok(format!("  re-detect/re-wire: {p} reload   (or '{p} vm up' to refresh the VM)",
                          p = crate::PROG));
    }
    // sing-box up front (may need internet); fails fast with guidance if offline
    crate::fetch::ensure_singbox(&ctx.cfg, &crate::here_dir(), false)?;
    // Best-effort: grab the ad-block rule-set while a VPN is (probably) still
    // up. Non-fatal — the block hand-list works without it, and `fetch host`
    // retries later.
    if !ctx.cfg.join("cache/geosite-category-ads-all.srs").is_file() {
        let _ = crate::fetch::ads_ruleset(&ctx.cfg, false);
    }
    crate::fetch::all_geosites(&ctx.cfg);
    match forced.as_str() {
        "host" => {
            sset(ctx, "mode", "host");
            eprintln!("==> mode forced to 'host' (skipping probe)");
        }
        "local" => {
            sset(ctx, "mode", "local");
            eprintln!("==> mode: local — the escape lane routes direct; no tunnel, no server needed");
        }
        "vm" => {
            eprintln!("==> mode: vm (skipping probe) — bringing up the VM first");
            // sets mode=vm + vm_ip only on success; fails otherwise, mode unchanged
            say(&crate::vm::cmd(ctx, here, "up")?);
        }
        // `cmd_probe || true` — a probe that reaches nothing has already said
        // so, and the render below will fail honestly on its own.
        _ => if let Ok(s) = crate::cmd_probe(ctx) { say(&s); },
    }
    let mode = ctx.mode();
    if mode == "vm" && !crate::vm::vm_running() {   // probe may have chosen vm
        say(&crate::vm::cmd(ctx, here, "up")?);
    }
    say(&cmd_render(ctx)?);
    router_stop(ctx);                    // restart, not up, so a mode switch takes
    // …and the result is NOT propagated, because the shell does not check it:
    // `cmd_router restart` failing leaves `up` to go on and set the proxy and
    // print "done", exiting 0 over a router that never came up. That is a bug
    // (PORTING.md §6.7) — `restart` and `reload` both gate on health and refuse
    // to touch the proxy — and it is bash's bug to fix on the bash side. The
    // router's own no-limbo step has already cleared the proxy by now, so the
    // machine is not stranded; only the exit status lies.
    match router_up(ctx) {               // effect on a router that is already live
        Ok(s) => say(&s),
        Err(e) => if e != crate::SILENT { eprintln!("error: {e}"); },
    }
    say(&cmd_proxy_on(ctx, false));
    // Switched to host mode: the VM is now dead weight (RAM/CPU/battery) and
    // its Lima port-forwards would clash with the router — so power it down.
    if mode == "host" && crate::vm::vm_running() {
        eprintln!("==> stopping the '{}' VM — unused in host mode", crate::vm::VM_NAME);
        match crate::vm::cmd(ctx, here, "down") {
            Ok(s) => say(&s),
            Err(e) => eprintln!("error: {e}"),
        }
    }
    println!();
    let mut out = Vec::new();
    if mode == "local" {
        eprintln!("==> done — mode=local. The escape lane routes direct; block and corp are unchanged.");
        out.push(format!("  back to the tunnel: {} up host", crate::PROG));
    } else {
        eprintln!("==> done — mode={mode}. Listed domains now route through your escape VPN.");
        out.push(format!("  switch anytime: {p} up host / {p} up vm / {p} up local", p = crate::PROG));
    }
    out.push(format!("  edit lanes:     {p} escape add <domain> / {p} corp add <domain>", p = crate::PROG));
    out.push("                  add --domain <host> matches that host ONLY (no subdomains)".to_string());
    Ok(out.join("\n"))
}

/// `cmd_restart` — bounce the tunnel in place: no re-render, no mode change.
///
/// Strict order so a mid-way failure never leaves an inconsistent state: the
/// system proxy goes OFF first, the components bounce, and it comes back ON
/// only once the router is confirmed up. A failed bounce leaves the proxy off,
/// which is safe; leaving it on would point the machine at a dead port.
pub fn cmd_restart(ctx: &Ctx, here: &Path) -> Result<String, String> {
    if !has_router_to_bounce(ctx) {
        return Err(format!("nothing to restart — run '{} up' first", crate::PROG));
    }
    eprintln!("==> restart: turning the system proxy off first…");
    say(&cmd_proxy_off(ctx));
    let up_ok = if ctx.sget("mode") == "vm" {
        match crate::vm::cmd(ctx, here, "restart") {
            Ok(s) => { say(&s); host_running(ctx).is_some() }
            Err(e) => { eprintln!("error: {e}"); false }
        }
    } else {
        router_stop(ctx);
        match router_up(ctx) {
            Ok(s) => { say(&s); true }
            Err(e) => { if e != crate::SILENT { eprintln!("error: {e}"); } false }
        }
    };
    if !up_ok {
        eprintln!("error: router did not come back up healthy (exited or clash API wedged) — leaving the system proxy OFF (no limbo). Check '{p} status' / '{p} router log'.",
                  p = crate::PROG);
        return Err(crate::SILENT.into());
    }
    say(&cmd_proxy_on(ctx, false));
    sset(ctx, "intent", "up");            // a live restart means "should be up"
    sset(ctx, "boot", &boot_id());
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------------------------------------------------- the splitter
    //
    // sing-box logs one line per failed connection, naming the outbound TAG,
    // and the splitter turns that into per-lane logs that `<lane> stats`
    // summarizes. It is the one part of rowt that reads sing-box's output, so
    // `cli-diff` cannot reach it at all — the sandbox's sing-box is a fake that
    // logs nothing. The oracle is the shell's Python splitter (bin/rowt,
    // SPLITTER_PY); every expectation below was taken from running it.

    // rowt #s132: which port a failure came in on. These lines are sing-box
    // 1.13.14's own, from a scratch router at `info` with two inbounds (`in`
    // and `agents-in`), the hosts renamed.
    const PORTS_STREAM: &str = "\
-0800 2026-12-01 16:29:29 INFO inbound/mixed[agents-in]: tcp server started at 127.0.0.1:47893
-0800 2026-12-01 16:29:29 INFO [3287800681 0ms] inbound/mixed[agents-in]: inbound connection from 127.0.0.1:59634
-0800 2026-12-01 16:29:29 INFO [3287800681 0ms] inbound/mixed[agents-in]: inbound connection to refused.example:1
-0800 2026-12-01 16:29:29 INFO [3287800681 0ms] outbound/direct[direct]: outbound connection to refused.example:1
-0800 2026-12-01 16:29:29 ERROR [3287800681 1ms] connection: open connection to refused.example:1 using outbound/direct[direct]: dial tcp 192.0.2.1:1: connect: connection refused
-0800 2026-12-01 16:29:29 INFO [1204163520 0ms] inbound/mixed[agents-in]: inbound connection from 127.0.0.1:59639
-0800 2026-12-01 16:29:29 INFO [1204163520 18ms] dns: exchanged SOA . 300 IN SOA a.root-servers.net. nstld.verisign-grs.com. 2026120102 1800 900 604800 86400
-0800 2026-12-01 16:29:29 ERROR [1204163520 18ms] router: lookup nx.example: (exchange4: NXDOMAIN | exchange6: NXDOMAIN)
-0800 2026-12-01 16:29:29 INFO [2548260292 0ms] inbound/mixed[in]: inbound connection from 127.0.0.1:59652
-0800 2026-12-01 16:29:29 INFO [2548260292 0ms] outbound/block[block]: blocked connection to blocked.example:80
-0800 2026-12-01 16:29:29 ERROR [2548260292 0ms] connection: open connection to blocked.example:80 using outbound/block[block]: operation not permitted
-0800 2026-12-01 16:29:30 ERROR [99 5.0s] connection: open connection to unseen.example:443 using outbound/direct[direct]: dial tcp 192.0.2.2:443: i/o timeout
-0800 2026-12-01 16:29:30 WARN [1204163520 20ms] some warning
not a sing-box line
";

    fn split_into(name: &str, stream: &str, level: Option<&str>) -> (PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("rowt-splitter-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        split_stream(std::io::Cursor::new(stream.as_bytes().to_vec()), &dir.join("host.log"), &dir, level);
        let host = fs::read_to_string(dir.join("host.log")).unwrap_or_default();
        (dir, host)
    }

    #[test]
    fn a_failure_carries_the_port_its_connection_came_in_on() {
        let (dir, _) = split_into("ports", PORTS_STREAM, Some("warn"));
        let direct = fs::read_to_string(dir.join("lane-direct.log")).unwrap();
        assert_eq!(direct, "\
2026-12-01 16:29:29\trefused.example\tdial tcp 192.0.2.1:1: connect: connection refused\tagents
2026-12-01 16:29:29\tnx.example\tlookup nx.example: (exchange4: NXDOMAIN | exchange6: NXDOMAIN)\tagents
2026-12-01 16:29:30\tunseen.example\tdial tcp 192.0.2.2:443: i/o timeout
", "a connection whose inbound line was never seen keeps the three fields");
        let block = fs::read_to_string(dir.join("lane-block.log")).unwrap();
        assert_eq!(block, "2026-12-01 16:29:29\tblocked.example\toperation not permitted\tmain\n", "`in` is main");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_log_holds_what_the_configured_level_would_have_printed() {
        let (dir, host) = split_into("warn", PORTS_STREAM, Some("warn"));
        assert!(!host.contains(" INFO "), "{host}");
        assert!(host.contains("open connection to refused.example:1"), "a non-block failure still goes to host.log: {host}");
        assert!(host.contains("router: lookup nx.example"), "{host}");
        assert!(!host.contains("blocked.example"), "the block flood stays out, as before: {host}");
        assert!(host.contains(" WARN "), "{host}");
        assert!(host.contains("not a sing-box line"), "a line with no level is kept: {host}");
        let _ = fs::remove_dir_all(&dir);

        // At `error`, a WARN line is below the floor too.
        let (dir, host) = split_into("error", PORTS_STREAM, Some("error"));
        assert!(!host.contains(" WARN ") && !host.contains(" INFO "), "{host}");
        assert!(host.contains("open connection to refused.example:1"), "{host}");
        let _ = fs::remove_dir_all(&dir);

        // At `fatal` a failure is below it as well: no lane log either, which
        // is what sing-box itself printed at fatal.
        let (dir, _) = split_into("fatal", PORTS_STREAM, Some("fatal"));
        assert!(!dir.join("lane-direct.log").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_a_level_nothing_is_filtered() {
        let (dir, host) = split_into("nolevel", PORTS_STREAM, None);
        assert!(host.contains("inbound connection from 127.0.0.1:59634"), "{host}");
        assert!(host.contains("dns: exchanged"), "{host}");
        let direct = fs::read_to_string(dir.join("lane-direct.log")).unwrap();
        assert!(direct.contains("connection refused\tagents\n"), "{direct}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_an_inbound_connection_line_teaches_a_port() {
        assert_eq!(parse_inbound("-0800 2026-12-01 16:29:29 INFO [7 0ms] inbound/mixed[vm-in]: inbound connection from 127.0.0.1:1"),
                   Some(("7", "vm".to_string())));
        assert_eq!(parse_inbound("-0800 2026-12-01 16:29:29 INFO [7 0ms] inbound/mixed[vm-in]: inbound connection to x.example:1"), None);
        assert_eq!(parse_inbound("-0800 2026-12-01 16:29:29 INFO [7 0ms] inbound/tun[tun]: inbound connection from 10.0.0.2:1"), None,
                   "an inbound rowt did not name is no port");
        assert_eq!(parse_inbound("-0800 2026-12-01 16:29:29 INFO inbound/mixed[in]: tcp server started at 127.0.0.1:7890"), None);
        assert_eq!(conn_id("-0800 2026-12-01 16:29:29 INFO inbound/mixed[in]: tcp server started"), None);
        assert_eq!(line_level("-0800 2026-12-01 16:29:29 INFO [7 0ms] x"), Some("INFO"));
        assert_eq!(line_level("+0530 2026-12-01 16:29:29 ERROR [7 0ms] x"), Some("ERROR"));
        assert_eq!(line_level("FATAL[0000] start service: bind"), None, "kept: not a form this filters");
        assert_eq!(line_level("goroutine 1 [running]:"), None);
    }

    #[test]
    fn an_id_is_kept_for_a_generation_after_the_one_it_was_learned_in() {
        let mut p = ConnPorts::new();
        p.learn("1", "vm".into());
        p.since -= ConnPorts::SPAN;
        p.learn("2", "main".into());
        assert_eq!(p.port("1"), Some("vm"), "one rotation later it is still known");
        p.since -= ConnPorts::SPAN;
        p.learn("3", "main".into());
        assert_eq!(p.port("1"), None, "two rotations later it is gone");
        assert_eq!(p.port("2"), Some("main"));
    }

    #[test]
    fn a_failure_line_is_split_into_domain_tag_and_reason() {
        let l = "2026-08-10 14:00:00 ERROR open connection to example.com:443 \
                 using outbound/direct[direct]: refused";
        assert_eq!(parse_conn(l), Some(("example.com".into(), "direct".into(), "refused".into())));
        assert_eq!(find_ts(l).as_deref(), Some("2026-08-10 14:00:00"));
    }

    #[test]
    fn an_ipv6_literal_keeps_every_colon_but_the_port() {
        // `(.+?):\d+` is anchored by ` using outbound/`, so the port is the
        // LAST colon-number — everything before it is the host, colons and all.
        let l = "2026-08-10 14:00:00 ERROR open connection to 2001:db8::1:443 \
                 using outbound/vless[escape]: timeout";
        assert_eq!(parse_conn(l), Some(("2001:db8::1".into(), "escape".into(), "timeout".into())));
    }

    #[test]
    fn a_unicode_host_survives_the_split() {
        // rowt routes IDN domains (there is a whole render-unicode scenario),
        // so they reach the log too.
        let l = "open connection to 中文.example:443 using outbound/direct[block]: unicode host";
        assert_eq!(parse_conn(l),
                   Some(("中文.example".into(), "block".into(), "unicode host".into())));
    }

    #[test]
    fn a_non_numeric_port_is_not_a_connection_line() {
        // `:\d+` — the Python declines to match and the raw line goes to
        // host.log untouched. Splitting on the last colon regardless would
        // invent a lane entry out of a line that is not one.
        let l = "open connection to host:abc using outbound/direct[direct]: nonnumeric port";
        assert_eq!(parse_conn(l), None);
    }

    #[test]
    fn a_reasons_trailing_space_is_kept() {
        // `(.*)` then `.rstrip("\n")` — newlines only. Trailing spaces are part
        // of what sing-box said, and the lane log is TAB-separated, so they
        // cannot corrupt a field.
        let l = "open connection to a.example:443 using outbound/direct[direct]: spaces   ";
        assert_eq!(parse_conn(l).unwrap().2, "spaces   ");
    }

    #[test]
    fn colour_codes_are_stripped_before_anything_is_parsed() {
        let l = "\x1b[31mopen connection to a.example:443 \
                 using outbound/direct[corp]: colored\x1b[0m";
        let clean = strip_ansi(l);
        assert!(!clean.contains('\x1b'));
        assert_eq!(parse_conn(&clean),
                   Some(("a.example".into(), "corp".into(), "colored".into())));
    }

    #[test]
    fn a_bracket_before_the_outbound_is_not_a_tag() {
        // `outbound/\w+\[` — the type is word characters, so a `]` sitting
        // between "outbound/" and the real `[` means this is not a connection
        // line. Searching for the first `[` and the first `]` independently
        // finds them in the wrong ORDER here, which is a panic, not a mismatch:
        // the splitter is a long-lived process, and a panic stops every lane
        // log until the router is restarted.
        let l = "garbage ] before [ open connection to a.example:443 \
                 using outbound/x]weird[tag]: r";
        assert_eq!(parse_conn(l), None);
    }

    #[test]
    fn a_timestamp_after_a_multibyte_character_is_still_found() {
        // The scan walks BYTE offsets and slices the string at them; a domain
        // with a multibyte character earlier in the line puts those offsets off
        // a character boundary. Slicing there panics — and the splitter dying
        // is silent, because it is a separate process from the router.
        let l = "ERROR 中文 2026-08-10 14:00:00 open connection to a.example:443 \
                 using outbound/direct[direct]: x";
        assert_eq!(find_ts(l).as_deref(), Some("2026-08-10 14:00:00"));
    }

    #[test]
    fn only_the_three_named_lanes_keep_their_tag() {
        // `tag if tag in ("block","direct","corp") else "escape"` — every
        // server tag is an escape-lane failure, whatever the server is called.
        let lane = |tag: &str| match tag {
            "block" | "direct" | "corp" => tag.to_string(),
            _ => "escape".to_string(),
        };
        assert_eq!(lane("block"), "block");
        assert_eq!(lane("direct"), "direct");
        assert_eq!(lane("corp"), "corp");
        assert_eq!(lane("hk-01"), "escape");
        assert_eq!(lane("escape"), "escape");
        // Not a prefix match: a server called "blocky" is still the escape lane.
        assert_eq!(lane("blocky"), "escape");
    }

    /// The router is started through `sh -c "exec <sb> run -c <cfg> 2>&1"`, so
    /// both paths are quoted into a shell command line. XDG_CONFIG_HOME can put
    /// the config anywhere, including a directory with a space or an
    /// apostrophe, and a quoting slip there is not a cosmetic bug: it is either
    /// a router that will not start or a shell that runs whatever the path
    /// says. Verified through a real `sh`, which is the only authority.
    #[test]
    fn every_path_survives_the_shell_it_is_pasted_into() {
        for raw in [
            "/Users/me/.config/rowt/host.json",
            "/Users/me/Application Support/rowt/host.json",
            "/tmp/it's mine/host.json",
            "/tmp/$(touch /tmp/pwned)/host.json",
            "/tmp/`id`/host.json",
            "/tmp/a\"b/host.json",
            "/tmp/back\\slash/host.json",
            "/tmp/semi;colon/host.json",
        ] {
            let out = Command::new("sh")
                .arg("-c").arg(format!("printf %s {}", shell_quote(raw)))
                .output().expect("sh");
            assert_eq!(String::from_utf8_lossy(&out.stdout), raw,
                       "sh did not give back {raw:?} from {}", shell_quote(raw));
        }
    }

    #[test]
    fn base64_matches_the_one_in_the_pipeline() {
        // `head -c N /dev/urandom | base64` — standard alphabet, padded.
        let n = |k: usize| b64(&(0..k as u8).collect::<Vec<u8>>());
        assert_eq!(n(1), "AA==");
        assert_eq!(n(2), "AAE=");
        assert_eq!(n(3), "AAEC");
        assert_eq!(n(4), "AAECAw==");
        // The width `clash_secret` actually asks for: 24 bytes, no padding.
        assert_eq!(n(24), "AAECAwQFBgcICQoLDA0ODxAREhMUFRYX");
    }

    #[test]
    fn a_minted_secret_is_at_most_24_alphanumerics() {
        // `| tr -dc 'A-Za-z0-9' | cut -c1-24` — the filter runs BEFORE the cut,
        // so 32 base64 characters yield 24 only when few of them were `+` or
        // `/`. They usually are few, and the shell has always been willing to
        // mint a shorter secret rather than draw again.
        let mint = |raw: &[u8]| -> String {
            b64(raw).chars().filter(|c| c.is_ascii_alphanumeric()).take(24).collect()
        };
        assert_eq!(mint(&(0..24u8).collect::<Vec<u8>>()), "AAECAwQFBgcICQoLDA0ODxAR");
        // The pathological draw: every sextet lands on `+` or `/` and the
        // secret comes out EMPTY. Vanishingly unlikely and not impossible, and
        // an empty secret is an unauthenticated clash API — which is why this
        // is written down rather than assumed away.
        assert_eq!(mint(&[0xfb, 0xff, 0xbf].repeat(8)), "");
    }

    /// The daemons' spawn hook puts the child in a session of its own: its
    /// process group is its own pid, not ours. (`ps` prints the child's pgid;
    /// a child that merely ignored SIGHUP would print ours.)
    #[test]
    fn a_detached_daemon_is_its_own_process_group() {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("echo $$; ps -o pgid= -p $$").stdin(Stdio::null());
        ignore_hangup(&mut cmd);
        own_session(&mut cmd);
        let out = cmd.output().expect("spawn sh");
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.lines().map(|l| l.trim().to_string());
        let (pid, pgid) = (lines.next().unwrap_or_default(), lines.next().unwrap_or_default());
        assert!(!pid.is_empty(), "no pid line in {text:?}");
        assert_eq!(pgid, pid, "child's pgid is its own pid (a new session), got {text:?}");
        let ours = unsafe { libc::getpgrp() }.to_string();
        assert_ne!(pgid, ours, "child must not share this process's group");
    }

    /// rowt #s142: a daemon starts from `/`, so it never holds the folder the
    /// command that started it ran in. `pwd -P` asks the kernel, not `$PWD`,
    /// which the child inherits from us.
    #[test]
    fn a_detached_daemon_starts_from_root() {
        let here = std::env::current_dir().expect("cwd");
        assert_ne!(here, Path::new("/"), "the test must run from somewhere other than / to mean anything");
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("pwd -P").stdin(Stdio::null());
        ignore_hangup(&mut cmd);
        own_session(&mut cmd);
        let out = cmd.output().expect("spawn sh");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "/");
    }

    /// The collector is found in a brew install, where the shell and rowt-rs
    /// both live in `libexec/bin` and `Cellar/rowt/X/bin` holds only links, and
    /// in a checkout, where rowt-rs is two levels under the tree. The brew half
    /// failed until 3.8.34; the parity sandbox runs from a checkout only.
    #[test]
    fn the_collector_is_found_in_a_brew_install_and_in_a_checkout() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("rowt-collector-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let exe = |p: &Path| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "#!/bin/sh\n").unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
        };
        let cfg = root.join("cfg");
        fs::create_dir_all(&cfg).unwrap();

        // brew: Cellar/rowt/X/{bin/<links>, libexec/bin/{rowt, rowt-rs, rowt-collector}}
        let keg = root.join("Cellar/rowt/9.9.9");
        let lx = keg.join("libexec");
        for n in ["rowt", "rowt-rs", "rowt-collector"] {
            exe(&lx.join("bin").join(n));
        }
        fs::create_dir_all(keg.join("bin")).unwrap();
        let here = crate::here_from(&lx.join("bin/rowt-rs"));
        assert_eq!(here, lx.canonicalize().unwrap());
        assert_eq!(collector_in(&here, &cfg, None), Some(here.join("bin/rowt-collector")));
        // The old lookup's folder: the keg, whose bin/ has no collector.
        assert_eq!(collector_in(&keg, &cfg, None), None);

        // checkout: <repo>/{skills/rowt, target/release/rowt-rs, rowt-monitor/target/release/rowt-collector}
        let repo = root.join("repo");
        fs::create_dir_all(repo.join("skills/rowt")).unwrap();
        exe(&repo.join("target/release/rowt-rs"));
        exe(&repo.join("rowt-monitor/target/release/rowt-collector"));
        let here = crate::here_from(&repo.join("target/release/rowt-rs"));
        assert_eq!(here, repo.canonicalize().unwrap());
        assert_eq!(collector_in(&here, &cfg, None), Some(here.join("rowt-monitor/target/release/rowt-collector")));

        // Nothing beside the shell: PATH, as `command -v`; a file that is not
        // executable does not count, as `[ -x ]` would not count it.
        let bare = root.join("bare");
        fs::create_dir_all(bare.join("bin")).unwrap();
        fs::write(bare.join("bin/rowt-collector"), "").unwrap();
        let onpath = root.join("onpath");
        exe(&onpath.join("rowt-collector"));
        let path = format!("/nonexistent:{}", onpath.display());
        assert_eq!(collector_in(&bare, &cfg, Some(&path)), Some(onpath.join("rowt-collector")));
        assert_eq!(collector_in(&bare, &cfg, None), None);

        let _ = fs::remove_dir_all(&root);
    }

    /// rowt #s139: a reboot leaves `host.pid` behind, and its pid may since
    /// name a live process that is no router. This test's own pid stands in
    /// for one.
    #[test]
    fn a_pidfile_from_before_this_boot_is_no_router() {
        let dir = std::env::temp_dir().join(format!("rowt-s139-pid-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ctx = Ctx::new(dir.clone());
        let me = std::process::id() as i32;
        fs::write(ctx.pidfile(), format!("{me}\n")).unwrap();
        let written = fs::metadata(ctx.pidfile()).unwrap().modified().unwrap()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();

        let booted_after = (written + 60).to_string();
        assert!(pidfile_from_last_boot(&ctx, &booted_after));
        assert_eq!(router_this_boot(&ctx, &booted_after), None);
        assert_eq!(host_running(&ctx), Some(me), "host_running itself is unchanged");

        let booted_before = (written - 60).to_string();
        assert!(!pidfile_from_last_boot(&ctx, &booted_before));
        assert_eq!(router_this_boot(&ctx, &booted_before), Some(me));

        // An unknown boot believes the pidfile, as before.
        assert!(!pidfile_from_last_boot(&ctx, ""));
        assert_eq!(router_this_boot(&ctx, ""), Some(me));

        let _ = fs::remove_dir_all(&dir);
    }
}
