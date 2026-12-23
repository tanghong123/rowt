# rowt — a personal VPN for chosen sites, alongside a corporate VPN

Run a personal **VLESS / VMess / AnyTLS / hysteria2 / Shadowsocks / Trojan / TUIC** VPN for selected sites **while the corporate
VPN keeps the default route**, without the two clients fighting over the tunnel.

📖 **[Product introduction](https://tanghong123.github.io/rowt/)** ·
**[中文版](https://tanghong123.github.io/rowt/zh.html)** — a slide deck covering
the problem, the architecture, onboarding, and a tour of the monitor. Start there
if you'd rather see it than read it.

## Fastest start: let your coding agent set it up

rowt ships an agent skill, so a coding agent (Claude Code, Codex, or another one
that reads skills) can do the setup with you. Keep your current VPN (Shadowrocket,
Clash, …) **on** for now: it's what reaches GitHub and your subscriptions.

```sh
brew install tanghong123/tap/rowt
rowt skill install        # hands the rowt skill to your coding agents
```

Then open a **new** agent session and ask it to *set up rowt*. The agent:

1. **Looks before it touches anything.** It runs `rowt doctor` and `rowt onboard`
   and tells you what it found: your other VPN apps, anything holding port 7890, a
   corporate auto-proxy (PAC) that would bypass rowt, and what your network can
   reach. Then it tells you its plan.
2. **Brings your servers in** from Shadowrocket, Clash Verge, V2Box or FlClash, or
   from share links or a subscription URL you give it. It shows you only names and
   protocols, never credentials, and asks which to keep.
3. **Starts rowt and verifies it** while your old VPN is still on. That includes
   checking that the agent's own API answers through rowt, so the switch can't cut
   the agent off mid-setup.

Only two steps need your hands:

- **One password.** When the agent asks, run `rowt watch install` in your own
  terminal. It installs the watcher and a narrow passwordless rule for setting the
  system proxy. The agent has no terminal to type a password into.
- **The switch.** When the agent says so, quit the old VPN app and connect your
  corporate VPN. It gives you the command to resume the session through rowt
  before you do.

Prefer to do it yourself? That's the next section.

## TL;DR — doing it by hand

Do the whole setup with **Shadowrocket (or any working VPN) ON** — `rowt up`
installs the bundled, pinned sing-box for you, so there's no separate fetch step. Only switch to
the corp VPN once it's up and working.

```sh
# --- with Shadowrocket ON the whole time ---

# 1. install, then look at what's around rowt (other VPN apps, port 7890, a PAC)
brew install tanghong123/tap/rowt          # or: ./install.sh
rowt doctor

# 2. bring your servers in — import from another client you already use:
rowt server import                        # from Shadowrocket (default)
#   or: rowt server import --from clash-verge | v2box | flclash
$EDITOR ~/.config/rowt/import-review.json  # delete stale servers/subs
rowt server import --apply    # (or: rowt server add '<vless://…>' / rowt sub add '<url>')

# 3. set up & start (installs the bundled sing-box, then renders/starts/proxies)
rowt up host                  # host mode (the common one); 'rowt up' auto-detects, 'up vm' forces vm, 'up local' runs with no tunnel

# --- now switch networks ---
# 4. quit Shadowrocket, connect the CORP VPN, then verify:
rowt explain www.google.com   # which lane a destination takes (was 'rowt route')
rowt status                   # mode / server / proxy / the escape lane's health, from the watchdog's last look
```

(Mode `vm` also needs its image — `up vm` fetches that too if it isn't cached.
Probing for host-vs-vm is most accurate with the corp VPN on, so if you let
`rowt up` auto-detect, re-run it once after connecting corp.)

**One-time shell setup (recommended).** Add this to your `~/.zshrc` (after
`brew shellenv`):

```sh
eval "$(rowt shell-init)"
```

It gives you **tab-completion** for every subcommand, the `rowt-proxy-on` /
`rowt-proxy-off` aliases used below, `rowt-remote-on` / `-off` for using another
tailnet node's rowt, `rowt-remote-system-on` / `-off` for doing that system-wide,
and optional `rowt-share-on` / `-off` / `-status` helpers for sharing rowt inside
your Tailscale tailnet — idempotent, so it's safe to keep in your rc.

Day to day:

```sh
rowt-proxy-on                 # point THIS shell's curl/git/npm/… at rowt (rowt-proxy-off to undo)
rowt-proxy-on guest           # …or at the named port 'guest' (see Named ports)
rowt-remote-on rowt-mac       # client: point this shell at rowt-mac:17890 (rowt-remote-off to undo)
rowt-remote-system-on rowt-mac # client: point macOS apps there (system-off to undo; needs admin)
rowt-share-on                 # tailnet-only TCP forward :17890 -> rowt :7890 (rowt-share-off to undo)
rowt escape add youtube.com   # send another site through the personal tunnel
rowt corp add intranet.example.com 10.0.0.0/8   # send a domain (and its subdomains) or a CIDR into the corp VPN
rowt block add ads.example.com   # sinkhole an ad/telemetry domain (no DNS, no dial)
rowt hotspot add unitedwifi.com  # a venue's captive portal: reached WITHOUT the proxy, so its login page loads
rowt config export --to shadowrocket  # the same routes (and servers) for Shadowrocket on your iPhone
rowt use JP                   # pick a server (rowt ping shows the fastest)
rowt status                   # is it working? (mode / server / proxy / the escape lane's health); --probe fetches live, --json for scripts
rowt speed <url>              # is a lane FAST enough — and is rowt the cause? (it says which)
rowt monitor                  # live full-screen dashboard (connections, errors, server health)
rowt reload                   # after switching Wi-Fi ↔ wired ↔ hotspot
rowt watch install            # (optional) auto-reload on every network change
rowt down                     # stop everything
```

`rowt-share-on` keeps sing-box bound to `127.0.0.1`; it asks Tailscale Serve to
publish a raw TCP forward on tailnet port `17890`. Other tailnet devices can use
`<this-mac>.ts.net:17890` as either an HTTP or SOCKS5 proxy for TCP traffic. Set
`ROWT_SHARE_PORT` to change the published port and `ROWT_PORT` if rowt itself uses
a non-default port. Access is governed by the tailnet policy: restrict that TCP
port to trusted devices, because shared clients can use every rowt lane,
including `corp`. This never uses Tailscale Funnel and does not expose rowt to the
ordinary LAN or public internet. This is access control, not port hiding: a
tailnet peer allowed by policy can discover `17890` by scanning the Mac's
Tailscale IP; a non-tailnet or policy-denied host cannot reach it. The Serve
mapping persists across restarts; `rowt-share-off` removes it, and
`rowt-share-status` shows both backend and Serve state.

On a client node, `rowt-remote-on <remote-host>` points that shell's lowercase
and uppercase HTTP/HTTPS proxy variables at `http://<remote-host>:17890` and its
`all_proxy` variables at `socks5h://<remote-host>:17890`; the latter keeps DNS on
the remote side so rowt receives the hostname it needs for lane classification.
Pass a Tailscale MagicDNS name or IP, not a URL. Bare IPv6 addresses are bracketed
automatically. A single-label machine name such as `aries-black` is matched
case-insensitively against `tailscale status --json` and expanded to its unique
full `DNSName` (without the trailing dot). If the Tailscale CLI or `jq` is
unavailable, or the name is unknown, the helper keeps the short name and lets
MagicDNS resolve it normally; an ambiguous match is rejected. Set
`ROWT_SHARE_PORT` before calling it for a non-default Serve port.
Before exporting anything, `rowt-remote-on` checks that the resolved host and
Serve port are reachable; failure prints the rejected endpoint and leaves the
existing proxy environment untouched. Success also prints the selected endpoint.
`rowt-remote-off` clears the same six variables. These helpers affect only the
current shell and do not change the client's macOS system proxy.

For GUI applications on a macOS client, `rowt-remote-system-on <remote-host>`
uses the same expansion and points the active physical network service's HTTP,
HTTPS, and SOCKS settings at the remote Serve port. It first refuses an
unreachable port, is idempotent, needs admin only when the settings differ, and
remembers that service for a paired
`rowt-remote-system-off` in the same shell. It deliberately leaves the service's
existing proxy bypass list untouched: whether private/corp destinations should
stay local or traverse remote rowt is client-specific policy. The off helper
disables all three proxy types on the remembered (otherwise current) service.
Do not run the rowt watchdog on that client while using this system helper: both
manage the same macOS proxy settings and the watcher may restore local rowt.

**`rowt monitor`** is the `htop`-style live view (with confirmed, reversible
controls — server switch, lane routing, proxy toggle) — press `?` for keys,
`q` to quit. Great for watching what's going through escape vs direct, spotting
domains that are failing (candidates for `rowt escape add`), and checking server
latency at a glance. See [Monitor (TUI)](#monitor-tui).

Tired of running `rowt reload` by hand after every network switch? **`rowt watch
install`** sets up a LaunchAgent that does it for you — it re-applies on each
network change, but only while the router is up, and skips when nothing actually
moved. `rowt watch status` shows whether it's active; `rowt watch uninstall`
removes it. (It installs a scoped passwordless-sudo rule for just the
`networksetup` proxy toggles so a Wi-Fi↔Ethernet switch doesn't prompt; that's
removed on uninstall.) After a `brew upgrade` it also notices when the new rowt
renders a different config than the running router's, and reloads once at a
quiet moment: just after the Mac wakes from sleep, or once traffic has stayed
low for 10 minutes. Until then `rowt status` says so on an `upgrade:` line;
`rowt reload` applies it at once.

Forgot where you left off? **`rowt onboard`** (or just `rowt` with no arguments)
prints a checklist of these steps with the exact next command to run.

That's it. The rest of this README explains how the three-way split works and the
full command set.

> **sing-box is fetched, not hand-installed.** rowt downloads a pinned `sing-box`
> into `~/.config/rowt/bin/` — but that download needs internet **from GitHub**,
> which in China means it must happen *while a working VPN (Shadowrocket) is on*.
> `rowt up` auto-fetches it if it's missing, which is why the common path above
> runs the whole setup (through `rowt up`) with Shadowrocket on, then switches to
> the corp VPN. You can also pre-download explicitly with `rowt fetch [host|vm]`.
>
> For **mode `vm`** the guest can't borrow the host's VPN (it's bridged onto the
> LAN), so `up vm` also fetches the ubuntu image + the linux sing-box into
> `~/.config/rowt/cache/` (if not already there); it then boots from the local
> image and installs sing-box into the guest from that cache — the VM never
> reaches GitHub itself.
>
> The engine itself needs no download: the Homebrew formula bundles the pinned
> sing-box (`pinned_version` in `crates/rowt-cli/src/fetch.rs`) and rowt copies it into place on
> first run. A brew-installed `sing-box` is used only when it is exactly that
> version — rowt refuses 1.14.x as **known-bad**: it spins at 100%+ CPU behind a
> corporate EDR network filter (the filter kills an idle UDP DNS socket 10 s after
> a reply; 1.14's shared DNS reader never notices and retries forever). `rowt status`
> shows an `engine:` line saying which version is running and whether it is the pin.
> Without the bundle and with GitHub blocked: `SINGBOX_TARBALL=/path/to/it rowt fetch host`.
> Other deps (`brew`, `jq`, `curl`) ship with macOS; mode `vm` also
> `brew install`s Lima.

The trick: don't run a second `tun`. `rowt` runs **sing-box on the host as
a rule-router** — a mixed HTTP+SOCKS proxy on `127.0.0.1:7890` — that splits
traffic **three ways**. Because it's a userspace proxy, there's no default-route
war with the corp client.

## Your rules on the iPhone (Shadowrocket)

Shadowrocket on the iPhone can route the same way rowt does on the Mac. rowt
writes your setup out for it:

```sh
rowt config export --to shadowrocket                 # rowt-shadowrocket.conf + rowt-shadowrocket-servers.txt
rowt config export --to shadowrocket --routes-only   # the routing config alone
```

**`rowt-shadowrocket.conf` is the routing**, as a Shadowrocket config:
escape → `PROXY`, block → `REJECT`, corp and hotspot → `DIRECT`. Anything
unlisted goes **direct, bypassing the proxy**: a Shadowrocket config's default
action is its `FINAL` rule, and the export ends the `[Rule]` section with
`FINAL,DIRECT`. The rules come in rowt's own order (Shadowrocket also takes the
first rule that matches), `geosite:` categories are written out in full (bar the
few regex entries some carry: Shadowrocket has no rule for a domain regex, and
the export counts what it leaves out), and `PROXY` means whichever server is
selected in Shadowrocket.

To use it:
1. AirDrop the file to the phone, or save it to iCloud Drive.
2. Open it with Shadowrocket, tap it under Config, and choose Use Config.
3. Set **Global Routing** on Shadowrocket's home screen to **Config**. Config
   follows the file's rules. **Proxy** sends everything through the server and
   ignores the rules, `FINAL` included, and **Direct** proxies nothing.

The export is a snapshot, so export again after changing lanes on the Mac. It
also names your corp domains (as `DIRECT` rules), so keep it off public URLs,
including a public remote-config link.

**`rowt-shadowrocket-servers.txt` is your servers**: each hand-added server as a
share link, followed by your subscription URLs, which Shadowrocket fetches
itself. Every link is checked when it is written by parsing it back, and a
server whose settings no share link can carry exactly is named and left out
rather than exported with those settings missing. Copy the file's text and add it
in Shadowrocket, which imports share links from the clipboard. **It holds
credentials:** the file is owner-only, AirDrop moves it encrypted, and it is worth
deleting once imported. `--routes-only` leaves it out, and `-` prints the
config to stdout (with `--routes-only`).

## Running commands with automatic environment set-up

CLI tools (`claude`, `git`, `npm`, `curl`, …) don't respect the macOS system
proxy — they only honour the `http_proxy` / `https_proxy` / `all_proxy`
environment variables. rowt gives you `rowt-proxy-on` / `rowt-proxy-off` for a
local rowt and `rowt-remote-on <remote-host>` / `rowt-remote-off` for a
tailnet-shared rowt (from `eval "$(rowt shell-init)"`) to set and clear those,
but if you
**hop between networks a lot** — corp VPN, home Wi-Fi, a hotspot, a plane —
or you have **several proxy apps** around (rowt, Shadowrocket, a corp client),
the right value keeps changing, and it's easy to forget which one is live.
Running a command through the wrong (or a stale) proxy env then fails in
confusing ways, and toggling `rowt-proxy-on`/`-off` by hand before every command
gets tedious.

**`rowt run <command> [args…]`** does it for you: it figures out which proxy path
can actually reach the internet *right now*, sets the env accordingly, and runs
your command with it — no manual toggling.

```sh
rowt run claude            # run claude through whatever path reaches the net
rowt run git pull          # a one-off git through the working proxy
rowt run npm install
```

It **probes in order** and uses the first that reaches the target:

1. the proxy already set in your shell (`http(s)_proxy` / `all_proxy`);
2. the **macOS system proxy** (exported as env for this run);
3. **rowt's own port** (`127.0.0.1:7890`) — only when the router is up *and* the
   system proxy is off (the "rowt is on but I don't want it hijacking everything"
   case);
4. **no proxy at all** (direct).

If none of them reach the target, `rowt run` **stops and does not run the
command** (exit 1) — so you never silently launch something into a dead network.

"Reaches the target" means the host actually answered (any `2xx`/`3xx`/`4xx` — a
`200`, a redirect, even a `401`/`404` all prove the path works). The default
target is **`https://www.google.com/`** — a domain that's genuinely blocked on a
restricted network, over **HTTPS** so a captive portal or poisoned DNS can't fake
it. (A CDN connectivity host like `gstatic.com` can stay reachable even when
Google proper is blocked — a false positive — which is why the real domain is
used.) Override with `ROWT_RUN_TARGET` to gate on whatever you actually need,
e.g. an API:

```sh
ROWT_RUN_TARGET=https://api.anthropic.com/ rowt run claude
```

Everything after `run` is the command, so its own flags (`--help`, `-v`, …) pass
straight through; use `rowt help run` for `run`'s own documentation.

### Captive portals (hotel / airplane Wi-Fi)

This is exactly why **"router up, system proxy *off*"** is a first-class mode —
and `rowt run` is built for it. On hotel/airline Wi-Fi you first have to load a
**captive-portal** page and authenticate. If the macOS **system proxy** is
pointed at rowt, that breaks: rowt can't reach the portal, and macOS's own
captive-portal *detection* gets confused, so the auth page never appears. Keeping
the system proxy **off** lets the portal flow work normally.

So the flow is:

1. `rowt down` (or just `rowt proxy off`) so the **system proxy is off** —
   `rowt status` shows `system proxy: No`, and `rowt monitor` shows
   `router: running` + `sys proxy: off`. Keep the router up.
2. Connect to the Wi-Fi and finish the captive-portal login in your browser.
3. Now run the tools that need the tunnel with **`rowt run`** — it routes just
   that command through rowt's port via env, without ever touching the system
   proxy (so it can't re-break the portal). It's captive-portal-aware too: the
   default `https://www.google.com/` target uses HTTPS, so a portal can't fake a
   success — `rowt run` refuses to launch until you've *actually* authenticated
   and the open internet is reachable.

`rowt monitor`'s split of **`router`** (is the tunnel engine up) vs **`sys
proxy`** (is system traffic being pointed at it) makes this mode legible at a
glance.

With `rowt watch install` the dance is automatic: the watchdog probes for a
portal on every tick (resolving the probe host at the Wi-Fi's own DHCP
resolver, where the portal's hijack lives, and re-probing a few times right
after a network change), drops the system proxy when it sees one, **opens the
portal's login page in your browser** (the request the OS made before the drop
died on the proxy, and nothing retries it), and restores the proxy once login
clears. It also writes the portal's **own hostname** into
`~/.config/rowt/log/watch.log`, with the ready-made `rowt hotspot add` line for
it — taken from the redirect, or out of the page itself when the portal answers
inline, following one hop for the venues (Aruba is the common one) that bounce
you through the probe's own address before naming themselves. That is the one
thing you need afterwards and the one thing nothing used to record. Only the
host is logged, never the query string, which carries your MAC and IP.

That still leaves a gap of up to a tick before the page appears, and
it needs the watchdog to be installed and the portal to show up in its probe —
so for venues you keep coming back to, put the portal's hostname in the
**hotspot lane**:

```sh
rowt hotspot add unitedwifi.com      # macOS bypass list gets unitedwifi.com AND *.unitedwifi.com
rowt proxy status                    # the bypass list as macOS holds it
```

Every entry goes on macOS's proxy *bypass* list, so the OS and every
system-proxy app reach the portal directly, proxy on or off — the login page
loads on the first request and there is no race to win. It is not a routing
lane: nothing in it is rendered, an edit refreshes the bypass list instead of
restarting the router, and `corp sync` stops mirroring a venue's DHCP-advertised
domain into the corp lane while it sits here. CLI tools ignore the macOS list;
`rowt proxy env` and `rowt run` export the same entries as `no_proxy` for them.

### Tailnet names (and any other scoped-only zone) — automatic

A tailnet host (`laptop.tail1234.ts.net`) answers at **one** resolver: the
overlay's own, at a CGNAT address like `100.100.100.100`, which macOS registers
as a *scoped* resolver for that zone. Nothing else can answer it — not a public
resolver, and not `/etc/resolv.conf`, which on macOS carries the primary resolver
alone. That is also what sing-box's "system" resolver reads, so such a name fails
in **every** lane, corp included: putting `ts.net` in the corp lane moves the
verdict and changes nothing on the wire.

So rowt does not route those zones — it hands them to the OS, which is the only
thing on the Mac that consults the scoped-resolver table. `corp sync` (every
watchdog tick) detects a zone served only from `100.64/10` and mirrors it into
the hotspot lane's auto-managed block, so macOS keeps those names off the proxy
and resolves them itself; the traffic then takes the overlay's own route, exactly
as the unbound corp lane would have sent it. Nothing to configure, and
`rowt explain laptop.tail1234.ts.net` says `BYPASS` rather than naming a lane.

A zone you have deliberately put in escape, block or corp is left alone — your
rule wins, and the sync tells you that the zone cannot actually resolve there.
One CGNAT resolver alongside a public one is treated as somebody's intranet
(split-horizon with public records), not an overlay, and stays a `corp suggest`
candidate for you to decide.

## Three-way routing

| bucket | list | where it goes | example |
| --- | --- | --- | --- |
| **escape** | `config/escape-domains.txt` | your personal **tunnel** (VLESS, VMess, AnyTLS, hysteria2, Shadowsocks, Trojan or TUIC) | google, youtube, github |
| **corp** | `config/corp-domains.txt` (domains **and** CIDRs) | **into the corp VPN** (via the OS routing table, so the corp client's own routes carry it) | `corp.example.com`, `10.0.0.0/8` |
| **direct** | everything else (the default) | **straight out the physical NIC**, bypassing *both* corp and escape | baidu, the China internet |

How each is enforced inside sing-box:

- **escape** → the VLESS selector (its uplink is bound to the physical NIC / or a VM, per mode).
- **corp** → a `direct` outbound with **no interface binding** — the OS routing table decides, so anything the corp VPN has a route for (internal IPs, its DNS) rides the tunnel. Corp domains also resolve via the **system resolver** (corp DNS) so intranet names resolve.
- **direct** → a `direct` outbound **bound to the physical NIC** (`en0`), resolving via a China DNS (223.5.5.5) over that NIC — no corp-DNS leak, China-optimal IPs.

Unlisted traffic defaults to **direct**; set `ROWT_FINAL=corp` to send the
catch-all through the corp VPN instead. Edit a list then reload:
`rowt reload`.

### Named ports (`rowt port add`)

One rowt can serve clients that want a different default posture than the Mac
itself. A VM, a container or a single app that uses this rowt as its proxy gets
the host's routing: listed names through the tunnel, corp names into the VPN,
and everything else **direct**, resolved by `dns-direct` and leaving from this
machine's own address. For a coding agent in a VM that pulls from ever-new hosts
that is three different failures (a throttled mirror, a slow download, an API
that refuses the region), none of them in its own code; for the engineer at the
keyboard, a full tunnel would be the wrong posture.

`rowt port add 7892 guest --final escape` adds a second local port,
`127.0.0.1:7892` (sing-box inbound `guest-in`), and the VM's forward points at it:

- the **same rules** as `127.0.0.1:7890`, first match wins: block, corp and escape
  names, geosite sets, corp CIDRs and private ranges;
- what **none of them matched** goes where the port's `--final` says. `escape`
  sends it through the tunnel with the **name handed to the far end** — no lookup
  on this machine (the router's `resolve` step for unmatched names on 7890 comes
  after this port's catch-all, so a name never reaches it; a client that dials
  an IP still meets the corp/private ranges). `direct` and `corp` share the
  lookup and only change the catch-all. Without `--final` the port gets main's
  own catch-all.
- `127.0.0.1:7890` is untouched; it is the port named `main`. In `local` mode an
  escape catch-all goes direct as well, since there is no tunnel.

`rowt port rm guest` removes it and `rowt port list` shows every port, main
first. Adding the same row again writes nothing and exits 0 (it still brings the
router onto the port if that is missing), and removing a name that is not there
exits 0 too, so a setup script can run both on every apply; a port
something else holds — even an owner `lsof` cannot show — is refused before
anything is written, by asking sing-box itself to bind it for a moment. `rowt status` prints a line per named port, and `rowt explain <host>`
names one only where it would answer differently from main. The table is
`ports.tsv` in the config dir — per machine, like the mode; not carried by
`config export` — so `render`, the watchdog's re-renders
and `router up` keep it. add/rm re-render and reload a running router in place
(SIGHUP: the same sing-box process, no system-proxy change, and the port is up
when the command returns; open connections on every port are reset by the
reload, as by any restart). A client that resolves names itself and dials the IP
is outside this: rowt sees only the address.

A shell on this Mac can use a named port too: `rowt-proxy-on guest` (from
`rowt shell-init`) points its curl/git/npm/… at `127.0.0.1:7892` instead of
7890, and `rowt-proxy-off` undoes it. `rowt proxy env guest` prints the same
exports for a script to `eval`. An unknown name is an error that sets nothing,
so a typo never leaves the shell on main by accident.

### Whole services via geosite (`geosite:<name>`)

A plain suffix like `google.com` matches `google.com` and `*.google.com` — but
**not** `google.com.hk`, `google.de`, `google.co.jp`, and the ~200 other ccTLDs.
Instead of enumerating them, add a **maintained [sing-geosite](https://github.com/SagerNet/sing-geosite)
category** to any lane file with a `geosite:` line:

```
# config/escape-domains.txt
geosite:google        # all Google domains (search, gmail, youtube, gstatic, …), all ccTLDs
geosite:telegram
api.anthropic.com     # normal suffixes still work alongside
```

It's fetched + cached (`rowt fetch host`, or automatically on the next `up`) and
rendered as a sing-box `rule_set` for that lane — the same mechanism the block lane
already uses for the ad/tracker set. It sits **after** your hand suffixes (an explicit
entry still wins) and before the ad-block set. Supported in the **escape** and
**block** lanes (block a whole service with `geosite:tiktok`); **not** corp, which
routes internal domains/CIDRs. A category that isn't cached yet is skipped with a
warning until you `rowt fetch host`.

`geosite:` is always an **explicit, deliberate** choice — rowt never swaps a specific
domain for a whole-service category behind your back. As a convenience, adding a
plain domain *shows* (does not apply) any categories that also cover it, so you can
opt in if you want:

```
$ rowt escape add cloudfront.net
  added: cloudfront.net
    cloudfront.net is also covered by these geosite categories — add a whole service if you want:
        rowt escape add geosite:amazon
```

A specific domain always beats a `geosite:` rule (suffix rules are matched first),
so keeping individual domains alongside a broad category is safe and deterministic.
To take a few names *out* of a set, put them in the **direct** lane:
`geosite:github` lists npm's domains, and the shipped direct list
(`npmjs.org`, `npmjs.com`, `npm.community`) sends npm straight out while the rest of
GitHub stays on escape. `rowt direct add <domain>` does the same for any other name.

Fixing the tunnel-uplink problem (so escape traffic doesn't get swallowed by the
corp tunnel) is done two ways, picked automatically by `probe`:

| mode | how the uplink escapes | when |
| --- | --- | --- |
| **host** | VLESS outbound with `bind_interface=<physical NIC>` — forced out the physical interface | corp enforces via **routes** (common). Compact, no VM, works while travelling. |
| **vm** | a **bridged Lima VM** runs the tunnel; the host forwards escape traffic to it over SOCKS. The VM has its own network stack. | corp enforces via a **packet filter** and `bind_interface` can't bypass it. |

In both modes the system-proxy target stays `127.0.0.1:7890`; only the `escape`
outbound differs (direct VLESS vs. SOCKS→VM), so switching modes is transparent.

## Install

**Homebrew** (recommended):
```sh
brew install tanghong123/tap/rowt
```

**From source** (needs Rust; `brew install rust`):
```sh
cargo build --release -p rowt-cli
./install.sh          # copies to ~/.local/share/rowt, symlinks ~/.local/bin/rowt
rowt version
```

### rowt is written in Rust

`rowt` is `rowt-rs`, the Rust CLI in `crates/`. The `rowt` on your PATH is a
small front door that finds the `rowt-rs` installed with it and hands it the
command line. Until 3.12.0 rowt was a bash script with Python helpers, and
`rowt-rs` began as its port; from 3.9.0 it answered every command, and 3.12.0
deleted the shell (it is in git history, at tag `v3.11.4`). `ROWT_IMPL=bash`
does nothing now: if your terminal or watchdog still sets it, `rowt-rs` answers
anyway, and on a terminal it adds a note that the setting can go.

The port was checked command by command against the shell — stdout, exit
status, the config tree with file modes, the argv trace and the audit log —
over 700 cases, and what the shell answered is kept under `tests/parity/` as
the reference the tests still compare with.

The installer is **version-guarded**: re-running it does nothing if the installed
copy is the same or newer than the source (`--force` overrides; `--uninstall`
removes it). `--prefix DIR` / `--bindir DIR` change the locations. You can also
just run it in place from the repo as `./bin/rowt` without installing, once
`cargo build --release -p rowt-cli` has built it.

## Quick start

```sh
# one or more servers (vless://, vmess://, anytls://, hysteria2:// / hy2://,
# ss://, trojan://, tuic://)…
./bin/rowt server add 'vless://<uuid>@host:port?security=reality&sni=...&pbk=...&sid=...#JP' \
                       'anytls://<pass>@host2:port?sni=...#US' \
                       'hysteria2://<pass>@host3:443?sni=...&insecure=0#SG' \
                       'ss://<base64 of method:password>@host4:8388#HK'
# …a subscription link (add several with --add)…
./bin/rowt sub add 'https://example.com/sub/xxxxx'
# …or migrate straight from Shadowrocket (see below):
./bin/rowt server import

# with the CORP VPN connected:
./bin/rowt up
```

**Shadowsocks, Trojan and TUIC.** An `ss://` link can be any of the three
shapes in circulation: SIP002 (`base64(method:password)@host:port`), SIP022's
plaintext form that carries 2022-blake3 keys, or the legacy all-base64 one. A
`plugin=` of `obfs-local` / `simple-obfs` or `v2ray-plugin` is kept; those are
the two plugins sing-box builds in. `trojan://` takes VLESS's `security`/`type`
parameters (TLS unless `security=none`), and `tuic://` is v5
(`uuid:password@host`), offering h3 when the link names no ALPN.

A `hysteria2://` link's **certificate pin** (`pinSHA256`, which Hysteria 2's own
docs recommend beside `insecure=1` for a self-signed server; Shadowrocket keeps
it as `hpkp`, Clash as `fingerprint`) **is kept.** sing-box pins a server's
public key (`tls.certificate_public_key_sha256`) and has no field for a
certificate hash, so `server add` and `server import --apply` fetch the
server's certificate once over QUIC, **refuse the server if its SHA-256 differs
from the pin**, and record the public-key hash — which sing-box then checks on
every connection, `insecure` or not. The fetch needs a QUIC-capable `openssl`:
Homebrew's `openssl@3` (the formula depends on it; macOS's own LibreSSL cannot
speak QUIC; `ROWT_OPENSSL=/path` names one by hand). Without one, or when the
server cannot be reached within `ROWT_PIN_TIMEOUT` seconds (10), or when it
sits behind Salamander obfs, the server is **refused with the reason** rather
than added unpinned — retry when it is reachable. A pinned link inside a
subscription is not fetched (a `note:` says so and the pin is not kept), and
`config export` reports a pinned server as not exported, since no share link
carries a public-key pin.

A server the pinned sing-box would refuse is **skipped with a warning when it
is added**, not saved: an unknown cipher, a 2022 key of the wrong length, another
plugin (`shadow-tls`, `kcptun`, …), or a malformed TUIC uuid. Saved, it would
fail `sing-box check` for the whole config, and every render with it, until
removed by hand. WireGuard and ShadowTLS servers are not supported: sing-box runs
them as an endpoint and as a pair of chained outbounds, which the config rowt
renders does not express, and neither serves what rowt is for (WireGuard is poor
at crossing a firewall on its own; ShadowTLS only wraps a self-hosted
Shadowsocks).

### Import from another client (Shadowrocket / Clash Verge / V2Box / FlClash)

`server import` reads a proxy client you already use and writes a **source-independent,
editable review file** (`~/.config/rowt/import-review.json`). Delete the entries you
don't want (stale servers/subs), then apply — `--apply` doesn't care which source it
came from:

```sh
./bin/rowt server import                        # from Shadowrocket (default)
./bin/rowt server import --from clash-verge      # …or Clash Verge Rev
./bin/rowt server import --from v2box            # …or V2Box
./bin/rowt server import --from flclash          # …or FlClash
$EDITOR ~/.config/rowt/import-review.json
./bin/rowt server import --apply    # import what remains; fetches the subs fresh
```

Each source contributes its **servers** (only the protocols rowt speaks — VLESS /
VMess / AnyTLS / hysteria2 / Shadowsocks / Trojan / TUIC; others are counted as
skipped) and, where it has them, its **subscription URLs** (added to `subs.txt` so they stay auto-updating — e.g. a
Clash Verge *remote* profile). Clash sources need [`yq`](https://github.com/mikefarah/yq)
(`brew install yq`); V2Box is read from its local database. The apps don't need to be
running — rowt reads their on-disk config. Shadowrocket is read from the server store in
its app container or, when that one can't be opened, from the copy it keeps in iCloud
Drive; an older and a newer version of the app write these in two layouts, and both are
read.

Anything you **already have is skipped** and reported: servers are matched by
*identity* (address / port / credentials — **not** name), so importing the same node
under a different name (say `Elm` when you already have `Hong-Server`) won't create a
duplicate; and a **subscription URL already in `subs.txt`** is skipped too (matched
ignoring a display-only `name=` param). `import --apply` is source-independent: it
applies whatever's in the review file, regardless of which client it came from.

VLESS, VMess, Trojan, TUIC, AnyTLS, Shadowsocks and Hysteria2 servers import
(Shadowsocks with its simple-obfs setting, Hysteria2 with its Salamander obfs,
VLESS, Trojan and VMess with a WebSocket or gRPC transport, TUIC with its UDP
relay mode). Other protocols, a Shadowsocks server chained through another, a
VLESS, Trojan or VMess entry with a transport other than those two, and a
Shadowsocks or Hysteria2 entry with a plugin or an SSR-style proto set are not
imported: the line after
the import's summary names them by protocol (`not imported: WireGuard (1)`), and
the review file counts them under `skipped`. For one you need, export its share
link from the app and `rowt server add` it. A Hysteria2 entry's `pluginParam`
is not read; when it holds settings, a `note:` on stderr says so. Its
certificate pin (`hpkp`) rides in the review file as `_pin_sha256`, which
`--apply` consumes the way `server add` consumes a link's `pinSHA256`: it
fetches the server's certificate, checks it against the pin and records the
public key, or refuses that server with the reason (see the pin paragraph
above). Like `_source`, the key never reaches sing-box. `PROXY`-rule domains
are merged into your escape list.

### Removing servers / subscriptions

```sh
./bin/rowt server rm <tag>   # remove a manual server (or `server clear`)
./bin/rowt sub               # list subscriptions (numbered)
./bin/rowt sub rm <n>        # remove a subscription (or `sub clear`)
```

A server that came from a subscription is removed by dropping that subscription
(individually-dead nodes are auto-avoided by `use auto`).

### Re-importing a server list (`--replace`)

An import only ever **adds**. When a list you import again has dropped some
servers — say a provider moved its entry points and your list now names them
by domain instead of by address — add `--replace`:

```sh
./bin/rowt server import --replace servers.json   # a `server dump` file
./bin/rowt server import --apply --replace         # a review file
```

Before merging, it drops the manual servers that the last import **from the
same source** brought in. A dump's source is its file name (`file:servers.json`);
a review file's is each entry's `_source` (`shadowrocket`, `clash-verge`, …).
A server another source also brought in stays, and one you added by hand with
`server add` is never dropped. Which import brought in which server is kept in
`~/.config/rowt/manual-sources.tsv` (source, tag, type:server:port — no
credentials); `server rm` and `server clear` keep it current. An import from
before this file existed recorded nothing, so the first `--replace` from that
source only adds; it says so, and that `rowt server clear` (every manual server)
followed by the import starts clean.

`up` runs `probe` (chooses host/vm), brings up the VM if needed, renders the
configs, starts the router, and points the macOS system proxy at it. Then edit
which sites escape and reload:

```sh
$EDITOR config/escape-domains.txt
./bin/rowt reload
```

## Multiple servers & switching

Every configured server (whatever its protocol, from manual imports and/or
subscriptions) is a member of a sing-box **selector** group named `escape`.

```sh
./bin/rowt server          # list servers; * marks the live one
./bin/rowt ping            # parallel latency test (router must run)
./bin/rowt use JP          # pin a specific server (manual — the default)
./bin/rowt use tokyo-1 --failover   # keep it as the preference; leave it when dead, back when it answers
./bin/rowt use best        # let rowt pick the fastest, by median latency
./bin/rowt use auto        # or sing-box's own auto-selection
./bin/rowt use auto --every 3m   # …re-testing every server every 3 minutes
```

**Manual is the default** (`use <tag>`): a plain selector that **never
health-checks its members**, so a flaky or dead subscription server just sits
idle and can't spin the CPU. Use `ping` to find a good one, then pin it —
switching between pinned servers is live via sing-box's Clash API.

`use best` lets **rowt** pick. Each server is measured as the **median of three**
delay samples, kept in `latency.tsv` (shared with `rowt ping` and the monitor),
and the watchdog re-measures every `ROWT_BEST_INTERVAL` (default 600 s) — at
once when the server in use stops answering. It keeps the current server unless
another's median beats it by more than `ROWT_BEST_TOLERANCE` (default 50 ms,
sing-box's own urltest default), so one slow or failed sample can no longer cause
a switch, and each switch is in the audit log with both medians. The selector
stays a plain one, so switching is live; it needs the watchdog
(`rowt watch install`) to keep re-picking.

`use auto` switches to sing-box's `urltest`, which auto-picks the fastest **live**
server by its own **single** samples and re-tests every server each round.
`use auto --every 3m` sets how often a round runs (30s to 30m) and keeps it in
state, so every later render, reload and watchdog reload uses it; without it the
round is 20 minutes, and `ROWT_AUTO_INTERVAL` overrides either while it is set;
`use auto --every default` forgets the saved interval. A round moves the pick
only to a server at least `ROWT_AUTO_TOLERANCE` ms faster (default 100; sing-box's
own is 50), so a short `--every` does not flap on one sample's noise.
Toggling to or from auto, or a new `--every`, re-renders and restarts (the
urltest appears/disappears, and sing-box reads its interval only at start); a
`use auto` that changes nothing leaves the router running.

A round is how `urltest` re-picks for speed. It is not how it leaves a server
that died: a connection through the pick that fails only deletes the pick's
figure, and the group keeps dialing it until the next round. So while the router
runs in `auto`, a small **failover follower** (`watch follow`, started and
stopped with the router) asks the clash API every 15 s whether the pick still
has a figure; when it has none — a failed connection, a failed watchdog probe —
it asks the group to re-test at once, which tests only the servers without a
fresh figure and moves to a live one. A dead pick is left within one check
period plus the re-test, well inside a minute, whatever `--every` is. Each move
is in `watch.log` and the audit log; `rowt status` shows the server auto is on,
the interval and its source, the follower, and the last switch.
`ROWT_AUTO_FOLLOW=0` turns the follower off; `ROWT_AUTO_FOLLOW_EVERY` sets its
period in seconds (both reach the watchdog's agent, like the other `ROWT_*`
settings). A router an older rowt started, before there was a follower, gets one at its
next reload.

`use <tag> --failover` keeps a pinned server as the **preference** and lets the
same follower leave it when it is dead and come back when it answers. A plain
selector never tests its members, so here the follower tests the pin itself:
every 15 s a delay test through it (the watchdog's probe, one try); when the
pin stops answering it moves the selector live to the first other server that
answers (back-off 30 s doubling to 10 min while none does, and the pin is
re-tested every round regardless); when the pin answers again it moves back.
A dead pin costs one probe timeout per round, and a sweep tests the others one
after another, so a round can stretch to a minute with several dead servers
before the back-off takes over. Each move is in `watch.log` and the audit log;
`rowt status` shows the preference, the server in use when it differs, and the
last move. A plain `use <tag>`, `use auto` or `use best` ends it. With every
server dead the follower stays on the pin and says so, and the watchdog holds
rather than reloading onto it (above).

When the pick changes, connections already open on the old server stay on it.
After a failover those hang until the app gives up on them;
`ROWT_AUTO_INTERRUPT=1` makes a switch close them, so apps reconnect through the
new pick at once. It is off by default because it also cuts healthy connections
when a round moves the pick only for speed; `rowt status` says when it is on.

### What `rowt status` knows about the escape lane

`rowt status` is **passive**: its `escape:` block comes from what rowt itself
last observed, not from a fetch of its own. The watchdog records each probe
(`~/.config/rowt/watch.last`: the stamp, what it probed, ok / slow / fail /
offline, the delay, when the lane was last seen ok, since when it has been ok
or failing) and the follower records each round (`follow.last`); `status`
reads the fresher of the two — fresh is within three watchdog intervals, six
minutes by default — and gives one of five words, with a reason:

| word | it means |
|---|---|
| `ok` | the lane answered its last probe |
| `degraded` | the probe is failing but the watchdog has not reached its limit (`probe-failing`), or only the patient probe answered (`slow`) |
| `holding` | the pinned server is dead and the watchdog holds instead of reloading (`pinned-dead`; the row names the remedy) |
| `down` | the streak reached the limit (`probe-failed`), no server answered the follower (`all-dead`), the NIC had no address (`offline`), the router is stopped, or a captive portal holds the proxy off |
| `unknown` | local mode (no tunnel), or nothing observed and no probe possible |

When nothing fresh was observed — no watchdog, a box just up, a stale record —
`status` makes one try of the watchdog's delay test itself, at once, and says
so (`probed now:`); the answer is reported, never recorded. `rowt status --probe` makes
that probe regardless and brings back the live `via proxy:` fetch through the
proxy and, when it fails, the `uplink:` verdict. `members:` lists each server's
last delay test: `83 ms at HH:MM:SS` as the clash API remembers it, `no answer
at HH:MM:SS` for a server that failed its last test (sing-box's API forgets a
server's history when a test fails, so this comes from the watchdog's latency
table), and `untested` only for a server never tested.

`rowt status --json` prints the same facts as one JSON object with a stable,
versioned schema (`"schema": 1`, additive changes only, never the clash secret,
no server addresses), for agents and fleet checks: `.escape.state` is the word
above, `.escape.reason` why, `.escape.since` from when, `.escape.active` the
server in use, `.escape.preferred` the pin, `.escape.servers` the members. It
needs no sudo, no TTY and no network when a record is fresh, answers in about
a second, and exits 0 whenever it could report. The keys are documented in the
skill, `skills/rowt/references/status-json.md`.

### Escape servers named by domain

When a server is named by a domain (`entry.example.com`, not an address), rowt
resolves that name itself before sing-box dials it — over DoH, asking **both**
AliDNS (`223.5.5.5`) and DNSPod (`1.12.12.12`) and comparing what they say:

- It **refuses**, by category, answers no public server has — private,
  loopback, link-local and CGNAT addresses, the reserved and multicast blocks,
  and `198.18.0.0/15`, the fake-IP range other proxy clients' DNS hands out. A
  refused answer counts as no answer.
- When the sources **agree** (or only one of them answers), that answer is used —
  unless it differs from the last good address. Then it must first pass the
  probe below: one resolver left alone by a network that blocks the other, or
  both behind a network that intercepts TLS, is not taken on its word. A real
  move passes once and is followed; a failed probe keeps the last good address.
- When they **disagree**, no one source is believed: a hijack can answer with an
  ordinary public address that no category catches. Each candidate address is
  put to the delay test **through the server itself** — a copy of the server's
  outbound dialing that address fetches `generate_204`, as the watchdog's probe
  does — and an address is used only when it alone passes. Otherwise the last
  good address stays; with none, the system resolver's answer, if it is not
  refused (used, never trusted: it never becomes the last good address); with
  nothing trustworthy, that server is not used.

The answer sing-box is given goes to `~/.config/rowt/escape-hosts`, which
sing-box reads live: when a provider moves its entry points, the watchdog's next
check (every 5 minutes) follows them with no restart. The probe runs only for a
name the sources disagree on: one short-lived `sing-box tools fetch` per
candidate address, all at once — one connection to that address and one fetch
through it — capped at `ROWT_HEALTH_TIMEOUT` + 2 seconds (10 s). A refresh with
no disagreement costs two DoH queries per name and opens nothing else.
`rowt status` lists every refusal and every disagreement (`escape dns:`), and
`watch.log` says each as it happens. Knobs, in `~/.config/rowt/escape-dns.txt`:

```
refuse 192.0.2.0/24             # a sinkhole seen on THIS box: never use it here
allow entry.example.com 203.0.113.0/24   # this name: only answers inside these
doh https://223.5.5.5/resolve https://1.12.12.12/dns-query   # the DoH sources (JSON API)
off                             # resolve server names the old way (dns-direct)
```

`refuse` is a local, per-box override; rowt ships no addresses in it. A server
that really does live on a private or CGNAT address behind a name (a box on your
LAN or tailnet) is refused by default: give it an address literal, an `allow`
line, or turn the check `off`. Only IPv4 is checked; a name with no A record
keeps the old resolver. In `vm` mode the servers live in the VM, which this does
not reach. An answer is asked for again once it is older than
`ROWT_ESCAPE_DNS_MAX_AGE` seconds (300); `ROWT_ESCAPE_DNS_MAX_AGE=0 rowt render`
asks now.

## Do apps need proxy config?

Mostly **no**. `rowt proxy on` sets the macOS **system proxy** (SOCKS +
HTTP + HTTPS) to `127.0.0.1:7890`, and GUI apps that honour it (Safari, Chrome,
most Electron apps) just work — the app sends *all* its traffic to the one
proxy and sing-box decides escape/corp/direct per destination. The app never
needs to know about the three buckets.

Exceptions:

- **Terminal / CLI tools** (`curl`, `git`, `npm`, …) ignore the macOS system
  proxy. Point them at the router with env vars:
  ```sh
  eval "$(./bin/rowt proxy env)"      # sets http_proxy/https_proxy/all_proxy
  eval "$(./bin/rowt proxy env --off)"  # unset them
  ```
- **Apps with their own proxy setting** (some browsers/extensions): set them to
  SOCKS5 `127.0.0.1:7890` (or HTTP `127.0.0.1:7890`).
- **Apps that bypass proxies entirely** aren't routed by escape; they follow the
  OS (i.e. the corp VPN / direct) as usual.

### When a full VPN (Shadowrocket-direct) would serve you better

escape only routes what reaches its **proxy** — great for web browsers and normal
apps, but a proxy can't catch everything a full packet tunnel does. You'd be
better off with a full tunnel when you need to route:

- **Games** and other UDP-heavy apps,
- **Voice/video calls** (Zoom, Teams, WhatsApp/Telegram calls), WebRTC, QUIC/HTTP3,
- **Torrents / P2P**, mail clients, or other non-HTTP protocols,
- **Apps that ignore proxy settings** entirely.

The catch is that a full tunnel (Shadowrocket-direct) is exactly what **conflicts
with the corp VPN** — that's why this tool exists. So the trade is: *escape =
coexists with corp, covers proxy-aware apps; Shadowrocket-direct = covers
everything, but can't run next to the corp client.* If you need full coverage for
one app, mode `vm` is the middle path (point that app/device at the VM).

See **[DESIGN.md](DESIGN.md)** for the full packet- and DNS-level walkthrough of
how routing works with the corp VPN on, and a Shadowrocket→escape mapping table.

## Diagnosing what a site needs

The default policy is **direct**, but web apps quietly reach out to domains that
may be blocked or need the tunnel — and it's rarely obvious which. Two read-only
tools tell you exactly what's happening, so you can move *just those* domains into
`escape` (or `corp`) instead of tunnelling everything. (Both read live state; the
per-lane error capture needs the router running, i.e. after `rowt up`.)

**What's flowing right now — `rowt connections`.** A live snapshot of active
connections, aggregated by host, showing which lane each is on, bytes up/down, and
the rule that matched. This is the only view that shows **successful** traffic:

```
$ rowt connections
13 active connections:  escape=7  direct=6
  escape  api.anthropic.com:443     2× ↑35.7M  ↓160K   domain_suffix
  escape  claude.ai:443             1× ↑31K    ↓13K    domain_suffix
  direct  gateway.icloud.com:443    1× ↑5K     ↓5K     final
  …
```

`rowt connections escape` filters to one lane; `rowt connections -w` refreshes
every 2s (Ctrl-C to stop).

**What's failing — `rowt <lane> errors [period]`.** sing-box runs quietly (warn
level), so it only logs *failed/refused* connections. The router sorts those per
lane into `~/.config/rowt/log/lane-<lane>.log` (`timestamp⇥domain⇥reason`, then
`⇥port` — `main` or a named port's name — while a named port exists), and
`errors` summarizes them by domain, categorizing the reason:

```
$ rowt direct errors 10m
direct lane — 12 failed connection(s) in the last 10m, across 3 domain(s):
        8  timeout  rr1.googlevideo.com
        3  reset    x.com
        1  dns      gateway.icloud.com
  → tunnel the real ones: rowt escape add <domain>  (timeout/reset/refused ⇒ likely blocked; dns ⇒ often transient)
```

- `timeout` / `reset` / `refused` ⇒ the site is almost certainly **blocked** — a prime escape candidate.
- `dns` ⇒ usually a transient resolver blip, not a routing problem.

Because only failures are logged, an **empty** `escape errors` means that lane had
*no errors* — **not** that it carried no traffic (for that, use `connections`).
Periods take minute granularity — `5m 10m 1h 24h 7d all` (default 10m; `block
errors` defaults to 24h). `rowt <lane> log` live-tails the raw log. All these logs
rotate automatically (bounded disk, 9 generations kept).

**The workflow — find and fix a misbehaving app** (keeping the default DIRECT):

```sh
# 1. reproduce the problem with the app on the default policy, then:
rowt direct errors 10m               # which domains couldn't be reached directly
# 2. tunnel the blocked ones (timeout/reset/refused):
rowt escape add googlevideo.com x.com     # or 'rowt corp add <host>' for an intranet name
#    editing a lane auto-reloads the router
# 3. confirm the new routing:
rowt explain rr1.googlevideo.com     # -> escape (explains which rule matched)
rowt connections escape              # watch them actually flow through escape
```

`rowt explain <domain>` explains the lane any destination *would* take and why,
without hitting the site — handy for sanity-checking a change. And `rowt block
errors [period]` (default 24h) shows what the ad/telemetry sinkhole refused, so you
can spot a chatty tracker or confirm the block lane is doing its job.

## Commands

Commands are grouped by noun. `rowt help` prints the full list, annotated by how
often you'll reach for each (**●** everyday · **◐** occasional · **○** advanced).
Every command has detailed help: `rowt <command> --help` (or `rowt help <command>`).

**Lifecycle**

| command | what it does |
| --- | --- |
| `onboard` | guided getting-started checklist — shows how far you are and the exact next command. `rowt` with no args shows it too. |
| `doctor [api-host]` | what's **around** rowt that decides whether setup goes smoothly: who holds ports 7890/9090 (a Clash client usually does), other proxy/VPN software and who owns the default route, a PAC or WPAD that would bypass rowt, what answers over the physical NIC vs through rowt (Google, GitHub, and the API host of the agent driving setup — default `api.anthropic.com`), whether the proxy can be written without a password, and which clients can be imported. Ends with FLAGS that the `rowt` agent skill acts on. Read-only. |
| `up [host\|vm\|local] [--force]` | ensure sing-box → probe (if no mode) → render → start router → proxy on. `local` = no tunnel at all, for when you are already outside the censored network: the escape lane's rules retarget to `direct` (keeping their precedence over broader block entries), block/corp/direct are unchanged, and no server is needed. A bare `up` chooses it when the `ROWT_GFW_CANARIES` answer over the physical NIC. Idempotent (no-op if already up), except vm mode re-detects the VM's DHCP IP and re-wires if it moved; `--force` does a full rebuild. Switching to host mode powers the VM down. |
| `down` | tear everything down: system proxy off, **kill sing-box** (incl. strays), VM down. |
| `restart` | bounce the tunnel in place (host or vm, whichever is active) — no re-render, no proxy change. Use if sing-box is stuck/high-CPU. |
| `reload` | re-detect the network interface, re-render, restart, re-apply the proxy — run after switching Wi-Fi ↔ wired ↔ hotspot. |
| `watch <install\|uninstall\|status>` | install/remove a LaunchAgent that (a) runs `reload` on every network change (debounced; a no-op when neither the interface nor the active-service proxy moved) and (b) on a timer **probes the escape tunnel** and auto-recovers it — a *wedged* tunnel (router up, not carrying traffic; 3 failed probes) or a *crashed* one (router down while your intent is up, same boot), via `reload`, cooldown-gated and verified by a re-probe — and **held off** while the network itself reaches nothing (its own unproxied probe failing), since no reload fixes an uplink; `watch.log` then says what the NIC and its gateway answered, in the words of `rowt status`'s `uplink:` line. Likewise held off when the **pinned server itself is dead** (`use <tag>`, and a direct TCP connect from the NIC to it fails): a reload would land on the same dead server, so the watchdog says so once (`watch.log`, `audit`, an `escape:` row in `status`) and points at `rowt use auto`, which fails over by itself. It also runs once at **login**, and after a reboot **brings rowt back as it was**: if rowt was up before it (no `rowt down` since), the router starts again in the same mode with the same server choice and ports, and the system proxy goes back on only if it was on (vm mode stays down: `rowt up vm`). If rowt was down or never set up, nothing starts, and a system proxy still set to `127.0.0.1:7890` is cleared, so the network isn't left pointing at a dead port. `install` also adds a scoped passwordless-sudo rule for the `networksetup` proxy toggles (so a Wi-Fi↔Ethernet switch doesn't prompt); `uninstall` removes both. Recoveries are recorded in `audit`. It further (c) restarts a router that is **up and answering but spinning** — high CPU with no traffic — which the liveness probe alone cannot see, (d) **re-syncs its own agent plist** when that plist was written by an older rowt, and (e) after an **upgrade** whose rowt renders a different config than the running router's, **reloads once at a quiet moment** — within 10 minutes of the Mac waking from a sleep of 5 minutes or more, or once the router has moved under 2048 B/s for 10 minutes (`ROWT_RELOAD_QUIET_BPS`) — and waits for one of those however long it takes; until then `status` shows an `upgrade:` line (`status --json`: `config.upgrade_reload`). `status` reports a stale agent instead of just `LOADED`. |
| `status [--json] [--probe]` | mode, servers, proxy state, the escape lane's health (`escape:`, from the watchdog's and the follower's last records; `--probe` fetches live) **and config validity** — rowt itself; `--json` is the same as one object, schema 1 (`skills/rowt/references/status-json.md`). Its `corp lane:` line says which tunnel rowt would route corp traffic into, and is **not a VPN health check**: a corp tunnel exists throughout exactly the outages that matter. For the VPN's health it shows a dedicated checker's verdict when one is published — corp-route's `<epoch> <ok\|fail\|down\|untested> <id>` file (`ROWT_CORP_HEALTH`), "no opinion" once older than `ROWT_CORP_HEALTH_STALE` (300 s) — and otherwise says the VPN's health is not rowt's to judge. `rowt doctor` prints the same line as its `corp` row. |
| `explain <domain\|ip>` | explain which lane a destination takes — `escape` (proxy), `corp` (into the corp VPN), `block`, or `direct` (pass-through) — and which rule matched. Mirrors the real routing: a `--domain` (whole-host) entry wins outright, else hand-list domain suffixes win by **longest match** across all four hand lists (the direct lane's included), then the cached `geosite:` rule-sets in the order the router checks them (the escape lane's, the block lane's, the ad set), asked through sing-box's own `rule-set match`, so a name only a set lists — `registry.npmjs.org`, which `geosite:github` carries — shows that set's lane; then — for a name no rule matched, when the final route is direct — the address the router resolves it to at its own resolver, checked against the corp CIDRs and the private/overlay ranges (a hit routes it corp), then final. A name that resolver cannot answer gets a note with both hand fixes (`corp add` for an intranet name, `hotspot add` for an overlay zone only the OS resolves); a set sing-box could not read (also on a hit, when that set comes first), or one a lane names that is not cached (so the router skips it until `fetch host` and a reload), gets a note too. Adds a live HTTP check if the router is running. (`route` still works as a hidden alias.) |
| `report` | full offline diagnostic (deps, configs, per-server reachability, DNS, through-proxy tests, log + audit tail) → `~/.config/rowt/diag-*.txt`, **secrets masked**, for sharing. |
| `audit [-n N\|all\|path\|clear]` | the **mutation trail** — one line per state-changing op, whether you ran it or the `watch` agent did, with `BEGIN`/`END`/`ABORT`, timing, and a `by=<parent>(<tty>)` field that says whether it was hands-on (`by=zsh`) or the watchdog (`by=launchd`). `BEGIN` is written before the work, so even a command that hangs leaves a trace. Read-only commands aren't recorded. Every **lane membership change** is in it too, as `LANE <from> -> <to> (<n>): <entries>` — an add, an `rm`, every entry of an `import`, a monitor route, a `corp sync` — and an edit made to a lane file outside rowt is logged as `outside rowt` at the next command or watchdog tick. `none` means "in no lane" and `direct` the direct lane (a line from before rowt had a direct lane says `direct` for "in no lane"); entries are written exactly as in the lane file, so reversing a line is `rowt <lane> add|rm` of the same text. → `~/.config/rowt/log/audit.log`. |
| `metrics [status\|top\|path\|query]` | **per-domain traffic history** — a `collector` sidecar records bytes in/out per domain/lane/port into a tiered SQLite store (5s → 1y). `status` shows liveness; `top [secs]` the heaviest domains; `path` the store path + schema; `query "<SQL>"` a read-only SQL passthrough. Surfaced interactively in `monitor` via the `v` flip. See [Traffic metrics](#traffic-metrics). |
| `config [list\|export\|import]` | **back up / move the whole setup** to another machine — or, with `export --to shadowrocket`, hand it to Shadowrocket on your iPhone (see [Your rules on the iPhone](#your-rules-on-the-iphone-shadowrocket)). `export [--no-servers]` bundles the source-of-truth files (server pool, subscriptions, escape/corp/block/direct/hotspot lane rules, `escape-dns.txt`, `manual-sources.tsv`) into a `.tgz`, with the server choice (`selection.txt`: the pin and its `--failover`, or `auto` with its `--every`, or `best`) — `--no-servers` omits the pool, those two and the choice (they name servers), so the lane rules are safe to share or commit. `import <file>` **merges** the bundle's lane lists into yours by default (union, deduped, single-lane; entries the bundle would pull into another lane are listed and confirmed first) and leaves your server pool and choice as-is; `--replace` overwrites the matching files instead — a whole-bundle restore — and takes the bundle's server choice when its pool holds that server (a bundle from an older rowt has none: a Mac with no choice then starts on `auto`, and the import says so). Either re-renders after. Skips the machine-specific `host.json`/the rest of `state`/binary — those regenerate via `render`/`up`. Bundle holds credentials: move it encrypted. |
| `monitor` | **full-screen TUI** (`htop`-style) — the live view of everything at once: connections + throughput, errors/blocked over a rolling window, and server health, plus confirmed, reversible controls (server switch, lane routing, proxy toggle). See [Monitor (TUI)](#monitor-tui). |
| `run <command> [args…]` | run a command through whatever proxy path actually reaches the internet — probes, in order, the current shell proxy env → the macOS system proxy → rowt's port (if the router is up and the system proxy is off) → direct, and execs the command with the first where the target host answers (default `https://www.google.com/`; override `ROWT_RUN_TARGET`). Aborts without running if none work. Handy for CLI tools (`claude`, `git`, `npm`…) that ignore the system proxy: `rowt run claude`. |

**Servers & selection**

| command | what it does |
| --- | --- |
| `server list` | list servers (`*` = active). |
| `server add '<vless://\|vmess://\|anytls://\|hysteria2://\|ss://\|trojan://\|tuic://…>' [more…]` | add manual server(s) from link(s), deduped. |
| `server rm <tag>` / `server clear` | remove a manual server / clear all manual. |
| `server import [--from shadowrocket\|clash-verge\|v2box\|flclash] [--apply [--replace]]` | import servers **and** subs from another client via an editable, source-independent review file. |
| `server import [--replace] <file.json>` | add the manual servers in a `server dump` (round-trips). `--replace` first drops what the last import from the same source brought in (see *Re-importing a server list*). |
| `server dump [file]` | export the manual servers as JSON (backup; has secrets). Subscription servers come from their subs — use `sub dump`. |
| `sub list\|add <url>\|rm <n>\|update\|clear` | manage subscriptions. |
| `sub import [--apply]` | same as `server import` (Shadowrocket). |
| `sub import <file>` | restore subscriptions from a `sub dump` (round-trips). |
| `sub dump [file]` | export the subscription URLs (one per line). |
| `use <tag>` / `use best` / `use auto [--every D]` | pin a server (manual, nothing probed); let rowt pick by median latency, re-checked by the watchdog (`best`); or sing-box's urltest (`auto`), re-testing every D (saved; default 20m), with a follower that leaves a dead pick within a minute. |
| `port add <N> <name> [--final escape\|direct\|corp]` / `port rm <name>` / `port list` | named extra ports for the clients on them (a VM, a container, one app): the same rules as main (7890), each with its own catch-all; `--final escape` tunnels unmatched traffic with the name resolved at the far end. |
| `ping [tag]` | **parallel** latency test through the tunnel (fastest first, `*`=active). Each server is sampled **three times** and the **median** is shown — the same figure `rowt monitor` shows (two answers give their mean, one gives itself). With no answer the row says which kind: `no answer in 8s` when every try ran out of time (a slow link reads exactly like a dead server, so it says nothing about which; raise `ROWT_PING_TIMEOUT`), `unreachable` when a try failed outright. One sample over a lossy link spikes or fails on its own. `auto` still switches on sing-box's own figure, the latest single sample. `ROWT_PING_URL` (default Google's `generate_204`) / `ROWT_PING_TIMEOUT` (8s per sample). |
| `probe` | with corp VPN up, test all servers (default route vs physical NIC) and pick `host` or `vm`. |

**Routing lanes** — `escape`, `corp`, `block` and `direct` share the same verbs:

| command | what it does |
| --- | --- |
| `escape` / `corp` / `block` (no verb) | list the lane. (`direct` with no verb is `direct errors`.) |
| `direct <list\|add\|rm\|import\|clear\|dump>` | **names sent straight out the physical NIC even where a broader rule would take them elsewhere** — above all a `geosite:` set on the escape lane. A name no rule matches goes direct already; this lane is for the names a set or the ad set would catch. rowt's default escape list carries `geosite:github`, which lists npm's domains, so the shipped direct list holds `npmjs.org`, `npmjs.com` and `npm.community`: npm goes direct while github.com stays on escape (`rowt direct rm npmjs.org npmjs.com npm.community` sends npm back through the set). It also holds `oss-accelerate.aliyuncs.com`, China-hosted downloads that a named port whose catch-all is escape would otherwise send abroad and back. Entries rank with the other hand lists by longest match, ahead of every geosite set; a tie with another lane goes to the other lane. Declines `geosite:` entries and addresses. A box upgraded from a rowt without this lane gets the file seeded at its next command, less any npm entry another lane already holds (logged in the audit as `LANE seeded: …`), and the router picks the npm entries up at the next `rowt reload` (or the first lane edit). |
| `hotspot <list\|add\|rm\|import\|clear\|dump>` | **captive-portal hosts — and overlay DNS zones — that bypass the proxy at the OS level**, so a venue's login page loads while rowt is up: each entry goes on macOS's proxy bypass list as `x.com` *and* `*.x.com` (`.x.com` or `*.x.com` = the `*.x.com` form alone; `--domain` = that exact host only; an IP/CIDR as written). Not a routing lane — nothing is rendered, an edit re-applies the bypass list (where rowt owns the proxy) instead of restarting the router, `corp sync` stops mirroring a DHCP-advertised domain that sits here, and `proxy env`/`run` export the list as `no_proxy`. Same single-lane rule as the others. `corp sync` also WRITES here, in its own auto-managed block: the DNS zones only an overlay resolver answers (a tailnet's, say), which no lane can resolve — see [Tailnet names](#tailnet-names-and-any-other-scoped-only-zone--automatic). See [Captive portals](#captive-portals-hotel--airplane-wi-fi). |
| `… add <d>…` / `… rm <d>…` | add / remove domains (corp also takes CIDRs). Each add pulls the entry out of the other lanes. A running router picks the change up **live**, no restart, no dropped connection — see below. |
| `… add --domain <d>…` | match the **whole host only**, not its subdomains — stored as `domain:<host>`, rendered as a sing-box `domain` rule instead of `domain_suffix`. `--domain-suffix` names the default explicitly. Applies to every entry of that `add`/`rm`, from any position. |
| `… add --force <d>…` | add an entry that is a **whole namespace**. Lane entries are suffixes, so `com` is every `.com` and `co.uk` is every `.co.uk`; both are declined unless you say `--force`. |
| `… import <file>` | batch-add one domain per line from a file (merges; never replaces). |
| `… clear` | remove every entry (keeps the file's comment header). Live if running, as above. |
| `… dump [file]` | export the lane (stdout, or to a file for backup/versioning). |
| `direct errors [5m\|10m\|1h\|…\|all]` | **which domains failed on the default DIRECT lane** in that window (default 10m) — your escape candidates. Reason is categorized (timeout/reset/refused ⇒ likely blocked; dns ⇒ transient). Reproduce a misbehaving app, then `direct errors 10m` and `escape add` the real ones. |
| `<lane> errors [5m\|…\|all]` | same for any lane: `block errors` (default 24h) = what got sinkholed; `escape errors` / `corp errors` = failures on those lanes. Only *failed/refused* connections are logged — an empty list means no errors, **not** no traffic. |
| `<lane> log` | live-tail that lane's connection-error log. |
| `connections [lane\|-w]` | **live view of active connections** and which lane each is on (escape/direct/corp/block), with bytes up/down and the matched rule. Unlike `errors`, this shows *successful* traffic — "what's actually going through escape right now". `-w` refreshes every 2s. |

**Edits are live.** A lane `add`, `rm`, `import` or `clear`, and a `corp sync`
that changed the lane, reach a running router without a restart: the lane
rules are rule-set files under `~/.config/rowt/rule-sets/` (one per lane per
label count, so the longest suffix still wins across lanes), `host.json` only
points at them, and sing-box re-reads a replaced file in place. The command
says so (`applied live through the lane rule-sets — router not restarted`).
What still restarts, because sing-box builds it at start: servers and
subscriptions, `use` and auto's knobs, ports, mode and interface changes,
`config import`, and a `geosite:` add or rm (its set is named in `host.json`).
The first edit after upgrading restarts once, since the running router predates
the sets; `ROWT_LANES_HOT=0` restarts every time, as before. `--no-reload`
still means "touch the router not at all".

**Suffix vs whole-host.** A lane entry is a `domain_suffix` by default, and
that is almost always what you want: `z.com` covers `z.com` and `a.z.com`, and —
since sing-box matches on a **label boundary** — does *not* cover `xz.com`. A
leading dot, `.z.com`, covers only what is under it (`a.z.com`, not `z.com`);
`*.z.com`, the way Shadowrocket and Surge write it, is stored as `.z.com` and
means the same. Reach for `--domain` only when one host must go somewhere its own
subdomains should not:

```sh
rowt corp add --domain dev.g.alicdn.com   # just this host into the corp VPN…
rowt escape add alicdn.com                # …while the rest of the CDN escapes
```

The two kinds are different entries, so the same name can sit in different lanes
one way each; the exact rule is emitted first and wins for that one host.

**Whole-namespace entries are declined.** Because entries are suffixes, `escape
add com` would route every `.com` through the tunnel — silently and completely.
`add` refuses two shapes: a single label (`com`, `cn`, `.com` — any bare TLD)
and a bare registry suffix (`co.uk`, `com.cn`, `ne.jp`). It is matched by
*shape*, not a list of TLDs, so it stays correct as new ones appear;
`bbc.co.uk` and `google.com` are unaffected. Add `--force` when you mean it —
a single label is exactly right for an internal namespace on the corp lane
(`rowt corp add --force lan`), which is why this is a guard and not a ban. The
monitor applies the same rule with no override, and paints the entry red as you
type it.

The router captures each failed/refused connection per lane (`timestamp⇥domain⇥reason`)
into `~/.config/rowt/log/lane-<lane>.log` — the block flood is diverted out of
`host.log`; direct/corp/escape failures are kept in `host.log` too. All rotate.
While a named port exists, each line also ends in `⇥port`, the port the
connection came in on: sing-box's failure line does not say, so the router then
runs at `info`, where it logs each connection's inbound, and the log splitter
learns the port from that line and keeps the rest out of the logs —
`ROWT_LOG_LEVEL` (default `warn`) still decides what `host.log` holds.

The **block** lane is an ad/telemetry sinkhole: matching domains are refused
instantly — no DNS lookup, no dial — which stops the direct-lane retry storm
(dead ad/tracker hosts retried in a tight loop) that can spike sing-box CPU. It's
additive on top of a large **geosite** ad/tracker rule-set (thousands of
domains) that `rowt fetch host` caches and rowt renders in automatically when
present (offline-safe: the hand list works without it). Block runs **before**
corp/escape/direct.

**Proxy & internals**

| command | what it does |
| --- | --- |
| `proxy status\|check\|on\|off\|env [<port>\|--off]` | show / verify / set / unset the macOS system proxy; `env` prints CLI env exports, for main or the named `<port>` (an unknown name prints nothing and exits 1). `on`/`off` are **idempotent** — they read the current state first (no sudo) and only invoke admin for what's actually wrong, so re-running never prompts if already correct. `on` is a **no-op unless the router is running** (else it would just point the system proxy at a dead port and break traffic) — run `rowt up` first, or `proxy on --force` to override. `check` exits 0 iff fully configured (used to re-apply after the OS config drifts). |
| `shell-init` | shell integration to `eval` in your rc — defines `rowt-proxy-on [<port>]`/`-off`, client-side `rowt-remote-on <remote-host>`/`-off`, system-wide `rowt-remote-system-on <remote-host>`/`-off`, the Tailscale `rowt-share-on`/`-off`/`-status` helpers, and loads tab-completion for subcommands (zsh/bash), idempotent. Add `eval "$(rowt shell-init)"` to `~/.zshrc`. |
| `completion <zsh\|bash>` | print a tab-completion script (normally auto-loaded by `shell-init`; defers to the live command set so it never drifts). |
| `render` | regenerate the sing-box configs from current state: `host.json`, `vm.json` (not in local mode with no servers, where the VM guest would have nothing to carry; one left from before is removed) and the lane rule-set files under `rule-sets/`. A running router started from the rendered `host.json` re-reads a changed set at once, so a `render` can change its lane rules on the spot; when the router runs an older `host.json` (after an upgrade, or a `geosite:` change), `render` alone changes nothing on the wire — `reload` is the command then, and after any hand edit of a lane file. |
| `fetch [host\|vm\|both]` | pre-download while a VPN is on so `up` works offline. `host` = the macOS sing-box binary; `vm` = the ubuntu image + linux sing-box tarball into `~/.config/rowt/cache/` (then `up vm` boots from the local image and installs sing-box into the guest from that cache — **the VM never reaches GitHub itself**). Default `both`. |
| `router up\|down\|restart\|status\|log` | the local rule-router process — the always-on proxy on `127.0.0.1:7890` (the front door your system proxy points at), which runs in **both** modes. (`router` is a process, not a mode — switch modes with `up host`/`up vm`.) |
| `vm up\|down\|restart\|status\|log\|delete` | the bridged Lima VM (mode `vm`). |
| `version` | print the version (`major.minor.revision`). |

## Monitor (TUI)

`rowt monitor` is a full-screen terminal UI for watching a running router — the
observe-everything companion to the one-shot `status` / `connections` / `errors`
commands. Everything is derived on a 2-second tick, and on top of that it offers
a small set of **confirmed, reversible overrides** — server switch, lane routing,
and the system-proxy toggle — each just a front-end to the same `rowt` commands
you could type. Everything else stays observe-only.

```sh
rowt monitor              # live view (falls back to a demo fixture if nothing is running)
rowt monitor --fixtures   # force the offline demo
rowt monitor --theme light  # pin the palette; also --theme dark|auto, or ROWT_MONITOR_THEME
```

**Themes.** The TUI ships a dark and a light palette — same layout, same glyphs,
same keys, only the colors change. `--theme auto` (the default) reads the
terminal's *actual* background (`COLORFGBG`, then an OSC 11 query with a 100 ms
budget) and picks light only for a near-paper background; anything dimmer, or no
answer at all, stays dark. Pin it with `--theme dark|light` if your terminal
reports its background wrongly, or if you switch light/dark mid-session.

**Layout** (reflows at 130 columns — side-by-side above, stacked below):

- **identity band** — mode/interface, active server + latency, router
  (`running · N%` CPU, or `down · <reason>`), `sys proxy`, `watch` (the
  auto-reload agent), `collector` (the metrics sidecar), uptime, and a status dot:
  green **LIVE** (breathing), red **DOWN** (router unreachable), orange **ERROR**
  (active server failing its probe / auto-mode with nothing reachable), grey
  **PAUSED**.
- **live connections** — press **`v`** to pan this pane across three views:
  **live** → **▲ upload** → **▼ download** (wrapping). `host` stays pinned as the
  first column while the rest of the columns change; selection rides along, so
  `e/c/b/d`/`y`/`f` work in every view.
  - *live* — a table of domains (host:port, concurrency, cumulative bytes, matched
    rule), colored by lane. Byte totals **persist per domain across short-lived
    connections**. A domain with no connection open now stays, greyed, under a line
    that says **`no connection now`**, with how long ago it was last seen
    (`seen 12m ago`) in place of its rule. While every port is shown and there is
    more than one, **`VIA PORT`** names the port or ports each domain came in on.
  - *upload / download* — per-domain byte **history** from the metrics store (see
    [Traffic metrics](#traffic-metrics)) over four trailing-window columns chosen
    by an **`s`**-selectable band: `recent` (1m/5m/1h/24h) · `days` (1d/3d/5d/7d) ·
    `year` (7d/30d/120d/1y). The same greyed list includes top historical domains
    not currently connected.
  - The header rows are a **per-lane aggregate** of whatever the pane shows (all /
    escape / corp / direct), and stay all-lanes even when `f` filters the detail
    list. Block-lane traffic is excluded.
  - Press **`P`** to show **one port's traffic and errors**: `main` (rowt's own
    127.0.0.1:7890), then each port from `rowt port add`, then every port again.
    Unlike `f`, the port scopes both panes, header rates and totals included, as
    if that port were the only one: live rows, the per-lane rates, the
    upload/download history, and the failures and blocks that came in on it.
    Each caption names it (`live connections · port vm`,
    `errors & blocked · port vm`). A failure logged with no port — by an older
    rowt, or by a router that had no named port then — counts only under every
    port. `esc` clears it, after the lane filter.
  - Press **`/`** to search hosts by **regex** (case-insensitive; a literal-substring
    fallback if it doesn't compile). It filters the detail rows of **both** panes at
    once and composes **AND** with the lane filter, but — like `f` — never touches
    the header aggregate. Full line-editing with a block cursor; `↵` commits (and
    persists across `v`/`s`/`f`), `esc` clears.
- **errors & blocked** — failures and sinkholed domains over a rolling window
  (`5m`/`10m`/`1h`/`24h`), colored by category (dns = transient, timeout/reset/
  refused = persistent, blocked = purple).
- **server health** — server availability and latency, with the active server
  marked `▶`. Press `g` to switch between scrolling and list views, or `r` to
  refresh latency measurements. See the [Monitor guide](rowt-monitor/README.md)
  for controls and details.

**Navigation:** `↑↓`/`jk` move (the first press *locks* a row by domain, so a
mid-tick re-sort can't shift what you act on; `Esc` unlocks; leaving a pane forgets
its selection) · `←→`/`hl` switch pane / pick a server (wrapping at the ends)
· `g` toggle scroll/list
· `Tab` cycle focus (connections → errors → health)
· `v` flip the connections pane (live / ↑ upload / ↓ download) · `s` span (the
metrics timescale band) · `f` (or `1`/`2`/`3`, `0`) lane filter · `P` port · `/` search
hosts (regex, filters both panes; `↵` commit, `esc` clear) · `w` / `[` `]`
errors window · `y` copy the selected domain · `p` pause · `?` help · `q` quit —
all focus-independent. Mouse: wheel scrolls the list
under the pointer; click a lane / window tab / row, a server chip (selects it in
place), or `sys proxy` to toggle it (hover-highlights).

**Controls** (confirmed, reversible — each maps to a `rowt` command):

- `e` / `c` / `b` / `d` — route the locked domain into **escape** / **corp** /
  **block**, or `d` back to **direct**. Armed by the first press (a confirm bar
  previews the change); a second press of the same key or `↵` commits, `Esc`
  cancels. Edits are batched: ~7s after the last edit settles, one render puts
  them all into the running router, live, with no connection dropped. Only a
  router started from a different config (an older rowt, or a `geosite:`
  entry that came or went) gets one restart instead.
- `t` — put the locked domain on the **hotspot** lane (macOS's proxy bypass
  list, so a venue's captive-portal page loads with the proxy on; see
  [Captive portals](#captive-portals-hotel--airplane-wi-fi)). Same arm/commit
  flow; the bypass list is refreshed on the spot, and `d` clears it too.
- `E` / `C` / `B` / `D` / `T` — the same five edits on the host's **parent suffix**
  rather than the host: `x.y.z.com` → `z.com`, so one keystroke covers the whole
  service. Registry second levels stay whole (`x.y.z.co.uk` → `z.co.uk`, never
  `co.uk`). The entry is bare: sing-box matches `domain_suffix` on a label
  boundary, so `z.com` covers the apex and every subdomain but not `xz.com` — a
  leading dot would only drop the apex. With nothing broader to add (an IP, or a host
  that already is its registrable domain like `x.com`) the shifted key is inert
  and says so, rather than silently doing the lowercase edit. Undo an `E` with
  `D` — removal is exact-line, so `d` on the host won't remove a suffix entry.
- **The confirm bar has two phases.** For the first **½ second** it is a plain
  confirmation — press the same key again to apply, or another arm key to
  re-target. After that it turns **amber with a block cursor** and the entry
  becomes an editable field, at which point the arm keys type instead of
  committing. Only colour and the cursor distinguish them; nothing moves.
- **Editing works from the left**, because a proposed entry is nearly always too
  specific rather than too short. The cursor starts on the first character;
  `Ctrl-W` drops the **leading** label (`i.ytimg.com` → `ytimg.com` → `com`) —
  the manual form of what `E` computes; `←→`/`Home`/`End` move, `Backspace`/
  `Delete` cut, `↵` applies what's in the field. There is no kill-line: an empty
  field is a cancel, and `Esc` says that directly. An armed edit **auto-cancels
  after 10s idle**, measured from the last keypress, so typing keeps it alive.
  Note printable keys go to the field once editable, so `q` types rather than
  quits — `Esc` first. An over-broad entry (`com`, `co.uk`) shows red and is
  refused; the CLI's `--force` has no equivalent here, deliberately.
- `u` — switch the active outbound server to the selected chip (immediate; a live
  switch between pinned servers — from auto mode it pins the chip, which turns
  auto off).
- `a` — auto server selection on/off, from any pane (or click `auto` above the
  strip). On is `rowt use best`: rowt picks by median latency and the watchdog
  keeps re-checking; the server in use comes first with a `▶` marker. Off pins
  that server, so traffic stays put. sing-box's own auto (`rowt use auto`) also
  reads as on here, and `a` pins its pick the same way.
- `o` — toggle the macOS system proxy on/off (immediate).

**Sources:** the clash API (`127.0.0.1:9090`), `host.json`, `state`/`servers.json`,
and `lane-*.log`. Env: `ROWT_MONITOR_PROBE_INTERVAL` (secs, default 600),
`ROWT_PING_URL` (probe target). It's a small Rust/`ratatui` binary built and
installed alongside `rowt` (also runnable standalone as `rowt-monitor`).

## Traffic metrics

A lightweight **always-on collector** records per-domain, per-lane bytes in/out
over time, kept apart by the port they came in on — so you can see where your
bandwidth actually went, and through which port, from the last five seconds to
the last year. It runs as a **sidecar of the router** (started once the
router comes up healthy, stopped with it — no separate service to manage), holding
the clash API's `/connections` websocket and diffing each connection's cumulative
counters into 5-second buckets. Set `ROWT_METRICS=off` to disable it.

Storage is a single **tiered SQLite** file at `~/.config/rowt/metrics/traffic.db`,
consolidated RRD-style so it stays tiny (well under ~15 MB):

| tier | resolution | retained |
|------|-----------|----------|
| `sample_5s` | 5 seconds | 1 hour |
| `sample_1m` | 1 minute  | 24 hours |
| `sample_1h` | 1 hour    | 90 days |
| `sample_1d` | 1 day     | 1 year |

Each row is `(ts, domain, lane, bytes_up, bytes_dn, port)`; a `meta` table holds
the collector heartbeat. `port` is the port the bytes came in on, as
`rowt port list` names it: `main` for rowt's own 127.0.0.1:7890, or a named
port's name. Rows recorded before rowt kept ports say `-`. Bytes moved by
connections too short-lived to sample land in an `(unattributed)` row, reconciled
against the router's monotonic grand totals so the books always balance.

```sh
rowt metrics                     # collector status: running? last write, size, rows
rowt metrics top [seconds]       # top 20 domains by download over the last N s (default 3600)
rowt metrics path                # the SQLite path + the table schema
rowt metrics query "<SQL>"       # run a read-only SQL query against the store
```

`query` opens the DB read-only, so an arbitrary statement can never mutate the
collector's data. Example — total bytes moved today:

```sh
rowt metrics query "SELECT sum(bytes_up) up, sum(bytes_dn) dn FROM sample_1m"
```

Per port over the last hour, and the heaviest domains on one port (each tier
holds its own span, so a longer window sums several tiers, as the monitor does):

```sh
rowt metrics query "SELECT port, sum(bytes_up) up, sum(bytes_dn) dn FROM sample_5s GROUP BY port"
rowt metrics query "SELECT domain, lane, sum(bytes_dn) dn FROM sample_5s WHERE port='vm' GROUP BY domain, lane ORDER BY dn DESC LIMIT 10"
```

The richer, interactive view is the monitor: `rowt monitor`, then **`v`** to flip
the connections pane through the upload/download history, and **`P`** to show one
port's traffic (see [Monitor](#monitor-tui)).

## How it decides (probe)

With the corp VPN connected, `probe`:
1. checks the server is reachable via the **default route** (sanity: server up / online);
2. checks it's reachable when **bound to the physical NIC** (`curl --interface`).

If (2) works → **host** mode. If (2) fails while (1) works → the corp client is
enforcing at the packet-filter layer, so → **vm** mode.

## Design notes / bulletproofing

- **Fail-closed:** listed domains only ever use the `escape` outbound. If the
  tunnel is down they **fail**, they don't silently leak onto the corp path.
- **Home LAN excluded by corp VPN:** the host→VM SOCKS hop rides the LAN, which
  corp full-tunnel clients exclude, so mode `vm` needs no route exclusion at home.
- **Remote DNS:** the router sniffs the destination host and hands the *domain*
  to the escape server, so escape lookups resolve at the exit — no leak to corp DNS.
- **Safe to leave running with the corp VPN off.** The escape and direct buckets
  work regardless; only *corp*-listed sites need the corp VPN and will simply fail
  until you connect it. No leak, no conflict — connect corp only when you need
  work sites.
- **Pinned sing-box** (1.13.14, overridden by `SINGBOX_VERSION` — ≥1.12 for AnyTLS) is
  downloaded to `~/.config/rowt/bin/` so configs always match the schema.
- **No secrets in the repo:** servers/subscriptions live under
  `~/.config/rowt/` (mode 600); the routing lists are seeded there from the
  repo templates on first use, so imports/edits never touch the tracked repo.
- **Live switching:** sing-box's Clash API (`127.0.0.1:9090`, or the VM's LAN IP
  in mode `vm`) is protected by a random secret stored in the state file.

## Requirements

- macOS on Apple Silicon (Intel works too), `brew`, `jq`, `curl`.
- Mode `vm` additionally installs **Lima + socket_vmnet** via brew and writes a
  bridged network to `~/.lima/_config/networks.yaml` (needs one `sudo` to
  authorize `socket_vmnet` — `limactl sudoers`).
- **Bridge over Ethernet when you can** — bridging onto Wi-Fi is the flaky path.

## Files

```
bin/rowt                   the front door: runs the rowt-rs installed with it
crates/rowt-cli/           rowt-rs, the tool itself (subcommands above)
crates/rowt-core/          share links, lanes, the render, the watchdog's planner
crates/rowt-platform/      what rowt asks of macOS (networksetup, scutil, launchctl)
config/escape-domains.txt  template for bucket 1 (escape) — seeded into ~/.config
config/corp-domains.txt    template for bucket 2 (corp), domains + CIDRs
lima/rowt-vm.yaml        bridged Lima VM template (mode vm)
```

The live, user-editable copies of the `*-domains.txt` lists live at
`~/.config/rowt/`; the repo files are just first-run templates. Beside them,
rowt writes `escape-hosts` and `escape-dns.tsv` (the checked addresses of
servers named by domain, and why) and `manual-sources.tsv` (which import
brought in which manual server); `escape-dns.txt` is yours, optional. The hotspot
lane (`hotspot-domains.txt`, the captive-portal hosts that bypass the proxy)
has no template — `rowt hotspot add` creates it.

> ⚠️ Routing around a mandated corporate VPN may violate acceptable-use policy.
> This tool is for a **personal machine at home**; confirm it's sanctioned before
> relying on it.
