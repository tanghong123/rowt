# rowt: everyday operation

Read this for day-to-day requests after onboarding. `rowt <cmd> --help` is the
version-current truth. Any command that starts or restarts the router runs in the
foreground with output redirected to a file (see SKILL.md → Rules).

## Networks, upgrades, stop and start

- **Network changes** (Wi-Fi ↔ Ethernet ↔ hotspot, corp VPN on or off): the watchdog
  (`rowt watch install`) re-applies by itself. It reloads only when the physical
  interface or the proxy actually moved; a VPN-only change runs `corp sync` and
  reloads only if the corp lane changed. Without the watchdog, run `rowt reload`.
  `rowt restart` bounces sing-box in place without re-rendering. `rowt down` stops
  everything: proxy off, router down.
- **After a restart of the Mac** (3.12.7+, with the watchdog installed): rowt comes
  back by itself at login as it was, in its mode, with its server choice, ports,
  and the system proxy on only if it was on. Run `rowt down` before the restart
  to keep it down. vm mode is the exception: `rowt up vm`.
- **Lane edits are live** (3.8.11+): `rowt escape|corp|block add|rm|import|clear` and
  `corp sync` change a running router's rules without a restart — the rules are
  rule-set files under `~/.config/rowt/rule-sets/` that sing-box re-reads. The first
  edit after the upgrade restarts once and says so; a `geosite:` add/rm, servers,
  ports and mode changes still restart. `ROWT_LANES_HOT=0` restarts every time.
- **After `brew upgrade rowt`**: the routing config (`host.json`) is rendered by
  the binary, so a new version changes nothing on the wire until the next render.
  Since 3.11 the watchdog checks: when the new rowt renders a different config, it
  reloads once at a quiet moment (just after the Mac wakes from a sleep, or once
  traffic has stayed low for 10 minutes), and until then `rowt status` shows an
  `upgrade:` line (`status --json`: `.config.upgrade_reload`). `rowt reload` applies
  it at once; without the watchdog, run it after every upgrade. The watchdog
  re-syncs its own LaunchAgent; if `rowt status` says the agent is `NOT loaded` or
  STALE, run `rowt watch refresh`.
- **Abroad, or anywhere without a firewall**: `rowt up local` runs with no tunnel and
  contacts no server. The escape rules stay in place but point at direct, so they
  still out-rank broader block entries. The direct lane resolves through a public
  resolver instead of AliDNS, and the watchdog stops probing a tunnel that isn't
  there. A bare `rowt up` chooses local mode by itself when Google answers over the
  physical NIC. Go back with `rowt up host`. Local mode works with a China corp VPN
  up, because direct is bound to the NIC.
- **A venue whose login page never appears while rowt says the network is fine**:
  some in-flight and lounge networks let rowt's probe host through on purpose, so
  rowt sees `clear` and never drops the proxy. `watch.log` says so when it spots
  the shape. Fix by hand: `rowt proxy off`, log in, `rowt proxy on`.
- **Captive portals (hotel, airport, plane Wi-Fi)**: automatic with the watchdog. It
  probes directly at the Wi-Fi's own resolver, drops the system proxy so the login
  page can load, opens that page in the browser, and restores the proxy after login.
  Meanwhile `rowt status` shows `captive:`. Without the watchdog: `rowt proxy off` →
  log in → `rowt proxy on`. For a venue the user visits repeatedly, add its portal host
  to the **hotspot** lane: `rowt hotspot add unitedwifi.com`. That puts it on macOS's
  proxy bypass list (`x.com` and `*.x.com`), so the page loads on the first try with
  the proxy on. It's not a routing lane: nothing is rendered, and an edit only
  refreshes the bypass list. If a portal page never loads, `watch.log` names the
  venue's host after an episode (`captive portal host: …`) along with the exact
  `hotspot add` command; failing that, ask for the blank tab's address bar.
- **Tailnet / overlay DNS zones**: handled automatically, and not by a lane. A zone
  served only by a resolver at a CGNAT address (Tailscale's MagicDNS at
  `100.100.100.100`, or a self-hosted control server's) answers nowhere rowt can point
  a lane: sing-box's "system" resolver is `/etc/resolv.conf`, which on macOS carries
  the primary resolver alone, never the scoped per-zone table that only mDNSResponder
  reads. So `corp sync` mirrors the zone into the hotspot lane's auto-managed block and
  macOS keeps those names off the proxy, resolving and routing them itself (the traffic
  takes the overlay's own route — what the unbound corp lane would have done). Check it
  with `rowt explain <tailnet-host>`: `BYPASS` is healthy. A zone the user has put in
  escape/block/corp is left alone and the sync says the zone cannot resolve there — so
  if a tailnet name fails, look for a hand-added entry in a routing lane rather than
  adding another. One case the bypass cannot reach: a client that hardwires
  `-x 127.0.0.1:7890` and ignores `no_proxy` (e.g. `curl --proxy …`) still fails on such
  a name, because it insists on the one path whose resolver has no answer — tell the
  user to drop the explicit proxy flag for that host, not to add a lane.

## Servers

- `rowt ping` ranks every server through the tunnel, fastest first; `*` marks the
  active one. Each figure is the median of three samples, the same number the
  monitor shows, so don't read one slow or failed sample as a dead server. `auto`
  doesn't use these medians: it switches on sing-box's latest single sample.
- `rowt use <tag>` pins a server: a plain selector that never health-checks, so
  flaky servers can't spin the CPU.
- `rowt use best` lets rowt pick: the median of three samples per server, re-checked
  by the watchdog every 10 minutes (at once if the server in use stops answering), and
  a switch only when another server is more than 50 ms faster. One noisy sample can't
  move it, and every switch is in `rowt audit` with both medians. Needs the watchdog.
- `rowt use <tag> --failover` keeps that server as the preference but lets the
  follower leave it when it is dead (to the first other server that answers) and
  come back when it answers again; `rowt status` shows the server in use. A plain
  `rowt use <tag>`, `use auto` or `use best` ends it.
- `rowt use auto` is sing-box's own auto: the fastest live server by single samples,
  re-tested every 20 minutes; `rowt use auto --every 3m` sets that round (30s–30m)
  and keeps it across reloads (`--every default` forgets it). While the router runs, a follower checks the pick
  every 15 s and moves off a dead one at once, so a lost server is left within a
  minute whatever the round. `rowt status` shows the server auto is on
  (`active: auto → <tag>`), the interval, the follower and its last switch.
  Connections already open stay on the old server after a switch; set
  `ROWT_AUTO_INTERRUPT=1` (then `rowt watch install` to bake it in) to have a
  switch close them. It is off by default because it cuts healthy ones too.
  In the monitor, `a` toggles `best`, and turning either auto off pins the server in use.
- Pool: `rowt server list|add|rm|clear|import|dump`. Re-importing a list that has
  dropped servers: `rowt server import --replace <dump.json>` (or `--apply --replace`)
  first drops what the last import from the same source brought in — never a server
  added by hand — so no `server rm` of old entries is needed. Subscriptions:
  `rowt sub list|add|rm|update|clear|import|dump`; `update` re-fetches them (`R` in
  Monitor, after `r` reprobe). The watchdog refreshes every six hours in
  `auto`/`best` while online and running. Each attempt resets the timer;
  unchanged subscriptions (a reorder included) skip reload, and failed fetches keep
  the old pool. `rowt audit` shows each watchdog refresh and any reload it caused.
- `server dump` and `sub dump` output contains secrets.
- `rowt port add <N> <name> [--final escape|direct|corp]` / `port rm <name>` / `port list`:
  named extra ports for clients that want a different default than the Mac itself — a VM,
  a container, one app. The same rules as main (7890); only the catch-all differs.
  `--final escape` tunnels unmatched traffic with the name resolved at the far end, not by
  dns-direct. Per machine; not in `config export`. `status` lists them; `explain` names one
  only where it answers differently from main.

## Lanes

- `rowt escape|corp|block|direct|hotspot <list|add|rm|clear|import|dump>`; escape,
  corp, block and direct also have `errors` (a bare `rowt direct` is `direct errors`).
- The **direct** lane is for names a broader rule would catch, above all a geosite
  set: `rowt direct add <domain>` sends it straight out the physical NIC. It ships
  with npm's domains (`npmjs.org`, `npmjs.com`, `npm.community`), which the default
  escape list's `geosite:github` lists, so npm goes direct while github.com stays on
  escape, and with `oss-accelerate.aliyuncs.com`, so a port whose catch-all is escape
  fetches China-hosted downloads directly. It takes no `geosite:` entries and no
  addresses. A tie with another lane
  goes to the other lane. After an upgrade that brings the lane, the router uses it
  from the next `rowt reload` (or lane edit).
- An entry lives in exactly one lane: adding it to one removes it from the others,
  hotspot included.
- Entries are suffixes on a label boundary: `z.com` matches `z.com` and `a.z.com`, but
  not `xz.com`. `.z.com` matches only what is under it; `*.z.com` (Shadowrocket's
  spelling) is stored as `.z.com`. `--domain` matches the whole host only.
- corp also takes CIDRs. `--force` is required for a whole namespace such as `com`.
- The longest match wins across lanes, and an exact `domain:` entry beats every
  suffix.
- `rowt explain <domain|ip>` says which lane a destination takes and why.
- `rowt escape errors` and `rowt direct errors` show what failed. A domain failing
  direct is a candidate for escape.
- **geosite categories** (escape and block only): `rowt escape add geosite:google`
  routes every Google domain (all ccTLDs, gstatic, youtube);
  `rowt block add geosite:tiktok` blocks a whole service.
  - Names are [sing-geosite](https://github.com/SagerNet/sing-geosite) tags. The set
    is fetched and cached in `~/.config/rowt/cache/`.
  - A plain `escape add <domain>` never swaps in a category; it only suggests the ones
    that cover the domain. A specific domain beats a category.
  - If GitHub is unreachable, copy `geosite-<name>.srs` into the cache from a machine
    that can reach it.
- **Corp lane**: `rowt corp suggest` lists this network's advertised internal domains
  (on the corp LAN or VPN). `rowt corp sync [--dry-run]` mirrors the corp VPN's DHCP
  domains and routed CIDRs; the watchdog runs it on connect. Learned entries persist
  when the tunnel drops, because they're still needed in the office. Private and
  overlay ranges already go to the corp lane.
  - **Only enterprise-internal ranges are mirrored automatically.** A VPN often
    routes its employer's public cloud space, and those ranges host everyone else
    too, so rowt refuses them and names each one with the `rowt corp add <cidr>`
    that would allow it. The user decides; a hand-added CIDR is never touched.
  - For Tailscale or other overlays, list the interface label in
    `~/.config/rowt/sync-ifaces.txt`.
  - A user's own escape or block entry always wins over an auto-discovered corp domain.
  - `ROWT_PRIVATE_DEFAULT=direct` restores the old behaviour, where private IPs go out
    the NIC.

## Watching

- `rowt status`: mode, server, engine, proxy, the escape lane's health (`escape:`, from the
  watchdog's and the follower's last records; `--probe` fetches live) and the watchdog line.
  `rowt status --json` is the same as one object, schema 1 (`status-json.md`): read
  `.escape.state` and `.escape.reason`.
- `rowt connections [lane|-w]`: live connections per lane.
- `rowt metrics top [secs]`: the heaviest domains. The collector records per-domain
  bytes (`rowt metrics query "<SQL>"` is read-only).
- `rowt audit`: who changed what, whether a person (`by=zsh`) or the watchdog
  (`by=launchd`). Lane changes are itemised: `LANE block -> none (1): x.com`
  (taken out of every lane, as the monitor's `d` does), `LANE none -> block (336): …`
  (an import, in full), `LANE escape -> direct (1): npmjs.org` (into the direct
  lane), `LANE outside rowt: …` (a lane file edited behind rowt's back, noticed at
  the next command or tick). `none` is "in no lane"; lines written before rowt had
  a direct lane spell that `direct`. To find when something got blocked:
  `grep -F 'x.com' ~/.config/rowt/log/audit.log`; to undo a line, re-add or
  remove the same entries in the lane on the other side of the arrow.
- `rowt report`: a masked, shareable diagnostic file.
- **`rowt monitor`** is a TUI; the user runs it in their own terminal. Keys:
  - `v` flips the view (live, up-history, down-history); `s` sets the span; `f`
    filters by lane; `/` searches.
  - `e`/`c`/`b`/`d`/`t` route the selected host to escape, corp, block, direct or
    hotspot. The shifted key routes its parent suffix.
  - `u` uses a server; `a` toggles auto server selection; `?` shows help.
  - `--theme dark|light|auto` sets the colours; pin it if auto guesses the background
    wrong.

## CLI tools and the system proxy

- **CLI tools ignore the macOS system proxy.** `rowt run <cmd>` probes, in order, the
  shell's proxy env, the system proxy, rowt's port, then direct, and execs the command
  through the first path that reaches `https://www.google.com/`. Change that target
  with `ROWT_RUN_TARGET=https://api.anthropic.com/`.
- `rowt proxy env` prints exports for a shell, including a `no_proxy` with the same
  bypass list macOS has. `rowt-proxy-on` and `rowt-proxy-off` come from
  `eval "$(rowt shell-init)"`. `rowt proxy env <port>` and `rowt-proxy-on <port>`
  use a named port instead of main; an unknown name sets nothing.
- `rowt proxy status|check|on|off` covers the system proxy itself. `check` also
  reports a PAC that would bypass rowt.

## Sharing inside a tailnet (from `rowt shell-init`)

- **Sharing:** `rowt-share-on` publishes the loopback proxy through a tailnet-only
  Tailscale Serve TCP forward on `ROWT_SHARE_PORT` (17890). `rowt-share-status` shows
  it and `rowt-share-off` removes it. It never uses Funnel and never binds rowt to the
  LAN.
- **Tailnet policy must restrict that port to trusted devices**: a shared client can
  use every lane, corp included.
- **Using a shared rowt:** on a client, `rowt-remote-on <host>` points the shell's
  HTTP/HTTPS/`socks5h` proxy variables at a tailnet host after checking it's
  reachable. A short name is expanded through `tailscale status --json`.
  `rowt-remote-off` clears them.
- **System-wide:** `rowt-remote-system-on <host>` and `-off` do the same for macOS
  (admin only when the settings change). Don't combine it with a local rowt watchdog:
  both manage the same settings.

## Moving, sharing and removing the setup

- **Moving:** `rowt config export` writes a chmod-600 `.tgz` of the servers,
  subscriptions, lane rules and the server choice (`selection.txt`: the pin and
  its `--failover`, or `auto` with its `--every`, or `best`). It holds
  credentials, so copy it only over an encrypted channel, then
  `rowt config import <file> --replace` and `rowt up`. The new Mac runs on the
  same server. A bundle from a rowt before the choice traveled has none, so a
  Mac with no choice of its own starts on `auto`, and import says so; pin with
  `rowt use <tag>`.
- **Sharing:** `--no-servers` exports only the lane lists, with no credentials, which
  is safe to hand to a colleague.
- **To an iPhone:** `rowt config export --to shadowrocket` writes a Shadowrocket
  config with the lanes in rowt's order (escape → PROXY, block → REJECT, corp and
  hotspot → DIRECT, everything else DIRECT), plus `…-servers.txt`: the hand-added
  servers as share links, each checked by parsing it back, and the subscription
  URLs. That file holds credentials, so it's owner-only; `--routes-only` skips it.
  The user opens the config with Shadowrocket (Use Config), sets Global Routing to
  Config (Proxy ignores the rules), and pastes the servers file's text into it.
  It's a snapshot: export again after lane changes.
- **Importing:** `config import` **merges** by default. It unions each lane list,
  reports an entry that lands in a different lane as a conflict, and leaves the
  recipient's servers and server choice alone. `--replace` overwrites instead,
  the choice included.
- **Removing:** `rowt uninstall` reverses the setup: down, proxy off, the watchdog and
  its sudoers rule removed, the shell-init line stripped. It keeps
  `~/.config/rowt`; add `--purge` to wipe that too. Then run `brew uninstall rowt`.
  `brew uninstall` alone leaves the watchdog, the proxy setting and the rc line
  behind.
