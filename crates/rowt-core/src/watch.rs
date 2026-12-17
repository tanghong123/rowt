//! The watchdog tick, as a decision function.
//!
//! Reimplements `cmd_watch`'s `tick` from bin/rowt. Every side effect becomes an
//! `Action` the caller performs, so the whole decision table — including the
//! captive-portal machine of DESIGN.md §11 — is testable without toggling a real
//! system proxy.
//!
//! The shell's tick is not one step: it observes, sleeps to let the network
//! settle, runs `corp_sync`, and observes again, because both of those can take
//! the router down underneath it. So this models two phases the caller drives,
//! matching that structure exactly rather than pretending one snapshot suffices.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptiveState {
    Clear,
    Captive,
    Unknown,
}

impl CaptiveState {
    pub fn as_str(self) -> &'static str {
        match self {
            CaptiveState::Clear => "clear",
            CaptiveState::Captive => "captive",
            CaptiveState::Unknown => "unknown",
        }
    }
    pub fn parse(s: &str) -> CaptiveState {
        match s {
            "clear" => CaptiveState::Clear,
            "captive" => CaptiveState::Captive,
            _ => CaptiveState::Unknown,
        }
    }
}

/// Everything the tick reads from the world at one instant.
#[derive(Debug, Clone, Default)]
pub struct Observation {
    pub proxy_intent: String,
    pub captive: Option<CaptiveState>,
    /// `ROWT_CAPTIVE_CHECK=0` — portal detection is switched off, so `captive`
    /// is `unknown` unconditionally and carries no information about the
    /// network at all.
    ///
    /// It is a field rather than `captive: None` because `None` is what gates
    /// the DISCOVERY JOURNAL in `guard` (`if let Some(cap) … Action::Journal`),
    /// and switching portal detection off must not switch network discovery
    /// off. Named for the DISABLED state on purpose: `Observation` derives
    /// `Default`, so a new bool is `false`, and `false` here means "the check
    /// is on" — which is what every existing watch-case fixture describes. The
    /// opposite name would have every fixture silently claim the check was off
    /// and the recovery rule below would never fire in any of them.
    pub captive_check_disabled: bool,
    /// (b): does the default gateway answer an echo? A gateway that replies
    /// while the probe host does not says the local link is up and something
    /// UPSTREAM is gating us — a walled garden. Nothing answering at all is a
    /// dead uplink. Both hold recovery (since 2026-10-26); the answer picks
    /// the words of the hold's log line.
    pub gateway_ok: bool,
    /// On `captive`: the portal's login page, as the probe saw it — the
    /// redirect target when it was redirected, else the probe URL itself (a
    /// portal serving its page under that URL answers the browser the same
    /// way). None otherwise.
    pub portal_url: Option<String>,
    /// On `captive`: the portal's OWN host — from the redirect target, or out
    /// of the body of a page that answered 200 inline. It is what
    /// `hotspot add` takes, and nothing recorded it before (see
    /// `_captive_body_url`). Empty or None when the probe could not name one.
    pub portal_host: Option<String>,
    pub active_service: Option<String>,
    /// `_proxy_any_on` — is any protocol currently proxied?
    pub proxy_any_on: bool,
    pub host_running: bool,
    pub intent: String,
    /// `sget boot` equals the current boot id — i.e. no reboot since `up`.
    pub boot_matches: bool,
    /// rowt #s139: when this boot began, epoch seconds (`kern.boottime`), 0
    /// when unknown. A recovery stamped before it belongs to the last boot,
    /// so it must not hold off the restore that follows a reboot.
    pub boot_time: i64,
    /// `detect_iface`; None means offline (no interface with both IP and gateway).
    pub iface: Option<String>,
    pub proxy_pointing_ok: bool,
    pub proxy_bypass_ok: bool,
    /// The `bind_interface` currently baked into host.json.
    pub bound_iface: Option<String>,
    pub net_id: String,
    pub mode: String,
    /// `_watch_probe` — is the escape tunnel answering? Only read in netcheck.
    pub health_ok: bool,
    /// The interface had no IPv4 address when the tunnel was about to be
    /// probed (`ipconfig getifaddr` empty), so nothing was probed: offline, the
    /// same as `iface == None`. Separate because `iface` is read earlier in the
    /// tick, and `ROWT_IFACE` names an interface without checking it. Shadowed
    /// as a failed probe, a Wi-Fi coming back from down (2026-10-20) counted a
    /// failure the shell never had.
    pub probe_offline: bool,
    /// The quick probe failed but a far more patient one answered: the tunnel
    /// is SLOW, not wedged. A link whose round trip sits on
    /// `ROWT_HEALTH_TIMEOUT` fails every probe by a hair, and three of those
    /// used to restart a router carrying traffic the whole time (measured
    /// 2026-09-27 on in-flight satellite: 0/20 at the 8s default, 20/20 at 25s,
    /// every RTT 7.6-8.8s). Only ever set when the quick probe failed, so a
    /// healthy tick pays nothing for it.
    pub health_slow: bool,
    /// FLOWING is not WEDGED: how many escape-lane connections opened in the
    /// last `FLOW_WINDOW_SECS` have received bytes through the tunnel. A wedged
    /// tunnel makes no new connections; a slow one keeps relaying responses on
    /// those it does open, however the probe host fares. Measured 2026-10-19 in
    /// flight: the patient probe failed too, and four reloads dropped every
    /// open connection on a router that was relaying the whole time. Download,
    /// not upload: a client's bytes are counted while the dial is still
    /// pending. Only ever read when the patient probe failed as well, so a
    /// healthy tick pays nothing for it.
    pub health_flows: u32,
    /// The escape selection when it is ONE concrete server (`use <tag>`) in
    /// host mode: the pinned tag. None under `auto` and `best`, which re-pick
    /// by themselves, and in local or vm mode, where there is no selector here.
    pub pinned: Option<String>,
    /// That server as the physical NIC would dial it, `ip:port` — the
    /// escape-hosts answer for a name, else the system resolver's — or "" when
    /// no address is known or the protocol is not carried by TCP (hysteria2,
    /// tuic), where a TCP connect says nothing.
    pub pinned_addr: String,
    /// A direct TCP connect from the NIC to `pinned_addr`, bypassing sing-box:
    /// Some(false) is the one piece of evidence that separates a dead SERVER
    /// from a wedged router, since the tunnel probe fails the same way for
    /// both. Measured only at the recovery decision, like `health_slow` and
    /// `health_flows`, so a healthy tick pays nothing; None = not measured, or
    /// nothing to measure (no `pinned_addr`), and recovery runs as before —
    /// never hold on ignorance (rowt #s36).
    pub pinned_reach: Option<bool>,
    /// `use <tag> --failover` is on (state `failover=1`): the follower already
    /// leaves a dead pin for any server that answers, so the hold's remedy is
    /// not "use auto" but the follower's own promise. The hold itself is the
    /// same — with every server dead the follower stays on the pin, and a
    /// reload onto it would be as futile as ever.
    pub failover: bool,
    /// `date -u '+%Y-%m-%d %H:%M:%S'` at this tick: the stamp a hold that
    /// begins now is written with. An input rather than derived from `now`,
    /// so both implementations stamp with the same program.
    pub hold_stamp: String,
    pub now: i64,
    /// rowt #s104: the router runs a config an older rowt rendered, and this
    /// rowt renders a different one, established by a dry render (nothing
    /// written). `None` on every tick where that is not known, which is every
    /// ordinary tick: the caller looks only when `host.running.by` names
    /// another version, and never again for a version it reloaded for once.
    pub upgrade: Option<Upgrade>,
    /// rowt #s105, the spin heal (`_watch_spin`): the one line the router's
    /// CPU and traffic sample had for the log on this healthy tick, if any
    /// (busy but idle, or spinning but healed once already, or the spin
    /// itself with its evidence file). Taken by the caller, because the
    /// sample, its records and the evidence are effects; `spin_step` decides.
    pub spin_log: Option<String>,
    /// …and the recovery reason when the sample asks for a heal
    /// (`spin_reason`). None on every tick that did not reach a healthy probe.
    pub spin: Option<String>,
}

/// A reload an upgrade is waiting for (#s104; Hong chose on #s102: "Watchdog
/// reloads at a quiet moment, and status flags it until then").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Upgrade {
    /// The installed rowt, whose render differs from the running config.
    pub version: String,
    /// The rowt whose render the router runs (`host.running.by`); empty when
    /// the router was started before that was recorded.
    pub from: String,
    /// Why now is a quiet moment: `woke` (within `UPGRADE_WAKE_SECS` of waking
    /// from a sleep of `UPGRADE_SLEEP_SECS` or more) or `idle` (the router
    /// moved under the byte-rate threshold from tick to tick for
    /// `UPGRADE_QUIET_SECS`). Empty: not quiet, so nothing happens.
    pub quiet: String,
    /// This tick is the one that found it, so the wait is said once.
    pub fresh: bool,
}

/// How long traffic has to stay under the threshold before an upgrade's
/// reload counts the moment as quiet.
pub const UPGRADE_QUIET_SECS: i64 = 600;
/// The threshold, up plus down, in bytes a second, from tick to tick
/// (`ROWT_RELOAD_QUIET_BPS` overrides it).
pub const UPGRADE_QUIET_BPS: u64 = 2048;
/// A sleep this long drops the connections a reload would: anything shorter
/// can leave a call standing.
pub const UPGRADE_SLEEP_SECS: i64 = 300;
/// "Just after the Mac woke": the first ticks within this of the wake.
pub const UPGRADE_WAKE_SECS: i64 = 600;

/// What the last tick saw of the router's traffic while an upgrade waits:
/// when, the clash API's `uploadTotal + downloadTotal` then, and since when
/// every tick-to-tick step has stayed under the threshold (0: not quiet).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sample {
    pub epoch: i64,
    pub total: u64,
    pub quiet_since: i64,
}

/// Is now a quiet moment for an upgrade's reload, and what to remember for
/// the next tick? `woke`/`sleep` are `kern.waketime`/`kern.sleeptime` in
/// seconds (0 when unknown); `total` is the router's byte counter (None when
/// the clash API did not answer). Pure, so the shell's `_upgrade_quiet` and the
/// CLI make the same call from the same numbers.
///
/// - Woke: the Mac woke within `UPGRADE_WAKE_SECS` from a sleep of at least
///   `UPGRADE_SLEEP_SECS`. A wake time before the sleep time, or either
///   unknown, says nothing.
/// - Idle: every step since `quiet_since` moved under `bps`, for
///   `UPGRADE_QUIET_SECS`. A counter that went DOWN (the router restarted),
///   a gap longer than the window (a missed tick, a sleep) or a clock that
///   went back starts the window over: the bytes in between are unknown.
pub fn upgrade_quiet(now: i64, woke: i64, sleep: i64, prev: Option<Sample>, total: Option<u64>, bps: u64) -> (&'static str, Option<Sample>) {
    if woke_quiet(now, woke, sleep) {
        return ("woke", prev);
    }
    let Some(total) = total else { return ("", None) };
    let fresh = Sample { epoch: now, total, quiet_since: 0 };
    let Some(p) = prev else { return ("", Some(fresh)) };
    let gap = now - p.epoch;
    if total < p.total || gap <= 0 || gap > UPGRADE_QUIET_SECS {
        return ("", Some(fresh));
    }
    let quiet_since = if (total - p.total) < bps.saturating_mul(gap as u64) {
        if p.quiet_since > 0 { p.quiet_since } else { p.epoch }
    } else {
        0
    };
    let idle = quiet_since > 0 && now - quiet_since >= UPGRADE_QUIET_SECS;
    (if idle { "idle" } else { "" }, Some(Sample { epoch: now, total, quiet_since }))
}

/// The wake half of `upgrade_quiet`, on its own so the caller skips the clash
/// API when the wake already answered (both sides, or the traces differ).
pub fn woke_quiet(now: i64, woke: i64, sleep: i64) -> bool {
    woke > 0 && sleep > 0 && woke >= sleep && woke - sleep >= UPGRADE_SLEEP_SECS && now >= woke && now - woke <= UPGRADE_WAKE_SECS
}

/// Netcheck's first question, shared with the caller so it observes an
/// upgrade under the same condition the planner acts on: does this tick
/// reload for the network's sake (the interface moved, or the system proxy
/// no longer points at rowt)?
pub fn reload_needed(obs: &Observation) -> bool {
    let iface_moved = matches!((&obs.iface, &obs.bound_iface), (Some(i), b) if Some(i) != b.as_ref());
    let proxy_wrong = obs.active_service.is_some() && !(obs.proxy_pointing_ok && obs.proxy_bypass_ok);
    iface_moved || proxy_wrong
}

/// A tick with nothing wrong to fix, on a network that is there: the tunnel
/// probe answered, or local mode (no tunnel to probe). Never without an
/// interface: a render then has none to bind, and would differ for that alone.
pub fn healthy(obs: &Observation) -> bool {
    obs.iface.is_some() && (obs.mode == "local" || (!obs.probe_offline && obs.health_ok))
}

/// `watch.cpu`: the router's last CPU and traffic sample, one line
/// `epoch cpusecs pid bytes` (cumulative CPU seconds from `ps -o time=`, the
/// clash API's `downloadTotal + uploadTotal`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CpuSample {
    pub epoch: i64,
    pub cpu: i64,
    /// As the pidfile spells it: the shell compares the two as strings.
    pub pid: String,
    pub bytes: i64,
}

impl CpuSample {
    /// The shell's `read -r last_e last_c last_p last_b`: the first line's
    /// words, a missing one empty. No epoch is no sample, which is how a
    /// missing or empty file reads.
    pub fn parse(s: &str) -> Option<CpuSample> {
        let mut w = s.lines().next().unwrap_or("").split_whitespace();
        let epoch = w.next()?.parse().ok()?;
        let num = |x: Option<&str>| x.and_then(|v| v.parse().ok()).unwrap_or(0);
        let cpu = num(w.next());
        let pid = w.next().unwrap_or("").to_string();
        let bytes = num(w.next());
        Some(CpuSample { epoch, cpu, pid, bytes })
    }

    /// The line the shell writes: `printf '%s %s %s %s\n'`.
    pub fn line(&self) -> String {
        format!("{} {} {} {}\n", self.epoch, self.cpu, self.pid, self.bytes)
    }
}

/// The spin detector's knobs: `ROWT_CPU_SPIN_PCT` (interval-average CPU, in
/// percent), `ROWT_CPU_SPIN_BYTES` (bytes a second under which the router is
/// doing no work), `ROWT_CPU_SPIN_TICKS` (such ticks in a row before it acts)
/// and `ROWT_CPU_HEAL_COOLDOWN` (seconds between two heals).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpinKnobs {
    pub pct: i64,
    pub bytes: i64,
    pub ticks: i64,
    pub cooldown: i64,
}

impl Default for SpinKnobs {
    fn default() -> Self {
        SpinKnobs { pct: 80, bytes: 65536, ticks: 2, cooldown: 86400 }
    }
}

/// What a spin check does to one of its records.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Rec {
    #[default]
    Keep,
    Remove,
    Write(i64),
}

/// One spin check: its two records, its log line, and whether it heals.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpinStep {
    /// `watch.cpustreak`: consecutive pathological ticks.
    pub streak: Rec,
    /// `watch.cpuheal`: when the last heal was, the one-shot latch.
    pub healed: Rec,
    /// The line for the watch log. The heal's own line is the caller's, since
    /// it names the evidence file the caller writes.
    pub log: Option<String>,
    /// A heal is due: `(pct, bps, dt)`.
    pub heal: Option<(i64, i64, i64)>,
}

/// The spin heal's decision (`_watch_spin`, rowt #s105). Restart a router that
/// is up and answering but burns CPU doing nothing, and only that: the
/// failure mode of a false positive is killing live connections.
///
/// - CPU is an interval average from cumulative CPU seconds, so a new pid (or
///   no earlier sample) has no interval yet and starts the streak over.
/// - "Sick" is both gates: at least `pct` CPU AND under `bytes` a second.
///   Busy is not sick: a proxy burns CPU moving bytes.
/// - It acts after `ticks` such ticks in a row, and then once: the latch
///   clears only when a tick sees the CPU calm again, so a deterministic spin
///   degrades instead of flapping the link every ten minutes.
///
/// - A heal the restart cooldown would hold back waits for it (#s106): it
///   neither stamps the latch nor captures, so the first tick past the
///   cooldown heals. `held` is `recovery_hold`'s answer, from the numbers
///   `recover_or_hold` will use, so the two never disagree.
///
/// `streak` and `healed` are the records' values now (0 when missing).
/// Integer arithmetic as the shell's `$(( ))` does it, truncating.
#[allow(clippy::too_many_arguments)]
pub fn spin_step(now: i64, pid: &str, cpu: i64, bytes: i64, prev: Option<&CpuSample>, streak: i64, healed: i64, held: Option<(i64, i64)>, k: &SpinKnobs) -> SpinStep {
    let Some(p) = prev.filter(|p| p.pid == pid) else {
        return SpinStep { streak: Rec::Remove, ..Default::default() };
    };
    let dt = now - p.epoch;
    if dt <= 0 {
        return SpinStep::default();
    }
    let pct = (cpu - p.cpu) * 100 / dt;
    let bps = ((bytes - p.bytes) / dt).max(0);
    if pct < k.pct || bps >= k.bytes {
        // A healthy tick clears the streak, and releases the latch when the
        // CPU is calm, so a real recurrence weeks later gets its one attempt.
        let healed = if pct < k.pct { Rec::Remove } else { Rec::Keep };
        return SpinStep { streak: Rec::Remove, healed, ..Default::default() };
    }
    let n = streak + 1;
    if n < k.ticks {
        return SpinStep {
            streak: Rec::Write(n),
            log: Some(format!("router busy but idle: {pct}% cpu, {bps} B/s ({n}/{})", k.ticks)),
            ..Default::default()
        };
    }
    if now - healed < k.cooldown {
        return SpinStep {
            streak: Rec::Write(n),
            log: Some(format!(
                "router spinning ({pct}% cpu, {bps} B/s) but already healed once {}m ago — leaving it (degraded beats flapping)",
                (now - healed) / 60
            )),
            ..Default::default()
        };
    }
    if let Some((since, cooldown)) = held {
        return SpinStep {
            streak: Rec::Write(n),
            log: Some(format!(
                "router spinning ({pct}% cpu, {bps} B/s) but the last recovery was {since}s ago (< {cooldown}s cooldown) — healing once that has passed"
            )),
            ..Default::default()
        };
    }
    SpinStep { streak: Rec::Write(n), healed: Rec::Write(now), log: None, heal: Some((pct, bps, dt)) }
}

/// Would a recovery now be held back by the cooldown? `Some((since,
/// cooldown))` when the last one (`watch.restart`, 0 when there was none) was
/// under `cooldown` seconds ago. `recover_or_hold`'s rule, and the spin
/// heal's, so it waits instead of stamping a heal that never runs (#s106).
pub fn recovery_hold(now: i64, last_recovery: i64, cooldown: i64) -> Option<(i64, i64)> {
    let since = now - last_recovery;
    (last_recovery != 0 && since < cooldown).then_some((since, cooldown))
}

/// The recovery reason a spin heal recovers with, in the shell's words.
pub fn spin_reason(pct: i64) -> String {
    format!("router spinning ({pct}% cpu, no traffic)")
}

/// How far back "a connection opened recently" reaches for `health_flows`:
/// long enough to span the three failed probes that bring a tick here, short
/// enough that a flow on it says the tunnel was making connections while the
/// probes were failing.
pub const FLOW_WINDOW_SECS: u32 = 120;

/// The bits of rowt's state the tick reads and writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub captive_flag: bool,
    pub health_fails: u32,
    pub last_net_id: Option<String>,
    pub last_recovery: i64,
    /// (c): when the network last changed under us. A portal is likely just
    /// after joining a network; a wedged tunnel is not. Persisted beside
    /// `last_recovery` because "recent" has to outlive the tick — the health
    /// streak takes three ticks to build, so by the time recovery is even
    /// considered the move that caused the portal is already minutes old.
    pub last_net_change: i64,
    /// rowt #s36: the watchdog is HOLDING instead of reloading, because the
    /// pinned server itself is dead and a reload would render the same config
    /// and restart the router onto the same dead server (2026-10-30: thirteen
    /// such reloads in half an hour, each cutting the corp and direct lanes
    /// too). Persisted as `watch.hold` ("<utc stamp>\t<tag>") so `rowt
    /// status` can say so and the warning is written once per hold, not once
    /// per tick. Retired when the probe answers, when the selection changes,
    /// and by any reload.
    pub hold: Option<Hold>,
}

/// A watchdog hold on a dead pinned server: when it began and which server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hold {
    /// `date -u '+%Y-%m-%d %H:%M:%S'` when the hold began.
    pub since: String,
    pub tag: String,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    pub health_fails: u32,
    pub health_cooldown: i64,
    /// `ROWT_HEALTH_TIMEOUT`, seconds — named in the slow-probe message so the
    /// reader is told which knob to turn.
    pub health_timeout: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config { port: 7890, health_fails: 3, health_cooldown: 600, health_timeout: 8 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Append to the discovery journal, if the signature changed.
    Journal(CaptiveState),
    Log(String),
    Audit(String),
    /// `_captive_proxy_off` — drop the proxy so a portal's login page can load.
    CaptiveProxyOff(String),
    /// `_captive_proxy_on` — put it back once the portal clears.
    CaptiveProxyOn(String),
    /// `_captive_open_portal` — hand the login page to the browser: the
    /// request the OS lost while the proxy was in the way.
    OpenPortal(String),
    /// A proxy left pointing at a dead router after a reboot.
    ClearStaleProxy(String),
    /// `_watch_recover <reason> cmd_reload`.
    Recover(String),
    /// rowt #s139: bring rowt back after a reboot as it was before it
    /// (`cmd_restore`): its mode, and the system proxy on or off as it was.
    Restore(String),
    CorpSync,
    WriteNetId(String),
    Reload(String),
    /// Record that the watchdog reloads for this rowt version (#s104), BEFORE
    /// the reload: whether the reload works or not, it is never tried again
    /// for the same version.
    MarkUpgrade(String),
}

/// What the caller should do after performing this phase's actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Tick is over.
    Stop,
    /// Sleep to let the network settle, re-check the router, run corp_sync,
    /// re-check again, then call `netcheck` with a fresh observation.
    Settle,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub actions: Vec<Action>,
    pub state: State,
    pub next: Next,
}

/// How far past the health threshold a hold may run before recovery is allowed
/// anyway. The escape hatch of (a): a probe host that has become permanently
/// unreachable must degrade back to the old behaviour rather than wedge
/// self-healing for good. At the defaults that is 9 failed ticks — about
/// eighteen minutes — before rowt stops believing the network story.
const HOLD_MULTIPLE: u32 = 3;

/// Should recovery be held because the NETWORK, not the tunnel, is the problem?
///
/// Recovery exists for a tunnel that is wedged while the network works — a
/// server-side connection death, a stuck UDP socket. That needs POSITIVE
/// evidence the physical path is fine, and a `clear` verdict is exactly that:
/// a direct, unproxied fetch of a known host succeeded. "not captive" is not
/// the same claim. `unknown` means we could not reach anything at all, and no
/// amount of restarting sing-box fixes a broken uplink.
///
/// `guard` stops the tick on a captive verdict, so what reaches here is
/// `clear`, `unknown`, or nothing.
/// (c): how long after a network change a portal is still the likelier story.
/// Generous next to the health streak — three failed probes at the default
/// interval is already six minutes, so a tighter window would expire before
/// recovery is ever considered and (c) would never fire at all.
const NET_CHANGE_WINDOW: i64 = 900;

/// (c): did the network change recently enough for a portal to be the likelier
/// explanation than a wedged tunnel?
fn moved_recently(obs: &Observation, st: &State) -> bool {
    st.last_net_change != 0 && obs.now - st.last_net_change < NET_CHANGE_WINDOW
}

/// The shape of a garden that WHITELISTS the captive probe host.
///
/// Many in-flight and lounge networks allow `captive.apple.com` through on
/// purpose, so the operating system's own captive popup stays quiet. rowt's
/// probe then fetches the genuine Success page and reports `clear` while every
/// real connection is still waiting for a login. Seen 2026-09-27 on a flight:
/// joined at 13:11:56, verdict `clear` at 13:12:44, and the escape probe failing
/// throughout — the user had to drop the proxy and log in by hand.
///
/// The tell is the combination: we only just joined, the captive probe says the
/// network is fine, and the tunnel cannot reach anything. `gateway_ok` is
/// deliberately NOT part of it — it is only measured when the verdict is not
/// clear (see `observe`) — and it would add nothing here, because a `clear`
/// verdict already proves a probe crossed the link and came back.
///
/// ADVISORY ONLY. It never drops the proxy and never changes the recovery
/// decision: DESIGN.md §11 admits only definite portal evidence for that, and a
/// heuristic this soft would eventually hold off a recovery someone needed.
fn suspect_whitelisted_portal(obs: &Observation, st: &State) -> bool {
    obs.captive == Some(CaptiveState::Clear) && !obs.health_ok && moved_recently(obs, st)
}

fn hold_for_network(obs: &Observation, fails: u32, cfg: &Config) -> bool {
    would_hold_for_network(obs.captive_check_disabled, obs.captive, fails, cfg)
}

/// `hold_for_network` on its three inputs alone, so the tick can ask it BEFORE
/// the observation is complete: the direct probe of a pinned server (rowt #s36)
/// is only worth making when this would not hold anyway — a dead gateway says
/// nothing about the server — and the shell applies the same condition, or the
/// two would disagree about the argv a tick produces.
pub fn would_hold_for_network(captive_check_disabled: bool, captive: Option<CaptiveState>, fails: u32, cfg: &Config) -> bool {
    // (a), the floor. With the check off every verdict is `unknown` by
    // construction, so the rule would read "never recover" — silently
    // disabling self-healing for anyone who turned portal detection off, which
    // is a far worse failure than one wasted reload.
    if captive_check_disabled {
        return false;
    }
    // The evidence recovery is waiting for.
    if captive == Some(CaptiveState::Clear) {
        return false;
    }
    // (a), the escape hatch. Note this can only be reached while the tunnel is
    // ALSO failing — `health_ok` short-circuits before this branch — so a dead
    // probe host on a healthy tunnel never gets here at all.
    if fails >= cfg.health_fails.saturating_mul(HOLD_MULTIPLE) {
        return false;
    }
    // Anything else the direct probe could not reach: hold. Until 2026-10-26
    // an `unknown` held only when corroborated — the gateway answering (b),
    // or a move within NET_CHANGE_WINDOW (c) — and with neither the tick
    // reloaded, "as good a guess as any". Then a corp Wi-Fi subnet with no
    // exit (gateway silent, the move long past) took eight reloads in 80
    // minutes, each dropping every open connection and each logged as a
    // tunnel fault. A silent gateway under a failed direct probe is not
    // ambiguous: neither probe passes through sing-box, so a wedged router
    // cannot produce that pair, and the next failed probes after the network
    // returns still catch a tunnel that is truly stuck. The hatch above bounds
    // the one case this delays (Hong, rowt #s21). `gateway_ok` now picks only
    // the words of the log line; (c) stays for `suspect_whitelisted_portal`.
    true
}

/// rowt #s36: is the pinned server itself dead? Only a measured `Some(false)`
/// says so: the tag it names and the NIC the connect was made from, for the
/// words of the hold. None of the other states — not pinned, no address, a UDP
/// server, a connect that reached it — hold anything.
fn pinned_dead(obs: &Observation) -> Option<(&str, &str)> {
    match (&obs.pinned, obs.pinned_reach) {
        (Some(tag), Some(false)) if !obs.pinned_addr.is_empty() => {
            Some((tag.as_str(), obs.iface.as_deref().unwrap_or("the NIC")))
        }
        _ => None,
    }
}

/// What the hold tells the reader to do: the short form (the "still dead"
/// line and the audit line) and the long one (the first warning). Under
/// `use <tag> --failover` the follower is already the remedy. Mirrors the
/// shell's `rem`/`rem2` in `_watch_health`, word for word.
fn hold_remedy(failover: bool, tag: &str) -> (String, String) {
    if failover {
        // Not "the follower found nothing": with ROWT_AUTO_FOLLOW=0, or a
        // router started before there was a follower, there is none to have
        // looked. Say what the flag promises and where to check.
        let r = format!("with --failover the follower moves off {tag} as soon as another server answers, and back when {tag} does; 'rowt status' says whether it is running");
        (r.clone(), r)
    } else {
        ("'rowt use auto' fails over by itself".into(),
         "'rowt use auto' fails over by itself, or pin another server with 'rowt use <other>'".into())
    }
}

/// `_watch_recover`'s cooldown: too soon after the last one and it only says so.
fn recover_or_hold(
    actions: &mut Vec<Action>,
    st: &mut State,
    obs: &Observation,
    cfg: &Config,
    reason: &str,
) {
    if let Some((since, cooldown)) = recovery_hold(obs.now, st.last_recovery, cfg.health_cooldown) {
        actions.push(Action::Log(format!("{reason} — last recovery {since}s ago (< {cooldown}s cooldown), holding off")));
        return;
    }
    st.last_recovery = obs.now;
    st.health_fails = 0;
    // A reload is a fresh start for the hold as well (`_watch_recover` removes
    // `watch.hold` beside `watch.health`): if the server is still dead, the
    // next streak says so again with a new stamp.
    st.hold = None;
    // `_watch_recover` logs before it acts, so the decision is visible even if
    // the reload then fails. Without this the shell writes a line the plan does
    // not, and every real recovery would read as a divergence.
    actions.push(Action::Log(format!("{reason} — recovering (cmd_reload)")));
    actions.push(Action::Recover(reason.to_string()));
}

/// rowt #s139: was rowt up before this boot, and is it down now? Then the
/// first tick of the new boot brings it back as it was (Hong, 2026-12-17:
/// "let it restart from the previous setting (if none, then don't)"). `intent`
/// is `down` after a `rowt down` and empty on a Mac never set up, so neither
/// comes back. vm mode is left down: its VM would have to boot first, inside a
/// tick, and `rowt up vm` is the way back there.
pub fn restore_pending(obs: &Observation) -> bool {
    !obs.host_running && obs.intent == "up" && !obs.boot_matches && obs.mode != "vm"
}

/// The restore itself, offline-deferred and cooldown-gated like a crash
/// recovery: a restore that fails leaves `intent` and `boot` as they were, so
/// the next tick past the cooldown tries again.
fn restore_or_hold(a: &mut Vec<Action>, s: &mut State, obs: &Observation, cfg: &Config) {
    let mode = if obs.mode.is_empty() { "host" } else { obs.mode.as_str() };
    let proxy = if obs.proxy_intent == "off" { "off" } else { "on" };
    if obs.iface.is_none() {
        a.push(Action::Log(format!(
            "rowt was up before the reboot (mode={mode}), but OFFLINE — restoring once the network returns"
        )));
        return;
    }
    // A recovery stamped in the last boot says nothing about this one.
    let last = if obs.boot_time > 0 && s.last_recovery < obs.boot_time { 0 } else { s.last_recovery };
    let reason = format!("rowt was up before the reboot (mode={mode}, system proxy {proxy})");
    if let Some((since, cooldown)) = recovery_hold(obs.now, last, cfg.health_cooldown) {
        a.push(Action::Log(format!("{reason} — last try {since}s ago (< {cooldown}s cooldown), holding off")));
        return;
    }
    s.last_recovery = obs.now;
    s.health_fails = 0;
    s.hold = None;
    a.push(Action::Log(format!("{reason} — bringing it back as it was (cmd_restore)")));
    a.push(Action::Restore(reason));
}

/// Phase one: intent, the captive machine, crash recovery, stale proxies.
pub fn guard(obs: &Observation, st: &State, cfg: &Config) -> Outcome {
    let mut a = Vec::new();
    let mut s = st.clone();

    // A deliberate proxy-off is a normal running state: hands off entirely, and
    // never re-enable a proxy the user turned off. A reboot is the one thing
    // that still brings the router back, with the proxy left off as it was: a
    // Mac that uses only its named ports runs that way.
    if obs.proxy_intent == "off" {
        if restore_pending(obs) {
            restore_or_hold(&mut a, &mut s, obs, cfg);
        }
        return Outcome { actions: a, state: s, next: Next::Stop };
    }

    if let Some(cap) = obs.captive {
        a.push(Action::Journal(cap));

        if cap == CaptiveState::Captive {
            // Drop once per episode. While a portal is in the way everything else
            // this tick would do is wrong: the walled garden blocks it, and a
            // re-asserted proxy hides the login page.
            if !s.captive_flag {
                s.captive_flag = true;
                // The login page to hand to the browser — the request the OS
                // made before the drop died on the proxy, and nothing retries
                // it. Once per episode (it sits inside the transition), and
                // only for a page: anything that is not http(s) is not one.
                // Announced with the drop's own lines, BEFORE the drop; the
                // `open` itself comes after it — the browser must not race a
                // proxy that is still on.
                let page = obs.portal_url.as_deref()
                    .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
                // The log keeps the address, not the identifiers: a portal's
                // query string carries the client's MAC and IP. `open` still
                // gets the URL whole.
                let host = obs.portal_host.as_deref().filter(|h| !h.is_empty());
                fn announce(a: &mut Vec<Action>, page: Option<&str>, host: Option<&str>) {
                    if let Some(u) = page {
                        let u = u.split('?').next().unwrap_or(u);
                        a.push(Action::Log(format!("captive portal: opening its login page in the browser — {u}")));
                        a.push(Action::Audit(format!("watchdog: captive portal — opened {u} in the browser")));
                        if let Some(h) = host {
                            a.push(Action::Log(format!(
                                "captive portal host: {h} — 'rowt hotspot add {h}' makes its page load with the proxy on"
                            )));
                        }
                    }
                }
                match (&obs.active_service, obs.proxy_any_on) {
                    (Some(svc), true) => {
                        a.push(Action::Log(format!(
                            "captive portal detected — dropping system proxy on '{svc}' so the login page can load (auto-restores after login)"
                        )));
                        a.push(Action::Audit(format!(
                            "watchdog: captive portal — system proxy off on '{svc}' (intent stays on; auto-restore on clear)"
                        )));
                        announce(&mut a, page, host);
                        a.push(Action::CaptiveProxyOff(svc.clone()));
                    }
                    _ => {
                        a.push(Action::Log(
                            "captive portal detected — proxy already off; waiting for login".into(),
                        ));
                        announce(&mut a, page, host);
                    }
                }
                if let Some(u) = page {
                    a.push(Action::OpenPortal(u.to_string()));
                }
            }
            return Outcome { actions: a, state: s, next: Next::Stop };
        }

        if s.captive_flag {
            // Only a provably CLEAR probe ends the episode — `unknown` (a timeout,
            // a refused connection) keeps us hands-off rather than guessing.
            if cap != CaptiveState::Clear {
                return Outcome { actions: a, state: s, next: Next::Stop };
            }
            s.captive_flag = false;
            if let Some(svc) = &obs.active_service {
                if obs.host_running {
                    a.push(Action::Log(format!(
                        "captive portal cleared — restoring system proxy on '{svc}'"
                    )));
                    a.push(Action::Audit(format!(
                        "watchdog: captive portal cleared — system proxy restored on '{svc}'"
                    )));
                    a.push(Action::CaptiveProxyOn(svc.clone()));
                } else {
                    a.push(Action::Log(
                        "captive portal cleared but the router is down — leaving the proxy off for recovery to handle".into(),
                    ));
                }
            }
        }
    }

    if !obs.host_running {
        // Router down. Bring it back only if the user wants it up: a crash in
        // the boot it was started in is recovered, and since rowt #s139 a
        // reboot is restored as it was. A deliberate `down` is never undone.
        if restore_pending(obs) {
            restore_or_hold(&mut a, &mut s, obs, cfg);
            return Outcome { actions: a, state: s, next: Next::Stop };
        }
        if obs.intent == "up" && obs.boot_matches {
            if obs.iface.is_some() {
                recover_or_hold(&mut a, &mut s, obs, cfg, "router is DOWN but marked up (crashed?)");
            } else {
                a.push(Action::Log(
                    "router down + marked up, but OFFLINE — deferring recovery until the network returns".into(),
                ));
            }
            return Outcome { actions: a, state: s, next: Next::Stop };
        }
        // Down on purpose, never set up, or up in vm mode before a reboot: the
        // system proxy rowt set survives the reboot all the same. Clear it so
        // the network is not stranded pointing at a dead port.
        if let Some(svc) = &obs.active_service {
            if obs.proxy_pointing_ok {
                if obs.intent == "up" && !obs.boot_matches && obs.mode == "vm" {
                    a.push(Action::Log(
                        "rowt was up in vm mode before the reboot — vm mode is not brought back by itself; 'rowt up vm' does it".into(),
                    ));
                }
                a.push(Action::Log(format!(
                    "rowt not running but '{svc}' proxy still set to 127.0.0.1:{} — clearing (stale, no-limbo)",
                    cfg.port
                )));
                let intent = if obs.intent.is_empty() { "unset" } else { &obs.intent };
                a.push(Action::Audit(format!(
                    "watchdog: cleared stale system proxy on '{svc}' (router down, intent={intent})"
                )));
                a.push(Action::ClearStaleProxy(svc.clone()));
            }
        }
        return Outcome { actions: a, state: s, next: Next::Stop };
    }

    Outcome { actions: a, state: s, next: Next::Settle }
}

/// Phase two, after the settle and `corp_sync`: has the network moved, and is
/// the tunnel still carrying traffic?
/// The third reason a watchdog reloads, beside a network change and a
/// re-pointed proxy: the installed rowt renders a different config than the
/// one the router runs. Said once while it waits for a quiet moment; at one,
/// marked and reloaded, once per version. The shell's `_watch_upgrade` builds
/// the same strings.
fn upgrade_reload(a: &mut Vec<Action>, u: &Upgrade) {
    let v = &u.version;
    let from = if u.from.is_empty() { "an older rowt".to_string() } else { format!("rowt {}", u.from) };
    let when = match u.quiet.as_str() {
        "woke" => "just after the Mac woke from sleep",
        "idle" => "traffic has stayed low for 10 minutes",
        _ => {
            if u.fresh {
                a.push(Action::Log(format!(
                    "rowt {v} renders a different config than the one the router runs (rendered by {from}) — \
                     the watchdog reloads once at a quiet moment (just after the Mac wakes from sleep, or once \
                     traffic has stayed low for 10 minutes); 'rowt reload' applies it now"
                )));
            }
            return;
        }
    };
    a.push(Action::Log(format!(
        "rowt {v} renders a different config than the one the router runs (rendered by {from}) — reloading once, {when}"
    )));
    a.push(Action::Audit(format!(
        "BEGIN watchdog reload — upgrade to rowt {v}: the router runs what {from} rendered; {when}"
    )));
    a.push(Action::MarkUpgrade(v.clone()));
    a.push(Action::Reload(format!("upgrade to rowt {v}")));
}

pub fn netcheck(obs: &Observation, st: &State, cfg: &Config) -> Outcome {
    let mut a = vec![Action::CorpSync, Action::WriteNetId(obs.net_id.clone())];
    let mut s = st.clone();

    // (c): stamp the move BEFORE any branch reads it, so "recent" means the
    // same thing however this tick ends.
    if st.last_net_id.as_deref() != Some(obs.net_id.as_str()) {
        s.last_net_change = obs.now;
    }

    let iface_moved = matches!((&obs.iface, &obs.bound_iface), (Some(i), b) if Some(i) != b.as_ref());
    let need = reload_needed(obs);

    if !need {
        // Log a real network move (rare); stay silent for a bare timer tick so the
        // periodic poll does not fill the log.
        if let Some(last) = &st.last_net_id {
            if *last != obs.net_id {
                a.push(Action::Log(format!(
                    "moved network [{last} -> {}] but iface={} + proxy '{}' unchanged — no reload needed, skip",
                    obs.net_id,
                    obs.iface.clone().unwrap_or_default(),
                    obs.active_service.clone().unwrap_or_default()
                )));
            }
        }
        s.last_net_id = Some(obs.net_id.clone());

        // local mode has no tunnel to probe; leaving this on would fail every tick
        // and drive recovery into a permanent reload loop.
        if obs.mode != "local" {
            // A hold names the server it is about. Pinned elsewhere now, or on
            // `auto`/`best`: that hold is over, whatever this tick finds.
            if s.hold.as_ref().is_some_and(|h| obs.pinned.as_deref() != Some(h.tag.as_str())) {
                s.hold = None;
            }
            if obs.iface.is_none() || obs.probe_offline {
                // Offline: a restart cannot help, and a returning network fires its
                // own tick. Reset the streak and wait.
                s.health_fails = 0;
            } else if obs.health_ok {
                s.health_fails = 0;
                // The server answers again: the hold is over.
                s.hold = None;
                // rowt #s105: the probe answering proves the network AND the
                // tunnel work, which is exactly the state a spin hides in, so
                // this is the only place the spin heal may act: it can never
                // be blamed on an uplink. Through the same cooldown as a
                // wedged tunnel (`_watch_recover`).
                if let Some(l) = &obs.spin_log {
                    a.push(Action::Log(l.clone()));
                }
                if let Some(r) = &obs.spin {
                    recover_or_hold(&mut a, &mut s, obs, cfg, r);
                }
            } else {
                s.health_fails += 1;
                if s.health_fails < cfg.health_fails {
                    a.push(Action::Log(format!(
                        "escape tunnel probe failed ({}/{})",
                        s.health_fails, cfg.health_fails
                    )));
                } else {
                    let n = s.health_fails;
                    if obs.health_slow {
                        // Slow is not dead. Recovery is expensive and rare, so
                        // one patient probe is cheap insurance against
                        // restarting a tunnel that was carrying traffic.
                        let t = cfg.health_timeout;
                        a.push(Action::Log(format!(
                            "escape tunnel answered a slower probe ({t}s → {}s) — slow, not wedged; not restarting. \
                             Raise ROWT_HEALTH_TIMEOUT if this link stays this slow (ROWT_HEALTH_TIMEOUT=20 rowt watch install bakes it into the agent)",
                            t * 3
                        )));
                        s.health_fails = 0;
                    } else if obs.health_flows > 0 {
                        // Flowing is not wedged. Positive evidence, like the
                        // slower probe answering, so the streak clears — and no
                        // escape hatch, because a tunnel relaying responses on
                        // connections it opened two minutes ago is working
                        // whatever the probe host says. What this leaves to a
                        // `rowt reload` by hand: some destinations flow while
                        // the probe host never does.
                        a.push(Action::Log(format!(
                            "escape tunnel is slow, not wedged: {} connection(s) opened in the last {FLOW_WINDOW_SECS}s \
                             received bytes through it; not restarting",
                            obs.health_flows
                        )));
                        s.health_fails = 0;
                    } else if hold_for_network(obs, n, cfg) {
                        // The 2026-09-14 hotel and the 2026-10-26 subnet with
                        // no exit: a reload that could not possibly succeed
                        // because the machine had no path to anything — and it
                        // burned the 600s cooldown and logged a failure that
                        // reads as a tunnel problem. Say what the two direct
                        // probes saw, in the words `rowt status` uses for the
                        // same measurement (`diag::uplink_verdict`). Mirrors
                        // `_watch_health`, word for word.
                        let nic = obs.iface.as_deref().unwrap_or("the NIC");
                        let cap = obs.captive.map(|c| c.as_str()).unwrap_or("none");
                        a.push(Action::Log(if obs.gateway_ok {
                            format!("{nic} reaches its gateway but nothing beyond it ({n} consecutive probe failures, captive={cap}) \
                                     — the network's exit is gating us, not the tunnel; a reload cannot fix this, holding off recovery")
                        } else {
                            format!("nothing answers over {nic}, not even its gateway ({n} consecutive probe failures, captive={cap}) \
                                     — the network is down or walled, not the tunnel; a reload cannot fix this, holding off recovery")
                        }));
                    } else if let Some((tag, nic)) = pinned_dead(obs) {
                        // rowt #s36 (Hong, #s35 option 1): the pinned server
                        // ITSELF is dead — a direct TCP connect from the NIC,
                        // which never passes through sing-box, cannot reach it
                        // — so a reload would render the same config (nothing
                        // else moved: `need` is false, and every command that
                        // changes a render input renders) and restart the
                        // router onto the same dead server, cutting the corp
                        // and direct lanes for nothing. Manual stays manual:
                        // hold, and say what to do instead. Said in full once
                        // per hold, with an audit line; a short line per tick
                        // after that, like the cooldown hold. A server that
                        // DOES accept TCP while the tunnel probe fails is a
                        // wedged router, and recovers below as it always did.
                        let addr = &obs.pinned_addr;
                        let (rem, rem_long) = hold_remedy(obs.failover, tag);
                        if s.hold.as_ref().is_some_and(|h| h.tag == tag) {
                            a.push(Action::Log(format!(
                                "pinned server {tag} still dead ({addr} does not accept a TCP connection over {nic}, \
                                 {n} consecutive probe failures) — holding, not reloading; {rem}"
                            )));
                        } else {
                            a.push(Action::Log(format!(
                                "pinned server {tag} is dead: {addr} does not accept a TCP connection over {nic} \
                                 ({n} consecutive probe failures) — a reload would render the same config and restart \
                                 the router onto the same dead server, so the watchdog holds instead of reloading; {rem_long}"
                            )));
                            a.push(Action::Audit(format!(
                                "watchdog hold: pinned server {tag} is dead ({addr} does not accept a TCP connection over {nic}) \
                                 — not reloading; {rem}"
                            )));
                            s.hold = Some(Hold { since: obs.hold_stamp.clone(), tag: tag.to_string() });
                        }
                    } else {
                        // Once per streak, not once per tick: the streak only
                        // grows from here while a cooldown holds recovery off.
                        if n == cfg.health_fails && suspect_whitelisted_portal(obs, &s) {
                            a.push(Action::Log(
                                "…on a network joined moments ago whose captive probe says clear — some venues \
                                 allow the probe host through, so a login page may be waiting: \
                                 rowt proxy off, log in, then rowt proxy on"
                                    .into(),
                            ));
                        }
                        recover_or_hold(
                            &mut a,
                            &mut s,
                            obs,
                            cfg,
                            &format!("tunnel wedged ({n} consecutive probe failures)"),
                        );
                    }
                }
            }
        }
        // rowt #s104: an upgrade changed what rowt renders, and the router
        // still runs the old config. Only on a tick that is otherwise healthy
        // (a failing tunnel takes the recovery path above, whose reload applies
        // the new config anyway), and only at a quiet moment: just after a
        // wake from sleep, or after ten minutes of low traffic. Not on a tick
        // that heals a spin (#s105): that recovery reloads, which applies the
        // new config too, and one tick never reloads twice.
        if let Some(u) = obs.upgrade.as_ref().filter(|_| healthy(obs) && obs.spin.is_none()) {
            upgrade_reload(&mut a, u);
        }
        return Outcome { actions: a, state: s, next: Next::Stop };
    }

    s.last_net_id = Some(obs.net_id.clone());
    let cur = obs.bound_iface.clone().unwrap_or_default();
    let ifc = obs.iface.clone().unwrap_or_default();
    let svc = obs.active_service.clone().unwrap_or_default();
    // Name the reason that actually fired. `need` has two independent causes and
    // this said "network change" for both, so a reload triggered by a re-pointed
    // system proxy logged `iface 'en0' -> 'en0'` — an interface that had not
    // moved, in a message about the interface moving. Four divergence bundles in
    // three weeks read that way, and the misreading cost a wrong bug report.
    let (why_log, why_audit, why_short) = if iface_moved {
        (
            format!("network change (iface '{cur}' -> '{ifc}', [{}], service '{svc}') — reloading", obs.net_id),
            format!("BEGIN watchdog reload — network change (iface '{cur}' -> '{ifc}', [{}])", obs.net_id),
            format!("network change '{cur}'->'{ifc}'"),
        )
    } else {
        (
            format!("system proxy on '{svc}' no longer points at rowt (iface '{ifc}' unchanged, [{}]) — reloading", obs.net_id),
            format!("BEGIN watchdog reload — system proxy on '{svc}' no longer points at rowt (iface '{ifc}', [{}])", obs.net_id),
            format!("proxy re-point on '{svc}'"),
        )
    };
    a.push(Action::Log(why_log));
    a.push(Action::Audit(why_audit));
    a.push(Action::Reload(why_short));
    Outcome { actions: a, state: s, next: Next::Stop }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running() -> Observation {
        Observation {
            proxy_intent: "on".into(),
            captive: Some(CaptiveState::Clear),
            captive_check_disabled: false,
            // A machine that is up normally has a gateway that answers; the
            // interesting cases set it false deliberately.
            gateway_ok: true,
            portal_url: None,
            portal_host: None,
            active_service: Some("Wi-Fi".into()),
            proxy_any_on: true,
            host_running: true,
            intent: "up".into(),
            boot_matches: true,
            boot_time: 0,
            iface: Some("en0".into()),
            proxy_pointing_ok: true,
            proxy_bypass_ok: true,
            bound_iface: Some("en0".into()),
            net_id: "Net 192.0.2.5/192.0.2.1".into(),
            mode: "host".into(),
            health_ok: true,
            probe_offline: false,
            health_slow: false,
            health_flows: 0,
            pinned: None,
            pinned_addr: String::new(),
            pinned_reach: None,
            failover: false,
            hold_stamp: "2026-10-30 09:00:00".into(),
            now: 1_000_000,
            upgrade: None,
            spin_log: None,
            spin: None,
        }
    }

    /// rowt #s104: a healthy tick after an upgrade changed the render, with
    /// the router run from 3.10.1's and 3.11.0 installed.
    fn upgraded(quiet: &str, fresh: bool) -> Observation {
        let mut o = running();
        o.upgrade = Some(Upgrade { version: "3.11.0".into(), from: "3.10.1".into(), quiet: quiet.into(), fresh });
        o
    }

    fn netcheck_plan(o: &Observation, st: &State) -> Vec<Action> {
        let st = State { last_net_id: Some(o.net_id.clone()), ..st.clone() };
        netcheck(o, &st, &Config::default()).actions
    }

    /// At a quiet moment: said, audited, marked BEFORE the reload (the once
    /// bound), then reloaded, in that order, after the netcheck openers.
    #[test]
    fn an_upgrade_reloads_once_at_a_quiet_moment() {
        let p = netcheck_plan(&upgraded("idle", false), &State::default());
        assert_eq!(p, vec![
            Action::CorpSync,
            Action::WriteNetId("Net 192.0.2.5/192.0.2.1".into()),
            Action::Log("rowt 3.11.0 renders a different config than the one the router runs (rendered by rowt 3.10.1) — \
                         reloading once, traffic has stayed low for 10 minutes".into()),
            Action::Audit("BEGIN watchdog reload — upgrade to rowt 3.11.0: the router runs what rowt 3.10.1 rendered; \
                           traffic has stayed low for 10 minutes".into()),
            Action::MarkUpgrade("3.11.0".into()),
            Action::Reload("upgrade to rowt 3.11.0".into()),
        ]);
        let p = netcheck_plan(&upgraded("woke", true), &State::default());
        assert!(p.contains(&Action::Reload("upgrade to rowt 3.11.0".into())), "{p:?}");
        assert!(p.iter().any(|a| matches!(a, Action::Log(m) if m.ends_with("reloading once, just after the Mac woke from sleep"))), "{p:?}");
    }

    /// Busy: nothing happens. The tick that found it says so once; the
    /// ticks after it say nothing (the status row carries it from there).
    #[test]
    fn a_busy_router_is_never_reloaded_for_an_upgrade() {
        let p = netcheck_plan(&upgraded("", true), &State::default());
        assert!(!p.iter().any(|a| matches!(a, Action::Reload(_) | Action::MarkUpgrade(_) | Action::Audit(_))), "{p:?}");
        assert!(p.iter().any(|a| matches!(a, Action::Log(m) if m.contains("the watchdog reloads once at a quiet moment"))), "{p:?}");
        let p = netcheck_plan(&upgraded("", false), &State::default());
        assert_eq!(p.len(), 2, "only the netcheck openers: {p:?}");
    }

    /// Not on a tick whose tunnel failed (recovery decides there, and its
    /// reload applies the new config anyway), nor offline. Local mode has no
    /// tunnel to probe, so there the quiet moment is enough. A router that
    /// started before `host.running.by` existed reads "an older rowt".
    #[test]
    fn an_upgrade_reload_waits_for_a_healthy_tick() {
        let mut o = upgraded("idle", false);
        o.health_ok = false;
        let p = netcheck_plan(&o, &State::default());
        assert!(!p.iter().any(|a| matches!(a, Action::MarkUpgrade(_))), "{p:?}");
        let mut o = upgraded("idle", false);
        o.probe_offline = true;
        assert!(!netcheck_plan(&o, &State::default()).iter().any(|a| matches!(a, Action::MarkUpgrade(_))));
        let mut o = upgraded("idle", false);
        o.mode = "local".into();
        o.health_ok = false;
        o.upgrade.as_mut().unwrap().from = String::new();
        let p = netcheck_plan(&o, &State::default());
        assert!(p.contains(&Action::MarkUpgrade("3.11.0".into())), "{p:?}");
        assert!(p.iter().any(|a| matches!(a, Action::Log(m) if m.contains("(rendered by an older rowt)"))), "{p:?}");
        // …but not without an interface, local mode or not: the Mac woke and
        // the Wi-Fi has not associated yet.
        o.iface = None;
        o.bound_iface = None;
        assert!(!netcheck_plan(&o, &State::default()).iter().any(|a| matches!(a, Action::MarkUpgrade(_))));
    }

    /// Woke: within ten minutes of a wake from a sleep of five or more. A
    /// short nap, a stale wake, a wake time before the sleep time, or either
    /// unknown says nothing, and the traffic window goes on as it was.
    #[test]
    fn a_wake_from_a_real_sleep_is_a_quiet_moment() {
        let p = Some(Sample { epoch: 9_000, total: 50, quiet_since: 0 });
        assert_eq!(upgrade_quiet(10_000, 9_700, 9_000, p, Some(60), 2048).0, "woke");
        assert_eq!(upgrade_quiet(10_000, 9_400, 9_000, p, None, 2048).0, "woke", "exactly 600 s after the wake");
        assert_eq!(upgrade_quiet(10_000, 9_700, 9_500, p, None, 2048), ("", None), "a 200 s nap");
        assert_eq!(upgrade_quiet(10_000, 9_300, 9_000, p, None, 2048), ("", None), "woke 700 s ago");
        assert_eq!(upgrade_quiet(10_000, 9_000, 9_700, p, None, 2048), ("", None), "wake before sleep");
        assert_eq!(upgrade_quiet(10_000, 9_700, 0, p, None, 2048), ("", None));
        assert_eq!(upgrade_quiet(10_000, 0, 9_000, p, None, 2048), ("", None));
        assert_eq!(upgrade_quiet(10_000, 10_500, 9_000, p, None, 2048), ("", None), "a wake in the future");
    }

    /// Idle: ten minutes of tick-to-tick steps under the threshold, counted
    /// from the first quiet step's start. One busy step starts it over.
    #[test]
    fn ten_quiet_minutes_of_traffic_are_a_quiet_moment() {
        let bps = 2048;
        let (q, s) = upgrade_quiet(1_000, 0, 0, None, Some(5_000_000), bps);
        assert_eq!((q, s), ("", Some(Sample { epoch: 1_000, total: 5_000_000, quiet_since: 0 })), "the first sample only");
        let (q, s) = upgrade_quiet(1_300, 0, 0, s, Some(5_000_000 + 300 * 1000), bps);
        assert_eq!((q, s.unwrap().quiet_since), ("", 1_000), "quiet from the step's start");
        let (q, s2) = upgrade_quiet(1_600, 0, 0, s, Some(5_300_000 + 300 * 2047), bps);
        assert_eq!((q, s2.unwrap().quiet_since), ("idle", 1_000), "600 s under the threshold");
        let (q, s3) = upgrade_quiet(1_600, 0, 0, s, Some(5_300_000 + 300 * 2048), bps);
        assert_eq!((q, s3.unwrap().quiet_since), ("", 0), "a step AT the threshold is busy");
        let (q, s4) = upgrade_quiet(1_900, 0, 0, s3, Some(5_300_000 + 300 * 2048), bps);
        assert_eq!((q, s4.unwrap().quiet_since), ("", 1_600), "the window starts over");
    }

    /// What the bytes in between cannot be known from: the counter went down
    /// (the router restarted), a gap longer than the window, a clock that
    /// went back, or no answer from the clash API. Never quiet on that tick.
    #[test]
    fn an_unknown_stretch_starts_the_quiet_window_over() {
        let p = Some(Sample { epoch: 1_000, total: 9_000, quiet_since: 100 });
        assert_eq!(upgrade_quiet(1_060, 0, 0, p, Some(10), 2048), ("", Some(Sample { epoch: 1_060, total: 10, quiet_since: 0 })));
        assert_eq!(upgrade_quiet(1_601, 0, 0, p, Some(9_000), 2048), ("", Some(Sample { epoch: 1_601, total: 9_000, quiet_since: 0 })));
        assert_eq!(upgrade_quiet(1_000, 0, 0, p, Some(9_000), 2048).0, "");
        assert_eq!(upgrade_quiet(900, 0, 0, p, Some(9_000), 2048).0, "");
        assert_eq!(upgrade_quiet(1_060, 0, 0, p, None, 2048), ("", None));
        // A gap of exactly the window still counts.
        assert_eq!(upgrade_quiet(1_600, 0, 0, p, Some(9_000), 2048).0, "idle");
    }

    /// A tick that reloads for the network already renders anew: no second
    /// reload, no mark (the reload records the version itself).
    #[test]
    fn a_network_reload_is_not_doubled_by_an_upgrade() {
        let mut o = upgraded("idle", false);
        o.iface = Some("en7".into());
        let p = netcheck_plan(&o, &State::default());
        assert_eq!(p.iter().filter(|a| matches!(a, Action::Reload(_))).count(), 1, "{p:?}");
        assert!(!p.iter().any(|a| matches!(a, Action::MarkUpgrade(_))), "{p:?}");
    }

    /// …nor by a spin heal (#s105): its recovery reloads, so the quiet
    /// moment's upgrade reload waits for a later tick, as the shell's hook
    /// does when `_watch_spin` recovered.
    #[test]
    fn a_spin_heal_is_not_doubled_by_an_upgrade() {
        let mut o = upgraded("idle", false);
        o.spin = Some(spin_reason(100));
        let p = netcheck_plan(&o, &State::default());
        assert!(p.contains(&Action::Recover(spin_reason(100))), "{p:?}");
        assert!(!p.iter().any(|a| matches!(a, Action::Reload(_) | Action::MarkUpgrade(_))), "{p:?}");
    }

    /// Under `use <tag> --failover` the hold is the same decision with the
    /// follower named as the remedy instead of `use auto`.
    #[test]
    fn under_failover_the_hold_names_the_follower_as_the_remedy() {
        let cfg = Config::default();
        let st = State { health_fails: cfg.health_fails - 1, ..State::default() };
        let mut o = pinned_dead_tick();
        o.failover = true;
        let r = netcheck(&o, &st, &cfg);
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover(_))), "{:?}", r.actions);
        let l = logs(&r);
        assert!(l.iter().any(|m| m.ends_with("so the watchdog holds instead of reloading; with --failover the follower moves off alpha as soon as another server answers, and back when alpha does; 'rowt status' says whether it is running")), "{l:?}");
        assert!(!l.iter().any(|m| m.contains("use auto")), "{l:?}");
        assert!(r.actions.iter().any(|a| matches!(a, Action::Audit(m) if m.ends_with("— not reloading; with --failover the follower moves off alpha as soon as another server answers, and back when alpha does; 'rowt status' says whether it is running"))), "{:?}", r.actions);
        assert!(r.state.hold.is_some());
    }

    /// rowt #s36: `use <tag>` on a server that is dead, as the 2026-10-30
    /// outage: the tunnel probe fails, the slow probe and the flows say
    /// nothing, the network is clear, and a direct TCP connect from the NIC
    /// cannot reach the server either.
    fn pinned_dead_tick() -> Observation {
        let mut o = running();
        o.health_ok = false;
        o.health_slow = false;
        o.health_flows = 0;
        o.pinned = Some("alpha".into());
        o.pinned_addr = "203.0.113.10:443".into();
        o.pinned_reach = Some(false);
        o
    }

    /// The hold replaces the reload: no `Recover`, the warning names the
    /// server, the address, the NIC and the remedy, the audit log gets one
    /// line, and the state carries the hold with this tick's stamp.
    #[test]
    fn a_dead_pinned_server_is_held_not_reloaded() {
        let cfg = Config::default();
        let st = State { health_fails: cfg.health_fails - 1, ..State::default() };
        let r = netcheck(&pinned_dead_tick(), &st, &cfg);
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover(_))), "{:?}", r.actions);
        let l = logs(&r);
        assert!(l.iter().any(|m| m.starts_with("pinned server alpha is dead: 203.0.113.10:443 does not accept a TCP connection over en0 (3 consecutive probe failures)")
                                  && m.contains("holds instead of reloading") && m.contains("'rowt use auto' fails over by itself")), "{l:?}");
        assert!(r.actions.iter().any(|a| matches!(a, Action::Audit(m) if m.starts_with("watchdog hold: pinned server alpha is dead"))), "{:?}", r.actions);
        assert_eq!(r.state.hold, Some(Hold { since: "2026-10-30 09:00:00".into(), tag: "alpha".into() }));
        // The streak keeps counting: this is not positive evidence of health.
        assert_eq!(r.state.health_fails, 3);
        assert_eq!(r.state.last_recovery, 0, "no recovery stamp: nothing was reloaded");
    }

    /// Once held, a tick says so in one short line and changes nothing: no
    /// second warning, no audit line, the stamp as it was.
    #[test]
    fn a_hold_in_progress_logs_one_short_line_and_keeps_its_stamp() {
        let cfg = Config::default();
        let hold = Hold { since: "2026-10-30 08:50:00".into(), tag: "alpha".into() };
        let st = State { health_fails: 7, hold: Some(hold.clone()), ..State::default() };
        let r = netcheck(&pinned_dead_tick(), &st, &cfg);
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover(_) | Action::Audit(_))), "{:?}", r.actions);
        let l = logs(&r);
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].starts_with("pinned server alpha still dead (203.0.113.10:443 does not accept a TCP connection over en0, 8 consecutive probe failures) — holding, not reloading"), "{l:?}");
        assert_eq!(r.state.hold, Some(hold));
    }

    /// The hold needs the evidence, not the pin: a server that accepts a TCP
    /// connection while the tunnel probe fails is a wedged router and is
    /// reloaded as before; so is one nothing could be measured about (a UDP
    /// server, no address), and so is `auto`, which the follower owns.
    #[test]
    fn without_evidence_that_the_server_is_dead_recovery_runs_as_before() {
        let cfg = Config::default();
        let st = State { health_fails: cfg.health_fails - 1, ..State::default() };
        let mut alive = pinned_dead_tick();
        alive.pinned_reach = Some(true);
        let mut unknown = pinned_dead_tick();
        unknown.pinned_reach = None;
        unknown.pinned_addr = String::new();
        let mut auto = pinned_dead_tick();
        auto.pinned = None;
        auto.pinned_addr = String::new();
        auto.pinned_reach = None;
        for (name, o) in [("alive", alive), ("unknown", unknown), ("auto", auto)] {
            let r = netcheck(&o, &st, &cfg);
            assert!(r.actions.iter().any(|a| matches!(a, Action::Recover(_))), "{name}: {:?}", r.actions);
            assert!(!logs(&r).iter().any(|m| m.contains("pinned server")), "{name}: {:?}", logs(&r));
            assert_eq!(r.state.hold, None, "{name}");
        }
    }

    /// A reload — the cooldown having passed — retires the hold along with the
    /// streak, and a hold left from before survives a cooldown tick untouched.
    #[test]
    fn a_recovery_retires_the_hold() {
        let cfg = Config::default();
        let hold = Hold { since: "2026-10-30 08:50:00".into(), tag: "alpha".into() };
        let mut alive = pinned_dead_tick();
        alive.pinned_reach = Some(true);
        let st = State { health_fails: 7, hold: Some(hold.clone()), ..State::default() };
        let r = netcheck(&alive, &st, &cfg);
        assert!(r.actions.iter().any(|a| matches!(a, Action::Recover(_))), "{:?}", r.actions);
        assert_eq!(r.state.hold, None);
        let cooling = State { health_fails: 7, hold: Some(hold.clone()), last_recovery: alive.now - 10, ..State::default() };
        let r = netcheck(&alive, &cooling, &cfg);
        assert!(logs(&r).iter().any(|m| m.contains("holding off")), "{:?}", logs(&r));
        assert_eq!(r.state.hold, Some(hold));
    }

    /// The hold is about one server: it ends when that server answers, and
    /// when the selection moves off it — to another pin or to `auto` — even
    /// on a tick that decides nothing else.
    #[test]
    fn the_hold_ends_when_the_server_answers_or_the_selection_moves() {
        let cfg = Config::default();
        let hold = Hold { since: "2026-10-30 08:50:00".into(), tag: "alpha".into() };
        let st = State { health_fails: 7, hold: Some(hold.clone()), ..State::default() };
        let mut answers = pinned_dead_tick();
        answers.health_ok = true;
        answers.pinned_reach = None;
        assert_eq!(netcheck(&answers, &st, &cfg).state.hold, None, "answered");
        let mut moved = pinned_dead_tick();
        moved.pinned = Some("beta".into());
        moved.pinned_addr = "203.0.113.11:8443".into();
        let r = netcheck(&moved, &st, &cfg);
        assert_eq!(r.state.hold, Some(Hold { since: "2026-10-30 09:00:00".into(), tag: "beta".into() }), "a new hold on the new pin, {:?}", r.actions);
        let mut auto = pinned_dead_tick();
        auto.pinned = None;
        auto.pinned_addr = String::new();
        auto.pinned_reach = None;
        let early = State { health_fails: 0, hold: Some(hold), ..State::default() };
        let r = netcheck(&auto, &early, &cfg);
        assert_eq!(r.state.hold, None, "moved to auto: {:?}", r.actions);
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover(_))), "a first failure under auto only counts: {:?}", r.actions);
    }

    /// #48: a link whose round trip sits ON the probe timeout fails every
    /// probe by a hair. Three of those used to restart a router that was
    /// carrying traffic — measured 2026-09-27 on in-flight satellite.
    #[test]
    fn a_tunnel_that_is_merely_slow_is_not_restarted() {
        let cfg = Config::default();
        let mut o = running();
        o.health_ok = false;   // the quick probe failed…
        o.health_slow = true;  // …but a patient one answered
        let st = State { health_fails: cfg.health_fails - 1, ..State::default() };
        let r = netcheck(&o, &st, &cfg);
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover { .. })),
                "a slow tunnel must not be restarted: {:?}", r.actions);
        assert!(logs(&r).iter().any(|l| l.contains("slow, not wedged")), "{:?}", logs(&r));
        assert!(logs(&r).iter().any(|l| l.contains("ROWT_HEALTH_TIMEOUT")), "name the knob");
        // The streak is cleared, so the next failure starts a fresh count
        // rather than recovering immediately.
        assert_eq!(r.state.health_fails, 0);
    }

    /// 2026-10-19, in flight: the link was slow enough that the patient probe
    /// failed too, and the watchdog reloaded a router that was relaying
    /// responses the whole time. Connections opened minutes ago that are
    /// receiving bytes are positive evidence the tunnel works.
    #[test]
    fn a_tunnel_still_relaying_on_fresh_connections_is_not_restarted() {
        let cfg = Config::default();
        let mut o = running();
        o.health_ok = false;
        o.health_slow = false; // the patient probe failed too…
        o.health_flows = 3;    // …but connections opened minutes ago are receiving bytes
        let st = State { health_fails: cfg.health_fails - 1, ..State::default() };
        let r = netcheck(&o, &st, &cfg);
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover { .. })),
                "a relaying tunnel must not be restarted: {:?}", r.actions);
        assert!(logs(&r).iter().any(|l| l.contains("slow, not wedged") && l.contains("3 connection(s)")), "{:?}", logs(&r));
        // Positive evidence clears the streak, exactly like the slower probe.
        assert_eq!(r.state.health_fails, 0);
    }

    /// …and a genuinely dead tunnel is still recovered exactly as before. The
    /// confirming probe is insurance, not a veto on self-healing.
    #[test]
    fn a_dead_tunnel_is_still_recovered_promptly() {
        let cfg = Config::default();
        let mut o = running();
        o.health_ok = false;
        o.health_slow = false; // the patient probe failed too
        let st = State { health_fails: cfg.health_fails - 1, ..State::default() };
        let r = netcheck(&o, &st, &cfg);
        assert!(r.actions.iter().any(|a| matches!(a, Action::Recover { .. })),
                "a dead tunnel must still recover: {:?}", r.actions);
    }

    /// #47: a garden that WHITELISTS the captive probe host. The probe tells
    /// the truth about itself and lies about the network, so `clear` arrives
    /// while nothing else can get out. Seen 2026-09-27 in flight.
    #[test]
    fn a_whitelisted_probe_host_earns_a_hint_but_never_an_action() {
        let mut o = running();
        o.health_ok = false; // the tunnel reaches nothing
        o.captive = Some(CaptiveState::Clear); // …yet the probe says fine
        let st = State {
            health_fails: Config::default().health_fails - 1, // this tick crosses it
            last_net_change: o.now - 60,                      // joined a minute ago
            last_net_id: Some(o.net_id.clone()),
            ..State::default()
        };
        let r = netcheck(&o, &st, &Config::default());
        let hint = logs(&r).iter().any(|l| l.contains("some venues allow the probe host through"));
        assert!(hint, "expected the hint, got {:?}", logs(&r));
        // ADVISORY: the proxy is never dropped, and recovery still happens.
        assert!(!r.actions.iter().any(|a| matches!(a, Action::CaptiveProxyOff(_))));
        assert!(r.actions.iter().any(|a| matches!(a, Action::Recover { .. })),
                "the recovery decision must be unchanged: {:?}", r.actions);
    }

    #[test]
    fn the_hint_stays_quiet_when_the_shape_does_not_match() {
        let cfg = Config::default();
        let base = State {
            health_fails: cfg.health_fails - 1,
            last_net_change: 1_000_000 - 60,
            last_net_id: Some("Net 192.0.2.5/192.0.2.1".into()),
            ..State::default()
        };
        let hinted = |o: &Observation, st: &State| {
            logs(&netcheck(o, st, &cfg)).iter().any(|l| l.contains("some venues allow"))
        };
        // A tunnel failing on a network we have been on for ages is just wedged.
        let mut o = running();
        o.health_ok = false;
        let old = State { last_net_change: 1, ..base.clone() };
        assert!(!hinted(&o, &old), "an old network is not a fresh garden");
        // A verdict that is not `clear` is the case hold_for_network owns.
        let mut o2 = running();
        o2.health_ok = false;
        o2.captive = Some(CaptiveState::Unknown);
        assert!(!hinted(&o2, &base));
        // And a healthy tunnel says nothing at all.
        assert!(!hinted(&running(), &base));
    }

    fn logs(o: &Outcome) -> Vec<String> {
        o.actions
            .iter()
            .filter_map(|a| match a {
                Action::Log(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }

    // ---- DESIGN.md §11: the captive decision table ----

    #[test]
    fn intent_off_means_completely_hands_off() {
        let mut o = running();
        o.proxy_intent = "off".into();
        o.captive = Some(CaptiveState::Captive);
        let r = guard(&o, &State::default(), &Config::default());
        assert!(r.actions.is_empty());
        assert_eq!(r.next, Next::Stop);
    }

    #[test]
    fn captive_with_the_proxy_on_drops_it_once() {
        let mut o = running();
        o.captive = Some(CaptiveState::Captive);
        let r = guard(&o, &State::default(), &Config::default());
        assert!(r.state.captive_flag);
        assert!(r.actions.contains(&Action::CaptiveProxyOff("Wi-Fi".into())));
        assert_eq!(r.next, Next::Stop);

        // second tick in the same episode: nothing further
        let r2 = guard(&o, &r.state, &Config::default());
        assert!(!r2.actions.iter().any(|a| matches!(a, Action::CaptiveProxyOff(_))));
        assert!(logs(&r2).is_empty());
    }

    #[test]
    fn captive_with_the_proxy_already_off_just_waits() {
        let mut o = running();
        o.captive = Some(CaptiveState::Captive);
        o.proxy_any_on = false;
        let r = guard(&o, &State::default(), &Config::default());
        assert!(!r.actions.iter().any(|a| matches!(a, Action::CaptiveProxyOff(_))));
        assert_eq!(logs(&r), vec!["captive portal detected — proxy already off; waiting for login"]);
        assert!(r.state.captive_flag);
        // With a page: announced after the detection line, opened last.
        o.portal_url = Some("http://portal.fake/login".into());
        let r = guard(&o, &State::default(), &Config::default());
        assert_eq!(logs(&r), vec![
            "captive portal detected — proxy already off; waiting for login",
            "captive portal: opening its login page in the browser — http://portal.fake/login",
        ]);
        assert_eq!(r.actions.last(), Some(&Action::OpenPortal("http://portal.fake/login".into())));
    }

    /// The portal page is opened on the drop — with the proxy on or already
    /// off — once per episode, and only when the probe named an http(s) URL.
    #[test]
    fn the_login_page_is_opened_once_per_episode_and_only_for_a_page() {
        let opens = |o: &Outcome| o.actions.iter().filter(|a| matches!(a, Action::OpenPortal(_))).count();
        let mut o = running();
        o.captive = Some(CaptiveState::Captive);
        o.portal_url = Some("http://portal.fake/login".into());
        let r = guard(&o, &State::default(), &Config::default());
        assert!(r.actions.contains(&Action::CaptiveProxyOff("Wi-Fi".into())));
        assert!(r.actions.contains(&Action::OpenPortal("http://portal.fake/login".into())));
        // The drop comes first: the browser must not race a proxy still on.
        let at = |k: &dyn Fn(&Action) -> bool| r.actions.iter().position(|a| k(a)).unwrap();
        assert!(at(&|a| matches!(a, Action::CaptiveProxyOff(_))) < at(&|a| matches!(a, Action::OpenPortal(_))));
        // second tick in the same episode: nothing further
        assert_eq!(opens(&guard(&o, &r.state, &Config::default())), 0);
        // proxy already off: still opened — the page is the point
        o.proxy_any_on = false;
        assert_eq!(opens(&guard(&o, &State::default(), &Config::default())), 1);
        // not a page
        o.portal_url = Some("javascript:alert(1)".into());
        assert_eq!(opens(&guard(&o, &State::default(), &Config::default())), 0);
        o.portal_url = None;
        assert_eq!(opens(&guard(&o, &State::default(), &Config::default())), 0);
    }

    #[test]
    fn unknown_never_reads_as_captive() {
        let mut o = running();
        o.captive = Some(CaptiveState::Unknown);
        let r = guard(&o, &State::default(), &Config::default());
        assert!(!r.state.captive_flag);
        assert_eq!(r.next, Next::Settle); // a timeout must not strand the tick
    }

    #[test]
    fn mid_episode_unknown_stays_hands_off() {
        let mut o = running();
        o.captive = Some(CaptiveState::Unknown);
        let st = State { captive_flag: true, ..Default::default() };
        let r = guard(&o, &st, &Config::default());
        assert!(r.state.captive_flag, "the episode must not end on a guess");
        assert_eq!(r.next, Next::Stop);
    }

    #[test]
    fn clear_after_an_episode_restores_the_proxy() {
        let o = running();
        let st = State { captive_flag: true, ..Default::default() };
        let r = guard(&o, &st, &Config::default());
        assert!(!r.state.captive_flag);
        assert!(r.actions.contains(&Action::CaptiveProxyOn("Wi-Fi".into())));
        assert_eq!(r.next, Next::Settle, "restore falls through to a normal tick");
    }

    #[test]
    fn clear_with_the_router_down_leaves_the_proxy_off() {
        let mut o = running();
        o.host_running = false;
        let st = State { captive_flag: true, ..Default::default() };
        let r = guard(&o, &st, &Config::default());
        assert!(!r.actions.iter().any(|a| matches!(a, Action::CaptiveProxyOn(_))));
        assert!(logs(&r).iter().any(|l| l.contains("leaving the proxy off for recovery")));
    }

    // ---- recovery and stale proxies ----

    #[test]
    fn a_crashed_router_is_recovered_only_within_the_same_boot() {
        let mut o = running();
        o.host_running = false;
        let r = guard(&o, &State::default(), &Config::default());
        assert!(r.actions.iter().any(|a| matches!(a, Action::Recover(_))));

        // rowt #s139: after a reboot it is restored instead, never recovered.
        o.boot_matches = false;
        let r2 = guard(&o, &State::default(), &Config::default());
        assert!(!r2.actions.iter().any(|a| matches!(a, Action::Recover(_))));
        assert!(r2.actions.iter().any(|a| matches!(a, Action::Restore(_))));
    }

    fn rebooted() -> Observation {
        let mut o = running();
        o.host_running = false;
        o.boot_matches = false;
        o.boot_time = o.now - 120;
        o
    }

    fn restores(r: &Outcome) -> Vec<&str> {
        r.actions.iter().filter_map(|a| match a { Action::Restore(s) => Some(s.as_str()), _ => None }).collect()
    }

    /// rowt #s139, Hong's ask: up before the reboot, so up again after it, in
    /// its mode, and the stale proxy is not cleared on the way (the restore
    /// sets it).
    #[test]
    fn a_reboot_brings_back_what_was_up() {
        let r = guard(&rebooted(), &State::default(), &Config::default());
        assert_eq!(restores(&r), vec!["rowt was up before the reboot (mode=host, system proxy on)"]);
        assert!(logs(&r)[0].ends_with("bringing it back as it was (cmd_restore)"), "{:?}", logs(&r));
        assert!(!r.actions.iter().any(|a| matches!(a, Action::ClearStaleProxy(_))));
        assert_eq!(r.next, Next::Stop);
        assert_eq!(r.state.last_recovery, rebooted().now);

        let mut o = rebooted();
        o.mode = "local".into();
        assert_eq!(restores(&guard(&o, &State::default(), &Config::default())),
                   vec!["rowt was up before the reboot (mode=local, system proxy on)"]);
    }

    /// A deliberate proxy-off survives the reboot: the router comes back and
    /// the proxy stays off. Every other proxy-off tick is still hands off.
    #[test]
    fn a_reboot_with_the_proxy_off_brings_back_the_router_only() {
        let mut o = rebooted();
        o.proxy_intent = "off".into();
        let r = guard(&o, &State::default(), &Config::default());
        assert_eq!(restores(&r), vec!["rowt was up before the reboot (mode=host, system proxy off)"]);

        let mut same_boot = running();
        same_boot.proxy_intent = "off".into();
        same_boot.host_running = false;
        assert!(guard(&same_boot, &State::default(), &Config::default()).actions.is_empty());
    }

    /// Down on purpose, or never set up: it stays down, and only the stale
    /// proxy goes, as before.
    #[test]
    fn a_reboot_leaves_down_what_was_down() {
        for intent in ["down", ""] {
            let mut o = rebooted();
            o.intent = intent.into();
            let r = guard(&o, &State::default(), &Config::default());
            assert!(restores(&r).is_empty(), "{intent:?}");
            assert!(r.actions.contains(&Action::ClearStaleProxy("Wi-Fi".into())), "{intent:?}");
        }
    }

    #[test]
    fn a_reboot_in_vm_mode_is_not_restored_and_says_how() {
        let mut o = rebooted();
        o.mode = "vm".into();
        let r = guard(&o, &State::default(), &Config::default());
        assert!(restores(&r).is_empty());
        assert!(r.actions.contains(&Action::ClearStaleProxy("Wi-Fi".into())));
        assert!(logs(&r)[0].contains("'rowt up vm' does it"), "{:?}", logs(&r));
    }

    /// The login tick often runs before the network is up: it waits, and the
    /// network's own tick restores.
    #[test]
    fn a_reboot_offline_waits_for_the_network() {
        let mut o = rebooted();
        o.iface = None;
        let r = guard(&o, &State::default(), &Config::default());
        assert!(restores(&r).is_empty());
        assert!(logs(&r)[0].contains("OFFLINE — restoring once the network returns"), "{:?}", logs(&r));
    }

    /// A failed restore is tried again past the cooldown; a recovery from the
    /// last boot holds nothing off.
    #[test]
    fn a_failed_restore_waits_its_cooldown_but_the_last_boot_does_not_count() {
        let o = rebooted();
        let tried = State { last_recovery: o.now - 10, ..Default::default() };
        let r = guard(&o, &tried, &Config::default());
        assert!(restores(&r).is_empty());
        assert!(logs(&r)[0].contains("holding off"), "{:?}", logs(&r));

        let last_boot = State { last_recovery: o.boot_time - 10, ..Default::default() };
        assert_eq!(restores(&guard(&o, &last_boot, &Config::default())).len(), 1);
    }

    /// Already up in this boot (`rowt up` by hand, or a restore that worked
    /// before `boot` was stamped): nothing to restore.
    #[test]
    fn a_router_up_after_the_reboot_is_left_alone() {
        let mut o = rebooted();
        o.host_running = true;
        let r = guard(&o, &State::default(), &Config::default());
        assert!(restores(&r).is_empty());
        assert_eq!(r.next, Next::Settle);
    }

    #[test]
    fn offline_defers_recovery_instead_of_flailing() {
        let mut o = running();
        o.host_running = false;
        o.iface = None;
        let r = guard(&o, &State::default(), &Config::default());
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover(_))));
        assert!(logs(&r)[0].contains("OFFLINE — deferring recovery"));
    }

    /// The 2026-10-20 divergence: `iface` was read while the Wi-Fi had an
    /// address, and by the probe it had none. The shell returns before its
    /// probe and resets the streak; so must the plan, and say nothing.
    #[test]
    fn no_address_at_the_probe_resets_the_streak_like_no_interface() {
        let mut o = running();
        o.health_ok = false;
        o.probe_offline = true;
        let st = State { last_net_id: Some(o.net_id.clone()), health_fails: 2, ..Default::default() };
        let r = netcheck(&o, &st, &Config::default());
        assert_eq!(r.state.health_fails, 0);
        assert!(logs(&r).is_empty(), "{:?}", logs(&r));
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover(_))));
    }

    #[test]
    fn a_proxy_outliving_a_reboot_is_cleared() {
        let mut o = running();
        o.host_running = false;
        o.intent = "".into();
        let r = guard(&o, &State::default(), &Config::default());
        assert!(r.actions.contains(&Action::ClearStaleProxy("Wi-Fi".into())));
        assert!(r.actions.iter().any(|a| matches!(a, Action::Audit(s) if s.contains("intent=unset"))));
    }

    #[test]
    fn recovery_respects_the_cooldown() {
        let mut o = running();
        o.host_running = false;
        let st = State { last_recovery: o.now - 10, ..Default::default() };
        let r = guard(&o, &st, &Config::default());
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover(_))));
        assert!(logs(&r)[0].contains("holding off"));
    }

    // ---- netcheck ----

    #[test]
    fn a_moved_interface_forces_a_reload() {
        let mut o = running();
        o.bound_iface = Some("en1".into());
        let r = netcheck(&o, &State::default(), &Config::default());
        assert!(r.actions.iter().any(|a| matches!(a, Action::Reload(_))));
    }

    #[test]
    fn a_reload_names_the_reason_that_actually_fired() {
        // The interface has NOT moved; the proxy is what is wrong. Saying
        // "network change (iface 'en0' -> 'en0')" here is how four real
        // divergence bundles came to be read as an interface problem.
        let mut o = running();
        o.proxy_pointing_ok = false;
        let st = State { last_net_id: Some(o.net_id.clone()), ..Default::default() };
        let r = netcheck(&o, &st, &Config::default());
        let l = &logs(&r)[0];
        assert!(l.starts_with("system proxy on 'Wi-Fi' no longer points at rowt"), "{l}");
        assert!(!l.contains("network change"), "{l}");
        assert!(r.actions.iter().any(|a| matches!(a, Action::Reload(s) if s == "proxy re-point on 'Wi-Fi'")));

        // …and a real interface move still says so, unchanged.
        let mut o2 = running();
        o2.bound_iface = Some("en1".into());
        let r2 = netcheck(&o2, &State::default(), &Config::default());
        assert!(logs(&r2)[0].starts_with("network change (iface 'en1' -> 'en0'"), "{}", logs(&r2)[0]);
    }

    #[test]
    fn a_new_ip_on_the_same_interface_only_logs() {
        let o = running();
        let st = State { last_net_id: Some("Old 10.0.0.2/10.0.0.1".into()), ..Default::default() };
        let r = netcheck(&o, &st, &Config::default());
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Reload(_))));
        assert!(logs(&r)[0].starts_with("moved network ["));
    }

    #[test]
    fn a_quiet_timer_tick_says_nothing() {
        let o = running();
        let st = State { last_net_id: Some(o.net_id.clone()), ..Default::default() };
        assert!(logs(&netcheck(&o, &st, &Config::default())).is_empty());
    }

    #[test]
    fn a_wedged_tunnel_recovers_only_after_the_streak() {
        let mut o = running();
        o.health_ok = false;
        let cfg = Config::default();
        let mut st = State { last_net_id: Some(o.net_id.clone()), ..Default::default() };
        for expect in 1..cfg.health_fails {
            let r = netcheck(&o, &st, &cfg);
            assert!(logs(&r)[0].contains(&format!("({expect}/{})", cfg.health_fails)));
            st = r.state;
        }
        let r = netcheck(&o, &st, &cfg);
        assert!(r.actions.iter().any(|a| matches!(a, Action::Recover(s) if s.contains("wedged"))));
    }

    /// Reach the streak with the captive probe in whatever state, and report
    /// the tick that crosses the threshold.
    fn wedged(o: &Observation, cfg: &Config) -> Outcome {
        let mut st = State { last_net_id: Some(o.net_id.clone()), ..Default::default() };
        for _ in 1..cfg.health_fails {
            st = netcheck(o, &st, cfg).state;
        }
        netcheck(o, &st, cfg)
    }

    /// The 2026-09-14 hotel, in one test. Three failed tunnel probes — but the
    /// captive probe reached nothing either, so the machine had no path to
    /// anything and a reload could not possibly have succeeded. It fired
    /// anyway, burned the 600s cooldown, and logged a failure that reads as a
    /// tunnel problem.
    #[test]
    fn a_wedged_tunnel_holds_off_when_the_captive_probe_reached_nothing_either() {
        let mut o = running();
        o.health_ok = false;
        o.captive = Some(CaptiveState::Unknown);
        o.gateway_ok = true; // (b): the local link is up, something upstream gates us
        let r = wedged(&o, &Config::default());
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover(_))),
                "a reload cannot fix an uplink");
        assert!(logs(&r).iter().any(|l| l.starts_with("en0 reaches its gateway but nothing beyond it (3 consecutive probe failures, captive=unknown)")),
                "{:?}", logs(&r));
    }

    /// `unknown` is only evidence when someone actually looked. With
    /// `ROWT_CAPTIVE_CHECK=0` every verdict is `unknown` by construction, so
    /// keying the rule on the verdict alone would silently disable self-healing
    /// for anyone who turned portal detection off — far worse than one wasted
    /// reload, and invisible while it happened.
    #[test]
    fn switching_portal_detection_off_must_not_switch_self_healing_off() {
        let mut o = running();
        o.health_ok = false;
        o.captive = Some(CaptiveState::Unknown);
        o.gateway_ok = true;
        o.captive_check_disabled = true;
        let r = wedged(&o, &Config::default());
        assert!(r.actions.iter().any(|a| matches!(a, Action::Recover(_))));
    }

    /// The 2026-10-26 subnet with no exit: the direct probe reached nothing and
    /// the gateway did not answer either, long after the last move. Until then
    /// this was "nothing to corroborate the unknown, reload anyway", and eight
    /// reloads in 80 minutes fixed nothing. Neither probe passes through
    /// sing-box, so a wedged router cannot produce that pair: hold, and say
    /// what the NIC and its gateway answered.
    #[test]
    fn a_silent_gateway_under_a_failed_direct_probe_holds_too() {
        let mut o = running();
        o.health_ok = false;
        o.captive = Some(CaptiveState::Unknown);
        o.gateway_ok = false;
        let r = wedged(&o, &Config::default());
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover(_))),
                "a reload cannot fix a dead first hop");
        assert!(logs(&r).iter().any(|l| l.starts_with("nothing answers over en0, not even its gateway (3 consecutive probe failures, captive=unknown)")
                                       && l.contains("not the tunnel")),
                "{:?}", logs(&r));
    }

    /// A move no longer decides the hold (the verdict does); it only ever
    /// corroborated a silent gateway, which now holds on its own. Recent or
    /// stale, the outcome is the same hold.
    #[test]
    fn a_move_recent_or_stale_no_longer_changes_the_hold() {
        let mut o = running();
        o.health_ok = false;
        o.captive = Some(CaptiveState::Unknown);
        o.gateway_ok = false;
        o.now = 10_000;
        let cfg = Config::default();
        // A move one minute ago, with the net id already recorded so netcheck
        // does not re-stamp it this tick.
        let mut st = State {
            last_net_id: Some(o.net_id.clone()),
            last_net_change: o.now - 60,
            ..Default::default()
        };
        for _ in 1..cfg.health_fails {
            st = netcheck(&o, &st, &cfg).state;
        }
        let r = netcheck(&o, &st, &cfg);
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover(_))));
        // …and the same move, long enough ago, holds just the same now.
        let mut stale = st.clone();
        stale.last_net_change = o.now - NET_CHANGE_WINDOW - 1;
        let r2 = netcheck(&o, &stale, &cfg);
        assert!(!r2.actions.iter().any(|a| matches!(a, Action::Recover(_))));
        assert!(logs(&r2).iter().any(|l| l.starts_with("nothing answers over en0")), "{:?}", logs(&r2));
    }

    /// And the floor under the floor: a probe host that has become permanently
    /// unreachable must degrade back to the old behaviour rather than wedge
    /// recovery for good.
    #[test]
    fn a_hold_gives_up_once_the_network_story_has_run_long_enough() {
        // Gateway answering or silent alike: the hatch is what bounds both.
        for gateway_ok in [true, false] {
            let mut o = running();
            o.health_ok = false;
            o.captive = Some(CaptiveState::Unknown);
            o.gateway_ok = gateway_ok;
            let cfg = Config::default();
            let mut st = State { last_net_id: Some(o.net_id.clone()), ..Default::default() };
            let mut recovered = None;
            for tick in 1..=(cfg.health_fails * HOLD_MULTIPLE + 2) {
                let r = netcheck(&o, &st, &cfg);
                if r.actions.iter().any(|a| matches!(a, Action::Recover(_))) {
                    recovered = Some(tick);
                    break;
                }
                st = r.state;
            }
            assert_eq!(recovered, Some(cfg.health_fails * HOLD_MULTIPLE),
                       "gateway_ok={gateway_ok}: recovery must resume at the multiple, neither sooner nor never");
        }
    }

    #[test]
    fn local_mode_never_probes_a_tunnel_it_does_not_have() {
        let mut o = running();
        o.mode = "local".into();
        o.health_ok = false;
        let st = State { last_net_id: Some(o.net_id.clone()), ..Default::default() };
        let r = netcheck(&o, &st, &Config::default());
        assert_eq!(r.state.health_fails, 0);
        assert!(!r.actions.iter().any(|a| matches!(a, Action::Recover(_))));
    }

    #[test]
    fn a_real_cooldown_episode_from_the_watchdog_log() {
        // Replayed from watch.log, 2026-08-08 13:35:50 → 13:45:51: a recovery,
        // then a wedge 459s later that must hold off, then one at 601s that must
        // act. Real timestamps, so the arithmetic and the threshold are checked
        // against what actually happened rather than against a guess.
        let cfg = Config::default();
        let recovered_at = 1_000_000i64;
        let mut o = running();
        o.health_ok = false;
        o.now = recovered_at + 459;
        let st = State {
            health_fails: 2,
            last_recovery: recovered_at,
            last_net_id: Some(o.net_id.clone()),
            ..Default::default()
        };
        let held = netcheck(&o, &st, &cfg);
        let l = logs(&held);
        assert_eq!(
            l[0],
            "tunnel wedged (3 consecutive probe failures) — last recovery 459s ago (< 600s cooldown), holding off"
        );
        // holding off must NOT reset the streak — the next failure is the fourth
        assert_eq!(held.state.health_fails, 3);
        assert!(!held.actions.iter().any(|a| matches!(a, Action::Recover(_))));

        o.now = recovered_at + 601;
        let acted = netcheck(&o, &held.state, &cfg);
        assert!(logs(&acted)[0].starts_with("tunnel wedged (4 consecutive probe failures) — recovering"));
        assert!(acted.actions.iter().any(|a| matches!(a, Action::Recover(_))));
        assert_eq!(acted.state.health_fails, 0, "a recovery clears the streak");
    }

    #[test]
    fn a_healthy_probe_clears_the_streak() {
        let o = running();
        let st = State { health_fails: 2, last_net_id: Some(o.net_id.clone()), ..Default::default() };
        assert_eq!(netcheck(&o, &st, &Config::default()).state.health_fails, 0);
    }

    /// `watch.cpu` as the shell reads and writes it.
    #[test]
    fn the_cpu_sample_round_trips_and_a_missing_one_is_none() {
        let s = CpuSample { epoch: 1_700_000_000, cpu: 42, pid: "4711".into(), bytes: 9000 };
        assert_eq!(s.line(), "1700000000 42 4711 9000\n");
        assert_eq!(CpuSample::parse(&s.line()), Some(s));
        assert_eq!(CpuSample::parse(""), None);
        assert_eq!(CpuSample::parse("\n"), None);
        // `read` leaves the missing words empty; arithmetic reads them as 0.
        assert_eq!(CpuSample::parse("1700000000 7"), Some(CpuSample { epoch: 1_700_000_000, cpu: 7, pid: String::new(), bytes: 0 }));
    }

    /// The streak, the both-gates rule and the one-shot latch, step by step,
    /// at the defaults (80%, 64 KiB/s, two ticks, a day).
    #[test]
    fn a_spin_heals_once_after_two_idle_ticks_and_never_for_a_busy_router() {
        let k = SpinKnobs::default();
        let prev = |e: i64, c: i64, b: i64| CpuSample { epoch: e, cpu: c, pid: "77".into(), bytes: b };
        let t = 1_000_000;
        // No earlier sample, or one from another router: no interval yet.
        assert_eq!(spin_step(t, "77", 500, 0, None, 1, 0, None, &k), SpinStep { streak: Rec::Remove, ..Default::default() });
        let other = CpuSample { pid: "76".into(), ..prev(t - 120, 0, 0) };
        assert_eq!(spin_step(t, "77", 500, 0, Some(&other), 1, 0, None, &k).streak, Rec::Remove);
        // The clock did not move: nothing to average over, nothing changes.
        assert_eq!(spin_step(t, "77", 500, 0, Some(&prev(t, 400, 0)), 1, 0, None, &k), SpinStep::default());
        // Calm: 10 s of CPU over 120 s is 8%. The streak and the latch go.
        let calm = spin_step(t, "77", 110, 0, Some(&prev(t - 120, 100, 0)), 1, t - 60, None, &k);
        assert_eq!((calm.streak, calm.healed, calm.log, calm.heal), (Rec::Remove, Rec::Remove, None, None));
        // Busy: 100% CPU while moving 1 MB/s is a proxy at work. The streak
        // goes, the latch stays (the CPU is not calm).
        let busy = spin_step(t, "77", 220, 120 * 1_000_000, Some(&prev(t - 120, 100, 0)), 1, t - 60, None, &k);
        assert_eq!((busy.streak, busy.healed, busy.heal), (Rec::Remove, Rec::Keep, None));
        // Sick, first tick: counted and said, not acted on.
        let one = spin_step(t, "77", 220, 0, Some(&prev(t - 120, 100, 0)), 0, 0, None, &k);
        assert_eq!(one.streak, Rec::Write(1));
        assert_eq!(one.log.as_deref(), Some("router busy but idle: 100% cpu, 0 B/s (1/2)"));
        assert_eq!(one.heal, None);
        // Second tick: heal, and the latch takes this tick's stamp.
        let two = spin_step(t, "77", 220, 0, Some(&prev(t - 120, 100, 0)), 1, 0, None, &k);
        assert_eq!((two.streak, two.healed, two.log, two.heal), (Rec::Write(2), Rec::Write(t), None, Some((100, 0, 120))));
        // Still spinning an hour after that heal: degraded beats flapping.
        let held = spin_step(t + 3600, "77", 220, 0, Some(&prev(t + 3480, 100, 0)), 2, t, None, &k);
        assert_eq!((held.streak, held.healed, held.heal), (Rec::Write(3), Rec::Keep, None));
        assert_eq!(held.log.as_deref(), Some("router spinning (100% cpu, 0 B/s) but already healed once 60m ago — leaving it (degraded beats flapping)"));
        // A counter that went down (the router restarted under the same pid
        // record) reads as no traffic, not as negative traffic.
        assert_eq!(spin_step(t, "77", 220, 0, Some(&prev(t - 120, 100, 5_000_000)), 1, 0, None, &k).heal, Some((100, 0, 120)));
    }

    /// A heal goes through the wedged tunnel's own cooldown, and a tick that
    /// heals reloads once: the line first, then the recovery.
    #[test]
    fn a_spin_heal_recovers_through_the_cooldown() {
        let cfg = Config::default();
        let mut o = running();
        o.spin_log = Some("router spinning: 100% cpu with 0 B/s over 120s (sing-box 1.13.14) — evidence in /x/spin.txt".into());
        o.spin = Some(spin_reason(100));
        let st = State { last_net_id: Some(o.net_id.clone()), ..Default::default() };
        let n = netcheck(&o, &st, &cfg);
        assert_eq!(&n.actions[2..], &[
            Action::Log("router spinning: 100% cpu with 0 B/s over 120s (sing-box 1.13.14) — evidence in /x/spin.txt".into()),
            Action::Log("router spinning (100% cpu, no traffic) — recovering (cmd_reload)".into()),
            Action::Recover("router spinning (100% cpu, no traffic)".into()),
        ]);
        assert_eq!(n.state.last_recovery, o.now);
        // Within the cooldown of another recovery: said, not done.
        let st = State { last_recovery: o.now - 100, ..st };
        let n = netcheck(&o, &st, &cfg);
        assert!(!n.actions.iter().any(|a| matches!(a, Action::Recover(_))));
        assert_eq!(logs(&n).last().unwrap(), "router spinning (100% cpu, no traffic) — last recovery 100s ago (< 600s cooldown), holding off");
        // Only on a healthy probe: a failing one takes the wedged path, which
        // never reads the spin.
        o.health_ok = false;
        let n = netcheck(&o, &State { last_net_id: Some(o.net_id.clone()), ..Default::default() }, &cfg);
        assert!(!logs(&n).iter().any(|l| l.contains("spinning")));
    }

    /// rowt #s106: a heal a recent recovery would hold back waits for it. The
    /// latch stays as it was and nothing is captured, so the first tick past
    /// the cooldown heals; the rule is `recover_or_hold`'s own.
    #[test]
    fn a_spin_heal_waits_for_the_recovery_cooldown_without_the_latch() {
        let k = SpinKnobs::default();
        let t = 1_000_000;
        let p = CpuSample { epoch: t - 120, cpu: 100, pid: "77".into(), bytes: 0 };
        let held = recovery_hold(t, t - 100, 600);
        assert_eq!(held, Some((100, 600)));
        let w = spin_step(t, "77", 220, 0, Some(&p), 1, 0, held, &k);
        assert_eq!((w.streak, w.healed, w.heal), (Rec::Write(2), Rec::Keep, None));
        assert_eq!(w.log.as_deref(), Some("router spinning (100% cpu, 0 B/s) but the last recovery was 100s ago (< 600s cooldown) — healing once that has passed"));
        // Past the cooldown, or never recovered: it heals, and stamps the latch.
        assert_eq!(recovery_hold(t, t - 600, 600), None);
        assert_eq!(recovery_hold(t, 0, 600), None);
        let h = spin_step(t, "77", 220, 0, Some(&p), 1, 0, recovery_hold(t, t - 600, 600), &k);
        assert_eq!((h.healed, h.heal), (Rec::Write(t), Some((100, 0, 120))));
        // A heal already done still says so first: the day's latch outranks
        // the ten minutes.
        let l = spin_step(t, "77", 220, 0, Some(&p), 1, t - 60, held, &k);
        assert!(l.log.unwrap().contains("already healed once 1m ago"));
        // The tick the caller then plans: the wait's line and no heal. Nothing
        // recovers and the cooldown's stamp stays; with no heal on this tick,
        // an upgrade waiting for a quiet moment reloads as on any healthy one.
        let cfg = Config::default();
        let mut o = upgraded("idle", false);
        o.spin_log = w.log.clone();
        o.spin = None;
        let st = State { last_net_id: Some(o.net_id.clone()), last_recovery: o.now - 100, ..Default::default() };
        assert_eq!(recovery_hold(o.now, st.last_recovery, cfg.health_cooldown), Some((100, 600)));
        let n = netcheck(&o, &st, &cfg);
        assert!(logs(&n).iter().any(|l| l.ends_with("— healing once that has passed")), "{:?}", n.actions);
        assert!(!n.actions.iter().any(|a| matches!(a, Action::Recover(_))), "{:?}", n.actions);
        assert_eq!(n.state.last_recovery, o.now - 100);
        assert!(n.actions.contains(&Action::Reload("upgrade to rowt 3.11.0".into())), "{:?}", n.actions);
    }
}
