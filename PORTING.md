# Porting rowt: bash → Rust, macOS → macOS + Linux

*Investigation and design, 2026-08-08. Status as of 2026-12-01: phases 0 to 4
and 6 done, and the shell deleted. rowt-rs ran as one Mac's everyday rowt from
2026-10-31, watchdog included from 2026-11-01, and the fourteen-day window
closed on 2026-11-14 with §6.5's promotion rule met (§6.6, "Data"). The owner
decided the same day to make it the default (#s91), and from 3.9.0 it was:
`rowt` handed every command to rowt-rs, and `ROWT_IMPL=bash` was the way back
(§6.6, #s92). On 2026-11-30 the owner decided to delete the shell (#s121), and
3.12.0 did: `bin/rowt` is a front door that runs rowt-rs, `config/*.py` are
gone, and the gates compare rowt-rs with what the shell and the Pythons
answered, recorded under `tests/parity/recorded/` while they existed (#s123 to
#s125). Phase 5 (Linux) not started.
The per-phase table in §5 is the authority — this line is a summary and will
drift first. What §6 says of the shell and the Pythons is how the port was
proved, kept as the record of it; where it says "is", read "was until
3.12.0".*

The question asked: rowt is mostly bash — does it make sense to refactor it
into a systems language, modularized, so that (a) it can run on both macOS and
Linux, and (b) maintenance and verification get easier?

**Verdict: yes — Rust, one Cargo workspace, strangler migration in six phases.**
Portability is the deciding factor: supporting Linux from bash means threading
`case $(uname)` through every platform call site of a 4.3k-line monolith, which
is strictly worse than both the status quo and a rewrite. A typed platform
layer is the cheaper path to the stated goal, and the testability gains come
along for free.

---

## 1. What exists today (measured 2026-08-08)

| Component | Language | Size | Role |
|---|---|---|---|
| `bin/rowt` | bash | 4,332 lines, 181 functions | everything: CLI, render, lanes, watchdog, captive, proxy, VM |
| `config/*.py` | Python | 2,529 lines (734 of them tests) | import pipeline, net-detect, reconcile, fake portal |
| `rowt-monitor/` | Rust | 4,344 lines + tests | TUI + collector sidecar; golden-test culture already in place |
| `install.sh` | bash | 148 lines | copy + symlink + zshrc wiring (no platform calls) |
| `lima/` | YAML/bash | — | VM escape variant (Lima + socket_vmnet) |
| sing-box | Go (external) | — | the actual router engine; **already cross-platform** |
| corp-route | bash (separate repo) | — | root route daemon; stays separate by design (DESIGN.md §6) |

`bin/rowt` breaks down into these subsystems (by line range):

| Subsystem | ~lines | Portable? |
|---|---|---|
| prelude, state (`sget`/`sset`), audit, utils | 330 | yes |
| artifact fetch (geosites, rulesets, guest images) | 100 | yes |
| lane lists: edit/add/rm, `corp_sync`, `corp_suggest` | 480 | yes (pure set logic) |
| lane logs, monitor launch, connections view | 250 | yes |
| **config render** (`assemble_host`, `group_jq`) | 235 | yes (pure: lists+state → JSON) |
| import / servers / sub / use / ping / probe | 420 | yes (heavy lifting already in Python) |
| host router + collector lifecycle | 175 | mostly (pid/exec) |
| **VM subsystem** (Lima, socket_vmnet) | ~280 | **no — macOS-only by purpose** |
| system proxy + captive + discovery journal | 200 | **no — networksetup ×37** |
| env / shell-init / completion | 130 | yes |
| setup / onboard | 195 | mixed |
| classify / explain / status | 135 | yes (pure) |
| **watchdog** (tick, recover, health, sudoers) | 365 | logic yes; effects no |
| uninstall / skill / revert / diag | 305 | mixed |
| help text | 525 | yes |
| audit / metrics / config / dispatch | 230 | yes |

The pattern is stark: **the logic is portable; the ~15% that touches the OS is
concentrated in three seams** (plus one macOS-only feature). `net-detect.py`
already demonstrates the target shape — a pure parser with `--input FILE` for
tests and exactly one platform subprocess (`scutil --dns`) behind it.

## 2. The platform seams

| Plane | macOS today | Linux equivalent | Notes |
|---|---|---|---|
| System proxy | `networksetup -set{socksfirewall,web,secureweb}proxy*` (37 call sites, sudoers-whitelisted) | fragmented: GNOME `gsettings`, KDE, env vars | **the hard seam — see §4.1** |
| Watchdog schedule | `launchctl` + LaunchAgent plist (7 sites) | systemd user service/timer | mechanical |
| Discovery | `scutil --dns`, `ipconfig getpacket` (8 sites) | `resolvectl status` / NetworkManager | net-detect.py parser split already isolates this |
| Route reading | `netstat -rn` (3 sites; rowt never *writes* routes) | `ip route` | trivial |
| Boot id | `sysctl kern.boottime` | `/proc/sys/kernel/random/boot_id` | trivial |
| Socket binding | `bind_interface` in sing-box config | same — sing-box maps to IP_BOUND_IF / SO_BINDTODEVICE itself | **free** |
| Captive probe | `curl --noproxy` | identical | free |
| VM escape variant | Lima + socket_vmnet | n/a — its purpose is "run the engine in a Linux guest"; moot on Linux | gate `cfg(target_os = "macos")`, do not port |

### 2.1 The LaunchAgent's `Program` is load-bearing — keep it unsignable

Background Task Management attaches a launch constraint (LWCR) when launchd
loads an agent at login, pinning the program's **code-signing identity**; once
that identity stops matching, launchd refuses the job with `EX_CONFIG` (78) and
logs nothing. `launchctl print` shows two flags and only the second can deny:
`managed LWCR` (BTM tracks the job) and `has LWCR` (a constraint is attached).
An unsigned script has no identity to pin. Measured on this Mac: all five
agents whose program is an unsigned script carry `managed LWCR` alone — one of
them 15,004 launches clean — while all three whose program is a signed Mach-O
(platform `bash`, plus two ad-hoc-signed Homebrew binaries) also carry
`has LWCR`. `bin/rowt` is an unsigned bash script, so the shipped watchdog
cannot hit this.

**Resolved 2026-09-27 (plist `v3`).** `Program` is now `/bin/sh`, with the real
command as its arguments:

```xml
<string>/bin/sh</string><string>-c</string><string>exec "$0" "$@"</string>
<string><the front door></string><string>watch</string><string>tick</string>
```

The pinned identity is therefore an OS binary that never changes, whatever the
`$0` beside it becomes — so the port may point this at `rowt-rs` later without
inheriting the hazard. `com.alibaba.ncs.upgrade` on this Mac already runs this
exact shape with `has LWCR` attached, so it is a tested arrangement, not a
guess. Existing agents carry the older marker and are rewritten by the next
tick's self-repair.

`$0` is the **front door**, never whichever binary wrote the file:
`_watch_self` in the shell (`command -v rowt`, else the `bin/rowt` beside it),
mirrored by `watch_self()` in `crates/rowt-cli/src/main.rs`, which `bin/rowt`
also hands down as `ROWT_SELF` when it delegates.

And the plist is now **compared**: `snapshot_fs` walks
`~/Library/LaunchAgents` as well as the config tree — the same blind spot the
rc files needed explicit handling for. Turning that gate on immediately found
two divergences that had been invisible: `rowt-rs` omitted the five
`ROWT_PPROF`/`ROWT_CPU_SPIN_*` knobs from the agent's environment, and wrote
`SINGBOX_VERSION` only when it was exported, where `bin/rowt` defaults it into
its own shell variable and so always writes the pin.

## 3. Why Rust (and not Go, and not modular bash)

- **Rust**: the repo already carries 4.3k lines of it with a working test
  culture (golden renders, doc-enforcement tests) and a proven brew
  prebuilt-asset release lane for Rust binaries. One workspace lets the
  monitor/collector consume `rowt-core` types instead of re-parsing state
  files. No new toolchain.
- **Go**: sing-box being Go is irrelevant — rowt *execs* it, never links it.
  Choosing Go adds a second toolchain and orphans the monitor. No advantage.
- **Modular bash**: splitting the monolith into sourced files fixes file size
  and nothing else. The pains that motivated this — the jq render as one giant
  single-quoted string (an apostrophe in a comment broke `bash -n`), captive
  tests requiring live system-proxy toggles, zsh quoting traps, stringly
  state — all survive. And Linux support would still fork every call site.

## 4. Target architecture

```
rowt/                       (Cargo workspace root)
├── crates/
│   ├── rowt-core/          # PURE: render + classify today; lanes, captive FSM,
│   │                       #       state, discovery journal, metrics to come
│   ├── rowt-platform/      # trait Platform + Mac (built); Linux in Phase 5
│   ├── rowt-cli/           # `rowt-rs` — built ALONGSIDE the shell, not replacing it
│   └── rowt-import/        # (last/optional) port of the Python import pipeline
├── rowt-monitor/           # existing crate, joins the workspace; uses rowt-core
├── config/*.py             # shrink over time; import pipeline may stay Python
└── bin/rowt                # shrinks each phase, deleted in Phase 4
```

The trait is deliberately small — everything the bash calls out for, nothing
more:

```rust
trait Platform {
    // proxy plane
    fn proxy_set(&self, cfg: &ProxyConfig) -> Result<()>;   // 3 protos + bypass list
    fn proxy_clear(&self) -> Result<()>;
    fn proxy_read(&self) -> Result<ProxyStatus>;
    // service plane
    fn watchdog_install(&self) -> Result<()>;
    fn watchdog_uninstall(&self) -> Result<()>;
    // discovery plane
    fn dns_snapshot(&self) -> Result<DnsSnapshot>;          // per-iface domains + ns
    fn dhcp_search_domains(&self, iface: &str) -> Result<Vec<String>>;
    fn default_route(&self) -> Result<Option<GatewayInfo>>;
    fn vpn_ifaces(&self) -> Result<Vec<String>>;
    fn boot_id(&self) -> Result<String>;
}
```

And the watchdog becomes a pure function — the payoff seam:

```rust
// No side effects. The captive state machine (DESIGN.md §11), recovery,
// health checks and journal decisions all live here, unit-testable with a
// fabricated Observation instead of a live proxy toggle.
fn watch_tick(obs: &Observation, st: &State) -> (Vec<Action>, State);
```

**Invariants — what does NOT change:**
- On-disk formats: `state` key=value file, lane list files, log formats,
  `~/.config/rowt` layout. The monitor and collector keep working mid-migration
  and `brew upgrade` stays seamless.
- CLI surface: every documented subcommand, flag and output shape (the rowt
  skill and muscle memory depend on them).
- sing-box stays the engine; corp-route stays a separate root daemon (its
  lifecycle, privileges and multi-corp scope are different — a rewrite does
  not absorb it, though it could later borrow `rowt-platform` as a library).

### 4.1 Linux design decisions

1. **Prefer tun mode over system proxy on Linux.** There is no
   `networksetup` equivalent — desktop proxy settings are fragmented
   (gsettings / KDE / env vars) and CLI apps ignore them anyway. sing-box tun
   mode removes the whole proxy plane: all traffic enters the lanes without
   any per-desktop wiring. Consequences:
   - needs `CAP_NET_ADMIN` → run the engine as a systemd system service with
     `AmbientCapabilities=CAP_NET_ADMIN` (analogous role to today's sudoers
     entry, and tighter).
   - captive handling changes shape: "drop the proxy" becomes "pause the tun
     route" — same FSM, different Action emitted, which is exactly what the
     pure-tick design accommodates.
   - explicit-proxy mode remains as fallback (gsettings on GNOME; otherwise
     print env exports), mainly for unprivileged setups.
2. **Tun must coexist with other VPN clients — by exclusion, never by
   fighting.** On macOS this problem doesn't exist: system proxy is opt-in
   per app, so a corp VPN client's outer tunnel and tailscaled never touch rowt, and
   rowt is route-inert (DESIGN.md §6). Naive tun breaks that on three fronts:
   `auto_route`'s policy rules outrank the VPN's routes (and `strict_route`
   is documented to break Tailscale's fwmark routing); DNS hijack collides
   with VPN-pushed per-link DNS; and tun captures the VPN client's *own*
   tunnel traffic — worst case the corp gateway endpoint lands in the escape
   lane and the corp VPN rides the VLESS proxy. The design therefore is:
   - `route_exclude_address` = PRIVATE_CIDRS (RFC1918 + 100.64/10 +
     169.254/16) + learned corp CIDRs (sing-box accepts rule-sets here, so
     `corp_sync` can feed it). Corp/overlay traffic never enters rowt's tun;
     the kernel hands it to the VPN's tun directly — the Linux analog of
     "corp lane = direct, unbound", one layer down. Accepted loss: corp-lane
     logs/metrics don't see that traffic on Linux.
   - `strict_route: false`; exclude the VPN clients' own traffic via
     sing-box's CIDR/interface/UID primitives (leave `tailscale0` and the
     corp tun alone; pin the corp gateway endpoint direct).
   - **No-fighting rule:** rowt never re-asserts routing rules against
     another daemon. If the watchdog sees its capture rule shadowed, it
     journals the event and fails open (traffic flows un-laned) — same
     philosophy as the captive handler stepping aside. Route arbitration
     stays corp-route's job if that daemon ever comes to Linux.
   - Whether a given corp VPN client ships a Linux build is open, but Tailscale does and
     has a documented sing-box interaction — coexistence is mandatory
     regardless.
3. **Discovery via systemd-resolved** (`resolvectl` or D-Bus): per-link
   domains ≈ `scutil --dns` scoped resolvers; DHCP search domains from
   NetworkManager when present. Same `DnsSnapshot` shape out.
4. **Watchdog as a long-running systemd service** with an internal tick
   (closest to launchd KeepAlive semantics), not a timer firing oneshots.
5. **VM subsystem is not ported** — compiled out on Linux.

## 5. Migration plan — strangler, every phase ships alone

Ordering rule: highest testability × lowest platform risk first. The bash
monolith stays the daily driver until Phase 4; each phase is individually
revertible and gated.

| Phase | Scope | Parity gate (mechanisms in §6) |
|---|---|---|
| **0** ✅ | Characterization: generate + harvest the corpus (§6.1), build the differential harness (§6.2) and platform shims (§6.4), write the coverage ledger (§6.8), commit synthetic fixtures | **done** — `tests/parity/`. Mask makes all 38 read-only commands byte-stable across runs; 92-verdict classifier golden; ledger green on all 37 command arms; containment verified (sandboxed `proxy on` / `up` / `down` leave the live system untouched) |
| **1** ✅ | `rowt-core::render` — replace the giant jq program. | **done** — `crates/rowt-render`, 18/18 cases canonically identical on host + vm (`parity render-matrix`), and identical against the real 22-server config. rowt-rs renders for itself, by default from 3.9.0 and alone since 3.12.0, which deleted the shell and its jq render; `render-matrix` compares it with the shell's renders, recorded. The throwaway-port outbound oracle was never built |
| **2** ✅ | classify/explain, lane set logic, absorb `corp-sync-reconcile.py` | **done** — classify: 9/9 cases × 92 destinations identical on `(lane, reason)`; lane edits: 12/12 cases identical across all three files + messages; reconcile: 210 generated cases identical to the Python. `selftest` 9/9 |
| **3** ✅ | watchdog: FSM into core, effects via `PlatformMac`; `cmd_watch` execs the Rust tick | **FSM + shadow done** — `rowt-core::watch`, 18 unit tests replaying §11's decision table; `parity watch-diff` 5/5; `ROWT_WATCH_SHADOW=1` compares the shell's decisions against the FSM's plan on every real tick, feeding it the tick's own captive verdict rather than re-probing. **Effects done too** — `perform` drives `PlatformMac`, runs the real `cmd_reload` for a recovery, and re-probes the escape lane through the clash delay test the way the shell does. The shadow window closed on 2026-11-14 (§6.6); the agent ran rowt-rs's tick by default from 3.9.0, and only it since 3.12.0, which deleted the shell's tick. `watch-shadow` compares it with the shell's ticks, recorded. **Done** |
| **4** ✅ | CLI. Built as `rowt-rs` alongside the shell first, so each command lands with evidence; only then does bash reduce to a wrapper and get deleted. Formula ships the prebuilt binary (monitor-asset pattern). | **all arms native AND gated** — `parity cli-diff` compares stdout, exit status, the **whole config tree** (content and mode), the **argv trace** and the **audit log**, over 727 cases by 3.12.0. Every arm but the TUI is compared; the lifecycle four were the last to be, and all four diverged when first asked. rowt-rs answered every command by default from 3.9.0, with `ROWT_IMPL=bash` the way back (§6.6); 3.12.0 reduced bin/rowt to the front door and deleted the shell, so the cases compare rowt-rs with the shell's answers, recorded. **Done** |
| **5** | `PlatformLinux` + tun mode + systemd units; CI matrix (macOS + ubuntu — core tests run on both, platform tests feature-gated); linux tar assets | fresh-VM install → onboard → probe → captive drill; VPN-coexistence drill with Tailscale up |
| 6 ✅ | port the import pipeline (1,302 lines of parsing Python). No longer optional — the 2026-08-09 decision is one language in the repo, and this is what retires `depends_on "python@3.12"`. | **ported AND cut over** — `rowt-core::{sharelink,importmerge,foreign,srimport}` (+`bplist`), plus `pycli` (the seven `config/*.py` command surfaces) and the log splitter. `bin/rowt` ran the Rust: every `python3 config/*.py` call site became `rowt-rs _py <tool>`, and `ROWT_PY=1` put the Pythons back so `cli-diff` still compared an extractor against an extractor, until 3.12.0 deleted them and the gates read their answers, recorded. Gates: `vless-diff` 2,000, `merge-diff` 1,500, `foreign-diff` 1,200, `sr-diff` 1,200, `netdetect-diff`, and two the cutover forced into existence — `geosite-diff` and `splitter-diff` |

#### What still reaches for bash, and the order it comes back in

*Closed: 3.12.0 deleted the shell (#s125), so nothing can. What follows is
how it got to none.*

**None do (2026-11-01).** The 37 arms ported
here answer natively, and so do the four commands that landed in the shell
afterwards: `hotspot` (#s71), `doctor` (#s72, with 16 cli-diff cases over six
scenarios of the machine around rowt), `speed` and `port` (#s73). CLI-LEDGER.md
reads 41 of 41. The two `config` paths that were the shell's came back last
(#s74): `config import`, whose merge re-invokes rowt-rs per lane against a
staging config as the shell re-invoked its own script, and `config export --to
shadowrocket`, built in `rowt-core::srexport` and compared over the geosite,
exact-host, hotspot and synced-corp scenarios. The §6.6 fallthrough now runs
nothing a registered command names; `help::is_registered` still tells a typo
from a command, `selftest` 23 asserts the two agree, and `selftest` 51 that
each arm ported since the 37 is answered by rowt-rs and not handed back.

**Since rowt #s124 nothing is handed back at all.** `native()`, `delegate()`
and `help::is_registered` are gone: an unknown sub-command of a lane, `proxy`,
`server`, `sub` or `router`, the last inputs that still went to the shell, is
answered by rowt-rs's own usage error, and `selftest` 27 now checks that every
command the registry documents has an arm in `run()`. The help, usage,
registry, completions, shell-init and onboard texts live in
`crates/rowt-cli/text/` instead of being cut out of bin/rowt at build time.

**From 2026-11-02 the direction is reversed** (Hong: "from now on, all
features need to be first implemented in rust and then port to bash"). A new
feature is written in rowt-rs first, with the cli-diff cases that specify it,
and then ported to `bin/rowt` until those cases are identical. Both land in one
push (CLAUDE.md, "Rust first"). The harness needs no change: cli-diff is
symmetric, so it gates a shell port of a Rust feature as it gated the reverse.
What changes is which side is the specification for new behaviour. §6.7 still
holds for behaviour that already exists.

The order this came back in, kept because the reasoning is the reusable part:

1. ~~**the import pipeline -> Rust.**~~ Done: `vless-parse.py`
   (`rowt-core::sharelink`), `import-merge.py` (`::importmerge`),
   `foreign-import.py` (`::foreign`) and `sr-import.py` (`::srimport`, on
   `::bplist`), each behind its own differential gate.
2. ~~**the shell around it -> Rust.**~~ Done: `crates/rowt-cli/src/pool.rs` —
   `rebuild_servers`, `after_import`, `server add|rm|clear`,
   `sub add|rm|update|clear`. Little logic, but it is what writes
   `servers.json`, so `parity cli-diff` grew a config-tree comparison
   (content AND mode) first: every one of those arms is a file writer whose
   stdout is a courtesy, and the gate could not see the files.
3. ~~**`server import` / `sub import`.**~~ Done:
   `crates/rowt-cli/src/importer.rs` — `--detect`, the four `--from`
   extractors, `--apply`, and the two dump restores. The I/O the extractors
   need moved out of the gate binaries into `rowt-core::{foreignio,srio}`
   first, so the product calls a library rather than exec'ing a gate artifact.
4. ~~**`config import`.**~~ Done, handed back to the shell when import began
   merging lane lists, and native again since #s74 (see above). It looked like the odd one out because it
   prompts on `/dev/tty` — but that is precisely what makes it gateable: a
   process with no controlling terminal cannot open one, and the shell reads
   that failure as "no". The harness now runs every case in its own session,
   so the refusal is compared like any other output, and it is the same
   refusal a pipe or a cron job gets rather than a test-only path. The rest —
   the three ways a bundle is rejected before the prompt, the extract, the
   0600 applied to the four secret-bearing files, and the quiet re-render — is
   ordinary cli-diff, over three committed `.tgz` fixtures.

All 32 help pages render in Rust. Three of them only ever LOOKED computed:
`\$(` in an unquoted heredoc is two literal characters — how a page shows the
reader a command to type — and the build-time classifier tested for `$(`
without checking the backslash. The two that really are computed (`escape|corp`
is one page for two lanes, `block` names its log through `$(lane_log block)`)
go through a small evaluator that understands exactly the two shapes the text
uses. Until #s124 anything else returned `Detail::Shell` and delegated; now a unit
test renders every page and fails on a shape the evaluator does not know.

Getting the escapes wrong is invisible without a comparison — a page with
`\$SHELL` expanded to the value of `$SHELL` still reads perfectly well — so the
gate now has a case per page rather than the seven that stood for 32.

The fallthrough was guarded against recursion (`ROWT_DELEGATED`), because
bin/rowt already reached for Rust binaries and §6.6 had it becoming a wrapper
(gone with the fallthrough in #s124).

It is also no longer where a typo goes. An unrecognized name is one of two
things that want opposite answers — a command bin/rowt documents but this
binary has no arm for (the escape hatch, still the shell's) or nonsense (the
shell's error-and-usage, which needs no shell to print). Until #s124 `native()` told them
apart with the command registry, extracted from bin/rowt at build time, so the
hatch covers a new shell command the moment it is documented. Exiting from
inside the audited region is part of the behavior: the shell's `*)` arm calls
`exit 1`, so an unknown command leaves a BEGIN with no END, and the case
compares that too.

**Python.** The decision (2026-08-09) is to port all of it — one language in
the repo. It splits into three groups with different urgency, not one job:
`corp-sync-reconcile.py` was already done and `fake-portal.py` is a test
harness; `net-detect.py` + `geosite-lookup.py` (~330 lines) are pure parsers on
hot paths and went next; the import pipeline (`vless-parse`, `foreign-import`,
`sr-import`, `import-merge` — 1,302 lines, 73% of the total) was last, because
it parses CREDENTIALS, where a subtle mis-parse yields a silently wrong
outbound rather than an error. Sequenced AFTER the bash port finished: two
rewrites converging on the same files is how a differential harness stops
telling you which side broke.

**All of it is ported AND cut over.** `bin/rowt` runs no Python: the twenty-two
`python3 config/*.py` call sites are `rowt-rs _py <tool>`, the log splitter is
`rowt-rs _splitter`, and the two inline `urllib.parse.quote` one-liners are a
bash function checked against the Python byte for byte.

An earlier draft of this section argued the two were the same thing — that the
scripts had to stay CALLED because they are the reference side of every gate.
They do not, and the distinction is worth keeping: `vless-diff` and its
siblings run `python3 config/X.py` against the gate binary DIRECTLY, never
through `bin/rowt`. All 5,900-odd cases are untouched by the cutover.

What the cutover really costs is narrower: `cli-diff`'s view of extractor
output. `ROWT_PY=1` buys that back — the shell takes the Python path, the gate
sets it, and the comparison is exactly what it was. The same shape as
`ROWT_IMPL`, one layer down, and a field escape hatch besides.

The scripts stay in the tree as the gates' reference side, and that is now their
only job. `depends_on "python@3.12"` no longer follows them: it followed
bin/rowt, and bin/rowt no longer needs it — on Apple Silicon, where the Formula
ships `rowt-rs`. On Intel it does not (the `elsif` branch builds only the
monitor), so the dependency is conditional on the architecture rather than
dropped outright, and it disappears there the day Intel gets the binary.

**One implementation, two callers.** The seven `config/*.py` command surfaces
live in `rowt_core::pycli`, and the gate binaries (`rowt-vless` and friends) are
three-line shims over it — the same code the product runs. This is not tidiness.
The cutover's first honest run failed 249/253, and both failures were one shape:
a check that existed in `pool.rs` and had never reached `pycli::vless_parse`,
which until that moment was a gate artifact whose stdout went nowhere. Two
parsers written to match each other is precisely what no differential gate can
see.

The same rule decides where new logic goes when the shell and rowt-rs both need
it and no reference implementation exists to diff against. The escape-server
name check (`rowt_core::escapedns`, #s321: DoH, refusal, the hosts file sing-box
reads) exists once, in Rust; bin/rowt reaches it as the hidden
`rowt-rs _escape-dns <refresh|guarded|status>` — answered ahead of the preamble,
like `_splitter` — and rowt-rs calls it in process at the same points (the
render, the watchdog tick, `status`). `cli-diff` then holds the two CALLERS to
the same places (the DoH calls sit inside the render's trace on both sides),
and the logic itself is held by unit tests and `tests/test_escape_dns.py`, not
by a comparison it could only win. Without rowt-rs the shell simply skips it.
`auto`'s failover follower (`watch follow`, `rowt_core::follow`) and
`server import --replace`'s provenance (`manual-sources.tsv`) went the usual
way instead — written twice and compared — because each has a shell-shaped
half (a sidecar the router starts; jq over manual.json) that cli-diff can see.

`vless-parse.py` (421 lines) landed first of that group, as
`rowt-core::sharelink` behind `parity vless-diff`; `import-merge.py` (172)
followed as `rowt-core::importmerge` behind `parity merge-diff`;
`foreign-import.py` (456) as `rowt-core::foreign` behind `parity foreign-diff`.
Three notes.

The existing tests are a **checklist, not a corpus**: `config/test_parse.py`
calls the parser functions in-process, so nothing in it can be replayed through
two binaries, and it never touches `parse_vless` or `parse_anytls` at all — the
whole Reality path, every transport branch, and the `sni`→`peer`→host fallback
had no coverage on either side. `config/test_foreign.py` is the same shape.
`config/test_import_merge.py` is the better case: it shells out, so its six
checks ARE replayable. Either way the assertions were carried over as Rust unit
tests and the gate's evidence comes from a generated corpus, which is what
reaches the shapes a hand-written test never does.

The importers' inputs are **directories**, which changes what a corpus is. A
case is a whole synthetic `$HOME` — a Clash profile tree, a V2Box SQLite store —
plus the PATH the run should see, because whether `yq` is present, missing,
failing or answering with non-JSON selects between code paths that behave
completely differently. Nothing is ever seeded from a real client install on
the machine, even where one exists.

They also **crash on inputs a user can produce**: a `reality-opts:` that is a
string, a `ZURL` column holding a BLOB, a `profiles.yaml` whose top level is a
list. Those are reproduced rather than tidied into clean failures — a port that
succeeds where the Python dies imports garbage into a server pool — but the
gate compares the exception TYPE and not the traceback, which is interpreter
detail. Fixing any of them is a separate commit under §6.7.

Most of the work is not the protocol logic but **Python's semantics underneath
it**, which is why `rowt-core` now carries `pyurl` and `pyjson`. `urlsplit`
splits userinfo at the LAST `@` and the FIRST `:`; `parse_qs` drops a blank
value so `sni=` reads as absent; `_first` unquotes what `parse_qs` already
unquoted, so `%2520` arrives as a space; `u.port or 443` turns port 0 into 443;
`base64.b64decode` discards stray characters but REFUSES a non-ASCII one
outright; `json.dump` defaults to `ensure_ascii=True` while `net-detect.py`
passes `ensure_ascii=False`, so the two need different writers. None of that is
visible in the protocol code, and all of it changes what an outbound points at.

Rough effort at this repo's session cadence: P0 ≈ a day, P1 2–3 d, P2 2 d,
P3 3–4 d, P4 2–3 d, P5 4–5 d — order of three focused weeks total, spreadable.

#### Phase 5 handoff — what it needs before it can start

Phase 5 is the only phase that cannot begin on the machine the rest of the port
was written on, and the reason is not effort. Written down here (2026-08-10) so
whoever picks it up starts from the blocker rather than rediscovering it.

**It needs a Linux target with systemd, systemd-resolved, and Tailscale.** Not
to run the finished thing — to *start*. Two of this repo's own rules make a
blind implementation worse than none:

- §6.1: the corpus is generated and harvested, never invented. `PlatformLinux`
  is mostly parsers — `resolvectl status`, `ip route`, `/proc/stat`'s `btime` —
  and the shape of that output is exactly what a fixture written from memory
  gets subtly wrong. `netdetect.rs` is the model: a pure parser over recorded
  `scutil --dns`, gated by `netdetect-diff`. There is no Linux equivalent to
  record from here.
- The phase's stated gate is a fresh-VM install → onboard → probe → captive
  drill, plus a VPN-coexistence drill with Tailscale up. §4.1.2 is a list of
  ways tun mode breaks *other people's* tunnels — `auto_route` outranking a
  VPN's routes, DNS hijack colliding with per-link DNS, tun capturing the VPN
  client's own traffic. Every one of those is a claim about a running machine.

**The work, in the order it unblocks:**

1. Harvest `resolvectl status`, `ip route`, `ip -o addr`, `/proc/stat` from a
   real box into `tests/parity/fixtures/linux/`, and add a `linux-diff` gate in
   the shape of `netdetect-diff`.
2. `PlatformLinux` against those fixtures. The trait is already the seam and
   already has everything the shell asks the OS for; what does NOT exist is a
   compile-time selection — `Mac` is named directly at 12 call sites across
   `lifecycle.rs`, `watch.rs`, `vm.rs` and `main.rs`. Deliberately left alone:
   introducing a `Host` alias changes nothing on macOS, so it produces no
   evidence, and it is one edit for whoever has a target to point it at.
3. Tun mode in `rowt-core::render` per §4.1.2 — `route_exclude_address` fed by
   `corp_sync`, `strict_route: false`, and the no-fighting rule (journal and
   fail open rather than re-assert a shadowed rule). An iPhone port would have
   needed the same render target, plus FakeIP for escape, an auto-detected
   interface and a pluggable corp transport ([research/ios-port.md](research/ios-port.md)
   §4, row 2). That port was cancelled on 2026-09-26 (see the decision at the
   top of the survey), so design this for Linux alone.
4. systemd units (§4.1.4: a long-running service with an internal tick, not a
   timer firing oneshots) and `CAP_NET_ADMIN` via `AmbientCapabilities`.
5. CI matrix — core tests on both, platform tests feature-gated — and the Linux
   tar assets.

**What is NOT a Phase 5 problem:** the VM subsystem is macOS-only by purpose
(§2) and gets `cfg(target_os = "macos")`, not a port.

## 6. Parity: proving the rewrite leaves no gaps

A rewrite of daily-driver infrastructure fails in three distinct ways, and
each needs a different instrument:

| Gap class | Example | Instrument |
|---|---|---|
| (a) known behavior, implemented wrong | render emits the corp outbound without `domain_resolver` | differential testing (§6.2–6.4) |
| (b) behavior nobody wrote down | `sort` order of a lane list; `\|\| true` swallowing a failure; what an empty list file does | harvested corpus (§6.1) + shadow mode (§6.5) |
| (c) behavior only visible in environments we can't stage | corp net with the VPN up; a hotel portal; the plane | shadow mode in production (§6.5) |

Class (b) is the real risk. It cannot be closed by reading the bash carefully,
because the thing you fail to notice is exactly the thing you fail to
reimplement. So the plan leans on *harvesting* observed behavior and on
*running both implementations against reality* rather than on inspection.

### 6.1 The corpus is generated and harvested, not invented

rowt has been recording its own behavior for months. Measured on this machine
2026-08-08:

| Artifact | Content | Serves as |
|---|---|---|
| **generated from the lane lists** | every suffix plus its near-misses (`sub.suffix`, `suffixsuffix`, partial prefixes), every CIDR at network / broadcast / ±1, the PRIVATE_CIDRS boundaries, IDN, malformed lines | **the primary classifier corpus** — exhaustive by construction, and committable when generated from synthetic lists |
| `log/lane-*.log` | 311 distinct domains seen in the un-rotated logs (7 rotations each behind them) | a source of *real* domain strings only. **Not an oracle**: these are error logs — the third field is a failure string (`NXDOMAIN`, `network is unreachable`, `operation not permitted`), not a match rationale, so the sample is biased toward what broke (one corp domain is 24k of 25k corp lines; 48k block lines span 9 domains) |
| `log/audit.log` | 104 mutating invocations, **23 distinct command shapes** (`proxy on` ×17, `corp sync` ×7, `server import` ×5, …) | which commands actually matter, ranked by real use — the priority order for transcript tests |
| `log/discovery.log` | real network signatures (office, home, plane, hotspot, VPN-up) | the watchdog `Observation` corpus |
| `~/.config/rowt/` live tree | real lists, state, servers | render input (sanitized) |
| `rowt report` | wide-surface snapshot | a single-command regression canary |

**Security constraint:** this corpus contains employer-internal hostnames. It
stays **local** — a gate run on this machine, never committed. Fixtures that
go into the public repo are synthetic domains plus hand-written edge cases
(empty file, comments, duplicates, IDN, CIDR, malformed line, missing file).

### 6.2 The differential harness

A `parity` script runs both implementations against the *same* sandboxed
`XDG_CONFIG_HOME`, captures stdout / stderr / exit code, and diffs all three.

`_is_readonly()` in the bash is already a machine-readable manifest of the
command surface, split exactly where the harness needs it: read-only commands
(24 families) run live and unshimmed on both sides — roughly half the surface
covered for free — while mutating ones go through §6.4's shims.

The gates, and what each one's other side is:

| gate | compares | against |
|---|---|---|
| `cli-diff` | stdout, status, config tree (content + mode), argv trace, audit log — 253 cases | `bin/rowt` |
| `render-diff` / `render-matrix` | the rendered sing-box config, canonically | the jq render |
| `classify-matrix`, `lanes-diff`, `watch-diff`, `platform-diff` | verdicts, lane files, tick plans, argv | `bin/rowt` |
| `vless-diff`, `merge-diff`, `foreign-diff`, `sr-diff`, `netdetect-diff`, `reconcile-diff`, `geosite-diff` | three streams, plus the files each writes | `config/*.py`, run **directly** |
| `splitter-diff` | host.log and every lane log, byte for byte | the `SPLITTER_PY` heredoc, extracted from bin/rowt |

That "directly" is the load-bearing word, and it is why the Phase 6 cutover cost
nothing: the extractor gates never went through `bin/rowt`, so what bin/rowt
shells out to does not touch them.

Two gates exist because the cutover created callers for code nothing had been
running. `geosite-lookup.py` was the only `config/*.py` whose Rust counterpart
stopped at the pure half, and `splitter-diff` reaches the one piece no
command-level gate can: `up` starts the splitter inside a process substitution,
it outlives the CLI, and the sandbox's fake sing-box exits without printing, so
no cli-diff case has ever made it write a line. Driving it from a file is also
the only way to compare it without a race.

`cli-diff` also checks that `rowt-rs`'s baked-in version matches `bin/rowt`'s
before it runs a single case. The pre-commit hook BUMPS that version, so the
binary is stale the moment a commit lands and the next sweep is the one that
pays — as a 137/253 that looks exactly like a catastrophic regression and is
entirely `v3.3.5` vs `v3.3.6` in the audit line.

### 6.3 Gating the render — and why `explain` cannot do it

**`explain` is not a view of the rendered config.** `cmd_explain` walks the
list files itself (`_list_hit`, `_longest_domain_hit`, `_private_hit`) and,
since #s96, asks sing-box's `rule-set match` about each cached geosite set in
render order; until then it stopped at the hand lists and only noted that "a
geosite rule-set may still match this". It is a *parallel model* of routing. A Rust render that dropped the
corp outbound's `domain_resolver`, reordered rules, or lost a geosite would
produce byte-identical `explain` output on both sides — the gate cannot fail
for the bug class Phase 1 introduces. So:

- **Canonical-JSON equality is the Phase 1 blocking gate** (`jq -S`, so key
  order is not noise). It is the only gate that inspects the artifact being
  rewritten. An intentional difference is rare enough to deserve a per-instance
  allow-list entry with a reason. `sing-box check` must also pass on both.
- **End-to-end decision oracle:** boot each rendered config on its own
  throwaway port (the technique proven in the 3.1.1 `domain_resolver`
  investigation) and dial the destination corpus through both, comparing the
  outbound actually selected via the Clash API / lane logs. This is derived
  from the artifact rather than from a second model of it.
  **Not needed while the configs are canonically identical** — identical JSON
  produces identical routing by definition, so running it would be theater. It
  becomes required the moment an intentional structural difference is
  allow-listed, because from then on equality no longer implies equivalence.
- **`explain` parity moves to Phase 2**, where classify/explain *is* the code
  under test and it is exactly the right oracle.

Note: `explain` runs a live HTTP probe when the router is up, so the harness
needs the router down or a `--no-live` flag added for determinism.

### 6.4 Side effects become diffable data

Mutating commands can't be run live twice. Put a recorder shim directory first
on `PATH` — `networksetup`, `launchctl`, `sudo`, `scutil`, `ipconfig`,
`netstat`, `curl`, `sing-box` — where each shim appends its argv to a trace
file and returns canned fixture output. Run both implementations, diff the
traces. "Did the Rust version set all three proxy protocols with the same
bypass list, in the same order, and skip the sudo when already off?" becomes a
text diff.

Argv traces alone are not enough — also **diff the sandboxed config directory
itself** after each mutating command (state file, lane lists, servers, modulo
timestamps). That is what proves the "on-disk formats unchanged" invariant of
§4 instead of merely asserting it, and it is the failure that would break the
monitor and collector mid-migration.

One pure function deserves its own golden by name: `_watch_sudoers_body()`
emits a sudoers file whitelisting *exact* command strings. Get it subtly wrong
and the watchdog silently loses the ability to flip the proxy — captive
handling then fails in precisely the environment that cannot be staged.

This also gives `bin/rowt` its first real behavioral test suite — worth having
even if the port stalled after Phase 2.

### 6.5 Shadow mode — the centerpiece

For each ported subsystem, before cutover: **bash stays authoritative, and
also runs the Rust implementation and diffs the result**, journaling
divergences to `log/parity.log` using the discovery journal's change-only
signature trick so the file stays small. Shadow output is never applied, so
the risk is zero.

**Bash captures the `Observation` once and hands it to the Rust tick** — the
shadow must never run its own captive probe or net-detect. Otherwise the two
implementations observe different instants, probe traffic to the four captive
hosts doubles, and `parity.log` fills with divergences that are timing
artifacts; a log you have learned to ignore is worse than no log. The
`watch_tick(obs, st) -> (actions, st)` signature exists for exactly this.

The coverage is real: the watchdog ticks continuously
across office, home, foreign networks, captive portals and VPN-up states —
class (c) environments that no fixture can stage, and exactly where the §4.1
coexistence questions live.

**Promotion rule per phase:** flip only after a real-use window with zero
unexplained divergences — suggest 14 days including at least one corp-network
day and one foreign-network day.

**The first comparator did not compare anything.** Worth recording in full,
because it looked like it was working for two days:

```bash
"$wb" --obs "$obs" | sed -n 's/^log //p' > "$plan"            # ONLY the Log actions
tail -n "+$((_SH_LOG0+1))" "$WATCH_LOG" | sed … > "$actual"  # EVERY line the tick logged
```

Three faults, each enough on its own:

* **The plan was filtered to `log `.** The tick prints one line per action —
  `journal`, `audit`, `corp-sync`, `recover`, `clear-stale-proxy`,
  `write-net-id`, `reload`, `next`. Every decision that was not a *message* was
  discarded before the diff. `Action::CorpSync` exists and was being decided
  correctly; it simply never reached the comparison.
* **The two sides spoke different languages.** What survived the filter was
  compared against the shell's human prose (`==> corp sync: updated corp lane…`),
  which no vocabulary of actions will ever equal.
* **The observation was built at EXIT**, after the tick had acted — so
  `proxy_any_on` was read *after* `_captive_proxy_off` had already run — and
  `mode` was hardcoded `"host"`, lying to the FSM on any machine in local mode.

Net effect: `identical` meant "both sides produced nothing", and any tick that
logged a sentence meant `DIVERGED`. The first window read 82 entries, 50
identical, 5 DIVERGED — and all five were artifacts, none a functional gap.
Exactly the failure this section warns about: a log you have learned to ignore.

**Now:** `_wact` records the shell's own actions in the tick's vocabulary as it
takes them, `_wobs` snapshots the observation at guard time (so both sides
decide from the same instant, per the rule above), and the full plan is compared
against the full trace. Proven both ways — a clean tick agrees on
`journal clear` / `next stop`, and mutating the shell to record `journal bogus`
is caught with a readable diff.

**Both phases are now shadowed.** `netcheck` gets its own snapshot, assembled
at the end of the tick from values captured as it read them, because two of its
inputs cannot be known up front: `health_ok` only after `_watch_health` probes,
and the streak counters only *before* the shell touches them —
`_watch_health` increments `watch.health` and `_watch_recover` stamps
`watch.restart`, so reading either at EXIT would hand the FSM the shell's own
result and it would count the same failure twice.

**What the tick does NOT promise: the same argv.** `watch tick` is compared by
`cli-diff` on everything the machine keeps — stdout, exit status, the config
tree, the audit log — and deliberately not on the argv trace (the cases carry
`PARITY_NOTRACE=1`, which the harness refuses for any other command). The two
implementations read the machine at different moments ON PURPOSE: the shell
reads each fact lazily, in the branch that needs it, while the port snapshots
one `Observation` up front — the discipline this whole section is about. So a
tick's trace carries proxy getters and a boot id the shell never reads on that
path, and making them match would mean giving up the snapshot. The tick's argv
is gated instead by `platform-diff` (the OS seams, call for call) and
`watch-shadow` (the real tick against the real planner).

Adding those cases (2026-09-12) immediately found four divergences in the half
that IS compared, none of them visible to any other gate: `watch.health` written
as `0` where the shell removes the file; the recovery stamp written to
`watch.recovery` while the shell reads `watch.restart`, so a native tick could
never honour `ROWT_HEALTH_COOLDOWN`; a `captive=` key rewritten on every tick;
and — the real one — a discovery journal that was never ported at all, writing a
second schema into the same log with no `discovery_sig`. A fifth, found on the
way: with `proxy_intent=off` the port probed the network and resolved a hostname
where the shell exits having read nothing.

**And the same fault came back in phase two anyway** (fixed 3.4.12). Assembling
netcheck's observation at the end of the tick is only safe for values captured
where the shell read them, and three were not: `proxy_pointing_ok`,
`proxy_bypass_ok` and `now` were re-read inside `_watch_shadow`. Those two
booleans are half of `need` — and the reload they trigger is `cmd_reload`, which
*re-points the proxy*. So every tick that reloaded because the proxy was wrong
told the planner the proxy was fine, and the plan dropped the very reload the
tick had just taken. Four bundles over three weeks, all reading
`iface 'en0' -> 'en0'`: the interface never moved, `proxy_wrong` was the whole
cause, and it was invisible in the evidence.

It cost a wrong diagnosis too, and that is the second lesson. **The bundle kept
only the guard observation.** A reader opening `obs.json` on a netcheck
divergence sees a record with no `net_id`, no `bound_iface` and no `health` —
and reasonably concludes the planner is blind to the network, which it is not.
A whole task was filed to add a field that had been there since 109d092.
Bundles now carry `obs-netcheck.json`, and `parity replay-bundle` replays both
phases.

The rule generalizes past this tick: **an observation is only as good as the
instant it names.** If a value is read anywhere other than where the decision
used it, it is not an observation — it is a second, later opinion, and the
comparison it feeds is meaningless in the one direction that matters.

It applies to *outcomes* as well as readings (rowt #s57, 2026-10-31). On
2026-10-20, 37 s after a Wi-Fi came back from down, `iface` was read while the
interface had an address, and by the probe it had none. `_watch_health` returned
before probing and reset the streak, but the snapshot reduced its three
outcomes to one boolean, so `offline` reached the planner as a failed probe,
and the plan counted "1/3". The native tick had the same gap: it probed anyway
and counted the failure. Both now carry `probe_offline`, and the native tick
skips the probes the shell skips. `parity watch-shadow` covers it with the
`watch-offline-probe` scenario, and selftest 10d proves the case can fail.

Two lessons from getting it wrong first:

* **Record the decision where it is made, not at the call site.** The first
  attempt recorded `recover` before calling `_watch_recover`, which also has a
  cooldown branch that logs "holding off" and recovers nothing — so every
  held-off recovery would have diverged. `_watch_recover` and `_watch_health`
  now record their own outcomes.
* **Say nothing about a phase that did not finish.** `corp_sync` can take the
  router down, and the tick then exits before the net-id is known — leaving a
  trace claiming netcheck actions against a plan containing only the guard. Both
  netcheck openers are therefore recorded at the point where phase two is known
  to be comparable, so the shadow stays silent about ticks it cannot judge.

**The sandbox can now catch the snapshot fault, not just the decision fault.**
`parity watch-shadow` runs the real tick with the real shadow armed and asserts
its verdict — no projection, no reimplementation of the comparison. That works
only because `shims/_recorder` models the one piece of state rowt both writes
and reads back inside a run: a `networksetup -set…` now rewrites the matching
`-get…` response. Against a frozen fixture an observation rebuilt at EXIT reads
the same world it did at guard time, agrees with the plan, and the gate passes
on a broken observation — the exact shape of a gate that cannot fail. `selftest`
steps 10b and 10c prove it does: rebuild the guard observation at EXIT, or blank
netcheck's `last_net_id`, and the gate fires.

One half is still proven only in production. The sandbox's `sing-box` is a
stub that exits immediately, so a reload there always fails and never reaches
its proxy-repair step — which means the late-read of `proxy_pointing_ok` cannot
be reproduced in the harness. Making it reproducible needs a fake router that
stays up and answers the clash API, which is a larger piece of work than the fix
it would gate. Until then that specific regression is caught live, on the tick
that takes a reload.

With that, the 14-day window is worth starting: a real-use window with zero
unexplained divergences, including at least one corp-network day and one
foreign-network day.

### 6.6 Cutover keeps a live escape hatch

`ROWT_IMPL=bash|rust` selects the implementation at runtime; the bash ships
alongside for at least one full release cycle (as `bin/rowt` itself, the front
door, rather than the `rowt-legacy` this section first planned), and the
Formula carries both. Rollback is an env var, not a reinstall. Phase 4 deletes the bash only
after a release cycle in which the fallback was never needed.

**Closed in 3.12.0** (#s121, #s125). The owner decided on 2026-11-30 to delete
the shell in the next minor release, and 3.12.0 did. `ROWT_IMPL` means nothing
now: whatever it says, the front door runs rowt-rs, which notes on a terminal
that a leftover `ROWT_IMPL=bash` can go. A watchdog plist that still names it
runs the front door too, and loses the key at its next refresh; the plist mark
stayed at v4, since a rewrite of every installed agent would remove only an
inert key. What follows is the hatch as it was.

**On by default since 3.9.0** (#s92). Through 3.8 it was built and off: the
door existed, and walking through it waited for §6.5's window, which closed on
2026-11-14 with the promotion rule met, and for the owner's decision the same
day. Now an unset `ROWT_IMPL` means rowt-rs and `ROWT_IMPL=bash` means the
shell. The details that are load-bearing:

* **It execs before the preamble.** rowt-rs migrates, rotates and audits for
  itself, and doing it on both sides doubles every audit line.
* **It reads `ROWT_DELEGATED` and deliberately does not set it.** That marker
  means "rowt-rs sent this here", and rowt-rs *refuses* to delegate when it is
  already set — so setting it here would close the escape hatch this section
  exists for: a command rowt-rs has no arm for would hard-error instead of
  falling back to the shell. Reading it and leaving it alone gives both
  properties: rust → bash runs natively, and there is no loop, because the
  second pass sees the marker and does not switch again.
* **Asked for by name, a missing binary is an error, not a fallback.**
  Silently handing bash to someone who asked for rust is how a fourteen-day
  window fills with evidence about the wrong implementation. `ROWT_IMPL=rust`
  takes rowt-rs from anywhere, PATH included.
* **The default takes only its own rowt-rs, and without one runs the shell.**
  Brew's `libexec/bin/rowt-rs`, install.sh's `$PREFIX/bin/rowt-rust`, a
  checkout's `target/` — never PATH, which from a checkout nobody built is
  whatever brew installed: another version, reading the same config. Nobody
  asked for rust, so the shell every rowt before 3.9.0 ran is the right
  answer there. Any `ROWT_IMPL` other than `bash` and `rust` is the default.
* **The watchdog's choice is remembered** (rowt #s65, #s92). launchd starts
  the tick with the plist's environment, never a shell's, so an `export` in
  `~/.zshrc` does not reach it. `watch install|refresh` remembers an explicit
  `ROWT_IMPL=bash` or `rust` in state as `watch_impl`, the way the shadow
  knobs are remembered (a post-upgrade refresh runs with an empty
  environment), and the plist names whichever state remembers; nothing
  remembered, nothing written, and the agent follows the default. Through
  3.8 only rust was written, because a missing key meant the shell; since the
  default moved, a watchdog put back on the shell needs its key as much as
  one switched to rowt-rs did. It comes from state rather than the
  environment so the tick's own self-heal writes the same file as the refresh
  that chose it. The plist's generation went to v4 with this, so each
  agent's first tick after the upgrade rewrites it, and one put back on the
  shell under 3.8, with no key, gets its `bash`. That rewrite was the
  shell tick's alone (`_watch_selfheal_plist`); rowt-rs's tick never had it,
  and with rowt-rs the default no plist change would have reached an agent
  again. It is ported word for word, reload script included, and unit-tested
  rather than run by cli-diff: its detached child outlives the case and,
  once a passing case's sandbox and shims are cleaned up, would reach the
  real launchctl and the real agent's label. Any other word is not
  recorded: the front door reads it as
  the default, and recording it as either would pin the agent to something
  nobody chose. A watchdog on rowt-rs ends §6.5's tick shadow on that
  machine, since the shadow compares the shell's tick and the shell's tick no
  longer runs; what is left there is behaviour (watch.log, the audit's
  restarts, captive episodes).
* **The gates hold their shell side on the shell.** cli-diff's shell side
  carries `ROWT_DELEGATED=1`, not `ROWT_IMPL=bash`: the latter would be
  recorded as `watch_impl` on that side of every watch case and never on
  rowt-rs's, and the case every upgraded Mac takes, nothing chosen, would go
  uncompared. `selftest` 54 mutates the shell and runs a case that asks for
  rust: a harness that let the front door hand its shell side to rowt-rs
  would compare rowt-rs with itself and miss the mutation. The front door
  itself is tested in `tests/test_front_door.py`.

`PARITY_BASH_IMPL=rust parity cli-diff` runs the whole matrix with the bash side
wrapped. Be blunt about what that proves: both sides are then the same binary,
so everything matches trivially and a wrong answer matches a wrong answer. Its
only claim is that the front door is transparent — that no argument is dropped,
no exit status mangled, no audit line doubled. `selftest` 26 makes the claim
falsifiable by removing the wrapper's `"$@"` and requiring the run to notice;
without that it would be a gate that cannot fail, which is the defect §6.5 took
two releases to remove from the shadow.

What is left before the switch becomes the DEFAULT is worth writing down as
three separate things, none of which is more porting:

1. **Data.** §6.5's promotion rule — 14 days of real use with zero unexplained
   divergences, including a corp-network day and a foreign-network day. The
   shadow window ships (3.2.6) but a window that was never started produces
   silence, and silence looks exactly like agreement. **Met on 2026-11-14**
   (#s59): fourteen days of everyday use, every audited command exiting 0,
   every shadow comparison identical on both machines since 2026-10-21, corp
   traffic every day and a day abroad in local mode. What the window found
   that no gate could were two install-layout bugs, both rowt-rs looking for a
   file where a brew keg does not keep it (#s76, #s89); the parity sandbox runs
   from a checkout, where every lookup agrees. An install layout the trial
   never ran, a pinned package or an Intel source build, is where the next one
   would hide.
2. ~~**Packaging.**~~ Done. `install.sh` excludes both `target/` trees and
   copies the five binaries into `$PREFIX/bin/`; the Formula installs `rowt-rs`
   into `libexec/bin` and symlinks it as `rowt-rust`. Both were one change, not
   two: `_render_bin` and `_collector_bin` used to FIND the sidecars in those
   build trees, so excluding them alone would have taken the sidecars with them.
   (Measured before the change: 406 MB of `target/` and 774 MB of
   `rowt-monitor/target/` copied into the prefix.) `_rust_cli` resolves
   `$HERE/bin/rowt-rs` first, which is what the brew layout produces, then the
   install.sh name, then a checkout's `target/`, then `PATH`.

3. ~~**The switch itself.**~~ Done in 3.9.0 (#s92), on the owner's word of
   2026-11-14 (#s91). Small, as expected: the door's condition turned round,
   the default stopped looking on PATH, and the plist learned to name the
   shell. The harness had to change more than the product (above).

### 6.7 Bash bugs are behavior until deliberately retired

If the Rust version "fixes" something the bash did wrong, that is still a
divergence. Parity lands first; the fix lands as a **separate** commit
afterward, with the golden update in that commit. Otherwise "it's a fix"
becomes the channel through which accidental regressions get laundered.

The running list — each is reproduced in Rust today, with a comment pointing
here, and each is a shell-side commit waiting to be written:

**Resolved 2026-08-13 — the dot-boundary row.** This table used to carry
"`domain_suffix` matching has no dot boundary, so `example.com` also captures
`xexample.com`", justified as "it matches what sing-box's `domain_suffix`
actually does". **It did not.** Measured with `sing-box rule-set match` on
1.13.14, the router matches on a label boundary in both forms:

```
entry     z.com  a.z.com  b.a.z.com  xz.com  com  xcom
z.com       Y       Y         Y        .      .     .
.z.com      .       Y         Y        .      .     .
com         Y       Y         Y        Y      Y     .
```

So the explainer was over-reporting — promising a lane the router would not
take — and the justification for keeping it was the thing that was wrong. Both
sides now use a boundary test (`suffix_matches` / the `"$e"|*".$e"` case in
`_longest_domain_hit`) and moved together. The corpus had it right the whole
time: its intent labels already read "no match: no dot boundary before the
suffix" for the seven cases whose golden verdicts this changed.

The lesson worth keeping: a characterization test pins behavior, not
correctness. This one's *name* asserted the false claim, so it read as
settled. When a comment says "this matches what X does", the cheap move is to
go ask X — here that was one command and a few seconds.

**Resolved 2026-09-26 — the wildcard spelling.** `rowt corp add
'*.corp.example.com'` was the example in `onboard` and the README, and both
implementations stored the `*` literally. sing-box's `domain_suffix` has no
wildcard, so the entry matched nothing, and `explain` agreed with the router
that it matched nothing. No differential gate could see this, because the two
sides were identically wrong. It surfaced while writing the Shadowrocket export
(Shadowrocket spells "the names under z.com" as `*.z.com`).

Both sides now read `*.z.com` as the dot-led `.z.com` in every list reader:
`list_json` and `parse_list`, `_longest_domain_hit` and `classify`, and the
hotspot bypass list, which now hands macOS `*.z.com` alone for either spelling.
So an entry already on disk works without an edit. `add`/`import` store the
dot. `rm` and the single-lane pull-out find either spelling (`_lane_has` /
`lanes::spells`). `add` declines any other `*` (`a*.z.com`, or one under
`--domain`), since it could only ever be dead.

| Behavior | Where | Why it is not "just fixed" |
|---|---|---|
| `resolve_ip` is defined **twice**; the second wins, so `explain` uses dig-then-dscacheutil and `probe` uses a different one | bin/rowt:1843 and :2853 | Two call sites currently depend on the two different behaviors. |
| A host render probes the interface **twice** — `build_escape_outbounds host` runs `detect_iface`, then `assemble_host` runs it again | bin/rowt:1203, :1304 | Six subprocess calls where three would do. Collapsing them changes the argv trace, which is a gate; it needs its own commit and a golden update. |
| A domain whose failures tie across two categories gets whichever `for (k in cc)` reaches first | `lane_errors`'s awk | Genuinely unspecified, so there is no behavior to copy. rowt-rs takes the lexicographically first to be repeatable. Do not build a fixture that hits this — it would compare two implementations against a coin flip. |
| `render` guards on `[ -s "$SERVERS" ]`, so a `servers.json` of `[]` — or of anything unparseable — renders happily, emitting an `auto` selector with no servers under it | `cmd_render`, mirrored in `lifecycle::cmd_render` | Whether `render` succeeds is what `up`, `reload` and `config import` branch on, so a stricter guard changes three other commands in a commit that is not about them. The scenario has existed as `render-empty-servers` all along; what was missing was a cli-diff case, since `render-diff` compares the two renders and not the two REFUSALS. |
| `up` never checks whether the router came up: it sets the system proxy and prints "done — mode=host. Listed domains now route through your escape VPN." over a router that is not there, and **exits 0** | `cmd_setup`, mirrored in `lifecycle::cmd_setup` | Its two siblings already do the right thing — `restart` and `reload` both require the clash API to answer before they touch the proxy, and say so when it does not. `up` is the one that forgot, and the fix is a two-line gate on the shell side. Nothing is stranded meanwhile (the router's own no-limbo step clears the proxy first); what lies is the exit status, which is exactly what a script or a `&&` chain reads. |
| A geosite download interrupted after the 200 leaves a truncated `geosite-<name>.srs` in the cache, and `cached()` globs `*.srs` — so the half-file is offered as already-downloaded from then on and that category's hint is dead until someone clears the cache by hand | `geosite-lookup.py`'s `urlretrieve`, mirrored in `pycli::geosite_lookup::fetch` | Three lines fix it (download to `.part`, rename on success) and the fix is strictly better, which is exactly why it is not in the port commit. Worth knowing before writing it: **no gate can see this one**. `curl -fsSL -o` and `urlretrieve` were measured against each other and agree on every failure that ENDS the request — refused, unresolvable, HTTP error, `file://` miss — leaving no destination file in any of them. Only an interruption mid-body separates them, and `geosite-diff` has no way to stage one. |
| `down` turns the system proxy off **three times** and says so each time — once itself, once inside `router down`'s no-limbo check, once more inside `vm down`'s | `cmd_revert`, mirrored in `lifecycle::cmd_revert` | Harmless and idempotent, and the repetition is the visible half of a real invariant: every teardown step independently refuses to leave a proxy pointing at a dead port. Collapsing it means deciding which step owns the guarantee, which is a design change, not a tidy-up. |
| A lane file holding a byte that is not UTF-8: the shell lists and edits it byte for byte (its readers run under the C locale, and `jq -R` renders the byte as U+FFFD); rowt-rs reads every file lossily, so it renders the same set (pinned by lane-bad-byte) but shows U+FFFD in `list`/`dump` and writes U+FFFD back on its next edit of that file | `list_json`, `_lane_has`, `edit_list`; `lifecycle::read`, `main::read`, `lanes::apply` | Until 3.8.20 rowt-rs read such a file as EMPTY (`read_to_string` → `unwrap_or_default`), which emptied the whole lane and, with the lane rules as live rule-sets, reached the running router on the next render — the dangerous half, fixed on #s60. A byte-preserving edit on the Rust side would mean editing lane files as bytes; left as is, since a lane file is text that `add` wrote. |

#### 6.7.1 Retired: `add` appended a lane entry into the region `corp sync` owns

The first bug found and retired in the same pass, rather than recorded and left
alone — because unlike every row above, reproducing it *lost user data*.

`edit_list`'s add did `printf '%s\n' "$e" >> "$file"`, and `append_line` in
`lanes.rs` did the same. The corp lane's last lines are two auto-managed blocks,
and `corp sync` — which the watchdog runs on **every tick** — rebuilds the file
as `head + domains + cidrs`, where `head` is everything above the first marker.
So an entry appended at EOF was reported `added:`, was rendered into the router,
and was deleted minutes later with nothing in any log to say why. Observed in
the wild: three hand-added corp entries lost across 21:05, 21:57 and 22:08 on
2026-08-10, each wiped by the next sync.

Nothing could see it. stdout is `added: x` either way; the exit status is 0; the
base fixture's corp lane has no markers at all, so even the fsstate diff had
nothing to compare. It took a new scenario (`corp-synced`) to make the file
shaped like a real one.

Both sides now insert at the end of the hand-kept region, keyed on the marker's
SIGNATURE — `auto-managed` **and** `do not edit below` on one comment line.
Requiring both halves is not fussiness: the first fixture's own header comment
said "auto-managed", became the boundary, and pushed the entry three lines up.
Prose that merely describes the blocks is not a marker, and escape's
`# --- imported ---` is deliberately excluded — nothing regenerates it.

Retired rather than recorded because §6.7's premise does not hold here. The rule
protects behavior something might *depend on*; nothing can depend on an entry
that disappears, and the shell was not "right" in a way the port had to match —
it was losing writes it had already acknowledged.

#### 6.7.2 Retired: `server import --from shadowrocket --path` could never work

`cmd_server_import` appended `--path <p>` to whichever dumper it picked, and
`sr-import.py` has no `--path` — it calls the override `--store`. So the
combination was an argparse error on every run, and `importer.rs` reproduced it
bug-for-bug, printing the argparse usage itself (a cli-diff case pinned it).
Both sides now pass the path as the Shadowrocket importer's `--store`
(`srio::resolve_store(path)` in Rust), so it reads the file it was given.

Retired on the same grounds as §6.7.1: nothing can depend on an option that
always fails. It surfaced while exercising the import flow for the agent skill,
through a user-level path (`--path` was undocumented until this change), not
through the gate, which had pinned the failure as behavior.

#### 6.7.3 Retired: a failed restart after `use`, `use best`, a lane edit or `corp sync` exited 0

`main` runs every mutating arm as `run_command … || _rc=$?`, which switches
`set -e` off inside it, so `cmd_use`, `_use_best`, `edit_list` and `corp_sync`
ran their restart as a bare statement and went on past one that did not come
back: the arm printed its own "escape -> …" or "added:" line and exited 0 over
a router that was down. Nothing was stranded — the no-limbo step had already
turned the proxy off — but the exit status lied, and a fleet play that read it
took a dead router for a switch that worked. rowt-rs reproduced it with
`lifecycle::stepped_over` once cli-diff's restart cases (use-auto-unchanged,
corp-vpn-running under `ROWT_LANES_HOT=0`, router-restart-ok) reached the path
on both sides.

Retired on Hong's word (2026-10-31, rowt #s55): the four arms now `|| return 1`
(rowt-rs: the `?` is back), the selection or edit lines after the restart are
not printed, and the same restart cases pin exit 1 on both sides. The audit END
line records rc=1 as for `reload`. `stepped_over` stays for the two arms whose
shell does step over a failed restart and were not part of the decision:
`server import --apply` (an explicit `return 0`) and the vm arm.

### 6.8 Coverage ledger

Every arm of `run_command`'s `case` plus every entry in `_is_readonly` becomes
a checklist row (command × representative args). A phase cannot be declared
complete while rows in its scope are unchecked — this is what stops "the
commands I remembered to test" from masquerading as the command surface.

The two ledgers this became, `LEDGER.md` (from the shell's `run_command`) and
`CLI-LEDGER.md` (how much of the shell rowt-rs answered), went with the shell
in 3.12.0. What is left of the question is `selftest` 27: every command the
registry documents must be an arm of rowt-rs's `run()`.

### 6.9 What parity deliberately does not cover

- **Help-text prose.** Command names, subcommands and flags are gated; the
  wording around them is free to change (the skill depends on the names).
- **Error-message wording**, except the specific strings quoted in the rowt
  skill's debugging section — those are gated, the rest may drift.
- **Timing and performance.** Rust will be faster; that is fine. But the
  watchdog's timeout constants must be carried over as *data*, not re-derived
  by judgement.
- **Interactive flows** (`onboard` prompts) — manual checklist, not automated.
- **Environments never visited during the shadow window.** Mitigated by
  fail-open design (§4.1.2) and the journal, not by tests.
- **A byte the log splitter cannot decode.** Python's decode happens in the
  `for` header, outside the per-line `try`, so one bad byte kills the splitter
  and sing-box's output stops being recorded at all; the Rust reads lossily and
  carries on. Staging that would be testing the harness — sing-box writes UTF-8
  — but "the port is more robust here" is still a difference, and an unrecorded
  one is how it later reads as a bug. Everything else about the splitter IS
  gated: `splitter-diff` feeds both halves the same stream and compares
  host.log and every lane log byte for byte, which is how the `.lines()` port
  was caught rewriting `\r\n` as `\n` and inventing a trailing newline on a
  final line that never had one.
- **The watchdog's EFFECTS.** `watch-diff` compares the pure tick — what the
  watchdog decides, given an observation — over the recorded episodes, and that
  is the half where the logic lives. What no gate reaches is `perform`: the
  reload it runs, the probe it re-runs afterwards, the lines it writes to
  watch.log. Two real divergences hid there and were found by reading, not by
  failing: `Action::Recover` inlined a partial reload that skipped the state
  stamps, and the liveness probe was an HTTP fetch through the mixed proxy —
  which the shell tried first and abandoned, because that target is routed by
  the normal rules and usually goes DIRECT, so a flaky CDN read as a wedged
  tunnel. Both are fixed; the gap that let them through is not.

#### 6.9.1 What the unit tests are for

Not coverage. `cli-diff` compares 253 whole commands against the shell — stdout,
exit status, the config tree with modes, the argv trace, the audit log — and no
`#[test]` competes with that. Unit tests earn their place only where a gate
**structurally cannot look**, and the three that paid for the whole exercise
were all of that kind:

| what | why no gate saw it |
|---|---|
| `vm.rs` rebuilt a YAML **list item** from its leading whitespace, dropping the `- ` and producing a Lima config that will not parse | every `limactl` is shimmed and the arm needs a real VM |
| the log splitter panicked on `[`/`]` out of order, and again on a byte offset inside a multibyte character (an IDN domain is enough) | the sandbox's sing-box is a fake that logs nothing, so the splitter never runs |
| `clash_secret` was read and never minted, rendering an unauthenticated clash API on a fresh config | the fixtures PIN the secret, precisely because minting is nondeterministic |

Both splitter bugs are silent in production: the splitter is a separate
long-lived process, so it dies while the router keeps running and the only
symptom is lane logs that stop.

So the rule for adding one: prefer an assertion about a DECISION or an
invariant over an assertion about a string. "The sudoers rule names seven verbs
and no bare `networksetup *`", "sing-box is only ever fetched from upstream or
an explicitly trusted URL", "a delay of 0 counts as an answer" — each of those
fails loudly under a plausible rewrite. A test that restates the implementation
line for line fails only when someone edits the line, which the diff already
told them.

Where a subprocess is in the way, split the decision out of the call — the shape
`first_digits`, `probe_verdict`, `bridged_ip` and `download_sources` all have.
The wrapper stays one line and the judgement becomes testable.

#### 6.9.2 When the gate could have looked and didn't, widen the gate

The rule above cuts both ways, and the more valuable half is the second: if a
gap is something a gate *could* see, the fix is the gate, not a `#[test]`.

`shell-init --install` shipped in 3.3.0 answering with a usage error and doing
nothing. bin/rowt appends an eval block to the user's rc; rowt-rs had no arm for
`--install` at all. Every gate stayed green, and each reason is worth naming:

* No case ran it. `cli-cases.txt` had `shell-init`, `help shell-init` and
  `shell-init nosucharm` — the text and the two error paths, never the one arm
  that writes.
* `snapshot_fs` walked `$XDG_CONFIG_HOME/rowt` only. The rc files live in `$HOME`
  *beside* that tree, so the one artifact the command produces was outside
  everything the harness compared.
* Nothing else could stand in. stdout is empty on both sides, `info` goes to
  stderr and cli-diff discards it, and the exit status is 0 whether or not the
  work happened.

So: `snapshot_fs` now also walks `$HOME` at depth 1 and reports the dotfiles as
`~/.zshrc`; scenarios grew a `home/` overlay so "the rc already has integration"
is reachable as a fixture; and selftest #24 mutates the shell's rc target to
prove the new coverage actually bites. Same principle as §6.4 — a side effect
that is not turned into diffable data is not gated, however many cases run.

Two other things fell out of writing the cases, both invisible for the same
structural reason rather than by anyone's oversight:

| what | why it was invisible |
|---|---|
| `sub import <file>` fetched schemeless subs.txt lines. urllib raises `unknown url type` without opening a socket; `curl -- example.com` assumes http and dials. rowt-rs made requests bin/rowt never made | `normalize.sed` drops the curl trace line for the fixture URL — deliberately, since the two use different HTTP clients — and every existing case used that URL. Fixed in `pool::has_scheme`, not recorded as a quirk: it is a defect |
| `server import <file>` and `sub import <file>` — the restore-a-dump half of a shared arm — had no case at all, valid or invalid | the arm's other half (`--from`, `--apply`, `--detect`) was well covered, which reads as coverage of the arm |

The `onboard` / `--install` / `uninstall` rc lists disagree — four files vs five
— in bin/rowt itself (`:2774` vs `:2502`, `:3553`). That one IS a quirk, kept,
and now pinned by test in both modules rather than silently re-typed in each.

## 7. Risks

- **sudoers coupling (macOS):** the watchdog's sudoers line whitelists exact
  commands. Cutover to a compiled binary must update it in lockstep — and a
  root-invoked compiled binary in the brew prefix is a *better* posture than
  a user-writable script (per the existing "root must not exec user-writable
  scripts" rule).
- **Render drift:** any silent divergence changes routing. Mitigated by
  canonical-JSON equality plus the throwaway-port outbound oracle (§6.3) —
  note that `explain` looks like a gate here and is not one.
- **Dual implementations mid-migration:** bounded by strangler order — each
  subsystem cuts over atomically behind a single call site; no dual-write.
- **Linux tun privileges:** cap-granting via systemd is standard but is a new
  operational surface; documented as part of Phase 5's install story.
- **VPN coexistence on Linux:** an aggressive VPN client can shadow rowt's
  capture rules. Mitigated by design (§4.1.2): capture exclusions + fail-open,
  never re-assertion. Residual risk is degraded coverage (un-laned traffic),
  which the journal records — not breakage of the VPN.

## 8. What this buys beyond Linux

- The render becomes typed serde builders — the quoting-trap class of bug
  (the `bash -n` apostrophe incident) is structurally gone.
- The captive/recovery machine gets a real unit-test suite instead of
  live-fire system-proxy toggles.
- State keys become an enum instead of stringly `sget`/`sset`.
- The monitor and collector read state through shared `rowt-core` types
  instead of re-parsing files.
- `cargo clippy` + tests replace `bash -n` as the strongest static gate.
