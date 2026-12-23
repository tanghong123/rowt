//! Data sources sit behind one trait so the UI can run against fixtures first
//! and real adapters later. A source is polled once per 2s tick with the
//! currently-selected error window (it scopes the log re-aggregation).

use std::collections::HashMap;

use crate::model::{Lane, Snapshot, Window};

/// Per-domain byte history keyed by domain: `(dominant_lane, [up per col], [dn
/// per col])` over the band's four spans (see `metrics::history_map`).
pub type History = HashMap<String, (String, [u64; 4], [u64; 4])>;

/// When each domain of the saved history last moved bytes, in seconds ago, and
/// the ports it came in on, the one last used first (see `metrics::last_seen`).
pub type Seen = HashMap<String, (u64, Vec<String>)>;

pub mod fixtures;
pub mod parse;
pub mod live;

/// Result of a control command (server switch / lane edit / proxy toggle),
/// surfaced back to the UI as a transient footer toast. Errors carry the CLI's
/// first stderr line so a failure (e.g. `proxy on` with the router down) is
/// visible rather than a silent no-op (CONTROLS.md §9.2).
#[derive(Clone, Debug)]
pub enum CtlOutcome {
    Ok(String),
    Err(String),
}

pub trait Source {
    /// Produce one observation. `window` scopes the errors/blocked aggregation;
    /// `lane` (the active lane filter) scopes both the connections list and the
    /// errors pane (None = all lanes).
    fn poll(&mut self, window: Window, lane: Option<Lane>) -> Snapshot;

    /// Per-domain byte history over the band's four spans, for the flipped
    /// connections views (both directions, so `v` need not re-query). `lane`
    /// scopes to one lane. Default empty — the store is a live-only concern.
    fn history(&mut self, _spans: [i64; 4], _lane: Option<Lane>) -> History {
        History::new()
    }

    /// How long ago each domain of the last `span` seconds of saved history was
    /// last seen, for the rows with no connection now. Default empty, as
    /// `history` is.
    fn last_seen(&mut self, _span: i64) -> Seen {
        Seen::new()
    }

    /// Scope later polls and history reads to one rowt port (`main` or a named
    /// port, as `Snapshot::ports` lists them); `None` = every port. Unlike the
    /// lane filter, which narrows only the detail rows, a port scope narrows
    /// what the connections pane counts, its header rates included: it shows
    /// that port's traffic as if it were the only one. The errors pane stays
    /// whole, since the lane logs do not say which port a line came in on.
    fn set_port(&mut self, _port: Option<&str>) {}

    /// Request an immediate server re-probe, or explain why it cannot start.
    fn force_probe(&self) -> Result<(), &'static str> { Err("probe unavailable") }

    /// Refresh saved subscriptions off the UI thread; completion goes to `drain_ctl`.
    fn update_subscriptions(&self) -> Result<(), &'static str> { Err("subscription update unavailable") }

    // ---- control layer (CONTROLS.md) — default no-ops so fixtures stay inert.
    // Each spawns the corresponding `rowt` command off the UI thread and reports
    // its outcome via `drain_ctl`. Lane edits pass `--no-reload`; the reload is
    // batched by the UI and fired via `reload_router` on the debounce timer.

    /// Select the escape server: `rowt use <tag>`, or `rowt use auto` for urltest
    /// selection. Pin → pin is a live clash switch; entering or leaving auto
    /// restarts the router (rowt renders the urltest group in or out).
    fn use_server(&self, _tag: &str) {}
    /// Route a domain into a lane (`rowt <lane> add <domain> --no-reload`).
    fn route_lane(&self, _domain: &str, _lane: Lane) {}
    /// Put a domain on the hotspot lane — the OS proxy-bypass list, for a
    /// venue's captive-portal page (`rowt hotspot add <domain> --no-reload`).
    /// The CLI refreshes the bypass list itself; `--no-reload` only spares
    /// the router bounce, which the batched reload issues if a pull-out needs it.
    fn route_hotspot(&self, _domain: &str) {}
    /// Remove a domain from every editable lane, hotspot included → back to
    /// direct (`--no-reload`).
    fn unroute(&self, _domain: &str) {}
    /// Toggle the macOS system proxy (`rowt proxy on|off`).
    fn set_proxy(&self, _on: bool) {}
    /// Issue the single batched router reload after lane edits settle.
    fn reload_router(&self) {}
    /// A control that may restart the router (`use`, the batched reload) is still
    /// running. rowt does not serialize restarts: two overlapping ones kill each
    /// other's routers (`_router_stop` pkills every sing-box on the config), and
    /// a failed one ends in the no-limbo guard turning the system proxy off with
    /// intent off — so the UI starts no restart while one is in flight.
    fn restart_in_flight(&self) -> bool {
        false
    }
    /// Drain any completed control-command outcomes (for the footer toast).
    fn drain_ctl(&self) -> Vec<CtlOutcome> {
        Vec::new()
    }

    /// Short human label for what's being observed (shown nowhere critical;
    /// useful for a future status line / --help). Fixtures say so plainly.
    fn label(&self) -> &str {
        "live"
    }
}

pub use fixtures::FixtureSource;
pub use live::LiveSource;
