# rowt metrics — per-domain traffic history

Lightweight, always-on collection of per-domain bytes in/out over time, kept
apart by the port the traffic came in on, with tiered rollup from 5-second
resolution (1 hour) up to daily (1 year), surfaced in the monitor by flipping
the connections pane.

## 1. Data source

The only per-domain byte data sing-box exposes is the clash API's connection
tracker. This build (`with_clash_api`, no `with_v2ray_api`) offers:

- `GET /connections` — snapshot; **also upgrades to a websocket that pushes the
  full snapshot ~1×/second** (verified). Each connection carries a stable `id`
  and **cumulative** `upload`/`download` counters, plus `metadata.host`
  (domain), `chains` (lane) and `metadata.type`, `<inbound type>/<inbound tag>`
  (the port). rowt renders main's inbound as `in` and a named port's as
  `<name>-in`, so `mixed/in` is port `main` and `mixed/vm-in` is port `vm`, the
  names `rowt port list` prints (verified on sing-box 1.13.14, 2026-11-14).
- Top-level `uploadTotal`/`downloadTotal` — **monotonic, loss-free** grand
  totals.

There is no close-event with final bytes: a closed connection simply vanishes
from the next frame. So per-domain accounting is inherently snapshot-diff based.

## 2. Collector (`rowt-collector`)

A separate binary (second `[[bin]]` in the rowt-monitor crate — **not** folded
into the TUI), run as a **sidecar with the router's lifecycle**: `bin/rowt`
spawns it right after `cmd_router up` reports healthy and kills it in
`_router_stop`/limbo. No LaunchAgent, no opt-in; present iff the router is up.

Mechanism — holds the `/connections` **websocket** (push, no poll-scheduler
gaps; idle backoff-reconnect while the router is down = ~zero overhead):

1. Per frame, per connection: `lane = classify_lane(chains)` (skip `block`);
   `domain = host || destinationIP || "?"`; `port = port_of_inbound(type)`.
   Diff cumulative counters against the in-memory per-`id` cursor: `Δ = current
   − last` (saturating, so a sing-box restart / id reuse can't go negative).
   Accumulate `Δ` into the current 5-second bucket keyed `(domain, lane, port)`.
2. **Reconcile** against the monotonic grand totals: `unattributed = ΔgrandTotal
   − Σ Δconn`, bucketed under `("(unattributed)", "-", "-")`. Captures the
   sub-second tail of connections that opened+closed inside one frame, so the
   books always balance against `uploadTotal`/`downloadTotal`. The grand totals
   are not split by port, so neither is this remainder.
3. On 5s bucket rollover, flush the bucket to SQLite (`bin += Δ` upsert).
4. Every 60s, run rollup (§4).
5. On ws disconnect: flush the pending bucket, clear the per-`id` cursor (counters
   reset when sing-box restarts), backoff-reconnect (1s→30s cap).

Because the counters are cumulative and the cursor lives in a persistent process,
a dropped frame loses nothing for still-open connections — the next frame's Δ
covers the gap. Only bytes moved by a connection entirely between two frames are
unattributed (and still land in the reconciliation bucket).

`ROWT_METRICS=off` skips spawning it.

## 3. Storage — SQLite (`~/.config/rowt/metrics/traffic.db`)

macOS ships `sqlite3`; the crate uses `rusqlite` (bundled). WAL mode. Four tiers,
same shape, `WITHOUT ROWID`:

```
sample_5s / sample_1m / sample_1h / sample_1d
  (ts INTEGER, domain TEXT, lane TEXT, bytes_up INTEGER, bytes_dn INTEGER,
   port TEXT DEFAULT '-',
   PRIMARY KEY (ts, domain, lane, port))
meta (k TEXT PRIMARY KEY, v TEXT)   -- schema_version, pid, started, last_write
```

`bytes_up` = upload (↑), `bytes_dn` = download (↓). `ts` = bucket start (epoch s).
`port` = the rowt port the bytes came in on: `main` or a named port's name; `-`
when it is not known. It comes last so the first five columns keep their
version-1 places for a `SELECT *` someone wrote against them.

**Schema version 2** (2026-11-14) added `port`. Version 1 was keyed
`(ts, domain, lane)`, and a key cannot be altered in place, so the collector's
`open_db` rebuilds each tier in one transaction: rename, create, copy with
`port = '-'`, drop. Rows from before the port was recorded say `-`, never
`main`: the store cannot tell which port they came in on. Whether a tier has the
column is read from the table, not from `schema_version`. Two version skews:

- **A new monitor on a version-1 store.** After `brew upgrade` the old collector
  keeps running until the router restarts, so the store stays at version 1 for a
  while. The monitor only reads, never migrates, and reads such a tier as all
  `-`: history shows whole with no port filter, empty with one.
- **An old collector on a version-2 store** (a downgrade). Its upsert names the
  version-1 key, which no longer matches a key, so its writes fail and nothing
  is recorded until rowt is upgraded again. The rows already there are kept.

## 4. Rollup / retention (RRD-style consolidation)

| tier | resolution | retention | folds into |
|------|-----------|-----------|-----------|
| 5s   | 5 s       | 1 hour    | 1m |
| 1m   | 1 min     | 24 hours  | 1h |
| 1h   | 1 hour    | 90 days   | 1d |
| 1d   | 1 day     | 1 year    | (deleted) |

Fold = `INSERT … SELECT (ts/step)*step, domain, lane, port, sum(up), sum(dn) …
WHERE ts < cutoff GROUP BY bucket,domain,lane,port ON CONFLICT DO UPDATE SET +=
…; DELETE … WHERE ts < cutoff`, in one transaction. At a few hundred rows/min
this stays well under ~15 MB steady-state; a named port adds rows only for the
domains its traffic reaches.

## 5. Surfacing in the monitor

No second UX. The connections pane is one conceptually-wide table with a pinned
`host` column; `v` pans the visible columns across `[live | ↑ upload | ↓ download]`
and wraps.

**One unified row list across all views** (so order is stable as you pan): the
live connections (in the source's throughput order) plus the top historical
domains not currently connected, appended and ranked by history. Hosts with no
live connection render **greyed** (`conns == 0`). Selection/route/yank/`e c b d`
key off the domain, so they work in every view. Both directions are loaded at
once, so `v` never re-queries or reorders.

**What a row of the live view means.** Above the line `no connection now`, a
site has at least one connection open: `#` is how many. Below it, a site has
none: it is there for its bytes, and says how long ago it was last seen
(`seen 12m ago`) where a connected site has its rule. That time is the later of
two: the last poll that still had one of its connections open, for one the
monitor watched close; and the end of the newest bucket in the database that
holds its bytes (`last_seen`), which also knows a connection that opened and
closed between two polls. A bucket's end can be up to one bucket too recent:
5 s within the last hour, a minute within a day, an hour within 90 days, then a
day. The `↑`/`↓` views have no such line: their rows are totals
over the past, not about now.

**Which port a row came in on.** With every port shown and more than one to
show, `VIA PORT` names the rowt ports of each row's connections (`main`,
`main,vm`, or the first and how many more, `agents +2`): the port with most
connections first, or, for a site with none, the port last seen first. In a pane
under 84 cells it takes the rule's place. With one port chosen, or `main` the
only one, there is nothing to tell apart and the column is not drawn. `—` is a
site whose port is not known: its bytes were recorded before the store kept it
(schema version 2, above).

- **`v`** pans `live → ▲ upload → ▼ download → live`; the caption shows
  `connections · ▲ upload · <band>`.
- **`s`** (span) — the metrics *timescale band*, a **global** key like `f`/`v`.
  From the Live view the first `s` engages the ▲ upload span view (so the bands
  are visible); after that `s` cycles the band:
  - recent: `1m  5m  1h  24h`   · days: `1d  3d  5d  7d`   · year: `7d 30d 120d 1y`
- **`w`** (+ `[` `]`) — the errors pane's rolling window, **global** (kept separate
  from `s` so neither key needs focus).
- **`f`** (+ `1/2/3/0`) — lane filter, scopes both panes incl. metrics.
- **`P`** — port scope, **global**: `all → main → each named port → all`, from
  `Snapshot::ports` (the inbounds of `host.json`). Unlike `f`, which narrows the
  detail rows and leaves the header aggregate whole, the port scopes everything
  the connections pane counts: the source filters the live connections by
  `RawConn::inbound` before building rows and the per-lane rates, keeps its
  closed-connection carry-over per port (capped per port, so a busy port cannot
  evict a quiet one's totals), and passes the port to `history_map`.
  So the pane reads as if that port were the router's only one. The errors pane
  is scoped too, and each caption names the port (`live connections · port vm`).
  The server-health override still reads every port's escape traffic. `esc`
  clears the scope after the lane filter; a port removed while chosen drops the
  scope on the next tick, with a toast. With main the only port, `P` says how to
  add one instead of cycling.
- **`/`** — host search: a case-insensitive regex (literal-substring fallback if it
  doesn't compile) on the host name, filtering the **detail rows of both panes**,
  composed **AND** with `f`. It never touches the header aggregate — search hides
  rows, it doesn't re-total. `/` opens a footer line-editor (block cursor, full
  mid-string editing: `←/→`, `Home`/`End`, `Backspace`/`Delete`, `Ctrl-U`/`Ctrl-W`);
  rows filter incrementally as you type. `↵` commits + persists (across `v`/`s`/`f`);
  `Esc` in the editor cancels the edit, `Esc` with a committed filter and nothing
  focused clears it. The committed indicator (`/pat/ (n/m)`, `n` = matched conns,
  `m` = conns before search) sits right-aligned in the footer; on a narrow terminal
  it echoes full for 10 s then retreats to `(n/m)`, then hides — the hotkey hints win.

The per-lane bandwidth rate table (`all / escape / corp / direct`) shows in the
header of **every** view. Column semantics: the two short columns render as
**rate** (`/s`), the longer two as **total bytes**; the `↑`/`↓` direction is the
prefix on each column label. A window spans tiers, so each column sums a UNION of
all four tiers filtered by `ts` (recent hour in `sample_5s`, older in the coarser
tiers — time-disjoint post-rollup). Magnitude is the number+unit (B→T); rows keep
the connection order, so no per-row axis is needed.

### Header identity grid

`uptime` moves to the top-right corner; `server` moves up into the top row of the
right column; `collector` status joins the left column under `sys proxy` (both
9-char labels align). Collector status: `on` (pid alive + fresh write) / `off`
(router up, no collector = failed to spawn) / `—` (router down / never run),
color-coded like `watch`.

Also: the `live · connections` caption drops its spurious mid-word dot → `live
connections` (the `·`-as-separator convention stays for real field joins).

## 6. Keys summary (all global — no focus required)

| key | effect |
|-----|--------|
| `v` | flip the connections pane: live / ↑ upload / ↓ download |
| `s` | span — from Live opens ↑ upload, then cycles the band (recent/days/year) |
| `w` `[` `]` | errors pane rolling window |
| `f` `1/2/3/0` | lane filter (scopes both panes) |
| `P` | port scope — one port's traffic and errors (main / each named port / all) |
| `/` | host search — regex filter on both panes (AND with `f`); `↵` commit · `esc` clear |
