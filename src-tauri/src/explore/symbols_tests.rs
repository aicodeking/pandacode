use super::{
    lex::{indent_of, Language, Lexed},
    limit::Limit,
    symbols::{extract, qualified_by, qualified_matches, Enclosing, Symbol, LINE_METADATA_BYTES},
};
use std::{
    sync::{atomic::AtomicBool, Arc},
    time::{Duration, Instant},
};

mod languages;
mod qualified;
mod spans;
fn limit() -> Limit {
    Limit::new(Arc::default())
}

fn symbols(path: &str, text: &str) -> Vec<Symbol> {
    extract(path, text, &limit())
}

fn names(path: &str, text: &str) -> Vec<(String, &'static str, usize, usize)> {
    symbols(path, text).into_iter().map(|s| (s.name, s.kind, s.line, s.end)).collect()
}

fn has(found: &[(String, &'static str, usize, usize)], name: &str, kind: &str, line: usize, end: usize) {
    assert!(found.iter().any(|s| s.0 == name && s.1 == kind && s.2 == line && s.3 == end), "{name} {kind} {line}-{end} not in {found:?}");
}

/// The one definition `qualifier::name` (or `name` alone) finds, as `path#…` and `symbols` do.
fn lookup<'a>(found: &'a [Symbol], qualifier: Option<&str>, name: &str) -> Vec<&'a Symbol> {
    let mut matched = Vec::new();
    qualified_matches(found, qualifier, |symbol| symbol.name == name, &limit(), |symbol| matched.push(symbol));
    matched
}
