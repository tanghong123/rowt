//! A site with no connection now must not read as connected (rowt #s144): the
//! live view parts it from the connected ones and says when it was last seen,
//! and with every port shown each row names the port its connections use.

use rowt_monitor::app::{conn_line, Action, App};
use rowt_monitor::model::{Snapshot, Window};
use rowt_monitor::source::{FixtureSource, History, Seen, Source};
use rowt_monitor::{model::Lane, render_app_text};

fn app() -> App {
    std::env::set_var("ROWT_MONITOR_NO_CLIPBOARD", "1");
    App::new(Box::new(FixtureSource::still()))
}

/// The connections pane's list lines, its left border and the errors pane cut off.
fn list(a: &App, w: u16, h: u16) -> Vec<String> {
    let frame = render_app_text(a, w, h);
    let lines: Vec<&str> = frame.lines().collect();
    let top = lines.iter().position(|l| l.contains("HOST")).expect("the column header");
    lines[top..].iter().take_while(|l| !l.starts_with('├')).map(|l| l.split('│').nth(1).unwrap_or("").trim_end().to_string()).collect()
}

const LINE: &str = " ── no connection now ──";

#[test]
fn the_live_view_parts_closed_sites_and_says_when_each_was_last_seen() {
    let a = app();
    for (w, h) in [(150, 38), (212, 52), (96, 41), (60, 41)] {
        let l = list(&a, w, h);
        let at = l.iter().position(|x| x.starts_with(LINE)).unwrap_or_else(|| panic!("no line over the closed rows at {w}: {l:#?}"));
        assert!(l[at - 1].contains("direct gatew") || l[at - 1].contains("dir gatew"), "the last connected site is right above it: {l:#?}");
        assert!(l[at + 1].contains("netfl"), "and the first closed one right below: {l:#?}");
        assert_eq!(l.iter().filter(|x| x.starts_with(LINE)).count(), 1);
    }
    let l = list(&a, 150, 38);
    let row = |host: &str| l.iter().find(|x| x.contains(host)).unwrap_or_else(|| panic!("no {host}: {l:#?}")).clone();
    assert!(row("netflix.com").ends_with("seen 3h ago"), "{:?}", row("netflix.com"));
    assert!(row("backups.corp.example.com").ends_with("seen 14m ago"));
    assert!(row("mail.google.com").ends_with("seen 40s ago"));
    assert!(!row("i.ytimg.com").contains("seen"), "a connected site is seen now");
    assert!(row("i.ytimg.com").ends_with("domain_suffix"), "and keeps its rule");
}

#[test]
fn a_closed_site_the_collector_saw_later_says_the_later_time() {
    // What the store says of each site, over the fixtures' own rows: github closed
    // two minutes ago as the monitor saw it, slack an hour ago.
    struct Stored(FixtureSource);
    impl Source for Stored {
        fn poll(&mut self, window: Window, lane: Option<Lane>) -> Snapshot {
            let mut s = self.0.poll(window, lane);
            let mut two = s.conns[..3].to_vec();
            for (c, (host, conns, ago)) in two.iter_mut().zip([("github.com", 0, Some(120)), ("slack.com", 0, Some(3_600)), ("open.example.com", 2, None)]) {
                (c.host, c.conns, c.seen_ago) = (host.to_string(), conns, ago);
            }
            s.conns = two;
            s
        }
        fn last_seen(&mut self, _span: i64) -> Seen {
            [("github.com", 30), ("slack.com", 7_200), ("open.example.com", 5)].into_iter().map(|(h, ago)| (h.to_string(), (ago, vec!["main".to_string()]))).collect()
        }
    }
    let a = App::new(Box::new(Stored(FixtureSource::still())));
    let ago = |host: &str| a.visible_rows().iter().find(|r| r.host == host).unwrap_or_else(|| panic!("no {host}")).seen_ago;
    assert_eq!(ago("github.com"), Some(30), "the collector saw a later connection");
    assert_eq!(ago("slack.com"), Some(3_600), "the monitor itself did");
    assert_eq!(ago("open.example.com"), None, "a connected site is seen now");
}

#[test]
fn the_line_stays_inside_its_pane_at_every_width() {
    let a = app();
    for w in 40..=100 {
        for h in [24, 38] {
            let frame = render_app_text(&a, w, h);
            for l in frame.lines().filter(|l| l.contains("── no conn")) {
                let cells: Vec<char> = l.chars().collect();
                assert_eq!(cells.iter().filter(|c| **c == '│').count(), 3, "both borders and the divider at {w}x{h}: {l:?}");
            }
        }
    }
}

#[test]
fn the_history_views_have_no_such_line() {
    let mut a = app();
    a.update(Action::ConnViewCycle);
    assert!(!a.conn_view.is_live());
    assert!(!render_app_text(&a, 150, 38).contains("no connection now"));
}

#[test]
fn with_every_port_shown_each_row_names_its_ports() {
    let a = app();
    let l = list(&a, 150, 38);
    assert!(l[0].contains("VIA PORT") && l[0].contains("RULE"), "{:?}", l[0]);
    let cells = |host: &str| {
        let row = l.iter().find(|x| x.contains(host)).unwrap();
        row.split_whitespace().map(str::to_string).collect::<Vec<_>>()
    };
    assert_eq!(cells("i.ytimg.com")[2], "main");
    assert_eq!(cells("mirrors.debian.org")[2], "vm");
    assert_eq!(cells("api.anthropic.com")[2], "main,vm");
    assert_eq!(cells("netflix.com")[2], "main", "a closed site too");

    // Too narrow for a column of its own: in place of the rule, beside the age.
    let l = list(&a, 96, 41);
    assert!(l[0].ends_with("VIA PORT") && !l[0].contains("RULE"), "{:?}", l[0]);
    let ends = |start: &str, end: &str| assert!(l.iter().any(|x| x.contains(start) && x.ends_with(end)), "{start} .. {end}: {l:#?}");
    ends("escape i.yt", " main");
    ends("escape api.", " main,vm");
    ends("escape netf", " main 3h");
}

#[test]
fn with_one_port_chosen_or_only_one_the_columns_are_as_before() {
    let mut a = app();
    a.update(Action::PortCycle);
    assert_eq!(a.port_scope.as_deref(), Some("main"));
    let frame = render_app_text(&a, 150, 38);
    assert!(!frame.contains("VIA PORT"));
    assert!(frame.contains("seen 3h ago"));

    struct MainOnly(FixtureSource);
    impl Source for MainOnly {
        fn poll(&mut self, window: Window, lane: Option<Lane>) -> Snapshot {
            Snapshot { ports: vec!["main".to_string()], ..self.0.poll(window, lane) }
        }
        fn history(&mut self, spans: [i64; 4], lane: Option<Lane>) -> History {
            self.0.history(spans, lane)
        }
        fn last_seen(&mut self, span: i64) -> Seen {
            self.0.last_seen(span)
        }
    }
    let a = App::new(Box::new(MainOnly(FixtureSource::still())));
    for w in [96, 150] {
        let frame = render_app_text(&a, w, 41);
        assert!(!frame.contains("VIA PORT") && frame.contains("RULE"), "{frame}");
    }
}

#[test]
fn a_line_of_the_list_is_the_row_drawn_on_it() {
    // Rows 0..2 connected, 3.. closed: the line over row 3 is no row.
    let rows = |scroll| (0..6).map(|l| conn_line(l, scroll, Some(3))).collect::<Vec<_>>();
    assert_eq!(rows(0), [Some(0), Some(1), Some(2), None, Some(3), Some(4)]);
    assert_eq!(rows(3), [None, Some(3), Some(4), Some(5), Some(6), Some(7)]);
    assert_eq!(rows(4), [Some(4), Some(5), Some(6), Some(7), Some(8), Some(9)], "scrolled past it");
    assert_eq!(conn_line(2, 5, None), Some(7));
}

#[test]
fn the_selected_row_is_always_in_the_list_and_a_click_selects_the_row_under_it() {
    let mut a = app();
    let n = a.visible_rows().len();
    for h in 1..=n + 2 {
        a.conn_h = h;
        a.conn_scroll = 0;
        a.conn_key = None;
        let on_screen = |a: &App| (0..h).any(|l| conn_line(l, a.conn_scroll, a.closed_from(h)) == Some(a.conn_sel));
        for step in 0..2 * n {
            a.update(if step < n { Action::Down } else { Action::Up });
            assert!(on_screen(&a), "h {h}, step {step}: row {} with the list at {}", a.conn_sel, a.conn_scroll);
        }
        // Down to the end again, then click every line of the scrolled list.
        for _ in 0..=n {
            a.update(Action::Down);
        }
        let top = a.conn_scroll;
        for line in 0..h {
            let Some(want) = conn_line(line, top, a.closed_from(h)).filter(|i| *i < n) else { continue };
            a.conn_scroll = top;
            a.update(Action::SelectConn(line));
            assert_eq!(a.conn_sel, want, "h {h}, line {line} of a list scrolled to {top}");
        }
    }
}

#[test]
fn a_click_in_a_scrolled_errors_list_selects_the_row_under_it() {
    let mut a = app();
    a.err_h = 4;
    a.update(Action::FocusErr);
    for _ in 0..8 {
        a.update(Action::Down);
    }
    assert_eq!((a.err_sel, a.err_scroll), (7, 4));
    a.update(Action::SelectErr(1));
    assert_eq!(a.err_sel, 5);
}
