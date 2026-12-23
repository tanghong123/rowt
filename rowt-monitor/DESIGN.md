# rowt monitor — design

A terminal UI for observing a running `rowt` proxy: live connections and
throughput, errors/blocked over a rolling window, and outbound-server health —
plus a small set of **confirmed, reversible controls** (server switch, lane
routing, system-proxy toggle) layered on top. The `htop`/`btop` companion to the
`rowt` CLI.

This document is the full design reference — the product/UX design **and** the
engineering internals. The original UX handoff (spec + HTML prototype) is
archived in
[`../archive/ux-design/rowt_monitor/`](../archive/ux-design/rowt_monitor/). The
monitor has moved past it (§10), so this doc, [COLORS.md](COLORS.md) and the
renders in [`renders/`](renders/) are the reference now.

---

## 1. Goals & principles

- **Observe + confirmed, reversible overrides.** The data path is pure
  derivation and never mutates anything. On top of it, a handful of keys apply
  **reversible** changes — server switch, lane routing, the system-proxy toggle —
  each a front-end to the exact `rowt` command the operator could type, gated by
  an explicit confirm for the routing edits (see §6). Lifecycle and
  server-management stay in the CLI. (The monitor also *actively measures* server
  latency — a delay probe through the tunnel, like `rowt ping` — which changes no
  routing but is real network work, so it runs off the UI thread on a gentle
  cadence.)
- **It is a terminal.** The whole thing renders into a fixed grid of
  identically-sized character cells. Emphasis is **bold + foreground color**
  only (no font sizes). Chrome is box-drawing; bars/sparklines are block glyphs.
- **Always renders something.** Missing/unreachable data degrades per-field; if
  there is no `rowt` config at all, it falls back to a demo fixture.
- **Responsive.** The 2s data tick and all I/O must never block the input/redraw
  loop. This drove several decisions below (no streaming `/traffic`, background
  prober, incremental log reads).
- **Cheap.** IO, CPU, and RAM scale with *new* data, not with log/pool size.

---

## 2. Product / UX design

The original UX spec — layout & reflow, the two panes, the server-health strip,
the design tokens, the data-provenance table, and the interaction contract —
and its interactive HTML prototype are archived in
**[`../archive/ux-design/rowt_monitor/`](../archive/ux-design/rowt_monitor/)**.
It was the source of truth for the first build. The monitor has since moved
past it: §10 lists the deliberate deviations, and later controls such as the
auto toggle postdate it. What the monitor looks like now is pinned by the
renders in [`renders/`](renders/) (§4.2) and the palette in
[COLORS.md](COLORS.md).

For orientation, the frame is: a single **outer frame** (the only rounded
corners) enclosing an **identity band** (logo + session facts + status dot) on
top; **`live · connections`** and **`errors & blocked`** panes side by side,
split by a center rule; and a full-width **`server health`** strip. Panes and the
strip are not inset boxes — they connect straight into the frame with `├ ┤` rules
(`┬ ┼ ┴` at the column split), and server health rides the closing `┴` merge
rule with one breathing row above it. Two things the engineering below leans on
that the handoff introduces: the lane color language (escape/corp/direct/block)
and the error categories (dns=transient, timeout/reset/refused=persistent,
blocked). Behaviors added *after* the frozen capture — the LIVE/DOWN/ERROR/PAUSED
status dot, the lane filter also scoping errors, cumulative-bytes columns, etc. —
are described where they're implemented (§5, §6) and catalogued in §10.

---

## 3. Architecture

Rust + [`ratatui`](https://ratatui.rs) + `crossterm`. A single binary,
`rowt-monitor`, invoked by the `rowt monitor` subcommand (and runnable
standalone).

```
src/
  main.rs      entry, arg parse, terminal setup/teardown, the event loop
  lib.rs       library surface + render_text() (used by tests and --render)
  app.rs       App: UI-local state + the update(Action) reducer
  input.rs     crossterm KeyEvent/MouseEvent -> Action
  ui.rs        the renderer: paints the whole frame into a ratatui Buffer
  paint.rs     small cell-painting helpers (put, put_right, hfill, truncate)
  theme.rs     truecolor design tokens (dark + light) + theme selection/detection
  format.rs    byte-rate formatters (rate_parts, compact)
  clipboard.rs OSC 52 + arboard fallback
  model.rs     data model (Snapshot, Conn, ErrRow, Server, Identity, Lane, …)
  source/
    mod.rs     the Source trait
    fixtures.rs FixtureSource — reproduces the golden renders (+ jitter for demo)
    live.rs    LiveSource — the real adapters
    parse.rs   pure parsers/aggregators (clash JSON, lane logs, buckets)
```

**Data flows one way.** A `Source` produces a `Snapshot` (an immutable
observation). `App` holds the latest snapshot plus UI-local state (focus,
selection, filter, window, pause). `ui::draw(buffer, area, &app, present)` is a
pure function of `(App, geometry)` → cells. Input events become `Action`s that
`App::update` folds into state; the next frame re-renders.

```
        ┌─────────── Source (fixtures | live) ───────────┐
        │  poll(window, lane_filter) -> Snapshot          │
        └───────────────────────┬─────────────────────────┘
   2s data tick / on-demand      │
        ┌───────────────────────▼─────────────────────────┐
        │  App  { snap, focus, selection, filter, window } │
        │  update(Action)                                  │
        └───────────────────────┬─────────────────────────┘
   input (keys/mouse -> Action)  │  every frame
        ┌───────────────────────▼─────────────────────────┐
        │  ui::draw(buf, area, &app, present) -> Hit        │
        └──────────────────────────────────────────────────┘
```

### 3.1 The event loop (`main.rs`)

Two cadences:

- **Data tick — 2s.** Re-`poll()` the source (unless paused).
- **Animation tick — ~70ms (~14 fps).** Redraw for the breathing dot and
  marquees. `ratatui` diffs the buffer, so an idle redraw repaints only the few
  changed cells.

`event::poll(ANIM_TICK)` provides the frame clock; a key/mouse event wakes it
sooner. **Animation is time-based, not iteration-based** — the pulse and
marquee offsets derive from `App::started.elapsed()`, not a per-iteration
counter. (An earlier counter-based version sped up when a burst of mouse-scroll
events woke the loop rapidly.)

Terminal setup: raw mode + alternate screen + SGR-1006 mouse capture, with a
panic hook and normal teardown that always restore the terminal.

---

## 4. Rendering

The renderer paints **absolute cells** into the `ratatui` Buffer (via `paint.rs`)
rather than composing high-level widgets. This is the only way to hit the
byte-exact column layout the design demands (section captions `─┤ label ├` on the
connecting rules, right-anchored numeric columns, the center divider, etc.).
Column offsets in `ui.rs` were measured from the ground-truth renders.

- **Single-frame topology.** `draw()` renders one outer frame (the only rounded
  corners); the two panes and the server strip connect into it with `├ ┤` rules.
  The identity band is followed directly by the split divider `├─┤ live ·
  connections ├─┬─┤ errors & blocked ├─┤`, then the summary rows, a `├─┼─┤` header
  cross, the data lists, one breathing row, and the `├─┴─┤ server health ├─┤`
  merge rule that closes the split and labels the strip in one go. The column
  split (connections/errors leftover ~5:2, errors held ≥~1/3) is two columns at
  every width — narrow terminals shorten the tab labels, not the topology. List
  row counts fill the available height. Focus + selection persist across reflow.
- **`present` vs interactive.** `draw(.., present)` takes a bool. `present=true`
  is a neutral "screenshot" state (no focus-brightening, no selection highlight,
  no marquee, full-brightness dot) — this is what `--render` and the golden
  tests use, so they match the frozen capture. `present=false` layers on the
  live affordances.
- **Selection** is a subtle background + emphasized text + a `▎` accent bar in
  the row's semantic color (not reverse-video).
- **Overflow:** long values truncate with `…`; only the *selected* row's
  overflowing field marquees. A thin scroll tick marks overflowing lists.

### 4.1 Themes (dark + light)

Two palettes, one contract. **[COLORS.md](COLORS.md) is the shipped palette** —
every token, both columns, its contrast, and where it renders; a test parses that
table and diffs it against `theme::{DARK,LIGHT}`, and the token list is checked
for exhaustiveness at compile time, so the doc cannot drift from the code. (It
supersedes the design handoff's own `COLORS.md`, which describes an older model of
the UX.) Same layout, same glyphs, same control behaviour between themes; only the
color values change, and a golden test asserts a light frame is cell-for-cell
identical to a dark one.

- **A terminal owns its background.** The TUI paints **foregrounds only**, plus
  the one small selection cell background — the handoff's three "mock-only
  surfaces" exist so the HTML prototype can render and must never reach a cell (a
  golden test asserts none of the six values does, as fg or bg). The palette
  therefore stores no surface color at all: `emphasize` (selection, hover) pushes
  text *away* from the background — brighter on dark, **darker on light**, since
  the brightening that lifts text off a dark terminal washes it out on paper —
  and `fade` (the `● LIVE` pulse) sinks it toward black on dark, toward white on
  light. White, not the mock's screen color: we never assume a specific paper.
- **Selection.** The handoff's `rgba(20,25,50,.05)` overlay is composited into a
  flat `selection_bg`, since a terminal can't blend cell backgrounds.
- **The focus ring** is the one place light diverges behaviourally. `border_focus`
  draws the help overlay's frame (the panes signal focus in their captions
  instead — the single split frame can't carry a per-pane ring). Dark slams it to
  `bright`: maximum lift, which reads as emitted light. On paper the same
  treatment reads as a smear — a heavy black slab around the box — so light takes
  a single-weight step to `dim` instead: unmistakable against `border`'s 2.0:1,
  without the slab. That's the terminal form of the handoff's "1px accent + soft
  halo, not 2px + inset glow": a cell has exactly one weight, so the softening
  has to land in the color step.
- **Theme selection.** `--theme dark|light|auto` (or `ROWT_MONITOR_THEME`),
  default `auto`. `auto` reads the terminal's *actual* background: `COLORFGBG`
  first — last field only; a non-numeric `default` is *no answer*, not a guess —
  then an OSC 11 query, else dark. `$TERM` is never consulted; it says which
  escape codes a terminal understands, not what color it's painted.
- **Near-paper guard.** The light tokens are tuned for relative luminance ≥ 0.75
  (`#eaeaea`–`#ffffff`, warm paper included). A dimmer background stays on dark
  rather than washing out, so a mid-gray terminal never gets the light palette.
- **The OSC 11 probe** goes to `/dev/tty` (not stdin/stdout, so a pipe can neither
  swallow the query nor block the read), on a non-blocking fd polled to a 100 ms
  deadline — an unanswering terminal costs 100 ms once at startup and never a
  wedged reader thread. It runs after raw mode is on (the reply is line-buffered
  and echoed otherwise) and before the alternate screen. Headless `--render` /
  `--render-ansi` never probe: `auto` there keeps the frozen dark palette so
  golden diffs stay stable, while an explicit `--theme` still applies.
- **No spare tokens.** Every `Palette` field has at least one render site, and
  `ui.rs` contains no literal color — a call site names a token or nothing. Five
  tokens from the handoff are deliberately absent, folded into a survivor because
  a terminal cell is not a CSS box: `rule`→`border` (a 1.2:1 hairline is a CSS
  affordance; a terminal draws a rule as a full `─` cell row, which at 1.2:1 on
  light reads as a rendering fault), `dimmest`→`dimmer` (three grey steps is one
  too many at a single font size, and it sat under AA at 3.4:1),
  `body`→`dim` (only the help overlay wanted it), `refused`→`persistent`
  (mislabeled upstream — `#d3788c` was never an error kind; **one red** now means
  "this is failing": persistent errors, DOWN servers, and `≥140 ms` alike), and
  `value`→`bright` (see the band's three tiers, next).
- **The session-facts band is three tiers, and only three.** Every **label**
  (`mode`, `sys proxy`, `collector`, `server`, `router`, `watch`, `uptime`,
  `MONITOR`) is `dimmer`. Every value that carries a **working/failed/warning
  state** — the `on`/`off` switches, CPU%, latency, `running · api slow`,
  `down · <reason>` — is
  semantic green/orange/red, or `dim` when there's no reading. **Everything else**
  (`LIVE`'s row-mates `host · en0`, `running`, the uptime) is plain `bright`;
  there is no fourth text weight. The one exception is the **active server's
  name**, which is `escape` purple because it marks *which* server, not how it's
  doing. The status **label takes its dot's color in every state**, healthy
  included — the status *is* the state, so `● LIVE` reads as one signal in two
  glyphs rather than a colored dot beside a plain word only when something breaks.

### 4.2 Golden-render verification

`tests/golden.rs` renders the still fixture at each geometry via
`ratatui::backend::TestBackend`, extracts the plain-text grid, and asserts it
equals the captures in `renders/*.txt` — byte-for-byte in
width. A `mask()` blanks the few regions that intentionally diverge from the
frozen capture (see §10) so the rest stays exact. A separate `colors_spot_check`
asserts key cells carry the expected fg/bold. `--render WxH` on the CLI is the
same path, for eyeballing.

The `.txt` captures are **glyphs only, and therefore theme-invariant** — there is
one set, not one per theme, and `tests/theme.rs` asserts a light frame is
cell-for-cell identical to a dark one. Color lives in the `.ansi` renders, which
*are* per-theme and are regenerated from the implementation:

```
rowt-monitor --render-ansi 96x41  --theme dark  > …/renders/rowt-monitor-96x30.ansi
rowt-monitor --render-ansi 96x41  --theme light > …/renders/rowt-monitor-96x30-light.ansi
# likewise 150x30 -> …-150x38{,-light}.ansi and 212x30 -> …-212x52{,-light}.ansi
```

(The filenames carry the *design capture's* geometry, which is not the geometry
they're rendered at — check an existing file's line count before regenerating.)

---

## 5. Data pipeline

`Source::poll(window, lane_filter) -> Snapshot`. Two implementations:
`FixtureSource` (demo/tests) and `LiveSource` (real). `LiveSource` derives each
field from one of: the clash API, config/state files, the lane logs, or system
facts — degrading per-field.

### 5.1 clash API — connections & throughput

`GET http://127.0.0.1:{ROWT_CLASH_PORT}/connections` (Bearer = `clash_secret`
from the state file), short timeouts so a dead API never hangs the tick.

- **Per-connection rate** = delta of the cumulative `upload`/`download` byte
  counters between two polls, divided by the real elapsed time (`Instant`).
  Connection `id`s are stable across polls, so the delta is well-defined; a new
  connection reads 0 until the next sample.
- **Lane classification** from the connection's outbound `chains`: `block` /
  `corp` / `escape` (or any escape-selector member) / else `direct`. Block-lane
  connections are excluded from the list and from throughput.
- **Header rows = instantaneous rates** (summed per lane, `B/s`); **the
  per-domain table row shows cumulative bytes**, not a rate. Rationale: idle
  keep-alive connections move 0 bytes between 2s samples, so an instantaneous
  per-connection rate reads 0 almost always — cumulative totals ("what actually
  moved data") are the useful view, and match the design's large numbers.
- **Per-domain byte history** (so short-lived connections still count). clash
  drops a connection's cumulative counters the moment it closes, so a row built
  only from the *live* set loses the traffic of bursty domains. Instead the live
  source keeps a per-domain (`lane, host, port`) accumulator: each poll, any
  connection that vanished since the last one is *closed* — its last-seen
  cumulative bytes are folded into that domain's history (`accumulate_history`,
  before the rows are built). A row's total is then **live cumulative + history**.
  Domains with history but **no live connection** become **dormant rows** —
  concurrency `0`, greyed, under a line that says `no connection now`, each with
  how long ago it was last seen (METRICS.md §5), sorted after the live rows (both
  groups by `up+down` desc). The history is session-scoped and capped (top 200 by
  bytes; smallest evicted) to bound RAM and the dormant-row count.
- We deliberately **do not** read clash's streaming `/traffic` endpoint: its
  first line can take ~1s to arrive, which blocked the UI thread every tick.
  Aggregate throughput is summed from per-connection deltas instead (a 2s
  average; a burst that starts and ends between samples is missed).

### 5.2 config / state (mtime-gated)

- `host.json` gives the run mode's interface, the config-OK check, and the
  escape server pool. It's ~19 KB, so it is parsed **only when its mtime
  changes** (a `stat` each tick is nearly free); the parsed view (`HostInfo`:
  escape set, members, iface, config-ok) is cached.
- `state` (key=value) gives `mode`, the `selected` server (or `auto`), and the
  `clash_secret`.
- `servers.json` is the pool source of record.

### 5.3 errors & blocked

This is the most engineered subsystem, because the lane logs are append-only and
can be large (the block lane is megabytes), and the pane must stay fresh (~6s) to
surface new blocked/failing domains without amplifying I/O.

**Incremental tailing.** Each `lane-*.log` is read by byte **offset**. The first
look seeds from the last 512 KB (recent history without reading the whole file);
every refresh reads only the bytes appended since (`[offset, EOF)`), advancing
the offset past the last newline (a partial trailing line is re-read next time).
`size < offset` means rotation/truncation → reset to 0. mtime/size-gated, so idle
logs cost nothing. Net: a 1 KB append costs a ~1 KB read and parses only the new
lines — IO and CPU scale with new data, not log size.

**Two stores, by lane cardinality:**

- **Sparse lanes** (escape / corp / direct) → a bounded rolling `Vec<ErrEvent>`
  (`{secs, domain, kind, lane}`), pruned to the widest window (24h) with a 40k
  hard cap.
- **Block lane** (high-volume, low-cardinality — thousands/day, a couple of
  domains) → **per-minute, per-domain counters**
  (`BTreeMap<minute, {domain -> count}>`). One-minute buckets are the coarsest
  that still support the 5-minute window (5 buckets, ≤20% boundary error); larger
  buckets would make the 5m window all-or-nothing. RAM: ~256 KB for a full 24h at
  2 domains, vs a 2.8 MB raw cap that held only ~2.5h. Block counts are
  bucket-accurate (~1 min) at the window boundary — fine for the block lane.

**Aggregation** (`parse::aggregate_split`) combines the sparse events (exact) and
the block buckets (bucketed) over the selected window into the three category
totals + a count-sorted per-domain row list. It runs **every 2s poll**, and the
window is referenced to **wall-clock now** — expressed in the same local
civil-seconds frame the lane logs use (system clock + local UTC offset from
`date +%z`, read once) — *not* the newest event timestamp. That is deliberate: a
newest-event reference froze the cutoff during a quiet spell, so entries older
than the window never aged out until a new event happened to arrive. Re-running
each poll against an advancing wall clock retires them in real time (in-memory,
no I/O). Log **reads** stay throttled to ~6s (fresh enough for new domains, cheap
enough not to re-read on every tick).

**Lane filter.** Each event carries its lane; `aggregate_split` filters the
sparse events to the active filter and drops the block category under a specific
lane (block is its own lane). This makes the connection-pane lane filter also
scope the errors pane — filter to `direct` to see exactly the timeout/reset/dns
domains that are escape candidates (the live equivalent of `rowt direct errors`).

**Port scope.** A lane-log line may end in a fourth field, the rowt port the
connection came in on (`main` or a named port's name). The router's splitter
writes it: while a named port exists the router runs at `info`, where sing-box
logs `inbound/mixed[<tag>]: inbound connection from …` under the same
connection id its failure line carries later, and the splitter keeps those ids
for a few minutes (rowt #s132). Each event keeps its port, and the block
buckets count per `(domain, port)`, so `aggregate_split` scopes every category
to the `P` port. A line with no port (older, or from a router with no named
port) counts only when every port is shown.

### 5.4 server health — the prober

Manual-selector mode leaves clash's `/proxies` delay history empty, so reading it
would mislabel every server "down". Instead a **background thread** actively runs
clash delay tests through the tunnel (like `rowt ping`) and writes results into a
shared map; the UI reads the latest.

- **Sampling:** each node is measured three times sequentially, with at most
  10 workers. Each worker publishes a completed node and takes the next;
  results appear on the next UI data tick. Latency is the median of successful
  samples (the mean for two, the value for one). Each request has a 5-second
  budget; clash answers 504 when the test outran it and 503 when it failed
  outright. When all three samples ran out of budget, one more is taken with a
  15-second budget and its figure stands alone — so a high-latency link (an
  in-flight one measured 7.2 s) reads as seconds, not as every server down.
  Down means failed at the slow budget too, or a 503. `probe 2m ago` measures
  time since the last full round completed; `probe —` means no round has
  completed yet.
- **Target:** `https://www.gstatic.com/generate_204` (overridable via
  `ROWT_PING_URL`). Google's endpoint is blocked when direct, so it 204s only
  *through* a working escape — this tests real escape reachability, matching
  rowt's auto-select urltest (Cloudflare, the old default, is reachable even
  without a working escape and only proved the server was "up").
- **Cadence:** every 10 min (`ROWT_MONITOR_PROBE_INTERVAL` secs); first round
  runs immediately. The thread re-reads the pool + secret from config each round,
  so `server add` / `sub update` / a rotated secret are picked up without a
  restart. Between rounds it waits on a zero-capacity channel with the interval
  as a timeout, so an accepted **force signal** (below) wakes it instantly.
  Requests during a round are ignored, never queued; `r` reports
  `previous probe still running…` without resetting the round or its timestamp.
- **Force / self-heal.** When idle, `r` forces a re-probe; a pool-membership change requests
  one automatically; and — key for network switches — the monitor forces a
  re-probe when the **router transitions down→up** (reload / Wi-Fi change) and
  keeps re-probing while the active server is failing — after 15 s when the
  escape lane is moving bytes, 60 s when it is not, then twice as long each
  time up to the probe interval — so a stale `ERROR` from a pre-switch probe
  clears within seconds instead of waiting for the 10-min cycle, while a link
  that stays slow is not hammered with back-to-back rounds of the whole pool.
- **Freshness.** A result is valid for 2× the interval (+margin); older than that
  is treated as *pending* (prober likely dead), never as "down". (Was a fixed
  90s, which emptied the strip between 10-min probes.)
- **Display.** `up` = last probe succeeded (a second or more reads as `7.2 s`),
  `down` = tested and failed, pending =
  no fresh reading (shown as `—`, counted as neither up nor down). All pool
  members appear immediately, including before the first probe and while the
  router is down, the active one first and marked `▶` when known (§6);
  it's not repeated in the stats line
  (it's already in the identity band). Latency is colored by threshold.

### 5.5 system facts

Process uptime (best-effort via `ps` on the sing-box process), the active
interface, the system-proxy state, and router liveness/port.

---

## 6. Interaction & input

`input.rs` maps crossterm events to `Action`s; `App::update` is the reducer.

- **Focus model:** exactly one focused region — the two lists **and** the server
  strip (`Focus::{Conn,Err,Health}`), cycled by `Tab`. Focus is shown by
  brightening that region's caption text (the single frame can't carry a
  per-pane border ring); the `┤ ├` connectors stay border-colored so they never
  look out of step. All focus changes route through `set_focus`, which **forgets
  the leaving region's selection** — re-focusing always starts fresh.
- **Deferred, locked selection:** a focused pane starts unselected; the first
  `↑/↓` locks a row **by its domain key** (not index) and tints the caption
  amber. `tick()` re-resolves the key to its current index each poll and drops it
  if the domain leaves the list — so the acted-on domain can't shift under the 2s
  re-sort. `Esc` releases it, and it also **auto-clears after 15s of input
  inactivity** (`SELECTION_IDLE_TIMEOUT`, checked in `on_frame`; any key/click
  resets the timer, hover doesn't) so a held selection doesn't
  stay stuck if the operator walks away — the panes then resume live scrolling.
- **Server modes:** `ServerMode::Scroll` is the default; lowercase `g` toggles
  modes, and `--servers scroll|list` sets the initial mode. Selection survives
  mode switches and is remapped by server name on poll, so sorting cannot change
  the target of `u`; removing a server clears its selection. Failed servers
  remain selectable, but `u` refuses to use them.
- **Scroll mode:** one row, preserving the original connection/error pane
  heights. When the pool overflows, the active `▶` chip is pinned outside the
  scrolling ring if at least `MIN_RING_W` cells remain; a ` │ ` seam separates
  it from the ring. `Hit` feeds back the ring width, pinned index, and rendered
  offset together so selection freezes exactly the frame shown. `←→` wraps
  through entries and reveals the selected chip. Clearing selection resets
  `marquee_off0` / `marquee_t0` to resume from the frozen offset; `↑` leaves
  the strip for connections.
- **List mode:** the active server comes first, even when down, followed by
  reachable servers in latency order, pending readings, and failed servers;
  names break latency ties. Whole entries wrap into at most two rows, falling
  back to one when height is limited. The renderer reserves those rows before
  laying out the panes and feeds width, row count, and page back through `Hit`.
  Additional rows form manual pages; selecting across a boundary reveals that
  page, while `Esc` clears selection without changing pages. Oversized names
  are clipped at the right edge, retaining latency; actions use the full name.
  Undersized frames preserve the last valid geometry for restoration on resize.
- **Control layer** (§1): contextual keys act on the current selection —
  `e`/`c`/`b`/`d` route the locked domain to escape/corp/block/direct, `t` puts
  it on the hotspot lane (the OS proxy-bypass list — `app::Target::Hotspot`,
  deliberately not a `model::Lane`, which is the connection lane and never
  carries a bypassed host), `u` switches to the selected server, `o` toggles
  the system proxy. Shifted,
  `E`/`C`/`B`/`D`/`T` make the same five edits on the host's **parent suffix**
  (`model::parent_suffix` — `x.y.z.com` → `z.com`; registry second levels take
  one label more, so `x.y.z.co.uk` → `z.co.uk`). The entry is **bare**: measured
  with `sing-box rule-set match` (1.13.14), `domain_suffix: ["z.com"]` already
  declines `xz.com`, so a leading dot would only drop the apex. `classify.rs`
  uses the same boundary rule (`suffix_matches`), so the explainer agrees. `None` — an IP, or
  a host that already is its registrable domain — is **inert with a toast**,
  never a silent fall back to the host: the uppercase key promises a suffix
  entry, and honouring it with the lowercase edit would leave the lane file
  unable to tell which key wrote it. The armed key is the uppercase letter, so
  the two forms can't cross-commit through the double-tap check.
- **Confirm bar, in two phases** (`Armed.domain` doubles as the buffer,
  `Action::ArmEdit` carries the op; `Armed::editing()` is the phase predicate).
  For `DOUBLE_TAP_WINDOW` (500ms) it is a plain confirmation — normal foreground,
  no cursor — and the ten arm keys keep committing/re-arming. After that it is
  amber with a block cursor and the field is live, so those keys type. Typing
  anything opens it immediately; there is nothing left to wait for once the
  operator has said what they want.

  Each phase advertises only the key that works in it (`press e again to apply`,
  then `↵ apply · esc cancel`), so the bar never offers a shortcut that is not
  live. Splitting the behaviours in TIME rather than by a mode flag is what makes
  that honest — a key cannot both commit and type.

  The bar is right-aligned, so its WIDTH positions everything, and the two hints
  differ in length. The tail is therefore laid out at the wider of them and the
  shorter is padded; sized to its own text, the narrower hint pulled the bar in
  and the entry visibly jumped at the phase change. With the padding — and the
  cursor's cell reserved from the start — the width is a function of the entry
  alone, so neither the phase change nor a keystroke moves the cursor or anything
  after it. `the_cursor_and_the_hint_after_it_never_move` pins exactly that,
  anchored on the append cell because it is the one landmark present in both
  phases (phase 1 draws no cursor; `^U` leaves no entry text to find).

  `↵` applies whatever is in the field, so the entry written need not be the one
  proposed. The cursor starts at index **0** and `^W` (`Edit::DropLabel`) strips
  the LEADING dot-component rather than killing backwards — both because a
  hostname is narrowed from the front, which is also what `parent_suffix`
  computes. There is no kill-line; an empty field is a cancel and `Esc` states
  that directly. One consequence: the cursor rides the entry's start, so `^W`
  moves it — the invariant that holds is the append cell, and therefore
  everything from the hint rightward. Every edit restamps `at`, so `ARM_TIMEOUT` is an INACTIVITY timer:
  10s since the last keypress auto-cancels, exactly as `Esc` would and just as
  silently. One value covers both phases — the bar is a live field within half a
  second, so an untouched arm and a half-typed one look identical and it would be
  strange for them to expire on different schedules. An empty buffer commits as a
  cancel, and one containing whitespace is refused rather than silently closed up
  (bash `edit_list` would `tr -d` it and write a different string than the bar
  showed).
- **Over-broad entries are refused** (`model::entry_risk`): a single label (any
  bare TLD, dot-led or not) or a bare registry suffix (`co.uk`, `com.cn`). A lane
  entry is a `domain_suffix`, so `com` routes every `.com` — silent and total,
  and one `^U` away in an editable field. The bar paints the entry in the block
  colour while it is unsafe, so the warning lands before `↵`, and the commit then
  declines outright rather than asking: the operator has already been shown it in
  red, so a keypress is not new information. Matched by SHAPE, never a TLD list —
  new TLDs appear, the mistake's shape does not. The rule lives in
  `rowt_core::lanes::entry_risk` and `rowt <lane> add` enforces it too, so the
  colour painted here and the entry the CLI declines cannot drift apart; the CLI
  offers `--force`, the TUI does not (a keystroke in a text field is not where a
  safety rule should be overridable).
- **Lane filter** is global (both panes) and shows as a `· <lane>` chip in both
  captions. Changing it re-polls immediately (cheap in-memory re-aggregation).
- **Mouse:** wheel scrolls (and focuses) the list under the pointer; clicking a
  row / lane / window-tab activates it; clicking a **server chip** focuses the
  list and selects it *in place* (every visible entry is hit-tested);
  clicking **`sys proxy`** toggles it. Hover over `sys proxy` highlights it — this
  needs any-motion reporting (xterm `1003`, enabled alongside SGR-1006 capture and
  disabled on exit). Clickable regions are recorded into `Hit` each draw.
- **Clipboard:** `y` yanks the selected row's **domain** (bare hostname, both
  panes) via OSC 52 (works over SSH) with an `arboard` fallback; app-level
  single-row drag-select reads the covered glyphs back out of the buffer on
  mouse-up. Paste is out of scope. `ROWT_MONITOR_NO_CLIPBOARD=1` disables the real
  clipboard (tests).
- **Toast:** a transient footer message (copied… / re-probing… / control outcome)
  auto-clears after ~4s (timestamped).

---

## 7. Resource characteristics

Design target: work scales with *new* data, not with the size of logs or the
pool.

- **IO:** idle → only `stat`s. Active → incremental reads proportional to bytes
  appended (not the 512 KB tail). clash calls are local HTTP with short timeouts;
  the blocking stream endpoint is avoided.
- **CPU:** only newly-appended log lines are parsed each ~6s refresh (not the
  whole tail); the errors aggregation re-runs each 2s poll but is a cheap
  in-memory filter/group over the bounded event buffer (so the window can age
  out against the wall clock).
- **RAM:** sparse-lane events pruned to 24h + 40k cap; block lane collapsed to
  per-minute per-domain counters (sub-MB for a normal block lane); `host.json`
  parsed once per change. The rest of the snapshot is small.

---

## 8. Integration & packaging

- `rowt monitor` (`bin/rowt`) `exec`s the `rowt-monitor` binary, resolved next to
  `bin/rowt` in the Homebrew `libexec` (or a local `cargo` build), passing args
  through. Listed in `rowt help`; tab-completion surfaces it via the live command
  registry.
- **Homebrew:** the tap formula `depends_on "rust" => :build` and builds the
  crate into `libexec/bin` (also symlinked as `rowt-monitor`). Guarded on the
  `rowt-monitor/` dir existing so older tarballs still install.
- Shipped in **rowt v2.0.0**; the crate versions independently (`Cargo.toml`).

---

## 9. Testing

- **Golden diff** (`tests/golden.rs`): byte-exact plain-text match at 96/150/212
  vs the original frozen captures, with masked divergences (§10) and a color
  spot-check. These tests and captures are unchanged by the list feature.
- **List and mode tests** (`tests/server_list.rs`, `tests/server_modes.rs`,
  `tests/resize.rs`): paging, sorting, selection, mode switches, CLI options,
  and compact/resized frames. List glyphs match separate
  `renders/rowt-monitor-list-*.txt` captures without masks.
- **Parsers** (`source/parse.rs`): clash JSON → connections/lanes/rates,
  timestamp/civil math, rule normalization, error classification, window
  aggregation, and the split (sparse + block-bucket) aggregation with lane
  filtering.
- **Interactions** (`tests/interaction.rs`): every key/action drives the expected
  state transition (movement/scroll, lane filter cycle/jump/clear + scoping,
  focus switch, stacked fall-through, window cycle/step/set, yank, pause/help,
  persistence across reflow).
- **Headless smoke:** `tmux` drives the real binary (send-keys / capture-pane) to
  confirm the frame renders, the filter chip appears, and it exits cleanly.

Capture filenames retain legacy dimensions: `96x30`, `150x38`, and `212x52`
correspond to actual render sizes **96×41**, **150×30**, and **212×30**, in both
modes. For example, generate list captures at the middle size with:

```sh
rowt-monitor --servers list --render 150x30
rowt-monitor --servers list --theme dark --render-ansi 150x30
rowt-monitor --servers list --theme light --render-ansi 150x30
```

ANSI captures are visual references; the automated golden comparisons use
plain-text glyphs. Preserve the original scroll baselines when updating list
captures.

---

## 10. Intentional deviations from the frozen capture

The original scrolling `.txt` captures are a frozen snapshot of the handoff.
Deliberate deviations are masked in `tests/golden.rs` and covered by dedicated
assertions. List mode uses separate baselines (§9).

- **Logo bottom row** shifted one space left so its stems align with the rows
  above.
- **Identity right column** moved right (67/75 → 70/78) for breathing room, and
  the server-name column is reserved from the pool's longest name so the ms
  column is stable and never collides with `router`; latency shows `—` when
  there's no reading (name greys out).
- **Errors TYPE colored by category** (dns=orange, timeout/reset/refused=red,
  blocked=purple) — the color carries the category.
- **Server strip** shows the active server marked `▶` (the capture excluded it);
  the stats line dropped `active <name>` since it's in the identity band.
- **Connections table** drops the per-row `↑`/`↓` (redundant with the UP/DOWN
  column headers; header rate rows keep theirs), and shows cumulative bytes
  (§5.1). Header/lane rows show `—` when a row has no connections.
- **Status dot** distinguishes LIVE/DOWN/ERROR/PAUSED (the capture only had LIVE),
  and its **label carries the dot's color in every state** — the capture drew a
  green dot beside a white `LIVE`, which made the healthy case the odd one out
  (§4.1). Only the dot breathes; the label holds the un-pulsed color.

---

## 11. Open items / future

- **`brew install` under the sandbox** — `brew fetch` validates the tarball, but
  a full install compiles the crate under Homebrew's build sandbox, which may
  block crates.io. If so, vendor the crates (`cargo vendor` + committed vendor
  dir / resources).
- **Domain interning** for the block buckets, if a block lane ever has dozens of
  always-on domains (would cut the per-bucket string duplication ~6×).
