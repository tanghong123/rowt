# The parity harness

The differential harness for the port described in [PORTING.md](../../PORTING.md).
It characterized what the bash actually did, and holds rowt-rs to that
behavior rather than to anyone's reading of the shell.

The port finished, and 3.12.0 deleted the shell and its Python helpers (rowt
#s125). What they answered is kept under `recorded/`, and every gate compares
rowt-rs with it (see "The recordings" below). Where this file says what the
shell or the Pythons do, read it as what they did, and what the recordings
hold.

## Running it

```sh
tests/parity/bin/parity list            # the command matrix
tests/parity/bin/parity run status      # one command, in a sandbox
tests/parity/bin/parity run -- explain example.com
tests/parity/bin/parity mask            # every read-only command, twice, diffed
tests/parity/bin/parity golden          # classifier verdicts vs the committed golden

# rowt-rs vs what the shell and the Pythons answered, recorded
tests/parity/bin/parity render-matrix    # the rendered config, canonically
tests/parity/bin/parity classify-matrix  # lane AND matched reason
tests/parity/bin/parity lanes-diff       # lane-list edits: files + messages
tests/parity/bin/parity reconcile-diff   # corp reconcile, over generated cases
tests/parity/bin/parity netdetect-diff   # scutil --dns parser, over generated cases
tests/parity/bin/parity vless-diff       # share-link parser: stdout + stderr + status
tests/parity/bin/parity merge-diff       # import accumulation: the review file itself
tests/parity/bin/parity foreign-diff     # other clients' config trees, over generated cases
tests/parity/bin/parity sr-diff          # Shadowrocket's plist + rules, over generated cases
tests/parity/bin/parity watch-diff       # watchdog decisions
tests/parity/bin/parity watch-shadow     # the real tick, end to end: log, effects, config tree
tests/parity/bin/parity platform-diff    # the argv the platform layer produces
tests/parity/bin/parity cli-diff         # whole commands

tests/parity/bin/selftest                # break each gate; every one must fire
```

The gates run `target/release/rowt-rs` directly, never `bin/rowt`, the
front door (selftest R25 swaps it for a stub that must not run).
`tests/test_front_door.py` is what tests the front door.

**Do not run `cargo` while a gate is running.** Every cross-implementation gate
execs `target/release/rowt-rs`, and `cargo test` removes that binary while it
builds its own test harness — so a `cargo test` in another terminal turns the
whole run into `rc(0/127)` failures that look like a catastrophic regression and
are nothing of the sort. It cost one confusing 192-case "failure" on
2026-09-27. Build first, then run the gate, then touch the tree.
```sh
cargo build --release --workspace && tests/parity/bin/parity cli-diff
```

## The recordings: what the gates compare rowt-rs with

Every gate below was built to run the shell and the Python helpers live,
beside rowt-rs. Since rowt #s123 they compare rowt-rs with **recordings** of
what the shell and the Pythons answered, committed under
`tests/parity/recorded/`, and 3.12.0 deleted both (#s125). A gate's reference
side is chosen by `PARITY_REF`:

| `PARITY_REF` | the reference side | when |
|---|---|---|
| `recorded` (the default) | read from `recorded/` | every run |
| `record` | rowt-rs, run twice, compared, and written to `recorded/` | `parity record <gate> [args]` |

`PARITY_REF=shell`, the live comparison with the shell, went with it.

```sh
tests/parity/bin/parity cli-diff                 # rowt-rs vs the recordings
tests/parity/bin/parity record cli-diff          # re-record every case from rowt-rs
PARITY_CASES=one.txt tests/parity/bin/parity record cli-diff   # …or only some
```

**What a recording holds.** cli-diff keeps one file per case,
`recorded/cli/<slug>-<cksum>.rec` (`parity rec-key '<case line>'` names it):
the exit status, the normalized stdout, argv trace and audit lines, the
checksum listing of the config tree, and the normalized content of every file
the command changed. Every other gate keeps one file, `recorded/<gate>.rec`,
with a section per case and artifact. watch-shadow's holds three per tick:
the log, the tick's effects (the commands in its argv trace that change the
machine, in order; the reads are left out, because the two implementations
make them at different moments by design), and the checksum listing of the
config tree it left. Both kinds are text: a `#### <name>` header, then each
line of content behind `| `, so a diff of a recording reads like the output it
records. A line that is neither fails the read, by line number.

**What is masked before it is written.** A recording is compared on another
day, from another directory and on another Mac, so nothing in it may depend on
any of them:

- the version is spelled `<VER>` wherever it stands as a version (not inside
  `13.12.0` or an address), so a version bump changes no recording
  (selftest R24);
- epochs the sandbox seeds relative to its own clock are `<NOW-n>`, and the
  ones the run writes `<EPOCH>`: the sandbox's build time tells them apart;
- a Python gate's work directory is `<WORK>`, in each spelling a program
  prints it (`/private/var/…`, the `…/T//parity-x` mktemp gives, and the same
  with the `//` squeezed);
- in a tick's log (watch-shadow), the spin evidence file's wall-clock name,
  the size of an age taken from a stamp seeded in the future, and the spin's
  span to the ten minutes (it counts from a sample seeded ten minutes back,
  plus however long a loaded box took to reach the tick);
- what is the Mac's own: the uid in a launchd domain (`gui/<UID>`), the
  macOS version, architecture and login shell that `report` and `doctor`
  print, and the length of `host.json` that `host.running` records (it names
  the sandbox, whose path is as long as that Mac's TMPDIR);
- a Python gate's raw stderr is not kept, only its squashed form, because a
  traceback carries the path of the checkout it ran in.

**Who runs on the sandbox's Mac.** `doctor` asks `lsof`, `nc` and `ps` who
holds rowt's ports and which proxy and VPN apps are running, and `port add`
asks `lsof`. They once read the real Mac on both sides, which was harmless
while both sides ran seconds apart; but a recording kept the recording Mac's
router pid, whether a router was up there at all (doctor then probes through
it), and the names of the apps it ran. So the sandbox puts `shims/_standin`
under those three names. It traces nothing, and it answers from the
scenario's `env/` under the recorder's whole-argv key. With no answer nothing
listens and nothing runs: an empty `lsof`, a refused `nc`, an empty whole-Mac
`ps` listing. A `ps -p <pid>` with no answer reaches the real `ps`, because
those pids are the sandbox's own (the caller's parent, a stand-in router). The
doctor scenarios put on the Mac what their cases need: rowt holding both ports
(firewalled), another app on one port and an owner `lsof` cannot see on the
other, with Clash Verge running (clash-verge), and Tailscale (vpn-default).

A fixture never holds a literal time that a command prints an age from. That
age grows by a day each day, so the recording would stop matching tomorrow.
Seed the time as `@NOW-<n>@` instead, and choose `n` away from a unit's
edge: a stale corp verdict is `@NOW-885600@`, so it is ten and a quarter days
old and prints "10 d" (#s123, found by replaying a day later on another Mac).

**What a run puts in place.** rowt finds the metrics collector beside itself,
in `bin/` or in a rowt-monitor build in the checkout, and a reload stops it by
that path. So that no recording depends on whether a checkout has built
rowt-monitor, a gate puts a do-nothing stand-in at `bin/rowt-collector`, which
both implementations look at first, and removes it when the run ends: every
checkout answers as a brew install does. A real collector there, or a link, is
left alone. Runs at once in one checkout share the stand-in: each is listed in
`bin/.parity-collector.users` while it runs, and the last one out removes it.
Both are in `.gitignore`. `list` and `rec-key` put nothing in place.

**The Python gates' corpora.** These gates generate seeded cases. A recording
keeps the answers, how many cases there were, and a fingerprint of their
inputs: every file the generator wrote, by name and content, with the work
directory masked, since a case may name its own files. A generator that
drifts fails as one sentence, "not the one recorded" (selftest R23), rather
than as hundreds of differences. vless-diff also keeps its inputs, a `--sub`
case's body included, because its generator imported `config/vless-parse.py`
as an oracle; it went with the script. foreign-diff notes the `yq` version it
was recorded with, since its `yq=real` cases run the Mac's own. A record with
no count keeps the count already recorded, and a smaller one is refused: with
the Pythons gone, nothing can grow a corpus back. To shrink one on purpose,
delete its recording first.

**When a recording may change.** Only when the behaviour it pins changes on
purpose:

- **rowt-rs is the specification** (rowt #s125). `record` writes what rowt-rs
  answers: where a gate ran the shell, it runs rowt-rs, and where it ran a
  `config/*.py`, the gate's own Rust side. So a change rowt-rs makes to
  recorded output on purpose is re-recorded in the same commit, and the commit
  says which behaviour changed and why. Read the recording's diff as part of
  the change: nothing else checks that what rowt-rs answers is right. A
  recording is never refreshed to make a gate pass.
- **vless-diff** has no generator (it needed `config/vless-parse.py`), so a
  record takes its inputs from the recording it replaces and rewrites only the
  answers; its corpus can no longer grow.
- **A new case** is recorded with its first run: `PARITY_CASES` with the new
  line, `parity record cli-diff`. A case with no recording fails, and so does a
  recording no case reads, after a whole run: a cli-diff file (selftest R7,
  R8) or a case in a gate's `.rec` (R30). `record` removes both kinds.

A `record` run compares as it records, and writes only what passed: it runs
rowt-rs on both sides, so two runs that disagree (a clock, a path, an
ordering left unmasked) refuse to be recorded. cli-diff writes a case only
when its two sides agree; every other gate writes its recording only when the
whole run passed (selftest R26), and otherwise keeps the one it had. A case where the alarm cut both sides short is not agreement:
it fails, and is not recorded, unless its line asks for the alarm with
`PARITY_TIMEOUT` (the streaming commands; R28). On a busy Mac, record with a
longer alarm (`PARITY_TIMEOUT=60`). The harness sorts as bytes (`LC_ALL=C`)
everywhere, so a recording does not depend on the recorder's locale (R31).

**Checking a recording.** A recording replayed on a second Mac must pass
there, and a record run repeated must write the same bytes (R27 does this for
reconcile-diff). A difference is a nondeterminism in the gate (a clock, an
ordering, a path, something the Mac has of its own), not a property of either
Mac, and is fixed in the harness. Recordings are public: before committing
one, sweep it for this Mac's host and user names and for addresses, as for any
fixture (see the end of this file).

`selftest`'s R steps break the recordings one compared artifact at a time,
and each must fail on the comparison itself. R25 runs every recorded gate
with `bin/rowt` cut down to its version line, cli-diff over the first case of
every command, and requires that nothing ran it.

## Proving the gates can fail

Everything above is pass-side evidence, and a suite that has only ever agreed
with itself has not been shown to detect anything. `bin/selftest` breaks a
throwaway copy of the repo once per gate and fails if any of them stays quiet —
a domain moved between lanes, normalization neutered, a live-path fixture gone
stale, and each compared artifact of a recording changed (the R steps). It
asserts each mutation actually landed first: a pattern that matched nothing
looks exactly like a gate that failed to fire. It runs in two halves, each
green on its own: `PARITY_SELFTEST_PART=numbered` and
`PARITY_SELFTEST_PART=recorded` (the R steps).

Until 3.12.0 most numbered steps (4 to 57) broke the shell or a Python
helper — a captive-probe host changed, the corp `domain_resolver` dropped, a
classifier reason reworded, the single-lane invariant disabled — and required
the live comparison to fire. They went with the shell, and the owner chose
not to rebuild them (#s129): a later change that needs proof that a gate
reaches some behaviour adds a step that breaks rowt-rs there. The steps
named below by number are among those retired.

Two case markers change what is compared, and both are narrow on purpose.
`PARITY_UNORDERED=1` compares the trace as a SET, for the commands that fan out
(`ping`, `probe`, `up`) and whose write order is the scheduler's. `PARITY_NOTRACE=1`
skips the trace entirely, and the harness **refuses it for anything but
`watch tick`** — whose argv divergence is a design decision recorded in
PORTING.md, not a gap. Both markers had a parsing bug until 2026-09-12: the case
pattern carried no wildcard, so the marker was never stripped and six cases ran
`rowt PARITY_UNORDERED=1 ping`, comparing two identical usage errors and
reporting them identical. Three commands were credited to cli-diff on that
basis; fixing the parse turned four of the six red — on a real stdout divergence
(`ping` let the router it starts for the test print onto stdout, where the shell
sends the whole start to /dev/null) and on a fidelity bug in the recorder itself.
`shims/_recorder` built each trace line with one `printf` per argument inside a
group redirection, i.e. one `write(2)` per argument, so the very commands
`PARITY_UNORDERED` exists for — the ones that fan out — interleaved INSIDE a
line: `digdig +short +time=2 +short …`. Sorting cannot repair a corrupted line.
The shim now formats the line into one string and writes it once, which
`O_APPEND` makes atomic at this size.

`watch-shadow` is the gate that most depends on this. It asserts the production
shadow's own verdict, and the thing it exists to catch — an observation captured
at the wrong instant — is invisible unless the sandbox changes underneath the
tick the way a real machine does. That is why `shims/_recorder` models the system
proxy causally (a `-set…` rewrites the matching `-get…` response) instead of
answering from a frozen fixture: without it, a tick that turns the proxy off and
then re-reads it still sees it on, both sides agree, and the gate passes on a
broken observation. Steps 10b and 10c of `selftest` are the proof it can fail.

This has repeatedly earned its keep. It caught `normalize.sed`'s temp-path rule
running greedy to end-of-token, so it swallowed whole paths and would have
hidden a file written to the wrong place. It caught `cmd | grep -q` under
`set -o pipefail` inverting its own result — grep exits on the first match, the
producer dies of SIGPIPE, and a detected difference reads as no difference. And
the lane gate once reported 12/12 identical purely because both sides were being
handed a malformed command and rejecting it in the same way.

## The sandbox

Every run gets a scratch tree with `HOME` and `XDG_CONFIG_HOME` pointed into
it, seeded from `fixtures/config`, and a shim directory first on `PATH`. The
shims (`shims/_recorder`, symlinked under each name) record their argv and
return canned responses from `fixtures/env`. `openssl` is among them for the
one call that leaves the machine — the QUIC handshake a certificate pin needs
(`s_client … -connect host:port`, answered per host by the pinned-hy2
scenario) — while the hashes run through `/usr/bin/openssl` by absolute path
on both sides, which no shim touches. The sing-box both sides run is
`fixtures/bin/sing-box`, a stub: it answers `version`, accepts `check`, exits
at once on `run` unless the scenario says otherwise, and decompiles a rule-set
only from a canned `env/decompile-<set>.json` — exit 1 without one, as the
real tool fails on a file it cannot read — which is what a `geosite:` lane
entry becomes in `config export --to shadowrocket`. Its `rule-set match`, which
explain and speed ask each cached set (#s96), answers from `env/match-<set>`,
the names that set lists, one per line; without one it fails the same way, so
a cached set with no answer takes the "sing-box could not read it" path.

A response is normally static: the same call always gets the same answer. A
`<key>.seq` file is a sequence instead — each call gets its next line, and an
empty line or a call past the end is an empty answer — for a call whose answer
legitimately varies. `rowt ping` samples each server three times and prints the
median, and with static answers all three samples agree, so both
implementations would match however they combined them; the `ping-samples`
scenario feeds each server a different sequence (see its README), and selftest
step 41 proves the comparison catches a different rule.

`best` (rowt's own auto mode) is gated the same way. latency.tsv lives in the
config tree, not cache/, so the format every writer produces is compared; its
UTC stamps are the masked `YYYY-MM-DD HH:MM:SS` shape. A fixture table that must
stay FRESH is dated 2999 and one that must be STALE is dated 2000, so neither
depends on the day the gate runs. Ticks skip the trace, so a switch shows as the
audit line with both medians and `best_pick` in state: best-tick-fresh (switch),
best-tick-keep (inside the 50 ms tolerance, no switch — selftest 42 sets the
tolerance to 0 on one side and requires cli-diff to fail), best-tick-stale
(measured through .seq first), best-use (`use best`, live switch), and
render-best / render-best-nopick in the render matrix.

That containment is not a nicety — rowt is a daily driver, and the matrix
includes `up`, `down`, `proxy on` and `restart`. Verified: a sandboxed
`proxy on --force` produces the full `networksetup` argv sequence in the trace
while the real system proxy is untouched, and sandboxed `up`/`down` leave the
running router alone. `sudo` is recorded and then delegates to the shim for the
command it wraps, so an unshimmed effectful command fails loudly instead of
running for real.

A case may also set `HTTPS_PROXY`, `HTTP_PROXY` or `ALL_PROXY` for both sides:
`doctor` reports where this shell's own API calls go (AGENT_VIA_PROXY_ENV),
and nothing but the environment can say so. Every other `[A-Z_]+=` token is
`PARITY_*` or `ROWT_*`.

A case token `ROWT_PARITY_SUDO=no-tty` makes that `sudo` refuse instead, in
sudo's own words — "a terminal is required to read the password", or "a
password is required" under `-n` — which is what a shell with no terminal and no
cached credential gets (an agent's). Both implementations key an explanation on
those words (`watch install` stops before writing anything, `proxy on` says to run
it in a terminal), so without the token the sandbox could only ever reach a
missing shim. It found a real divergence the day it was added: `rowt-rs` ignored
a failed proxy write and carried on, where the shell dies.

Four artifacts come out of each run: `stdout`, `stderr`, `rc`, `trace` (every
shimmed call with its argv) and `fsstate` (the config tree afterwards, plus the
two things that live BESIDE it — the shell rc files and the LaunchAgent plist —
checksummed over *normalized* content).

Each case also runs in its own **session**, with no controlling terminal. That
is what makes `config import` comparable: it asks for confirmation on
`/dev/tty` rather than stdin, and a process that cannot open one treats the
failure as "no". The gate is therefore comparing the same thing a pipe or a
cron job would get, not a test-only path. The wrapper that arranges this also
signals the whole process group on timeout, so a `<lane> log` case's `tail -f`
dies with the case instead of outliving the run.

That timeout is a total, `PARITY_TIMEOUT` seconds (25), except in `watch-diff`
and `watch-shadow`. There a tick is killed only when the trace, which every
shimmed call appends to, has not grown for `PARITY_TIMEOUT` seconds, or after
`PARITY_STALL_CAP` seconds in all (600), the backstop for a loop. A total
measured the box as much as the tick: on a loaded box each shimmed call is a
slow child, and a tick that was only slow was killed half-way with nothing
logged, which `watch-diff` reported as a behaviour change (rowt #s112). Both
gates now report a killed tick as `DID NOT FINISH`, never as a difference, and
`selftest` keeps the report of a pre-mutation run that fails, printing its
path. The shell side of `golden`, `classify-matrix`, `lanes-diff`,
`render-matrix` and `live-fixtures` (and `replay-bundle`, until 3.12.0) has
no short timeout at all, only the `PARITY_STALL_CAP` backstop: a render, an explain or a lane edit
waits on nothing, so 25 s only measured the box, and on a busy one it cut a
render off half-written (rowt #s116). `cli-diff` keeps `PARITY_TIMEOUT`,
because its cases that wait on a router rely on it.

### The bundle fixtures

Five `.tgz` files under `fixtures/` are what `config import` is pointed at:
`config-bundle.tgz` (a well-formed bundle, every file stored 0644 so the 0600
the import applies to the four secret-bearing ones — and to manual-sources.tsv —
is visible in `fsstate`; it also carries an `escape-dns.txt`, in documentation
ranges),
`not-a-bundle.tgz` (a readable archive carrying neither `servers.json` nor
`escape-domains.txt`), `bundle-no-servers.tgz` (`servers.json` is `[]`,
which still renders — see PORTING.md §6.7), `conflict-bundle.tgz` (lanes that
cross the base seed, for the merge's conflict prompt) and `hotspot-bundle.tgz`
(a hotspot lane beside an escape one, for the fold that must leave the system
proxy alone). They are binary and committed, so
the regeneration is written down: stage the files, `chmod 644`, `touch -t
202608100000`, then

```
COPYFILE_DISABLE=1 tar cf - --uid 0 --gid 0 <files> | gzip -n > <name>.tgz
```

— `-n` and the fixed mtime keep the archive byte-stable, and
`COPYFILE_DISABLE` keeps macOS from adding `._` entries.

## What Phase 0 established

**The nondeterministic-field mask** — `normalize.sed`. With it, all 49
terminating read-only commands are byte-identical across two runs. Each rule
was earned by a `parity mask` failure, never added speculatively:

- wall-clock stamps and the audit log's `+0800` variant
- pids, in output and in the audit context
- operation durations (`rc=0 (3s)`)
- `rowt report`'s saved filename, which embeds the wall clock — the *name*
  varies, not only the contents, so it has to be masked in `fsstate` too

One nondeterminism was fixed at the fixture instead: `clash_secret` generates
itself randomly on first use, so the fixture pre-seeds it.

**The classifier golden** — `golden/classify.tsv`, 92 verdicts generated from
the lane lists by `bin/gen-corpus.py`: every suffix with its near-misses, every
CIDR at its boundaries, the RFC1918 fall-through edges, and controls. This is
the corpus the design calls for, and it is deliberately *not* the lane logs —
those are error logs, so their domains are whatever happened to fail.

It records rowt's own `matched:` reason next to the lane. The lane alone is a
weak gate: with four lanes over 92 cases, a classifier that matched the wrong
suffix — or matched by resolved IP instead of by suffix — still lands on the
right lane and passes.

**The coverage ledger** — `LEDGER.md`, generated from `run_command()` and
expanded by each `cmd_*` function's first-argument `case`, so subcommands are
measured too. Counting only first-level commands would let `watch install` hide
behind `watch status`. 63 rows, all covered; entries that cannot run
unattended (`tail -f` and the TUI) or that MUTATE the machine are skipped with a
stated cause — `mask` asks whether a read-only command is byte-stable across two
runs, which is not a question a writer has. Those are `cli-diff`'s, and the
skip reasons now say which scenario compares each one. Subcommands reachable only
through a `*` catch-all cannot be enumerated from the source and are not
listed.

Both ledgers are **generated, and nothing used to regenerate them**. `speed`
landed as a command arm in 3.4.11 and neither table noticed for two releases:
`CLI-LEDGER.md` went on reading "37 of 37 command arms answered natively" and
`LEDGER.md` did not list the arm at all. Both aged in the direction that
*over*-reports, which is the unsafe one — a reader asking whether the port was
done got yes.

*Both ledgers, and the hook below, went with the shell in 3.12.0: they
measured how much of it rowt-rs stood in for. What follows is how they
worked.*

So `ledger` and `cli-ledger` took `--check`: regenerate into a temp file, print
the diff, exit non-zero, and leave the committed file alone. A `--check` that
rewrote the file would pass by fixing what it was asked to detect. The
`.githooks/pre-commit` hook runs both when a commit stages one of the three
inputs they are derived from — `bin/rowt`, `crates/rowt-cli/src/main.rs`,
`cli-cases.txt`/`commands.txt` — and refuses rather than regenerating: a hook
that rewrote `tests/parity/*.md` during a commit touching only `bin/rowt` would
surprise more than it helps, and the message names the one command that fixes
it. Not CI, for the same reason the rest of this directory is not there.

**Overlay DNS coverage** — `corp sync` writes a third auto-managed block, and the
only one outside `corp-domains.txt`: the zones that only an overlay resolver
answers go on the OS proxy bypass list, in `hotspot-domains.txt`.
`PARITY_SCENARIO=overlay-dns` supplies a Tailscale-shaped scoped resolver (see
its README) with four shapes on purpose — two nested overlay zones, one the user
has claimed in the corp lane, one with a public nameserver alongside the CGNAT
one, and a reverse zone. `selftest` step 38 renames the marker on one side to
prove the file is inside what `cli-diff` compares; without that, the two
implementations could write different bypass lists in silence (the same blind
spot #51 found for the LaunchAgent plist). `overlay-dhcp-clash` and
`overlay-dhcp-settled` cover rowt's two auto-mirrors claiming the same zone: the
settled scenario's config files are the clash run's output byte for byte, so its
no-op case is the "second watchdog tick changes nothing" proof — without it, a
zone could ping-pong between the corp lane and the bypass on every tick.

**Watchdog coverage** — the captive decision table of DESIGN.md §11 runs from
the matrix: clear, captive-by-body, captive-by-redirect, unknown-on-failure,
plus the drop and restore branches. A scenario overlay
(`PARITY_SCENARIO=proxy-on`) supplies machine states the base fixtures don't
describe, since the drop only fires when the proxy is actually on. Verified: the
drop emits the full `sudo networksetup …` sequence and logs the §11 line.

## The cross-implementation gates

`crates/rowt-core` holds the render, the classifier, lane edits, the corp
reconcile and the watchdog's decision table. Each has a gate:

| gate | compares | scale |
|---|---|---|
| `render-matrix` | rendered config, canonical JSON | 36 shapes × host + vm |
| `classify-matrix` | `(lane, reason)` per destination | 11 shapes × 92 destinations |
| `lanes-diff` | all three lane files + messages | 37 edits |
| `reconcile-diff` | stdout contract vs the Python | 210 cases, 200 randomized |
| `netdetect-diff` | stdout BYTES vs the Python (key order is contract) | 800 generated cases |
<!-- `overlay_domains` rides along here: the generator emits CGNAT nameservers
     and `ts.example`-shaped zones, so the suffix collapse and the
     "one overlay address is not enough" rule are both differentially covered. -->
| `vless-diff` | stdout + stderr + exit status vs the Python | 2,000 generated cases |
| `merge-diff` | the review FILE, plus the streams, vs the Python | 1,500 generated cases |
| `foreign-diff` | stdout + stderr + exit status, over client config TREES | 1,200 generated cases |
| `sr-diff` | stdout + stderr + exit status, over Shadowrocket installs | 1,200 generated cases |
| `watch-diff` | decisions, read back from watch.log + trace; a case file names its phase with `_phase` (`guard` unless it says `netcheck`) | 8 cases |
| `platform-diff` | the argv the platform layer produces | 12 cases |
| `cli-diff` | stdout, status, the config tree + rc files + LaunchAgent plist (content + mode), argv trace, audit log | 561 cases |
| `live-fixtures` | each scenario whose committed host.json spells `@CFG@` is still a render of that scenario, byte for byte (vm.json too) | 16 scenarios |

`merge-diff` is the only gate whose primary artifact is a file written in
place: `cmd_import` reads the accumulation straight back with jq, and a human
edits it between the extract and the apply, so `_source`'s position inside an
entry and the top-level key order are compared as bytes. It also runs each case
twice in two copies of its own directory, since the run mutates its inputs.

`foreign-diff` and `sr-diff` are the two whose input is a DIRECTORY rather than
a string, because the programs they gate read another application's install.
Each case is a whole fake `$HOME`. For `foreign-diff` that holds a Clash
profile tree or a V2Box SQLite store, plus the PATH the run should see — so the
same corpus drives `yq` present, missing, failing, and answering with something
that is not JSON. That last axis is not
decoration: with a `profiles.yaml` index a `yq` problem is fatal and without
one it is `except Exception: continue`, so the same broken `yq` either stops
the import or silently yields nothing depending on which client wrote the
directory.

`sr-diff` is the one that reads a binary format. Its corpus writes real
NSKeyedArchiver plists with `plistlib`, then truncates and byte-flips a fifth
of them — so the gate is as much about agreeing on which damaged stores are
still READABLE as about what a readable one yields. Its server entries come in
both shapes real stores write, flat dicts and archived `NS.keys`/`NS.objects`
dictionaries, mixed within one store. It also carries the two
places the Rust is deliberately narrower than the Python, both named in
`rowt-core::bplist`: XML plists are not read, only `bplist00`, which is what
Shadowrocket writes and all `bin/rowt` can produce; and an integer wider than
16 bytes, which Apple's writer never emits, is refused where `plistlib` hands
back a bignum. The corpus contains no XML plist, and no store in it has
`plistlib` read a `0x15`–`0x1f` marker: its byte flips never write one, and
damage that would still send the reader to one already in the file (a flipped
offset or ref, or a truncation that makes the trailer out of other bytes; a ref
to objects 21–31 is such a byte) is drawn again. A corpus that avoids a gap is
not evidence the gap is closed — the module doc is.

`vless-diff`, `merge-diff`, `foreign-diff` and `sr-diff` are the gates that
compare stderr, because it is where stderr is a result: `server add` and the
subscription rebuild run the parser with stderr on the user's terminal, so
"skipping a link (…)" and "not importing 'X' — same server as 'Y'" are what the
user learns about their own servers.

They are also the only gates that normalize anything, and they report how many
cases it touched so a growing number is visible. `vless-diff` squashes the
parenthetical of a `JSONDecodeError`, whose wording is interpreter-version
specific. `foreign-diff` and `sr-diff` squash tracebacks to `<EXC:TypeName>` on
both sides:
several inputs really do die rather than fail cleanly — a `reality-opts:` that
is a string, a BLOB in the `ZURL` column — and the invariant worth holding is
that the SAME inputs crash with the same kind of error and the same inputs
succeed byte for byte. Matching frame lines would pin the interpreter, not the
behaviour. Everything printed before the traceback still compares exactly.

One interpreter difference is pinned rather than normalized, because it changes
WHAT decodes, not how an error is worded. CPython 3.13 made `base64.b64decode`
read on past a complete pad sequence, where 3.12 and earlier stop: `YQ==Yg==`
is `a` on one and `a\x06 ` on the other. `vless-parse.py`'s `_b64decode`
applies the old rule on every Python, which is also rowt-rs's (see
`rowt-core::sharelink`). `gen-link-cases` puts data after a pad into vmess
payloads, ss userinfo and subscription bodies so the gate holds the rule, and
`selftest` step 34 drops the pin to prove the gate would notice.

### The CLI gate, and why it reads the disk

`cli-diff` compares five things, and the biggest of them is not a stream: after
both sides run, it snapshots the whole config tree — every file except logs,
pidfiles, caches and the sing-box binary — as a normalized checksum plus the
file MODE, and requires the two to match.

Two things rowt writes are NOT in that tree and are walked separately: the
shell rc files in `$HOME`, and `~/Library/LaunchAgents/*.plist`. Both were
blind spots that let a real divergence reach a release — `shell-init --install`
did nothing on the Rust side while every gate stayed green, and `watch install`
wrote a different `Program` and a different agent environment on each side
(#51). If rowt writes it outside `~/.config/rowt`, it needs a line here.

That was added for the pool arms (`server add|rm|clear`, `sub add|rm|update|clear`),
and it is what makes them gateable at all: what those commands DO is write
`manual.json`, `subs.txt`, the rebuilt `servers.json` and the `selected` line of
`state`. Their stdout is a summary of the result, so an implementation that
printed the summary and wrote nothing would have passed. The mode travels with
the checksum because those files hold credentials and subscription tokens and
are 0600 on purpose — a checksum cannot see a dropped `chmod`, and getting one
wrong is a security regression rather than a near-miss.

It found three real divergences the day it was added: `rowt-rs` was writing
`host.json`, `vm.json` and `state` world-readable where the shell's
`mktemp`-then-`mv` idiom left them owner-only. `host.json` carries the escape
server's uuid.

Three limits, stated rather than implied:

* **A successful subscription fetch is not compared.** `bin/rowt` fetches with
  `urllib` inside `vless-parse.py`, which no PATH shim can reach; `rowt-rs`
  runs `curl`, which the recorder shim answers. The fixture subscriptions point
  at a closed local port so both sides take the fetch-FAILED path, and
  `normalize.sed` drops the one `curl` line only one of them can produce. What
  a real subscription body parses into is `vless-diff`'s job.
* **`server import --from <client>` is compared on an EMPTY machine.** The
  sandbox `HOME` contains no VPN client, so what those cases prove is that both
  sides find nothing and fail identically. What a client tree full of data
  yields is `foreign-diff`'s and `sr-diff`'s question, over 1,200 synthetic
  installs each — and `yq` is not on the sandbox PATH, so the Clash YAML path
  could not be compared here even with a fixture. The half that writes,
  `--apply`, IS fully compared, from a seeded `import-review.json`.
* **A lifecycle arm under a running router runs against a stand-in.** A
  scenario's `host.pid.self` makes `make_sandbox` start a throwaway `sleep` as
  the router (it once wrote the harness's own pid, and the first case to reach
  `reload` shot the gate), so a case may stop or restart it. What such a case
  reaches is the restart's FAILURE path: the sandbox's sing-box exits at once,
  readiness never sees it, and both sides run the no-limbo step — which is the
  path on which the two implementations had quietly disagreed (exit status,
  a stray proxy line on stdout, a missing reload) until the restart cases in
  `cli-cases.txt`. A scenario that ships `env/sing-box-run-stays` and a canned
  `/version` answer gets the restart that comes back instead
  (`router-restart-ok`), with the sidecars kept off by the case's own
  `ROWT_METRICS=off ROWT_AUTO_FOLLOW=0`. The arms are still gated from a
  router-down start too, the state whose failure path clears the proxy. A
  scenario that also ships `host.running.self` gets `host.running`, the cksum of
  its filled-in host.json, so a lane edit or corp sync there takes the LIVE
  path — the rule-set files under `rule-sets/` change and the router is left
  alone (`lanes-live`, `corp-vpn-running`). That holds only while the committed
  host.json IS what the scenario renders; `parity live-fixtures` checks it, and
  `--update` regenerates it after a deliberate render change.
* **"Now" and "this rowt" are filled in.** The watchdog's upgrade reload
  (#s104) reads when the Mac woke (a canned `sysctl`) and its own traffic
  sample (`cache/upgrade-pending`) against the clock, and the sample names the
  installed version. A scenario writes `@NOW-<seconds>@` and `@ROWT_VERSION@`
  in its `config/` or `env/` files, and `make_sandbox` fills in each sandbox's
  own when it builds it (`watch-upgrade-woke`, `watch-upgrade-idle`,
  `upgrade-pending-status`, `upgrade-failed-status`).
* **The spin heal's records name the stand-in.** `watch.cpu` holds the
  router's last CPU and traffic sample, `epoch cpusecs pid bytes`, and a
  scenario that seeds one names the stand-in as `@ROUTER_PID@`, which
  `make_sandbox` fills once the `sleep` runs (#s105). The two runs of a case
  are seconds apart with two different stand-ins, so the tree compare
  (`snap_norm`) masks `watch.cpu`'s pid, and an epoch in `watch.cpu`,
  `watch.cpuheal` or `watch.restart` only when it is the run's own stamp
  (within five minutes of now). The seeds carry nonzero CPU seconds and
  bytes, which a fresh sample of the stand-in never has, and a heal or a
  recovery already done is stamped in 2100, the same in both runs: so a
  sample left unwritten, or a latch rewritten, still shows, and a heal that
  really recovers compares in cli-diff too (`watch-spin-heal`). So a case
  that seeds one of these stamps seeds it outside that window (2100, or
  `@NOW-600@` and older): a seed inside it would be masked, and a side that
  wrongly re-stamped it would compare equal.
* **A scenario can take a base file away.** Its overlay can only add files, so
  a scenario's `absent` lists, one per line, the base fixture's config files
  `make_sandbox` removes after the overlay (`direct-seed`: no
  `direct-domains.txt`, so the first command seeds it from the template, as on
  a box last run by a rowt from before the direct lane).
* **Links are part of the tree.** The snapshot records each symlink in the
  config tree with its target, outside `log/`, `cache/` and `bin/` as for
  files. A link is not a file to `find -type f`, so before this one side
  removing a lane's dangling link and the other keeping it read as agreement
  (`direct-dangling`, selftest 55).
* **A purge leaves nothing to compare, and that is agreement.** `diff -q` on
  two files that are both absent exits 2, which reads like "differs" — so the
  lane-file check asks whether either side still has the file before it
  compares. `uninstall --purge` removes the config directory on both sides,
  and for a while that looked like three diverging lane files.

### The render gate

`parity render-matrix` runs every case in `render-cases.txt`, covering the selector branches
(auto / pinned / unknown / no servers), cached and uncached `geosite:`
categories, the ad set, an empty corp lane, vm mode, unicode and tie-breaking
suffixes, and the `ROWT_*` knobs — and requires canonical-JSON equality on both
`host.json` and `vm.json`.

Canonical rather than byte-exact, because key order is not meaning. But
**blocking**, because this is the only gate that inspects the artifact being
rewritten: `explain` walks the list files and never reads the rendered config,
so a render that lost the corp outbound's `domain_resolver` would diff
perfectly clean through it. `selftest` step 5 drops exactly that field and
requires the gate to go red.

Validated against the real config too — 22 servers, real lane lists, cached
geosites — canonically identical. That is a **local-only** check: the rendered
config carries credentials, so compare it in place and never copy or paste the
output.

## Shadow mode

*Gone with the shell in 3.12.0: the shadows ran inside the shell's render and
tick, and compared them with rowt-rs's. Kept as the record of how the
watchdog's port was proved on real networks.*

Two shadows existed, both off unless switched on, and neither ever authoritative:

    ROWT_RENDER_SHADOW=1    every `rowt render` also renders in Rust and
                            compares canonically
    ROWT_WATCH_SHADOW=1     every watchdog tick compares the shell's decisions
                            against the FSM's planned actions

Divergences land in `~/.config/rowt/log/parity.log`, recorded only when the
verdict changes so steady state stays quiet. The watch shadow is handed the
captive verdict the tick already computed rather than probing for itself — a
shadow that probed separately would observe a different instant, double the
traffic to the probe hosts, and fill the log with timing artifacts.

This is what accumulates evidence from networks no fixture can stage: offices,
hotels, planes, VPN-up states. `selftest` steps 6 and 10 verify both shadows
actually record a divergence rather than failing quietly.

### Divergence bundles

A verdict alone tells you *that* two implementations disagreed, which is the
least useful half. So the watch shadow also captures, on divergence only, the
raw output of every command the observation was built from — `scutil --dns`,
the `networksetup` readers, `route`, `ipconfig`, `ifconfig`, `netstat`,
`sysctl` — keyed exactly the way the recorder shim expects.

    ~/.config/rowt/log/parity/<timestamp>/
      obs.json   what the Rust tick was given
      plan       what it decided
      actual     what the shell decided
      state      the state keys that fed it — the PRE-tick captive flag, since
                 the tick may have just changed it
      env/       the machine, as raw command output

    tests/parity/bin/parity replay-bundle <dir>

Because env/ is shim-shaped, replaying drops it straight into a sandbox and
both implementations see exactly the machine that disagreed — offline, and as
often as you like. That matters most for the failure this cannot otherwise
catch: the two sides *parsing the same machine differently*. A decision log can
never show that.

The replay pins the captive verdict to what the bundle recorded rather than
probing again, or it would classify the portal afresh and answer a question you
did not ask.

Bundles are mode 700 and **local only** — they contain your DNS configuration,
network names and internal addresses.

## Does it actually work? (`bin/boot-test`)

Every other gate compares rowt-rs with a recording. This one asks what
comparison cannot: sing-box is handed rowt's render and real traffic is pushed
through each lane.

    tests/parity/bin/boot-test                       # synthetic servers
    tests/parity/bin/boot-test --server <tag>        # …plus a real tunnel

It renders, makes sing-box judge the output, boots that config on a private
port, and drives the direct, block and escape lanes for real — then runs
`reload` and `router down` and checks the machine is untouched. (Until 3.12.0
it also rendered with the shell and required the two renders to agree.)

**The safety rule it encodes, learned by breaking it:** a private config
directory and a private port do *not* isolate the system proxy. That setting is
global, and `up`, `down`, `reload`, `restart` and `router down` all reach for
it — `reload` re-points it at the test instance's port, `router down` turns it
off. Running a second instance without accounting for that will break the
machine's networking, which is exactly what happened here first.

So every system-proxy write goes through a single guarded function —
`sudo_networksetup` in rowt-platform (and `_ns_write` in the shell, while it
lived) — and `ROWT_NO_SYSPROXY=1` turns them all into no-ops while reads
keep working. With the guard set, the lifecycle commands that used to be too
dangerous to test are the ones this exercises. The test verifies the guard held
by comparing the system proxy before and after.

`--server` copies real credentials into a mode-700 scratch directory removed on
exit, including on failure. Local only; never CI.

## Characterized behavior worth knowing

Facts the golden pins down, none of which are bugs introduced here. Under
§6.7 of the design these are **behavior**: the Rust port reproduces them
first, and any change to them is a separate, deliberate commit.

- **Suffix matching has no dot boundary.** `_longest_domain_hit` compares with
  `case "$val" in *"$e")`, so the suffix `example.com` also captures
  `xexample.com` — a different domain. This mirrors sing-box's `domain_suffix`
  (HasSuffix), which the render targets, so `explain` and the live router
  agree. Write `.example.com` if you want the boundary.
- **Addresses just outside a corp CIDR can still be corp** via the RFC1918
  fall-through — `10.100.0.0` is outside `10.99.0.0/16` and still lands in
  corp, because `10.0.0.0/8` catches it.
- **`resolve_ip()` is defined twice** (bin/rowt lines ~1750 and ~2726). The
  second wins for every call; the first — which pins the lookup to
  `$DNS_DIRECT` — is dead code.

## Fixtures are synthetic, and stay that way

Everything committed here uses documentation domains and RFC 5737 ranges. The
generator accepts `--lists` pointing at a real config directory, which is a
**local-only** operation: that output carries employer-internal names and must
never be committed.
