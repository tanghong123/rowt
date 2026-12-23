//! Pure parsers for the live data sources — kept free of I/O so they can be
//! unit-tested against captured sample payloads. `live.rs` wires them to the
//! clash API, config/state files, and lane logs.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use crate::model::*;

/// Block-lane counts, bucketed by minute: `minute -> {(domain, port) -> count}`.
/// The block lane is high-volume but low-cardinality, so per-minute per-domain
/// counters use a fraction of the RAM of raw events (at ~1-minute accuracy).
/// The port (`ErrEvent::port`) keeps a port scope's block count its own.
pub type BlockBuckets = BTreeMap<i64, HashMap<(String, Option<String>), u32>>;

/// Minute index for an epoch-seconds timestamp (bucket key).
pub fn minute_of(secs: i64) -> i64 {
    secs.div_euclid(60)
}

// ---------------- key=value state file ----------------

/// Parse `~/.config/rowt/state` (`key=value` lines).
pub fn parse_state(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

// ---------------- clash /connections ----------------

#[derive(Clone, Debug)]
pub struct RawConn {
    pub id: String,
    pub host: String,
    pub port: u16,
    pub up: u64,   // cumulative bytes
    pub down: u64, // cumulative bytes
    pub chains: Vec<String>,
    pub rule: String,
    /// The rowt port it came in on (`port_of_inbound`): `main`, a named port's
    /// name, or `-` when the feed names no inbound. Not `port`, which is the
    /// destination's.
    pub inbound: String,
}

/// The rowt port a connection came in on, from the feed's `metadata.type`,
/// `<inbound type>/<inbound tag>`. rowt tags main `in` and a named port
/// `<name>-in` (`rowt_core::render`), so `mixed/in` is `main` and
/// `mixed/vm-in` is `vm`, the names `rowt port list` prints. A tag rowt did
/// not render is kept as it is; no tag at all is `-`.
pub fn port_of_inbound(ty: &str) -> String {
    port_of_tag(ty.split_once('/').map(|(_, tag)| tag).unwrap_or(""))
}

/// The rowt port an inbound tag stands for (see `port_of_inbound`).
pub fn port_of_tag(tag: &str) -> String {
    match tag {
        "" => crate::metrics::NO_PORT.to_string(),
        "in" => crate::metrics::MAIN_PORT.to_string(),
        // A port named `-` (tag `--in`) keeps its tag, so it is not taken
        // for the "port not known" marker.
        tag => tag.strip_suffix("-in").filter(|n| !n.is_empty() && *n != crate::metrics::NO_PORT).unwrap_or(tag).to_string(),
    }
}

/// The ports a rendered `host.json` listens on, as `rowt port list` names
/// them: main first, then each named port in the order rowt rendered them.
pub fn ports_of_host(host: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for ib in host.get("inbounds").and_then(|v| v.as_array()).into_iter().flatten() {
        let Some(tag) = ib.get("tag").and_then(|t| t.as_str()) else { continue };
        let port = port_of_tag(tag);
        if port != crate::metrics::NO_PORT && !out.contains(&port) {
            out.push(port);
        }
    }
    if let Some(i) = out.iter().position(|p| p == crate::metrics::MAIN_PORT) {
        let main = out.remove(i);
        out.insert(0, main);
    }
    out
}

/// Identity of a connections-table row: its lane, host, and port.
pub type ConnKey = (Lane, String, u16);

/// Cumulative bytes carried over from a domain's already-**closed** connections,
/// plus its last-seen matched rule (for a dormant row's RULE column). This is
/// what lets the table total a domain's traffic across short-lived connections
/// instead of losing it when each connection drops out of the live set.
#[derive(Clone, Default, Debug)]
pub struct ConnHist {
    pub up: u64,
    pub down: u64,
    pub rule: String,
    /// When one of those connections was last seen open, in epoch seconds
    /// (0 = not known).
    pub seen: i64,
    /// The ports they came in on, the one last seen first. Filled where the
    /// per-port history is read (`live::history_for_port`).
    pub via: Vec<String>,
}

/// Parse the clash `/connections` payload into raw per-connection records.
pub fn parse_connections(v: &Value) -> Vec<RawConn> {
    let mut out = Vec::new();
    let Some(arr) = v.get("connections").and_then(|c| c.as_array()) else {
        return out;
    };
    for c in arr {
        let meta = c.get("metadata").cloned().unwrap_or(Value::Null);
        let host = meta
            .get("host")
            .and_then(|h| h.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| meta.get("destinationIP").and_then(|h| h.as_str()))
            .unwrap_or("")
            .to_string();
        let port = meta
            .get("destinationPort")
            .map(port_of)
            .unwrap_or(0);
        let chains = c
            .get("chains")
            .and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        out.push(RawConn {
            id: c.get("id").and_then(|s| s.as_str()).unwrap_or("").to_string(),
            host,
            port,
            up: c.get("upload").and_then(u64_of).unwrap_or(0),
            down: c.get("download").and_then(u64_of).unwrap_or(0),
            chains,
            rule: normalize_rule(c.get("rule").and_then(|s| s.as_str()).unwrap_or("")),
            inbound: port_of_inbound(meta.get("type").and_then(|s| s.as_str()).unwrap_or("")),
        });
    }
    out
}

fn u64_of(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_f64().map(|f| f as u64))
}

fn port_of(v: &Value) -> u16 {
    v.as_u64()
        .map(|n| n as u16)
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0)
}

/// Clash reports rule kinds in a few shapes: `DomainSuffix`, `Final`, or a
/// verbose `domain_suffix=[a b c...] => route(escape)`. The UI wants just the
/// short snake_case kind (`domain_suffix`, `final`).
pub fn normalize_rule(r: &str) -> String {
    if r.is_empty() {
        return "final".to_string();
    }
    // Verbose form: keep only the kind before the first '=', '[', ' ' or '('.
    let head = r.split(['=', '[', ' ', '(']).next().unwrap_or(r).trim();
    let r = if head.is_empty() { r } else { head };
    if r.chars().any(|c| c.is_uppercase()) && !r.contains('_') {
        // CamelCase -> snake_case
        let mut out = String::new();
        for (i, ch) in r.chars().enumerate() {
            if ch.is_uppercase() {
                if i > 0 {
                    out.push('_');
                }
                out.extend(ch.to_lowercase());
            } else {
                out.push(ch);
            }
        }
        out
    } else {
        r.to_string()
    }
}

/// Which lane a connection took, from its outbound chain.
pub fn classify_lane(chains: &[String], escape_tags: &HashSet<String>) -> Lane {
    let has = |name: &str| chains.iter().any(|c| c == name);
    if has("block") {
        Lane::Block
    } else if has("corp") {
        Lane::Corp
    } else if has("escape") || chains.iter().any(|c| escape_tags.contains(c)) {
        Lane::Escape
    } else {
        Lane::Direct // explicit "direct" chain, or route final = direct
    }
}

/// Build the connections table + per-lane aggregates + the `all` aggregate.
/// `rates` maps connection id -> (up_bytes_per_s, down_bytes_per_s). Block-lane
/// connections are excluded from both the list and the throughput totals.
/// `now` (epoch seconds) is what a closed row's age is counted from.
pub fn build_conn_rows(
    raw: &[RawConn],
    rates: &HashMap<String, (f64, f64)>,
    escape_tags: &HashSet<String>,
    history: &HashMap<ConnKey, ConnHist>,
    now: i64,
) -> (Vec<Conn>, Vec<LaneAgg>, AllAgg) {
    // Group by (lane, host, port) -> concurrency + summed rates.
    struct Agg {
        lane: Lane,
        host: String,
        port: u16,
        conns: u32,
        up: f64,
        down: f64,
        rule: String,
        via: Vec<(String, u32)>, // port -> its connections
        seen_ago: Option<u64>,
    }
    let mut groups: Vec<Agg> = Vec::new();
    let mut lane_up: HashMap<Lane, f64> = HashMap::new();
    let mut lane_down: HashMap<Lane, f64> = HashMap::new();
    let mut lane_conns: HashMap<Lane, u32> = HashMap::new();

    for c in raw {
        let lane = classify_lane(&c.chains, escape_tags);
        if lane == Lane::Block {
            continue;
        }
        // Lane/all aggregates are instantaneous RATES (header shows B/s).
        let (u, d) = rates.get(&c.id).copied().unwrap_or((0.0, 0.0));
        *lane_up.entry(lane).or_default() += u;
        *lane_down.entry(lane).or_default() += d;
        *lane_conns.entry(lane).or_default() += 1;

        // Per-connection row shows cumulative bytes moved over the connection's
        // life (never 0 for a connection that did anything) — idle keep-alives
        // have a 0 instantaneous rate, which is unhelpful in the table.
        let (tu, td) = (c.up as f64, c.down as f64);
        let known = c.inbound != crate::metrics::NO_PORT;
        if let Some(g) = groups.iter_mut().find(|g| g.host == c.host && g.port == c.port && g.lane == lane) {
            g.conns += 1;
            g.up += tu;
            g.down += td;
            match g.via.iter_mut().find(|(p, _)| *p == c.inbound) {
                Some((_, n)) => *n += 1,
                None if known => g.via.push((c.inbound.clone(), 1)),
                None => {}
            }
        } else {
            groups.push(Agg {
                lane,
                host: c.host.clone(),
                port: c.port,
                conns: 1,
                up: tu,
                down: td,
                rule: c.rule.clone(),
                via: if known { vec![(c.inbound.clone(), 1)] } else { Vec::new() },
                seen_ago: None,
            });
        }
    }

    // Fold in each live domain's carried-over history (bytes from its connections
    // that have since closed), so the row totals a domain across short-lived
    // connections rather than only its currently-open ones.
    for g in groups.iter_mut() {
        if let Some(h) = history.get(&(g.lane, g.host.clone(), g.port)) {
            g.up += h.up as f64;
            g.down += h.down as f64;
        }
    }
    // Domains with history but NO live connection this tick → dormant rows
    // (concurrency 0, greyed by the renderer), shown after the live ones.
    let live: HashSet<ConnKey> = groups.iter().map(|g| (g.lane, g.host.clone(), g.port)).collect();
    for (key, h) in history {
        if !live.contains(key) {
            groups.push(Agg {
                lane: key.0,
                host: key.1.clone(),
                port: key.2,
                conns: 0,
                up: h.up as f64,
                down: h.down as f64,
                rule: h.rule.clone(),
                via: h.via.iter().map(|p| (p.clone(), 0)).collect(),
                seen_ago: (h.seen > 0).then(|| (now - h.seen).max(0) as u64),
            });
        }
    }

    // Live rows first, then dormant rows; within each group, by throughput
    // (down+up) desc for a stable, useful ordering. Dormant rows come from a
    // map built afresh each poll, so equal totals are ordered by host and port
    // rather than by that map's random order, which would swap them every
    // tick. Live rows keep the feed's order on a tie, as they always did.
    groups.sort_by(|a, b| {
        (a.conns == 0).cmp(&(b.conns == 0)).then((b.down + b.up).total_cmp(&(a.down + a.up))).then_with(|| {
            if a.conns == 0 && b.conns == 0 {
                (&a.host, a.port).cmp(&(&b.host, b.port))
            } else {
                std::cmp::Ordering::Equal
            }
        })
    });
    let conns: Vec<Conn> = groups
        .into_iter()
        .map(|mut g| {
            // The busiest port first; the sort is stable, so ports with as
            // many (a closed row's all have none) keep the order they came in.
            g.via.sort_by(|a, b| b.1.cmp(&a.1));
            Conn {
                lane: g.lane,
                host: g.host,
                port: g.port,
                conns: g.conns,
                up: g.up,
                down: g.down,
                rule: g.rule,
                via: g.via.into_iter().map(|(p, _)| p).collect(),
                seen_ago: g.seen_ago,
            }
        })
        .collect();

    let mut lanes = Vec::new();
    for lane in Lane::FILTERABLE {
        lanes.push(LaneAgg {
            lane,
            up: lane_up.get(&lane).copied().unwrap_or(0.0),
            down: lane_down.get(&lane).copied().unwrap_or(0.0),
            conns: lane_conns.get(&lane).copied().unwrap_or(0),
        });
    }
    let all = AllAgg {
        up: lane_up.values().sum(),
        down: lane_down.values().sum(),
        conns: lane_conns.values().sum(),
    };
    (conns, lanes, all)
}

// ---------------- lane logs ----------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrEvent {
    pub secs: i64,
    pub domain: String,
    pub kind: ErrKind,
    pub lane: Lane, // which lane logged it (for the lane filter)
    /// The rowt port the connection came in on (`main` or a named port's
    /// name), from the lane log's fourth field; `None` on a line without one —
    /// logged before rowt #s132, or by a router with no named port. Such a
    /// failure counts only when every port is shown.
    pub port: Option<String>,
}

/// Classify a lane-log error message into a UI category.
pub fn classify_err(is_block: bool, msg: &str) -> ErrKind {
    if is_block {
        return ErrKind::Blocked;
    }
    let m = msg.to_ascii_lowercase();
    if m.contains("lookup") || m.contains("no such host") || m.contains("server misbehaving") {
        ErrKind::Dns
    } else if m.contains("refused") {
        ErrKind::Refused
    } else if m.contains("reset") {
        ErrKind::Reset
    } else if m.contains("timeout") || m.contains("deadline exceeded") || m.contains("timed out") {
        ErrKind::Timeout
    } else {
        // unreachable / broken pipe / etc. — persistent
        ErrKind::Reset
    }
}

/// Parse one lane-log line (TSV: `timestamp\tdomain\tmessage[\tport]`) for
/// `lane`. The port is last, so a reader that knows only three fields reads
/// it as part of the message; it is taken as a port only when it looks like
/// one (a port name is letters, digits, `-` and `_`).
pub fn parse_lane_line(line: &str, lane: Lane) -> Option<ErrEvent> {
    let mut it = line.splitn(3, '\t');
    let ts = it.next()?;
    let domain = it.next()?;
    let rest = it.next().unwrap_or("");
    let (msg, port) = match rest.rsplit_once('\t') {
        Some((m, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') => (m, Some(p.to_string())),
        _ => (rest, None),
    };
    Some(ErrEvent {
        secs: parse_ts(ts)?,
        domain: domain.to_string(),
        kind: classify_err(lane == Lane::Block, msg),
        lane,
        port,
    })
}

/// Parse a whole `lane-*.log` (TSV: `timestamp\tdomain\tmessage[\tport]`).
pub fn parse_lane_log(text: &str, lane: Lane) -> Vec<ErrEvent> {
    text.lines().filter_map(|l| parse_lane_line(l, lane)).collect()
}

/// Aggregate events within the window (referenced to the newest event, so it is
/// timezone-agnostic). Returns (transient, persistent, blocked, rows).
/// (transient, persistent, blocked, per-domain rows sorted by count).
pub type ErrAgg = (ErrCat, ErrCat, ErrCat, Vec<ErrRow>);

pub fn aggregate_errors(events: &[ErrEvent], window_secs: i64) -> ErrAgg {
    let now = events.iter().map(|e| e.secs).max().unwrap_or(0);
    let cutoff = now - window_secs;

    let mut tr_ev = 0u32;
    let mut pe_ev = 0u32;
    let mut bl_ev = 0u32;
    let mut tr_dom: HashSet<&str> = HashSet::new();
    let mut pe_dom: HashSet<&str> = HashSet::new();
    let mut bl_dom: HashSet<&str> = HashSet::new();

    // per-domain: total count + kind tally
    let mut per: HashMap<&str, (u32, HashMap<ErrKind, u32>)> = HashMap::new();

    for e in events.iter().filter(|e| e.secs >= cutoff) {
        match category(e.kind) {
            Cat::Transient => {
                tr_ev += 1;
                tr_dom.insert(&e.domain);
            }
            Cat::Persistent => {
                pe_ev += 1;
                pe_dom.insert(&e.domain);
            }
            Cat::Blocked => {
                bl_ev += 1;
                bl_dom.insert(&e.domain);
            }
        }
        let entry = per.entry(&e.domain).or_insert((0, HashMap::new()));
        entry.0 += 1;
        *entry.1.entry(e.kind).or_default() += 1;
    }

    let mut rows: Vec<ErrRow> = per
        .into_iter()
        .map(|(dom, (count, kinds))| {
            let kind = kinds
                .into_iter()
                .max_by_key(|(_, n)| *n)
                .map(|(k, _)| k)
                .unwrap_or(ErrKind::Reset);
            ErrRow {
                count,
                kind,
                domain: dom.to_string(),
            }
        })
        .collect();
    rows.sort_by(|a, b| b.count.cmp(&a.count).then(a.domain.cmp(&b.domain)));

    (
        ErrCat { count: tr_ev, domains: tr_dom.len() as u32 },
        ErrCat { count: pe_ev, domains: pe_dom.len() as u32 },
        ErrCat { count: bl_ev, domains: bl_dom.len() as u32 },
        rows,
    )
}

/// Aggregate the errors pane from sparse non-block events (exact, per-event) plus
/// the block-lane minute buckets. `now` is the newest timestamp across both.
/// Block counts are bucket-accurate (~1 minute) at the window boundary. When
/// `lane_filter` is set, only that lane's failures are counted and the block
/// category is dropped (block is its own lane, not escape/corp/direct). When
/// `port` is set, only failures and blocks that came in on that port count,
/// in every category; one whose port is unknown counts under no port.
pub fn aggregate_split(non_block: &[ErrEvent], blocks: &BlockBuckets, window_secs: i64, now: i64, lane_filter: Option<Lane>, port: Option<&str>) -> ErrAgg {
    let cutoff = now - window_secs;
    let on_port = |p: &Option<String>| port.is_none_or(|want| p.as_deref() == Some(want));

    // Non-block lanes: exact per-domain aggregation, scoped to the lane filter.
    let mut tr_ev = 0u32;
    let mut pe_ev = 0u32;
    let mut tr_dom: HashSet<&str> = HashSet::new();
    let mut pe_dom: HashSet<&str> = HashSet::new();
    let mut per: HashMap<&str, (u32, HashMap<ErrKind, u32>)> = HashMap::new();
    for e in non_block
        .iter()
        .filter(|e| e.secs >= cutoff && lane_filter.is_none_or(|l| e.lane == l) && on_port(&e.port))
    {
        match category(e.kind) {
            Cat::Transient => {
                tr_ev += 1;
                tr_dom.insert(&e.domain);
            }
            Cat::Persistent => {
                pe_ev += 1;
                pe_dom.insert(&e.domain);
            }
            Cat::Blocked => {} // block lane isn't kept as raw events
        }
        let entry = per.entry(&e.domain).or_insert((0, HashMap::new()));
        entry.0 += 1;
        *entry.1.entry(e.kind).or_default() += 1;
    }

    // Block lane: sum minute buckets from the window's start minute onward.
    // Skipped entirely when a specific lane is filtered (block is not that lane).
    let mut bl_ev = 0u32;
    let mut bl_dom: HashMap<&str, u32> = HashMap::new();
    if lane_filter.is_none() {
        for (_min, counts) in blocks.range(minute_of(cutoff)..) {
            for ((dom, p), cnt) in counts {
                if !on_port(p) {
                    continue;
                }
                bl_ev = bl_ev.saturating_add(*cnt);
                *bl_dom.entry(dom.as_str()).or_default() += cnt;
            }
        }
    }

    let mut rows: Vec<ErrRow> = per
        .into_iter()
        .map(|(dom, (count, kinds))| {
            let kind = kinds.into_iter().max_by_key(|(_, n)| *n).map(|(k, _)| k).unwrap_or(ErrKind::Reset);
            ErrRow { count, kind, domain: dom.to_string() }
        })
        .collect();
    for (dom, cnt) in &bl_dom {
        rows.push(ErrRow { count: *cnt, kind: ErrKind::Blocked, domain: (*dom).to_string() });
    }
    rows.sort_by(|a, b| b.count.cmp(&a.count).then(a.domain.cmp(&b.domain)));

    (
        ErrCat { count: tr_ev, domains: tr_dom.len() as u32 },
        ErrCat { count: pe_ev, domains: pe_dom.len() as u32 },
        ErrCat { count: bl_ev, domains: bl_dom.len() as u32 },
        rows,
    )
}

enum Cat {
    Transient,
    Persistent,
    Blocked,
}

fn category(k: ErrKind) -> Cat {
    match k {
        ErrKind::Dns => Cat::Transient,
        ErrKind::Timeout | ErrKind::Reset | ErrKind::Refused => Cat::Persistent,
        ErrKind::Blocked => Cat::Blocked,
    }
}

pub fn window_secs(w: Window) -> i64 {
    match w {
        Window::M5 => 5 * 60,
        Window::M10 => 10 * 60,
        Window::H1 => 60 * 60,
        Window::H24 => 24 * 60 * 60,
    }
}

// ---------------- time ----------------

/// Parse `YYYY-MM-DD HH:MM:SS` to seconds (tz-agnostic; only differences are
/// used, and all lane-log timestamps share one clock).
pub fn parse_ts(s: &str) -> Option<i64> {
    let (d, t) = s.split_once(' ')?;
    let mut di = d.split('-');
    let y: i64 = di.next()?.trim().parse().ok()?;
    let m: i64 = di.next()?.parse().ok()?;
    let da: i64 = di.next()?.parse().ok()?;
    let mut ti = t.split(':');
    let h: i64 = ti.next()?.parse().ok()?;
    let mi: i64 = ti.next()?.parse().ok()?;
    let se: i64 = ti.next()?.trim().parse().ok()?;
    Some(days_from_civil(y, m, da) * 86400 + h * 3600 + mi * 60 + se)
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn state_parse() {
        let s = parse_state("clash_secret=abc\nselected=Hong-Server\nmode=host\n");
        assert_eq!(s["selected"], "Hong-Server");
        assert_eq!(s["mode"], "host");
    }

    #[test]
    fn ts_and_civil() {
        // 2026-07-04 15:25:44 vs 2026-07-04 15:20:44 == 300s apart
        let a = parse_ts("2026-07-04 15:25:44").unwrap();
        let b = parse_ts("2026-07-04 15:20:44").unwrap();
        assert_eq!(a - b, 300);
        // 1970-01-01 00:00:00 == 0
        assert_eq!(parse_ts("1970-01-01 00:00:00").unwrap(), 0);
    }

    #[test]
    fn rule_normalization() {
        assert_eq!(normalize_rule("DomainSuffix"), "domain_suffix");
        assert_eq!(normalize_rule("Final"), "final");
        assert_eq!(normalize_rule("domain_suffix"), "domain_suffix");
        assert_eq!(normalize_rule(""), "final");
    }

    #[test]
    fn lane_classification() {
        let esc: HashSet<String> = ["Hong-Server", "Ds415"].iter().map(|s| s.to_string()).collect();
        assert_eq!(classify_lane(&["Hong-Server".into(), "escape".into()], &esc), Lane::Escape);
        assert_eq!(classify_lane(&["Ds415".into()], &esc), Lane::Escape);
        assert_eq!(classify_lane(&["corp".into()], &esc), Lane::Corp);
        assert_eq!(classify_lane(&["block".into()], &esc), Lane::Block);
        assert_eq!(classify_lane(&["direct".into()], &esc), Lane::Direct);
        assert_eq!(classify_lane(&[], &esc), Lane::Direct);
    }

    #[test]
    fn err_classification() {
        assert_eq!(classify_err(true, "operation not permitted"), ErrKind::Blocked);
        assert_eq!(classify_err(false, "lookup x: broken pipe"), ErrKind::Dns);
        assert_eq!(classify_err(false, "dial tcp 1.2.3.4:443: i/o timeout"), ErrKind::Timeout);
        assert_eq!(classify_err(false, "connect: connection refused"), ErrKind::Refused);
        assert_eq!(classify_err(false, "read: connection reset by peer"), ErrKind::Reset);
        assert_eq!(classify_err(false, "connect: network is unreachable"), ErrKind::Reset);
    }

    #[test]
    fn connections_parse_and_aggregate() {
        let v = json!({
            "connections": [
                {"id":"a","metadata":{"host":"api.anthropic.com","destinationPort":"443"},
                 "upload":100,"download":200,"chains":["Hong-Server","escape"],"rule":"DomainSuffix"},
                {"id":"b","metadata":{"host":"api.anthropic.com","destinationPort":"443"},
                 "upload":10,"download":20,"chains":["Hong-Server","escape"],"rule":"DomainSuffix"},
                {"id":"c","metadata":{"host":"ads.example","destinationPort":"443"},
                 "upload":5,"download":5,"chains":["block"],"rule":"RuleSet"},
                {"id":"d","metadata":{"host":"baidu.com","destinationPort":"443"},
                 "upload":1,"download":1,"chains":["direct"],"rule":"Final"}
            ]
        });
        let raw = parse_connections(&v);
        assert_eq!(raw.len(), 4);
        let esc: HashSet<String> = ["Hong-Server"].iter().map(|s| s.to_string()).collect();
        let mut rates = HashMap::new();
        rates.insert("a".to_string(), (1000.0, 2000.0));
        rates.insert("b".to_string(), (100.0, 200.0));
        rates.insert("d".to_string(), (5.0, 5.0));
        let hist: HashMap<ConnKey, ConnHist> = HashMap::new();
        let (conns, lanes, all) = build_conn_rows(&raw, &rates, &esc, &hist, 1_000);
        // block excluded; anthropic grouped (concurrency 2)
        let anth = conns.iter().find(|c| c.host == "api.anthropic.com").unwrap();
        assert_eq!(anth.conns, 2);
        assert_eq!(anth.lane, Lane::Escape);
        assert_eq!(anth.rule, "domain_suffix");
        // Per-connection column = cumulative bytes (upload 100 + 10), not rate.
        assert_eq!(anth.up, 110.0);
        assert!(!conns.iter().any(|c| c.host == "ads.example"), "block excluded");
        let esc_lane = lanes.iter().find(|l| l.lane == Lane::Escape).unwrap();
        assert_eq!(esc_lane.conns, 2);
        assert_eq!(all.conns, 3); // escape 2 + direct 1, block excluded
        assert_eq!(all.down, 2205.0);
    }

    #[test]
    fn inbound_names_the_rowt_port() {
        // The shapes sing-box 1.13's clash feed was seen to carry, plus the edges.
        assert_eq!(port_of_inbound("mixed/in"), "main");
        assert_eq!(port_of_inbound("mixed/vm-in"), "vm");
        assert_eq!(port_of_inbound("mixed/guest-net-in"), "guest-net");
        assert_eq!(port_of_inbound("mixed/other"), "other", "a tag rowt did not render is kept");
        assert_eq!(port_of_inbound("mixed/-in"), "-in", "an empty name is not a port");
        assert_eq!(port_of_inbound("mixed/--in"), "--in", "a port named - is not the no-port marker");
        assert_eq!(port_of_inbound("mixed"), "-");
        assert_eq!(port_of_inbound(""), "-");
        let v = json!({"connections": [
            {"id":"a","metadata":{"host":"x.example","destinationPort":"443","type":"mixed/vm-in"},"upload":1,"download":2,"chains":["direct"]},
            {"id":"b","metadata":{"host":"x.example","destinationPort":"443"},"upload":1,"download":2,"chains":["direct"]}
        ]});
        let raw = parse_connections(&v);
        assert_eq!(raw[0].inbound, "vm");
        assert_eq!(raw[1].inbound, "-", "no type in the feed");
    }

    #[test]
    fn dormant_rows_with_equal_totals_keep_one_order() {
        // Two closed connections with the same totals, handed over in either
        // order (a HashMap's), come out the same way round.
        let k = |h: &str| (Lane::Direct, h.to_string(), 443u16);
        let h = |n: u64| ConnHist { up: n, down: n, ..Default::default() };
        let a: HashMap<ConnKey, ConnHist> = [(k("b.example"), h(5)), (k("a.example"), h(5))].into_iter().collect();
        let b: HashMap<ConnKey, ConnHist> = [(k("a.example"), h(5)), (k("b.example"), h(5))].into_iter().collect();
        let esc = HashSet::new();
        let hosts = |m: &HashMap<ConnKey, ConnHist>| {
            build_conn_rows(&[], &HashMap::new(), &esc, m, 1_000).0.into_iter().map(|c| c.host).collect::<Vec<_>>()
        };
        assert_eq!(hosts(&a), vec!["a.example", "b.example"]);
        assert_eq!(hosts(&b), hosts(&a));
    }

    #[test]
    fn ports_of_host_lists_main_then_named_ports() {
        // The inbounds rowt_core::render writes: main's `in`, then `<name>-in`.
        let host = json!({"inbounds": [
            {"type":"mixed","tag":"in","listen":"127.0.0.1","listen_port":7890},
            {"type":"mixed","tag":"vm-in","listen":"127.0.0.1","listen_port":7891},
            {"type":"mixed","tag":"guest-in","listen":"127.0.0.1","listen_port":7892}
        ]});
        assert_eq!(ports_of_host(&host), vec!["main", "vm", "guest"]);
        assert_eq!(ports_of_host(&json!({"inbounds": [{"tag":"in"}]})), vec!["main"]);
        assert!(ports_of_host(&json!({})).is_empty(), "no inbounds, no ports");
    }

    #[test]
    fn conn_rows_merge_history_and_add_dormant_rows() {
        let v = json!({
            "connections": [
                {"id":"a","metadata":{"host":"api.anthropic.com","destinationPort":"443"},
                 "upload":100,"download":200,"chains":["Hong-Server","escape"],"rule":"DomainSuffix"}
            ]
        });
        let mut raw = parse_connections(&v);
        // Three more to it: two on `agents`, and one whose port the router didn't tell.
        for (id, port) in [("b", "agents"), ("c", "agents"), ("d", crate::metrics::NO_PORT)] {
            raw.push(RawConn { id: id.into(), up: 0, down: 0, inbound: port.into(), ..raw[0].clone() });
        }
        raw[0].inbound = "main".into();
        let esc: HashSet<String> = ["Hong-Server"].iter().map(|s| s.to_string()).collect();
        let rates = HashMap::new();
        let mut hist: HashMap<ConnKey, ConnHist> = HashMap::new();
        // anthropic has carried-over history from earlier closed connections…
        hist.insert(
            (Lane::Escape, "api.anthropic.com".into(), 443),
            ConnHist { up: 900, down: 800, rule: "domain_suffix".into(), seen: 940, via: vec!["main".into()] },
        );
        // …and github is dormant (history only, no live connection now).
        hist.insert(
            (Lane::Escape, "github.com".into(), 443),
            ConnHist { up: 5000, down: 50, rule: "domain_suffix".into(), seen: 940, via: vec!["vm".into(), "main".into()] },
        );
        let (conns, _lanes, _all) = build_conn_rows(&raw, &rates, &esc, &hist, 1_000);

        // Live domain totals live cumulative + history: 100+900 up, 200+800 down.
        let anth = conns.iter().find(|c| c.host == "api.anthropic.com").unwrap();
        assert_eq!(anth.conns, 4);
        assert_eq!(anth.up, 1000.0);
        assert_eq!(anth.down, 1000.0);
        // Its ports, the one with the most connections first, an unknown one never
        // named; connected, so no age.
        assert_eq!((anth.via.join(","), anth.seen_ago), ("agents,main".into(), None));

        // Dormant domain present with concurrency 0 and its history bytes, last seen
        // at 940 of 1000, on the ports its history names.
        let gh = conns.iter().find(|c| c.host == "github.com").unwrap();
        assert_eq!(gh.conns, 0);
        assert_eq!((gh.via.join(","), gh.seen_ago), ("vm,main".into(), Some(60)));
        assert_eq!(gh.up, 5000.0);
        assert_eq!(gh.down, 50.0);

        // Ordering: every live row (conns>0) precedes every dormant row (conns==0),
        // even though github (5050) out-totals anthropic (2000).
        let first_dormant = conns.iter().position(|c| c.conns == 0).unwrap();
        assert!(conns[..first_dormant].iter().all(|c| c.conns > 0));
        assert_eq!(conns[first_dormant].host, "github.com");
    }

    #[test]
    fn split_aggregation_buckets_block_lane() {
        // Non-block: one direct timeout (persistent), one direct dns (transient).
        let non_block = vec![
            ErrEvent { secs: 600, domain: "dl.google.com".into(), kind: ErrKind::Timeout, lane: Lane::Direct, port: None },
            ErrEvent { secs: 590, domain: "gateway.icloud.com".into(), kind: ErrKind::Dns, lane: Lane::Direct, port: None },
        ];
        // Block buckets: ads.example 5x + trk.example 2x at minute 10 (600s), and
        // ads.example 3x back at minute 0 (0s, outside a 5m window). now = 600.
        let mut blocks: BlockBuckets = BlockBuckets::new();
        blocks.entry(minute_of(600)).or_default().insert(("ads.example".into(), None), 5);
        blocks.entry(minute_of(600)).or_default().insert(("trk.example".into(), None), 2);
        blocks.entry(minute_of(0)).or_default().insert(("ads.example".into(), None), 3);

        // 10-minute window, no lane filter -> cutoff 0 -> includes everything.
        let (tr, pe, bl, rows) = aggregate_split(&non_block, &blocks, 10 * 60, 600, None, None);
        assert_eq!(tr.count, 1); // dns
        assert_eq!(pe.count, 1); // timeout
        assert_eq!(bl.count, 5 + 2 + 3); // all block events
        assert_eq!(bl.domains, 2); // ads.example, trk.example
        // ads.example totals 8 across buckets -> top row, marked blocked.
        assert_eq!(rows[0].domain, "ads.example");
        assert_eq!(rows[0].count, 8);
        assert_eq!(rows[0].kind, ErrKind::Blocked);

        // 5-minute window (cutoff 300 -> minute 5): drops the minute-0 bucket.
        let (_, _, bl5, _) = aggregate_split(&non_block, &blocks, 5 * 60, 600, None, None);
        assert_eq!(bl5.count, 5 + 2); // only minute-10 buckets

        // Lane filter = direct: keep the direct failures, drop the block lane.
        let (trd, ped, bld, _) = aggregate_split(&non_block, &blocks, 10 * 60, 600, Some(Lane::Direct), None);
        assert_eq!(ped.count, 1); // direct timeout
        assert_eq!(trd.count, 1); // direct dns
        assert_eq!(bld.count, 0); // block is not the direct lane

        // Lane filter = escape: no escape events -> everything empty.
        let (_, pee, ble, rowse) = aggregate_split(&non_block, &blocks, 10 * 60, 600, Some(Lane::Escape), None);
        assert_eq!(pee.count, 0);
        assert_eq!(ble.count, 0);
        assert!(rowse.is_empty());
    }

    #[test]
    fn a_lane_log_line_may_name_the_port_it_came_in_on() {
        let e = parse_lane_line("2026-12-01 16:29:29\trefused.example\tdial tcp 192.0.2.1:1: connect: connection refused\tagents", Lane::Direct).unwrap();
        assert_eq!(e.port.as_deref(), Some("agents"));
        assert_eq!(e.kind, ErrKind::Refused);
        let e = parse_lane_line("2026-12-01 16:29:29\tblocked.example\toperation not permitted\tmain", Lane::Block).unwrap();
        assert_eq!(e.port.as_deref(), Some("main"));
        let e = parse_lane_line("2026-12-01 16:29:29\ta.example\ti/o timeout", Lane::Direct).unwrap();
        assert_eq!(e.port, None, "a line from before ports, or from a router with none");
        let e = parse_lane_line("2026-12-01 16:29:29\ta.example\tdial: bad\tthing here", Lane::Direct).unwrap();
        assert_eq!(e.port, None, "a tab inside the message is not a port");
    }

    #[test]
    fn a_port_scope_counts_only_that_ports_failures_and_blocks() {
        let ev = |dom: &str, kind, port: Option<&str>| ErrEvent { secs: 600, domain: dom.into(), kind, lane: Lane::Direct, port: port.map(str::to_string) };
        let non_block = vec![
            ev("vm-only.example", ErrKind::Timeout, Some("vm")),
            ev("main-only.example", ErrKind::Dns, Some("main")),
            ev("unknown.example", ErrKind::Reset, None),
        ];
        let mut blocks: BlockBuckets = BlockBuckets::new();
        let m = blocks.entry(minute_of(600)).or_default();
        m.insert(("ads.example".into(), Some("vm".into())), 4);
        m.insert(("ads.example".into(), Some("main".into())), 7);
        m.insert(("trk.example".into(), None), 2);

        let (tr, pe, bl, rows) = aggregate_split(&non_block, &blocks, 600, 600, None, Some("vm"));
        assert_eq!((tr.count, pe.count, bl.count), (0, 1, 4));
        assert_eq!(rows.iter().map(|r| (r.domain.as_str(), r.count)).collect::<Vec<_>>(),
                   vec![("ads.example", 4), ("vm-only.example", 1)]);

        let (tr, pe, bl, _) = aggregate_split(&non_block, &blocks, 600, 600, None, Some("main"));
        assert_eq!((tr.count, pe.count, bl.count), (1, 0, 7));

        // Every port: all of it, the lines with no port included.
        let (tr, pe, bl, _) = aggregate_split(&non_block, &blocks, 600, 600, None, None);
        assert_eq!((tr.count, pe.count, bl.count), (1, 2, 13));
    }

    #[test]
    fn error_aggregation_window() {
        let log = "\
2026-07-04 10:00:00\tvpn.corp.example.com\tdial tcp 1.1.1.1:443: i/o timeout
2026-07-04 10:00:10\tvpn.corp.example.com\tdial tcp 1.1.1.1:443: i/o timeout
2026-07-04 10:05:00\tgateway.icloud.com\tlookup gateway.icloud.com: broken pipe
2026-07-04 09:00:00\told.example.com\tdial tcp: i/o timeout";
        let events = parse_lane_log(log, Lane::Direct);
        assert_eq!(events.len(), 4);
        // 10m window referenced to newest (10:05:00) -> excludes the 09:00 event
        let (tr, pe, bl, rows) = aggregate_errors(&events, 10 * 60);
        assert_eq!(pe.count, 2); // two timeouts
        assert_eq!(pe.domains, 1);
        assert_eq!(tr.count, 1); // one dns
        assert_eq!(bl.count, 0);
        assert_eq!(rows[0].domain, "vpn.corp.example.com");
        assert_eq!(rows[0].count, 2);
        assert_eq!(rows[0].kind, ErrKind::Timeout);
        assert!(!rows.iter().any(|r| r.domain == "old.example.com"), "outside window");
    }

    #[test]
    fn window_retires_entries_as_now_advances() {
        // The live source references the window to WALL-CLOCK now, not the newest
        // event — so with a *fixed* event set, entries age out as `now` moves.
        let non_block = vec![
            ErrEvent { secs: 1000, domain: "a.example".into(), kind: ErrKind::Timeout, lane: Lane::Direct, port: None },
            ErrEvent { secs: 1000, domain: "a.example".into(), kind: ErrKind::Timeout, lane: Lane::Direct, port: None },
        ];
        let blocks = BlockBuckets::new();
        // now just after the events (5m window): still visible.
        let (_, pe, _, rows) = aggregate_split(&non_block, &blocks, 5 * 60, 1000, None, None);
        assert_eq!(pe.count, 2);
        assert_eq!(rows.len(), 1);
        // now advanced 6 minutes past the events (still no new events): retired.
        let (_, pe_later, _, rows_later) = aggregate_split(&non_block, &blocks, 5 * 60, 1000 + 6 * 60, None, None);
        assert_eq!(pe_later.count, 0, "events older than the window age out even with nothing new arriving");
        assert!(rows_later.is_empty());
    }
}
