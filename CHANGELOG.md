# Changelog

Notable changes to rowt, newest first. A version heading is added when a
release is cut; everything under Unreleased ships with the next one.

## Unreleased

## 3.12.9 — 2026-12-23

- **`rowt monitor` tells a closed site from a connected one.** The live
  connections pane keeps a site after its last connection closes, for its byte
  totals, and it looked connected but for its colour and a `0`. Those sites now
  come under a line, `no connection now`, and each says how long ago it was last
  seen.
- **`rowt monitor` names the port of each connection.** With named ports
  (`rowt port add`) and every port shown, a `VIA PORT` column says which port or
  ports a site's connections came in on. One port chosen with `P` looks as
  before.
- **A click in a scrolled list of `rowt monitor` selects the row under it.** It
  selected the row that would have been there with the list at its top, in both
  panes.

## 3.12.8 — 2026-12-21

- **rowt's background processes no longer hold the folder rowt was started
  from.** sing-box, the log splitter, the metrics collector and the failover
  follower each kept the working directory of the shell that ran `rowt up` for
  as long as they ran, so a tool that leaves a folder alone while a process is
  in it, such as a job that keeps git clones up to date, kept skipping that
  one. They now start from `/`. Routing, lanes and commands are unchanged. A
  process already running keeps its old folder until rowt restarts it:
  `rowt restart` does that now.

## 3.12.7 — 2026-12-17

Also carries 3.12.5 and 3.12.6, which were not released on their own.

- **After a reboot, rowt comes back as it was.** Until now rowt never started
  by itself: after a restart, an OS update's included, the Mac had no router
  until someone ran `rowt up` by hand. With the watchdog installed
  (`rowt watch install`), the first tick after login now restores what ran
  before the reboot: the same mode, server choice and ports, and the system
  proxy only if it was on. If the last act was `rowt down`, or rowt was never
  set up, nothing starts, as before. vm mode stays down (`rowt up vm`).
  - Offline at login, it waits for the network. A restore that fails turns
    the proxy off and tries again after the recovery cooldown (10 minutes),
    keeping what it is to restore.
  - The watchdog no longer takes a `host.pid` left from before the reboot for
    a running router when its pid has since gone to another process.
- **The shipped direct list holds `oss-accelerate.aliyuncs.com`.** A named port
  whose catch-all is escape, such as an agents port in host mode, sent
  China-hosted downloads from that endpoint abroad and back, slowly enough for
  a signed download link to expire mid-transfer. Only that endpoint is listed:
  a direct entry skips the corp CIDR check, so the whole cloud suffix would take
  its other names off corp. Seeding fills only a config with no
  `direct-domains.txt`, so an existing config keeps its list:
  `rowt direct add oss-accelerate.aliyuncs.com` adds the entry there.
- **`config export` carries the server choice, and `config import --replace`
  takes it.** A Mac set up from a bundle used to come up on `auto`, because
  the choice lives in `state`, which the bundle leaves out. Nothing on screen
  said so: the monitor showed no server selected. The bundle now packs
  `selection.txt` beside the pool: the pinned server and its `--failover`, or
  `auto` with its `--every`, or `best`. `--replace` sets it as `use` would,
  provided the pool holds that server. `--routes-only` and a merging import
  leave it out, as they leave out the pool. A bundle from an older rowt carries
  none; a Mac with no choice of its own then starts on `auto`, and the import
  says so.
  - With no choice in `state`, `rowt status`, `server list` and the monitor now
    read it as `auto`, which is what the router runs, and name the server auto
    is on. The failover follower watches it too.

## 3.12.4 — 2026-12-02

- **`rowt-proxy-on <port>` points a shell at a named port.** `rowt proxy env
  <port>` prints the same exports at that port's address, and the shell-init
  helper passes the name through, so `rowt-proxy-on agents` sends this shell's
  curl/git/npm/… through `agents` instead of main. `main` and no name work as
  before. An unknown name is an error that sets nothing; until now
  `rowt-proxy-on agents` silently pointed at main and exported an empty variable
  named `agents`.
  - `rowt-proxy-on` is now a shell function rather than an alias. A shell opened
    before the upgrade keeps the old alias; open a new one.

## 3.12.3 — 2026-12-01

- **The monitor's `P` scopes the errors & blocked pane too.** Until now `P`
  showed one port's live connections and history while the errors pane stayed
  on every port, because the router's logs did not say which port a failure
  came in on. They do now: while a named port exists, each line of
  `log/lane-<lane>.log` ends in a fourth field, `⇥main` or the port's name,
  and under `P` the errors pane counts only that port's failures and blocks,
  its totals included, with the port in its caption. To learn the port, the
  router runs at `info` while a named port exists. Its log splitter keeps
  what is below `ROWT_LOG_LEVEL` out of `host.log`, so `host.log` holds what
  it did, except after a failed start's plain-log retry, which has no
  splitter. Failures logged before the router ran with a named port carry no
  port and count only under every port. `rowt <lane> errors` reads old and
  new lines alike. `port add`/`port rm` restart a router an older rowt
  started rather than reloading it in place.
- **The monitor's shorter hint rows show `P port`** when a named port exists.
  The full row needs about 205 columns, so on a usual-width terminal the key
  never showed.

## 3.12.0 — 2026-12-01

- **rowt is the Rust CLI alone; the shell version is gone.** Since 3.9.0
  every command was answered by rowt-rs, with `ROWT_IMPL=bash` as the way back
  to the bash script it was ported from. This release deletes that script and
  its Python helpers (`config/*.py`). `bin/rowt` is now a short front door
  that runs the rowt-rs installed with it, and says what to do when there is
  none. Apart from what follows, nothing a command prints, writes or exits
  with changes. If your terminal still sets `ROWT_IMPL=bash`, rowt-rs runs
  anyway, with a note on the terminal that the setting can go. A watchdog
  installed with it keeps running, and `rowt watch refresh` drops the key
  from its LaunchAgent. `rowt report` no longer lists `python3`, and `help`
  and `onboard` no longer mention `ROWT_IMPL`. The shell is in git history
  at tag `v3.11.4`.
- **Homebrew: the `rowt-rust` command is gone,** with the shell it was run
  beside; `rowt` is the one command. On Intel Macs, which build rowt from
  source, the build now finds its version: it could not read it once the
  formula had moved `bin/` into place, so `rowt version` said `0.0.0`. The
  Intel install is the one path not tested on an Intel Mac before release.
- **Installing from source needs a build first.** `./install.sh` now requires
  `target/release/rowt-rs` (`cargo build --release -p rowt-cli`), built from
  the same version as the source, and installs it as `bin/rowt-rs`. It no
  longer copies `rowt-render` or `rowt-watch-tick`, which rowt no longer runs
  (only the shell's comparisons did), and removes the `rowt-rust` link an
  earlier install put on your PATH.

## 3.11.4 — 2026-11-23

- **Local mode starts without a server.** `rowt up local` on a Mac with no
  servers stopped with "generated vm.json failed validation", although local
  mode needs no server. Every render also built the VM guest's config, whose
  escape group is the servers, and sing-box refuses an empty one. Now, in
  local mode with no servers, no guest config is rendered (it only runs in vm
  mode), one left from before is removed, and `rowt render` says
  `vm: not rendered (local mode, no servers)`. `rowt reload` and
  `rowt restart` no longer refuse local mode for want of servers either, so
  the watchdog can recover a router running that way. Both rowt-rs and the
  shell had this, ever since local mode shipped.

## 3.11.2 — 2026-11-20

- **A spin heal that has to wait no longer gives up for a day.** When the
  watchdog had recovered the router less than 10 minutes before
  (`ROWT_HEALTH_COOLDOWN`), a heal for a spinning router was held back, yet
  it was recorded as done (`watch.cpuheal`), so the router spun on for a day
  with the log saying "already healed once". Now the heal waits for the
  cooldown without recording a heal, and the first tick past it heals.
  Both watchdogs (rowt-rs and the shell) had this.
- **A Shadowrocket import keeps certificate checks on unless the entry turns
  them off.** Shadowrocket can store `allowInsecure` as the string "0" or
  "false", and the importer read any non-empty string as on, so AnyTLS,
  Trojan and TUIC servers imported that way skipped certificate checks. Now
  only 1 or true (an int, a bool, or a string in any case) turns them off.
  Hysteria2 has the same fix, from junhuaw (PR #7). A server imported before
  keeps what it was given, and so does a `server dump` or config bundle made
  from it. To import one again from Shadowrocket: run `rowt server import`
  while it is still in the pool (that clears its old copy from the review
  file), then `rowt server rm <tag>` and `rowt server import`, edit
  `~/.config/rowt/import-review.json` down to the servers you mean to bring
  in (`--apply` takes everything left in it), and run
  `rowt server import --apply`.

## 3.11.0 — 2026-11-18

- **The watchdog reloads once after an upgrade, at a quiet moment.** A
  `brew upgrade` leaves the router running the config the old rowt rendered,
  so a fix that lives in that config did nothing until someone ran
  `rowt reload`. Now the watchdog renders without writing anything and
  compares: when the new rowt renders a different config, it reloads once,
  just after the Mac wakes from a sleep of 5 minutes or more, or once traffic
  has stayed under 2048 B/s for 10 minutes (`ROWT_RELOAD_QUIET_BPS`). It waits
  for one of those however long it takes, and never reloads twice for one
  version. Until it does, `rowt status` says so on an `upgrade:` line (and if
  that one reload failed, says that), and `status --json` has
  `config.upgrade_reload` and `config.running_by`; `rowt reload` applies it at
  once. A render now records which rowt made it (`host.json.by`), and the
  router which render it runs (`host.running.by`); a router an older rowt
  started is checked by the checksum of the config it started from, so the
  upgrade to this release is covered too.
- **The watchdog restarts a spinning router again.** Since 3.9.0 the default
  watchdog (rowt-rs) never ran the spin check: a router that burns CPU while
  carrying no traffic, which the liveness probe cannot see, was left spinning,
  and the `ROWT_CPU_SPIN_*` and `ROWT_CPU_HEAL_COOLDOWN` knobs did nothing.
  It samples the router on every healthy tick again (`watch.cpu`), and after
  two idle ticks at high CPU it writes the evidence to `log/spin-*.txt` and
  reloads, once: a router still spinning after that is left alone for a day.
  The shell always did this.
- The shell (`ROWT_IMPL=bash`) leaves a lane file that is a dangling link as it
  is and lists that lane as empty, as rowt-rs does. It used to remove the link
  at the first command, and `rowt <lane> list` stopped with no output while a
  lane could not be read.

## 3.10.1 — 2026-11-18

- **A direct lane: `rowt direct add|rm|list|import|clear|dump`.** Names in
  `direct-domains.txt` go straight out the physical network even where a
  broader rule would take them elsewhere, above all a geosite set on the
  escape lane. It ships with npm's domains (`npmjs.org`, `npmjs.com`,
  `npm.community`): rowt's default escape list carries `geosite:github`, which
  lists them, so npm went through the escape server; now it goes direct while
  github.com stays on escape. `rowt direct rm npmjs.org npmjs.com
  npm.community` puts npm back through the set. The lane's entries rank with
  the other hand lists by longest match, ahead of every geosite set and the ad
  set, and a tie with another lane goes to the other lane, so a box that
  already routed npm by hand keeps its own entry. It declines `geosite:`
  entries and addresses. The file is seeded at the first command after the
  upgrade; the router uses it from the next `rowt reload` or lane edit. Bare
  `rowt direct` is still `rowt direct errors`. The seeding leaves out an npm
  entry another lane already holds, and the audit log records it as
  `LANE seeded: …`. Around it:
  - the audit's lane lines spell "in no lane" `none` (it was `direct`), so
    `LANE escape -> direct` means the entry moved into the direct lane; older
    lines keep the old spelling;
  - `rowt status --json` gains `lanes.direct`, and the buckets line in
    `status` and `report` gains `direct=N`;
  - `config export` bundles `direct-domains.txt` and `config import` merges
    it, ahead of the other lanes, so an entry a bundle holds twice keeps the
    router's choice; `config export --to shadowrocket` writes its entries as `DIRECT` rules
    ranked with the other hand lists;
  - `explain` says "no block/corp/escape/direct rule" when no hand list
    matches;
  - `corp sync` leaves a direct entry alone, as it does the other lanes' hand
    entries;
  - the monitor's `d` takes the host out of the direct lane too, and says
    "taken out of every lane" rather than "→ direct";
  - the render's warning about one entry in two lanes no longer says "in
    different case" when the case is the same.
- `rowt explain` and `rowt speed` name the lane the router really takes for a
  host only a geosite rule-set lists. They used to stop at the hand lists, so
  with `geosite:github` on the escape lane (rowt's default list has it),
  `rowt explain registry.npmjs.org` said DIRECT while the router sent npm
  through the escape server, because the GitHub set lists npm's domains. Both
  now ask the bundled sing-box about each cached set, in the order the router
  checks them, and explain names the set. explain also notes a set sing-box
  could not read, and one a lane names that is not cached yet (`rowt fetch
  host`, then `rowt reload`).
- `rowt help` and `rowt onboard` say what 3.9.0 changed: rowt runs its Rust
  CLI, rowt-rs, and `ROWT_IMPL=bash` in front of a command runs the shell
  version instead. `ROWT_IMPL=bash rowt watch refresh` puts the watchdog on the
  shell too. Until now only the README and the rowt skill said so.

## 3.9.0 — 2026-11-15

- **rowt-rs is the default.** `rowt` hands every command to its Rust CLI,
  which answers all 41 commands and ran as the everyday `rowt`, watchdog
  included, through a fourteen-day trial with nothing to explain. The shell
  still ships: `ROWT_IMPL=bash` runs it, and `ROWT_IMPL=bash rowt watch
  refresh` puts the watchdog on it, remembered through upgrades
  (`ROWT_IMPL=rust rowt watch refresh` puts it back). A watchdog nobody
  switched follows the default from its first tick after the upgrade. A rowt with no
  Rust CLI of its own install, such as a checkout nobody built, runs the shell
  as before. A watchdog put back on the shell now carries `ROWT_IMPL=bash` in
  its plist, and every watchdog's plist is rewritten once, by its first tick
  after the upgrade, so one put back under 3.8 gets the key. That rewrite
  used to happen only on the shell's tick; rowt-rs's tick does it too now, or
  no change to the plist would ever reach an agent again. Any `ROWT_IMPL`
  other than `bash` or `rust` is read as the default and no longer recorded
  for the watchdog.
- Traffic metrics record the port each byte came in on: `main`, or a named
  port from `rowt port add`. `traffic.db` moves to schema 2, which adds a
  `port` column to every tier; the upgrade migrates the store in place, and
  rows from before it read as port `-`. `rowt metrics path` shows the new
  column and a per-port query. A downgrade to 3.8.40 or earlier leaves the
  store at schema 2, which the older collector cannot write to: nothing is
  recorded until rowt is upgraded again.
- The monitor's `P` key shows one port's traffic: it cycles all ports, `main`,
  then each named port, and back. The header's rates, the live connections and
  their history follow the choice; the errors pane stays on all ports and says
  so. With only `main`, `P` says how to add a port.

## 3.8.40 — 2026-11-10

- The monitor's control keys (`R`, `u`, `a`, `o`, and the lane keys) keep
  working after `brew upgrade`. Under `ROWT_IMPL=rust`, `rowt monitor`
  told the monitor to run its keys through rowt-rs by its versioned Homebrew
  path, which the upgrade deletes; a monitor left open (it switches itself to
  the new build) then failed every key with "…/rowt-rs: No such file or
  directory". rowt-rs now hands over Homebrew's stable `opt/rowt` path, and
  the monitor finds the installed rowt itself when the path it was given is
  gone or belongs to an older install. The shell version was not affected.

## 3.8.39 — 2026-11-07

- `rowt status` says `no answer at HH:MM:SS` of an escape server whose last
  delay test failed, and `untested` only of one never tested. sing-box's
  clash API forgets a server's delay history when a test fails, so a server
  that had just stopped answering read as "untested" next to members with
  numbers, as if it had never been tried; status now reads the watchdog's
  latency table where the API has nothing. `status --json` fills `alive`,
  `last_delay_ms` and `last_test_at` the same way; the schema is unchanged.
- `rowt server import --from shadowrocket` converts Trojan, VMess and TUIC
  entries too, with their TLS settings and, for Trojan and VMess, a WebSocket
  or gRPC transport; a TUIC entry's UDP relay mode (native or quic) comes
  along. They used to be counted as "not imported" although `rowt server
  add` takes the same servers from a share link. The mapping comes from real
  Shadowrocket entries made from rowt's own links, not from guesswork; an
  entry with a transport the importer does not know is still skipped and
  named in the summary. (A Trojan entry Shadowrocket made from an h2 link
  has no transport in Shadowrocket's own store, so it imports as Shadowrocket
  has it: plain TLS.) Both the shell and the Rust version.
- A VLESS entry with a WebSocket transport imports with its path and its Host
  header in the right places. The importer read the field Shadowrocket keeps
  the Host in as the path, so such a server came out with its Host as its
  path and no Host header, and would not connect; a gRPC service name was read
  from the same wrong field. The older store layout, which has no separate
  path field, keeps the reading it had. A VLESS entry with a transport the
  importer does not know is now skipped and named in the summary, as a Trojan
  or VMess one is, instead of imported without it. Both the shell and the
  Rust version.
- `rowt server import --from shadowrocket` now reads the copy of the server
  store that Shadowrocket keeps in iCloud Drive. A newer Shadowrocket writes
  its entries there as archived dictionaries, a layout the importer did not
  read, so on a Mac that could not open the app's own container the import
  found no servers and said nothing. Both the shell and the Rust version.

## 3.8.35 — 2026-11-03

- `rowt status` and `rowt watch status` no longer report the watchdog as
  "NOT loaded" when run over SSH while launchd is running it. The check now
  asks launchd's gui domain for the agent by name (`launchctl print
  gui/<uid>/<label>`, the domain `watch install` bootstraps into) instead of
  `launchctl list`, which only answers for the caller's own session. The
  same question now backs `status --json`'s watchdog field, the `use best`
  warning and the tick's self-heal verify. A box checked remotely used to
  read as broken and be told to run a needless `watch refresh`.

## 3.8.34 — 2026-11-03

- **The metrics collector runs again on the Rust version** (`ROWT_IMPL=rust`).
  It looked for the collector in the wrong folder of a Homebrew install, so
  from the first reload on the Rust version it stopped the running collector
  and never started a new one: `rowt monitor` and `rowt metrics` had no fresh
  data. It now looks where the shell version does: next to rowt, in a local
  build, then on your PATH. The shell version was never affected.

## 3.8.33 — 2026-11-01

- `rowt config export --to shadowrocket` no longer stops, silently and with
  no file, when one of your lanes has no entries. This one is a fix for
  everyone, not only for the Rust version.
- **`rowt hotspot` runs on the Rust version** (`ROWT_IMPL=rust`) instead of
  being handed to the shell. 38 of the 41 commands now are. Nothing changes
  in what it does: 31 cases compare it with the shell — output, exit status,
  files, the proxy calls it makes and the audit log. Three smaller fixes come
  with it, for the Rust version only, each matching the shell:
  - `<lane> import` with no file aborts, and the audit records it as aborted;
  - `rm` or `clear` on a lane file that doesn't exist says the list is empty;
  - an `add` creates the lane file even when no entry goes in.
- `rowt doctor` runs natively in rowt-rs (`ROWT_IMPL=rust`), row for row and
  FLAG for FLAG with the shell, compared by cli-diff over six scenarios of the
  Mac around rowt. The `apps` row lists the clients it finds in a fixed order;
  it used to follow awk's hash order.
- **`rowt speed` and `rowt port` run on the Rust version** too, so all 41
  commands do. Behaviour is unchanged. 46 cases compare the
  two with the shell, `speed` over a fixed set of throughput samples (every
  cell, median and verdict) and `port` down to the undo when a running router
  will not take the change.
- `rowt config import` and `rowt config export --to shadowrocket` run natively
  in rowt-rs too, the last two `config` paths that went to the shell. The merge
  folds each lane through rowt-rs itself against a staging copy, as before
  through the shell; the Shadowrocket export writes the same rules. Nothing
  rowt-rs answers reaches for the shell any more.

## 3.8.28 — 2026-11-01

- A hysteria2 **certificate pin is kept** — `pinSHA256` in a link given to
  `server add`, `hpkp` in a Shadowrocket entry, a Clash proxy's `fingerprint`.
  sing-box pins a public key (`tls.certificate_public_key_sha256`) and has no
  field for a certificate hash, so the add fetches the server's certificate once
  over QUIC, refuses the server if its SHA-256 differs from the pin, and records
  the public-key hash, which sing-box checks on every connection. A certificate
  it cannot fetch refuses too, with the reason: no QUIC-capable `openssl`
  (Homebrew's `openssl@3`, now a dependency of the formula), an unreachable
  server, Salamander obfs. The pin used to be dropped in silence: the server
  connected, and the one check a self-signed server had was gone. A pinned
  link inside a subscription is not fetched; a `note:` says so.
- `server import` from Shadowrocket converts Hysteria2 entries (auth string,
  ALPN, allow-insecure, Salamander obfs with its password in the obfs
  argument). They were counted under `skipped`. An entry with a plugin or an
  SSR-style proto set is skipped, as a Shadowsocks one is; settings in
  `pluginParam` are not read, and a note says so.
- **The watchdog can run rowt-rs, and remembers it across upgrades.**
  `ROWT_IMPL=rust rowt watch install|refresh` records the choice in state as
  `watch_impl`, and the LaunchAgent plist carries `ROWT_IMPL=rust` only when
  state says so; a plist nobody switched is unchanged. The way back is
  `ROWT_IMPL=bash rowt watch refresh`. A watchdog on rowt-rs ends the tick
  shadow on that machine.
- `use <tag>`, `use best`, a lane edit and `corp sync` exit 1 when the router
  does not come back from the restart after them. They exited 0 before, with
  their own "escape -> …" or "added:" line, over a router that was down (the
  proxy already turned off by the no-limbo step); a fleet play that read 0 now
  sees the failure.
- **Lane edits are live.** `escape|corp|block add|rm|import|clear` and a
  `corp sync` that changed the lane reach a running router without a restart
  and drop no connection. Every lane rule is a local sing-box rule-set under
  `rule-sets/` (one directory per set; 48 banded sets that keep
  longest-suffix-wins for every entry of up to eight labels, plus the corp
  CIDR set), and `host.json` only
  points at them. What still restarts: servers and subscriptions, `use` and
  auto's knobs, ports, mode and interface changes, `config import`, a
  `geosite:` add or rm, and the first edit after upgrading. `ROWT_LANES_HOT=0`
  restarts every time, as before.
- `corp sync` applies live through rule-sets (a contributor's change), and its
  synced DHCP domains rank by depth with the hand entries again.
- `rowt render` alone can change a running router's lane rules at once: it
  writes the rule-sets the router watches — when the router runs the rendered
  `host.json`; otherwise, as before, only `reload` reaches it.
- A lane file with a byte that is not UTF-8 no longer renders as an empty lane
  in rowt-rs (3.8.21). One invalid byte emptied the whole file on the Rust
  side, and with live rule-sets the empty lane reached the running router on
  the next render; the shell kept the entries. Every reader now decodes
  lossily, so both sides render the same set.
- The monitor's batched lane edits go live too: the render after a batch of
  TUI lane edits already reaches the router, so the monitor no longer restarts
  it afterwards (which dropped every connection on the Mac for nothing); it
  restarts only when the router does not run what was rendered.
- Lane entries compare without case in `add`, `rm` and the single-lane rule,
  and the rule-sets hold them lowercased — a mixed-case entry, which matched
  nothing before, now matches. The render warns on a case twin across lanes and
  on the one eight-label pair the deepest band ranks by lane order.
