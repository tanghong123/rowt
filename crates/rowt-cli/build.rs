//! The version comes from bin/rowt, not from Cargo.toml.
//!
//! bin/rowt declares `ROWT_VERSION`, the pre-commit hook bumps it there, and
//! `rowt version` must agree with it exactly — a number maintained in two
//! places is a number that will disagree. Read it at build time so drift is
//! impossible rather than merely unlikely.
//!
//! Everything else this script hands the CLI is text it prints: the help
//! pages, the usage and its command registry, shell-init, the completions,
//! onboard's reference block and `metrics path`'s schema. Until rowt #s124
//! those were cut out of bin/rowt's heredocs at build time; they live in
//! `text/` beside this file, where they are edited, and since rowt #s125
//! deleted the shell they are the only copy. Each reaches OUT_DIR under the
//! name the code includes.

use std::path::PathBuf;

fn main() {
    // Where the crate is NOW, read when this script runs. `env!` would fix it
    // when the script was compiled, and cargo reuses a compiled build script
    // after the tree moves (`git worktree move`): it then read the old path,
    // found no text/, and failed the build (rowt #s128).
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let shell = manifest.join("../../bin/rowt");
    println!("cargo:rerun-if-changed={}", shell.display());
    let version = std::fs::read_to_string(&shell)
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("ROWT_VERSION="))
                .and_then(|l| l.split('"').nth(1).map(|v| v.to_string()))
        })
        .unwrap_or_else(|| "0.0.0".into());
    println!("cargo:rustc-env=ROWT_SHELL_VERSION={version}");

    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let text = manifest.join("text");

    // Copied as they are. The help texts are written the way the shell's
    // unquoted heredocs were: `$PROG`, `$PORT` and a dozen other markers that
    // help.rs expands at runtime, and `\$` for a literal dollar. `usage` is
    // three pieces, a head, the command registry rendered in the `%-42s`
    // layout, and a tail, so adding a command is one line in registry.txt.
    for n in ["usage_head", "usage_tail", "registry", "shell_init", "completion_zsh",
              "completion_bash", "onboard_ref", "metrics_path"] {
        let p = text.join(format!("{n}.txt"));
        println!("cargo:rerun-if-changed={}", p.display());
        let body = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        std::fs::write(out.join(format!("{n}.txt")), body).unwrap();
    }

    // The help pages, one per command, each `@@@ <patterns>` then its text up
    // to the next `@@@ ` line. The patterns are kept verbatim
    // (`escape|corp`) and split at match time, so an alias is added here with
    // no Rust change. help.rs reads them as records: patterns, US, a mark,
    // US, text, newline, RS.
    let p = text.join("help.txt");
    println!("cargo:rerun-if-changed={}", p.display());
    let src = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let mut recs = String::new();
    for (pats, page) in pages(&src) {
        // Two pages say more than a variable: `escape|corp` is one page
        // written twice by `$1` and a pair of conditionals, and `block` names
        // its log through `$(lane_log block)`. They are marked so help.rs runs
        // its small evaluator on them instead of printing them raw.
        //
        // The mark is about UNESCAPED substitution. Three more pages contain
        // `\$(`, which is not one — that is how a page shows the reader a
        // command to type (`eval "\$($PROG shell-init)"`). Testing for the two
        // characters called all five dynamic.
        recs.push_str(&format!("{pats}\u{1f}{}\u{1f}{page}\n\u{1e}",
                               if needs_eval(&page) { "dyn" } else { "text" }));
    }
    std::fs::write(out.join("help_detail.txt"), recs).unwrap();

    // `seed_lists` copies four templates out of the repo's config/ directory.
    // The shell finds them relative to itself; embedding them instead keeps
    // rowt-rs working from target/release, a brew prefix or anywhere else, and
    // they are static text with no logic, so there is nothing to reimplement.
    let cfgdir = manifest.join("../../config");
    let mut seeds = String::from("pub const SEEDS: [(&str, &str); 4] = [\n");
    for n in ["escape-domains.txt", "corp-domains.txt", "block-domains.txt", "direct-domains.txt"] {
        let p = cfgdir.join(n);
        println!("cargo:rerun-if-changed={}", p.display());
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        seeds.push_str(&format!("    ({n:?}, r#\"{text}\"#),\n"));
    }
    seeds.push_str("];\n");
    std::fs::write(out.join("seeds.rs"), seeds).unwrap();
}

/// help.txt's pages: each `@@@ <patterns>` line opens one, and its text is
/// every line up to the next, without the newline that ends the last of them.
fn pages(src: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut cur: Option<(String, Vec<&str>)> = None;
    let body = src.strip_suffix('\n').unwrap_or(src);
    for line in body.split('\n') {
        if let Some(p) = line.strip_prefix("@@@ ") {
            if let Some((pats, lines)) = cur.take() {
                out.push((pats, lines.join("\n")));
            }
            cur = Some((p.to_string(), Vec::new()));
        } else if let Some((_, lines)) = cur.as_mut() {
            lines.push(line);
        } else {
            panic!("help.txt: text before the first `@@@ ` page: {line:?}");
        }
    }
    if let Some((pats, lines)) = cur {
        out.push((pats, lines.join("\n")));
    }
    out
}

/// Does this page need more than variable expansion — an unescaped `$(…)` or
/// a positional `$1`?
///
/// A backslash escapes the next character in an unquoted heredoc, so `\$(` is
/// two literal characters and not a command substitution. Answering this with
/// `contains("$(")` marked three pages dynamic that are entirely static once
/// their `\$` are unescaped.
fn needs_eval(text: &str) -> bool {
    let b: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            '\\' => i += 2,
            '$' if matches!(b.get(i + 1), Some('(') | Some('1')) => return true,
            _ => i += 1,
        }
    }
    false
}
