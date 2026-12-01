# CLAUDE.md

Guidance for Claude Code (claude.ai/code) working in this repository.

This file covers **developing and releasing rowt itself**. For how the tool
*behaves* — lanes, config layout, and the operational rules (e.g. run
`up`/`reload`/`restart` in the foreground and redirect their output to a file
rather than piping it: through rowt 3.5.8 the log splitter held a pipe open and
the command never returned; through 3.6.6 sing-box also stayed in the caller's
process group, so killing that group — a timed-out task, or launchd cleaning up
the daemon an SSH command ran under — killed the router) — use the **`rowt`
skill** in `skills/rowt/`. Don't duplicate that here.

## Repo layout

- **`crates/`** — rowt itself, a Rust workspace: `rowt-core` (pure),
  `rowt-platform` (the OS seam), `rowt-cli` (`rowt-rs`). It began as the
  strangler port of a bash script; 3.12.0 deleted the script and its Python
  helpers (#s121, #s125; they are in git history at tag `v3.11.4`).
  **PORTING.md** has the phase plan and how the port was proved.
- **`bin/rowt`** — the front door, about 50 lines of bash: it finds the
  rowt-rs of its own install (`bin/rowt-rs` beside it, or this tree's
  `target/release`, then `target/debug`) and execs it, so `bin/rowt …` in a
  checkout runs the last build, however stale. It also holds
  `ROWT_VERSION="X.Y.Z"`, which `crates/rowt-cli/build.rs` bakes into
  rowt-rs, the pre-commit hook bumps, and a release is tagged from.
  `ROWT_IMPL` means nothing now. The interactive shell here is zsh with
  `noclobber`, so use `>|` (or the file tools) for redirection.
- **`rowt-monitor/`** — a *separate* workspace (own `Cargo.lock`, own goldens),
  two bins: the ratatui TUI (`rowt-monitor`) and the metrics `collector`
  sidecar. Absolute-cell rendering matched **byte-for-byte** against golden
  captures in `rowt-monitor/renders/`.
- **`config/`** — the lane templates (`*-domains.txt`) seeded into a new
  `~/.config/rowt`.
- **`tests/parity/`** — the differential harness (see below). The Python
  integration tests in `tests/` (`test_subscriptions.py`, `test_escape_dns.py`,
  `test_auto_follow.py`, `test_failover_follow.py`, `test_front_door.py`) run
  rowt-rs in a scratch config; `tests/fake-portal.py` is the captive-portal
  stand-in DESIGN.md's drill uses.
- **`skills/rowt/`** — the end-user skill. `~/.agents/skills/rowt` is a symlink
  to the **brew-installed** copy (`/opt/homebrew/opt/rowt/libexec/skills/rowt`),
  *not* to this tree — so editing it here changes nothing live until the next
  release + `brew upgrade`. Keep it in sync with `rowt help` / `rowt onboard`
  when commands change. `SKILL.md` is the agent's onboarding playbook (knack's
  budget is 24 KB — bulk goes in `references/`). The diagnosis it runs first is
  `rowt doctor` (`crates/rowt-cli/src/doctor.rs`), whose
  FLAG names SKILL.md's table maps to actions — rename one and change the table
  in the same pass.
- **`share/knack/rowt.toml`** — the knack foreign-owner recipe, printed by
  `rowt skill recipe`. The formula installs `share/` into `libexec`, so adding a
  file here that the CLI reads means changing `Formula/rowt.rb` in the same pass.
- **Docs:** `README.md`, `DESIGN.md`, `PORTING.md`, `FUTURE.md`,
  `rowt-monitor/{README,DESIGN,METRICS,COLORS}.md`. Keep them current with
  behavior you change.
- **`research/`** — surveys that answer a question before any code exists, e.g.
  `ios-port.md` (can rowt's lanes run on an iPhone). Each is dated and cites
  its platform sources. Treat it as a snapshot: re-verify the claims before
  building on one.
- **`archive/`** — material the repo has outgrown, kept for history and not
  maintained: the original monitor UX handoff (`ux-design/`) and resolved
  investigations such as `BUG-corp-lane-throughput.md`. No code or test reads
  from it, so don't cite it as current.
- **`.githooks/pre-commit`** — the auto version-bump. Enable in a fresh
  clone: `git config core.hooksPath .githooks`.
- **`.githooks/commit-msg`** — refuses a commit message carrying agent
  attribution (`Co-Authored-By: Claude`, `Claude-Session:`, "Generated with
  Claude Code"), through `.githooks/check-commit-messages.sh`. CI's
  `commit-messages` job runs the same script over a PR's commits and
  description and over every push to `main`, which is the only place a squash
  merge written on GitHub (`gh pr merge --body`) gets checked: write that body
  without the lines. Commits on `main` from before the gate keep theirs (Hong,
  2026-10-17: no history rewrite).

## Rust only

From 2026-11-02 every feature was written in Rust first and then ported to the
shell (Hong: "from now on, all features need to be first implemented in rust
and then port to bash"). Since 3.12.0 there is no shell to port to (Hong's
decision #s121, "Delete the shell in the next minor release; bin/rowt becomes
only the front door"). A feature or fix is written in `crates/`, with its
unit tests and the `tests/parity/cli-cases.txt` cases that pin what it
prints, exits with and writes, recorded with `parity record` (see "The
differential gates" below).

"Bash bugs are behavior" (PORTING.md §6.7) still holds in its new form: the
recordings are what the shell did, so a change that moves one is a behaviour
change, made on purpose and read line by line in the recording's diff.

## Gates

**`.github/workflows/ci.yml` is the authoritative list** — read it rather than
trusting a summary. It runs on every push to `main` and every PR:

- **Shell:** `bash -n` over `bin/rowt install.sh .githooks/pre-commit`
  (shellcheck is advisory, `continue-on-error`), and
  `python3 tests/test_front_door.py`, which runs the front door against
  stand-ins (no build needed). The Python lint job went with `config/*.py`
  in 3.12.0.
- **Rust:** `cargo build --release --workspace` and `cargo test --workspace` on
  macOS (the platform layer talks to `networksetup`, `scutil`, `launchctl`,
  `kern.boottime`). The monitor is a separate workspace and needs its own
  `cd rowt-monitor && cargo test` or it is simply not built.

For subscription/watchdog changes, also run `python3 tests/test_subscriptions.py`
locally after the release build. It uses Python stdlib + `jq`, isolated configs,
a loopback feed, and a fake router; no live subscription or sing-box is needed.

No parity gate passes through the front door: every gate runs rowt-rs
directly. `tests/test_front_door.py` is what covers `bin/rowt`.

**Do NOT run `cargo fmt`.** The tree is intentionally hand-formatted with long
lines and is not fmt-clean. CI deliberately omits `cargo fmt --check`. Match the
surrounding style by hand. A pre-existing clippy "very complex type" note in
`metrics.rs` is expected.

Monitor golden tests compare glyphs with a mask (`rowt-monitor/tests/golden.rs`);
when you change layout, update the goldens/assertions deliberately.

### The differential gates (pre-release, local only)

`tests/parity/bin/parity` runs rowt-rs inside a sandbox that cannot touch this
machine — `HOME`/`XDG_CONFIG_HOME` point at a scratch tree and every effectful
command is a recorder shim — then compares **stdout, exit status, the argv
trace, the audit log and the whole config tree** against a recording under
`tests/parity/recorded/`: what the shell and its Python helpers answered,
recorded while they existed. `parity record <gate>` rewrites a recording from
rowt-rs itself (run twice; two runs that disagree refuse), so a deliberate
behaviour change re-records the cases it reaches, and the recording's diff is
part of the review.

They are **not in CI**: `parity cli-diff` alone is ~727 cases and ~25 minutes,
and five cases wait on a router designed not to come up. CI's job is catching
what doesn't compile. `parity list` shows the matrix; the main gates are
`cli-diff`, `lanes-diff`, `render-matrix`, `classify-matrix`, `watch-shadow`,
`golden`, `live-fixtures`, and `selftest`. **See `tests/parity/README.md`** —
it is the source of truth.

Run these before any release that touches `bin/rowt` or `crates/`.

## What agents may do here under Hong's account

Hong, 2026-10-30 ("I feel the rule overly cautious. Check how other repos'
commit rule works and be consistent"), on the terms steward and
agentdev-toolbox grant:

- **Commit and push to `main` directly**, once the gates for what the commit
  touches pass on the exact tree: CI's list above, plus the differential gates
  for a change to `bin/rowt`, `crates/`, `config/` or `tests/parity/`. Small
  commits, pushed by
  fast-forward.
- **A release waits for Hong's word**, asked on record as a `--for person`
  decision with the release as its yes action. Unlike steward's, a rowt release
  reaches colleagues' Macs through `brew upgrade`, not only his.
- **A contributor's pull request** merges on Hong's word; small fixes after it
  are ours to make.
- **Not granted:** force-pushing or rewriting `main`'s history, or changing the
  repository's visibility or settings.

## Versioning & commits

The pre-commit hook **auto-bumps the PATCH** in `bin/rowt` for any commit
touching `bin/`, `crates/`, `config/`, `lima/`, `install.sh`, `README.md`, or
`DESIGN.md` — **unless** a `ROWT_VERSION=` change is already staged (a manual
minor/major). A bump changes the version rowt-rs is built with, so rebuild
before running the gates: `cli-diff` refuses a rowt-rs whose version is not
`bin/rowt`'s.

**`rowt-monitor/`-only changes do NOT bump.** A monitor fix commits at the
current version; to *release* it you must bump `ROWT_VERSION` in `bin/rowt`
yourself, in the same commit.

Conventional-commit subjects; explain the *why* in the body. When to commit and
push: the section above.

Testing against the **live** `~/.config/rowt`: run the repo's `bin/rowt`, but
remember a later `rowt up`/`reload` from the *installed* binary re-renders
`host.json` — so a feature must land in the installed version too. Run any
reload/restart in the **foreground** (see the `rowt` skill).

## Cutting a release

Repo `tanghong123/rowt`; the tap is a working clone of
**`tanghong123/homebrew-tap`** (`Formula/rowt.rb`), installed as
`tanghong123/tap`. Its path differs per box: `~/personal/homebrew-tap` on
aries-black, `~/code/homebrew-tap` on hong-devserver. Only on Hong's word (see
"What agents may do here").

1. Clean tree at the intended version — confirm `grep ROWT_VERSION= bin/rowt`.
2. `git tag -a vX.Y.Z -m "…" && git push origin vX.Y.Z`
3. `gh release create vX.Y.Z --title "rowt X.Y.Z" --notes "…"`
4. **Prebuilt binary asset** (Apple Silicon pours it — the formula's
   `resource "rowt-monitor"`; the name is historical, it now carries every
   prebuilt binary, from **two** workspaces). Build native on arm64:

   ```sh
   (cd rowt-monitor && cargo build --release --bins)   # rowt-monitor, rowt-collector
   cargo build --release --workspace                   # rowt-render, rowt-watch-tick, rowt-rs
   COPYFILE_DISABLE=1 tar --no-mac-metadata -czf /tmp/rowt-monitor-aarch64-apple-darwin.tar.gz \
     -C rowt-monitor/target/release rowt-monitor rowt-collector \
     -C "$PWD/target/release" rowt-render rowt-watch-tick rowt-rs
   tar tzf /tmp/rowt-monitor-aarch64-apple-darwin.tar.gz   # must list exactly those five
   gh release upload vX.Y.Z /tmp/rowt-monitor-aarch64-apple-darwin.tar.gz -R tanghong123/rowt
   MON_SHA=$(shasum -a 256 /tmp/rowt-monitor-aarch64-apple-darwin.tar.gz | awk '{print $1}')
   ```

   **The second `-C` is absolute on purpose**: `tar`'s `-C` is relative to the
   previous one, so a relative `-C target/release` would look for
   `rowt-monitor/target/release/target/release`.

   **Every name in that list is one the formula calls `.install` on, so a
   missing one fails the install, not the build.** This step once tarred only
   two of the four the formula then installed, producing an asset `brew install`
   rejected. If you add or drop a prebuilt binary, change this command *and*
   `Formula/rowt.rb` in the same pass.

5. Source sha: `curl -sL https://github.com/tanghong123/rowt/archive/refs/tags/vX.Y.Z.tar.gz | shasum -a 256`
6. Update `Formula/rowt.rb`: source `url` + `sha256`, the
   `resource "rowt-monitor"` `url` + `sha256` (`$MON_SHA`), and the
   `assert_match "rowt X.Y.Z"` test. Keep `caveats`/`depends_on` current with any
   new user-facing command. **When the pinned sing-box changes (`pinned_version`
   in `crates/rowt-cli/src/fetch.rs`, `SINGBOX_VERSION` in `bin/rowt` before 3.12.0), update
   both `resource "sing-box"` blocks (arm64 + amd64 `url` and `sha256`) in the same
   pass** — the formula bundles the pinned engine (it no longer `depends_on
   "sing-box"`, whose version brew picks) and rowt copies it from `libexec/bin`;
   if the two disagree, `onboard` reports the bundle as non-pinned and rowt tries
   GitHub instead. If the formula carries a `revision N` line (from a prior
   formula-only fix — a packaging or sing-box change with no rowt source bump),
   **delete it** in this pass: a new version resets the revision to 0, so
   `3.5.9` + a leftover `revision 1` would wrongly pour as `3.5.9_1`.
   `git pull --rebase` the tap first, commit `rowt X.Y.Z`, push.
7. Validate: `brew update && brew fetch tanghong123/tap/rowt` (errors on either
   sha mismatch) and `brew info tanghong123/tap/rowt` (shows `stable X.Y.Z`).

Intel gets no asset but is not a lesser install: the formula's `on_intel` branch
builds **`rowt-monitor` and `crates/rowt-cli`** from source
(`depends_on "rust" => :build`). That second `cargo install` is rowt itself
since 3.12.0: without `rowt-rs` an Intel install has a front door and nothing
behind it. The collector, render and watch-tick binaries stay
Apple-Silicon-only; the last two only the deleted shell ran, and are still
shipped because the parity gates build and use them. **This is the one install path this machine cannot
test** — if you touch it, say so in the release notes.

Monitor-only releases still need the manual `ROWT_VERSION` bump in step 1, and
still rebuild + re-upload the step-4 asset (the pinned resource must point at
the new tag).

## Shared work queue and review store

**This repository is public**, so both the shared taskq queue and mdrev's
review store live outside it, in the private `github.com/tanghong123/rowt-notes`
(collaborators only), each at its own hidden ref. Still, never put a secret, a
real employer hostname or a CIDR in a task's text or a review thread.

- **taskq** — `refs/notes/taskq` of `tanghong123/rowt-notes`; `.taskq.json`
  names it. `tasks/` is never committed. On every dev box, once, the person runs
  `taskq share --accept` in their checkout, in a terminal of their own (it
  refuses inside an agent session); they need write access to rowt-notes. Until
  then, taskq on that box says the queue is not accepted there.
- **mdrev** — `refs/notes/mdrev-review` of `tanghong123/rowt-notes`;
  `.mdrev.json` names it. On every box, once: `mdrev --review-pair --email <git
  email>` (plus `--name "<Name>-on-<box>"` unless the box has a display name,
  `mdrev --display-name`), then confirm in the viewer (`mdrev README.md`). It
  needs mdrev 1.1.20 or later and write access to rowt-notes; mdrev refuses a
  store anyone can read.

## Notes

- **`rowt onboard` is the shared getting-started + reference surface** for both
  CLI users and the `rowt` skill: it prints the stateful checklist *plus* the
  full command reference and on-disk doc paths. The formula ships `README.md`
  and `DESIGN.md` into `libexec` (with a `File.exist?` guard) so `$HERE/README.md`
  resolves for brew users. A new user-facing command or flow should land in
  `onboard`, `README.md`, and `skills/rowt/` together.
- The importers shell out to `yq` for Clash YAML (`rowt-core::foreignio`) and
  to the bundled `sing-box rule-set decompile` for geosite membership
  (`rowt-core::geosite`). Reuse `rowt-core::sharelink`'s
  `parse_link`/`combine`/`key_of` rather than duplicating outbound/dedup logic.
- Fixtures use documentation domains (`example.com`, `corp.example`, RFC 5737
  ranges). **Never commit real employer hostnames or CIDRs** — the repo is
  public and was swept once already.
