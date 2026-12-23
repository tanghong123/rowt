//! Static fixture reproducing the three golden renders in `renders/`. Values
//! are chosen so the formatters (`format.rs`) emit the exact strings shown.
//!
//! A small bounded random-walk is layered on the rates/#conn so the UI shows
//! motion during manual testing — anchored to the render values, never a
//! monotonic climb (see README: `#conn` is concurrency, not a counter).

use crate::model::*;
use crate::source::Source;

pub struct FixtureSource {
    tick: u64,
    /// Deterministic pseudo-random state (no `rand` dep; jitter for liveliness).
    seed: u64,
    /// When true, every field returns its exact anchor value (no jitter). Used
    /// by `--render` so the output matches the golden captures byte-for-byte.
    still: bool,
    /// The port scope (`Source::set_port`). The fixture has two ports: `vm`,
    /// a guest VM's apt mirror and some of its API calls, and `main`, the
    /// rest. Unscoped it shows both, exactly as the golden captures do.
    port: Option<String>,
}

/// The fixture's ports, as `rowt port list` would name them.
const FIXTURE_PORTS: [&str; 2] = ["main", "vm"];

/// The fixture's failures that came in on `vm`; every other one is main's.
const FIXTURE_VM_ERRORS: [&str; 2] = ["dl.google.com", "doubleclick.net"];

impl FixtureSource {
    pub fn new() -> Self {
        FixtureSource { tick: 0, seed: 0x9e3779b97f4a7c15, still: false, port: None }
    }

    /// A motionless fixture: anchors only, for golden-render diffing.
    pub fn still() -> Self {
        FixtureSource { tick: 0, seed: 0x9e3779b97f4a7c15, still: true, port: None }
    }

    /// Which fixture port the scope names: Some(true) = vm, Some(false) =
    /// main, None = unscoped (every port).
    fn scope_is_vm(&self) -> Option<bool> {
        self.port.as_deref().map(|p| p == "vm")
    }

    fn next_unit(&mut self) -> f64 {
        // xorshift64* -> [0,1)
        let mut x = self.seed;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.seed = x;
        ((x.wrapping_mul(0x2545F4914F6CDD1D)) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Jitter a rate by +/- pct around its anchor, clamped non-negative.
    fn jitter(&mut self, base: f64, pct: f64) -> f64 {
        if self.still {
            return base;
        }
        let d = (self.next_unit() * 2.0 - 1.0) * pct;
        (base * (1.0 + d)).max(0.0)
    }

    /// Random-walk a small concurrency count within [lo, hi] around base.
    fn walk_conn(&mut self, base: u32, lo: u32, hi: u32) -> u32 {
        if self.still {
            return base;
        }
        let step = (self.next_unit() * 3.0) as i32 - 1; // -1,0,1
        (base as i32 + step).clamp(lo as i32, hi as i32) as u32
    }
}

impl Default for FixtureSource {
    fn default() -> Self {
        Self::new()
    }
}

const KB: f64 = 1_000.0;
const MB: f64 = 1_000_000.0;

impl Source for FixtureSource {
    fn label(&self) -> &str {
        "fixtures"
    }

    fn history(&mut self, spans: [i64; 4], lane: Option<Lane>) -> crate::source::History {
        // Synthetic history so `v` demos offline. Some hosts overlap the live
        // connections (they'll show live + history); two (netflix / backups) are
        // dormant-only — heavy in history but not connected now — to show the
        // greyed superset rows. Each anchor is a ~24h download total, apportioned
        // across the band columns by span; upload is a fraction.
        //
        // Per port: vm carries all of the debian mirror and 300 MB of the API
        // calls; main the rest. Unscoped is the sum, the anchors as before.
        let all: [(&str, Lane, u64); 6] = [
            ("api.anthropic.com", Lane::Escape, 1_240_000_000),
            ("www.youtube.com", Lane::Escape, 980_000_000),
            ("netflix.com", Lane::Escape, 1_500_000_000), // dormant-only
            ("mirrors.debian.org", Lane::Direct, 128_000_000),
            ("backups.corp.example.com", Lane::Corp, 340_000_000), // dormant-only
            ("mail.google.com", Lane::Escape, 96_000_000),
        ];
        let vm: [(&str, Lane, u64); 2] = [
            ("api.anthropic.com", Lane::Escape, 300_000_000),
            ("mirrors.debian.org", Lane::Direct, 128_000_000),
        ];
        let anchors: Vec<(&str, Lane, u64)> = match self.scope_is_vm() {
            None => all.to_vec(),
            Some(true) => vm.to_vec(),
            Some(false) => all
                .iter()
                .map(|(d, l, day)| (*d, *l, day - vm.iter().find(|v| v.0 == *d).map_or(0, |v| v.2)))
                .filter(|(_, _, day)| *day > 0)
                .collect(),
        };
        let widest = spans[3] as f64;
        anchors
            .iter()
            .filter(|(_, l, _)| lane.is_none_or(|f| *l == f))
            .map(|(dom, l, day)| {
                let dn = *day as f64;
                let up = dn / 6.0;
                let dcols = std::array::from_fn(|i| (dn * (spans[i] as f64 / widest)) as u64);
                let ucols = std::array::from_fn(|i| (up * (spans[i] as f64 / widest)) as u64);
                ((*dom).to_string(), (l.label().to_string(), ucols, dcols))
            })
            .collect()
    }

    /// The three hosts with history and no connection (see `history`), main's.
    fn last_seen(&mut self, _span: i64) -> crate::source::Seen {
        if self.scope_is_vm() == Some(true) {
            return crate::source::Seen::new();
        }
        [("netflix.com", 3 * 3600), ("backups.corp.example.com", 14 * 60), ("mail.google.com", 40)]
            .into_iter()
            .map(|(d, ago)| (d.to_string(), (ago, vec!["main".to_string()])))
            .collect()
    }

    fn poll(&mut self, _window: Window, _lane: Option<Lane>) -> Snapshot {
        // The demo fixture doesn't scope errors by lane (no per-lane fixture
        // data); the live source honours the filter.
        self.tick += 1;

        let conns = vec![
            conn(Lane::Escape, "i.ytimg.com", 443, self.walk_conn(5, 3, 8), self.jitter(8.0 * MB, 0.15), self.jitter(352.2 * MB, 0.1), "domain_suffix"),
            conn(Lane::Escape, "raw.githubusercontent.com", 443, self.walk_conn(2, 1, 4), self.jitter(915.0 * KB, 0.15), self.jitter(96.8 * MB, 0.1), "domain_suffix"),
            conn(Lane::Escape, "fonts.gstatic.com", 443, self.walk_conn(3, 1, 5), self.jitter(12.5 * MB, 0.15), self.jitter(43.1 * MB, 0.1), "domain_suffix"),
            conn(Lane::Escape, "www.youtube.com", 443, self.walk_conn(5, 3, 8), self.jitter(18.2 * MB, 0.15), self.jitter(427.7 * MB, 0.1), "domain_suffix"),
            conn(Lane::Escape, "api.anthropic.com", 443, self.walk_conn(2, 1, 4), self.jitter(376.1 * MB, 0.12), self.jitter(414.4 * MB, 0.1), "domain_suffix"),
            conn(Lane::Escape, "en.wikipedia.org", 443, self.walk_conn(1, 1, 3), self.jitter(1.4 * MB, 0.2), self.jitter(1.8 * MB, 0.2), "domain_suffix"),
            conn(Lane::Corp, "jira.corp.example.com", 443, self.walk_conn(5, 3, 7), self.jitter(8.1 * MB, 0.15), self.jitter(414.6 * MB, 0.1), "domain_suffix"),
            conn(Lane::Direct, "mirrors.debian.org", 443, self.walk_conn(1, 1, 3), self.jitter(509.0 * KB, 0.2), self.jitter(128.6 * MB, 0.12), "final"),
            conn(Lane::Direct, "dl.google.com", 443, self.walk_conn(1, 1, 3), self.jitter(104.0 * KB, 0.2), self.jitter(47.8 * MB, 0.12), "final"),
            conn(Lane::Direct, "gateway.icloud.com", 443, self.walk_conn(2, 1, 4), self.jitter(610.0 * KB, 0.2), self.jitter(519.0 * KB, 0.2), "final"),
        ];

        // Per-lane aggregates match the header rows in the renders.
        let mut lanes = vec![
            LaneAgg { lane: Lane::Escape, up: self.jitter(2.7 * MB, 0.06), down: self.jitter(3.5 * MB, 0.06), conns: 20 },
            LaneAgg { lane: Lane::Corp, up: self.jitter(144.0 * KB, 0.1), down: self.jitter(44.0 * KB, 0.1), conns: 3 },
            LaneAgg { lane: Lane::Direct, up: self.jitter(5.0 * KB, 0.15), down: self.jitter(2.0 * KB, 0.15), conns: 2 },
        ];
        let mut all = AllAgg {
            up: self.jitter(2.9 * MB, 0.05),
            down: self.jitter(3.5 * MB, 0.05),
            conns: 25,
        };
        let mut conns = conns;
        // A port scope: vm's share, or main as the whole less vm's share.
        // vm holds one API connection (120 MB up, 96 MB down so far, moving
        // 0.4/0.6 MB/s) and the debian mirror's one.
        let vm_api = (120.0 * MB, 96.0 * MB);
        let vm_lanes = [(Lane::Escape, 0.4 * MB, 0.6 * MB, 1u32), (Lane::Corp, 0.0, 0.0, 0), (Lane::Direct, 1.0 * KB, 1.0 * KB, 1)];
        match self.scope_is_vm() {
            None => {}
            Some(true) => {
                conns.retain(|c| c.host == "api.anthropic.com" || c.host == "mirrors.debian.org");
                for c in &mut conns {
                    if c.host == "api.anthropic.com" {
                        (c.conns, c.up, c.down) = (1, vm_api.0, vm_api.1);
                    }
                }
                for (l, (lane, up, down, n)) in lanes.iter_mut().zip(vm_lanes) {
                    debug_assert_eq!(l.lane, lane);
                    (l.up, l.down, l.conns) = (up, down, n);
                }
            }
            Some(false) => {
                conns.retain(|c| c.host != "mirrors.debian.org");
                for c in &mut conns {
                    if c.host == "api.anthropic.com" {
                        (c.conns, c.up, c.down) = (c.conns - 1, c.up - vm_api.0, c.down - vm_api.1);
                    }
                }
                for (l, (lane, up, down, n)) in lanes.iter_mut().zip(vm_lanes) {
                    debug_assert_eq!(l.lane, lane);
                    (l.up, l.down, l.conns) = (l.up - up, l.down - down, l.conns - n);
                }
            }
        }
        if let Some(p) = &self.port {
            for c in &mut conns {
                c.via = vec![p.clone()];
            }
            all = AllAgg {
                up: lanes.iter().map(|l| l.up).sum(),
                down: lanes.iter().map(|l| l.down).sum(),
                conns: lanes.iter().map(|l| l.conns).sum(),
            };
        }

        let errors = vec![
            err(15, ErrKind::Timeout, "vpn.corp.example.com"),
            err(13, ErrKind::Blocked, "googlesyndication.com"),
            err(13, ErrKind::Blocked, "doubleclick.net"),
            err(12, ErrKind::Dns, "gateway.icloud.com"),
            err(11, ErrKind::Timeout, "dl.google.com"),
            err(11, ErrKind::Blocked, "criteo.com"),
            err(10, ErrKind::Blocked, "adnxs.com"),
            err(10, ErrKind::Blocked, "google-analytics.com"),
            err(10, ErrKind::Reset, "x.com"),
            err(8, ErrKind::Timeout, "rr5.googlevideo.com"),
        ];
        // A port scope: vm's failures are two of these, main has the rest, and
        // the category totals are counted from the rows the scope keeps.
        let (mut transient, mut persistent, mut blocked) =
            (ErrCat { count: 12, domains: 1 }, ErrCat { count: 50, domains: 5 }, ErrCat { count: 57, domains: 5 });
        let errors = match self.scope_is_vm() {
            None => errors,
            Some(vm) => {
                let kept: Vec<ErrRow> = errors.into_iter().filter(|r| FIXTURE_VM_ERRORS.contains(&r.domain.as_str()) == vm).collect();
                let cat = |f: fn(ErrKind) -> bool| ErrCat {
                    count: kept.iter().filter(|r| f(r.kind)).map(|r| r.count).sum(),
                    domains: kept.iter().filter(|r| f(r.kind)).count() as u32,
                };
                transient = cat(|k| k == ErrKind::Dns);
                persistent = cat(|k| matches!(k, ErrKind::Timeout | ErrKind::Reset | ErrKind::Refused));
                blocked = cat(|k| k == ErrKind::Blocked);
                kept
            }
        };

        // The original capture contains nine healthy servers, including the active one.
        let chips = vec![
            Server { down: false, name: "JP-Tokyo".into(), ms: Some(42), active: true },
            Server { down: false, name: "JP-Osaka".into(), ms: Some(175), active: false },
            Server { down: false, name: "KR-Seoul".into(), ms: Some(72), active: false },
            Server { down: false, name: "DE-Frankfurt".into(), ms: Some(195), active: false },
            Server { down: false, name: "HK-1".into(), ms: Some(82), active: false },
            Server { down: false, name: "SG-1".into(), ms: Some(81), active: false },
            Server { down: false, name: "TW-Taipei".into(), ms: Some(110), active: false },
            Server { down: false, name: "US-LA".into(), ms: Some(151), active: false },
            Server { down: false, name: "NL-Ams".into(), ms: Some(68), active: false },
        ];

        Snapshot {
            identity: Identity {
                mode: "host · en0".into(),
                uptime: "3h 15m".into(),
                server_name: "JP-Tokyo".into(),
                server_ms: Some(42),
                router: "running".into(),
                router_cpu: Some(3.0),
                router_reason: String::new(),
                router_up: true,
                active_ok: Some(true),
                proxy: "on".into(),
                watch: "on".into(),
                watch_age: None,
                collector: "on".into(),
                name_reserve: 8, // matches the golden (JP-Tokyo, ms at col 55)
            },
            monitor_stale: None,
            all,
            lanes,
            conns,
            transient,
            persistent,
            blocked,
            errors,
            servers_total: 10,
            servers_up: 9,
            servers_down: 1,
            probe_age: None,
            active_server: "JP-Tokyo".into(),
            auto_now: None,
            chips,
            ports: FIXTURE_PORTS.iter().map(|p| p.to_string()).collect(),
        }
    }

    fn set_port(&mut self, port: Option<&str>) {
        self.port = port.map(str::to_string);
    }
}

fn conn(lane: Lane, host: &str, port: u16, conns: u32, up: f64, down: f64, rule: &str) -> Conn {
    // The ports `history` shares them out by; a port scope leaves the one.
    let via: &[&str] = match host {
        "api.anthropic.com" => &["main", "vm"],
        "mirrors.debian.org" => &["vm"],
        _ => &["main"],
    };
    Conn { lane, host: host.into(), port, conns, up, down, rule: rule.into(), via: via.iter().map(|p| p.to_string()).collect(), seen_ago: None }
}

fn err(count: u32, kind: ErrKind, domain: &str) -> ErrRow {
    ErrRow { count, kind, domain: domain.into() }
}
