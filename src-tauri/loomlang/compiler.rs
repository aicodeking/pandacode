//! Line-oriented, closed-vocabulary compiler shared by build.rs and negative tests.
//! Nothing except validated identifiers and parsed numbers reaches generated Rust.
use std::collections::BTreeSet;
use std::fmt::Write;

const LOCKS: [&str; 4] = ["Agents", "TryModeWrite", "Store", "Harnesses"];
type Order = [[bool; LOCKS.len()]; LOCKS.len()];

fn lock(name: &str) -> Result<usize, String> {
    LOCKS
        .iter()
        .position(|&l| l == name)
        .ok_or_else(|| format!("unknown resource {name}"))
}

fn resource(order: &mut Order, chain: &[&str]) -> Result<(), String> {
    if chain.len() < 3
        || chain.len().is_multiple_of(2)
        || chain.iter().skip(1).step_by(2).any(|s| *s != "<")
    {
        return Err("expected resource A < B [< C]".into());
    }
    for pair in chain.windows(3).step_by(2) {
        order[lock(pair[0])?][lock(pair[2])?] = true;
    }
    // Transitive closure. Incomparable resources cannot be acquired together.
    for k in 0..LOCKS.len() {
        for i in 0..LOCKS.len() {
            for j in 0..LOCKS.len() {
                order[i][j] |= order[i][k] && order[k][j];
            }
        }
    }
    for (i, row) in order.iter().enumerate() {
        if row[i] {
            return Err("cyclic resource order".into());
        }
    }
    for (i, row) in order.iter().enumerate() {
        if row[..i].contains(&true) {
            return Err("resource order violates native lock order".into());
        }
    }
    Ok(())
}

fn names<'a>(items: &[&'a str]) -> Result<Vec<&'a str>, String> {
    let mut seen = BTreeSet::new();
    if items.is_empty()
        || items.iter().any(|s| {
            !s.starts_with(|c: char| c.is_ascii_uppercase())
                || !s.bytes().all(|b| b.is_ascii_alphanumeric())
                || matches!(*s, "Self" | "Ignore")
                || !seen.insert(s)
        })
    {
        return Err("expected distinct upper camel case names".into());
    }
    Ok(items.to_vec())
}

fn expand<'a>(pattern: &'a str, all: &[&'a str]) -> Result<Vec<&'a str>, String> {
    if pattern == "*" {
        return Ok(all.to_vec());
    }
    let parts: Vec<_> = pattern.split('|').collect();
    if parts.iter().any(|s| !all.contains(s)) {
        return Err(format!("unknown state or event {pattern}"));
    }
    Ok(parts)
}

#[derive(Default)]
struct Machine<'a> {
    name: &'a str,
    states: Vec<&'a str>,
    events: Vec<&'a str>,
    stale: bool,
    seen: BTreeSet<(&'a str, &'a str)>,
    arms: String,
}

impl<'a> Machine<'a> {
    fn line(&mut self, words: &[&'a str], order: &Order) -> Result<(), String> {
        match words {
            ["states", list @ ..] if self.states.is_empty() => self.states = names(list)?,
            ["events", list @ ..] if self.events.is_empty() => self.events = names(list)?,
            ["stale", "->", "Ignore"] if !self.stale => self.stale = true,
            [from, event, "->", rest @ ..]
                if !self.states.is_empty() && !self.events.is_empty() =>
            {
                let states = expand(from, &self.states)?;
                let events = expand(event, &self.events)?;
                for &s in &states {
                    for &e in &events {
                        if !self.seen.insert((s, e)) {
                            return Err(format!("duplicate transition {s} {e}"));
                        }
                    }
                }
                let result = match rest {
                    ["Ignore"] => "Decision::Ignore".to_owned(),
                    [to, "where", guard, "effects", effect, "transaction", locks, "after_commit", post]
                        if self.states.contains(to)
                            && matches!(*guard, "Always" | "Ready" | "Contiguous")
                            && matches!(*effect, "Claim" | "Persist" | "Finish" | "Append")
                            && matches!(*post, "Launch" | "Publish" | "Notify") =>
                    {
                        let ids = locks.split(',').map(lock).collect::<Result<Vec<_>, _>>()?;
                        if ids
                            .iter()
                            .any(|&i| !order[i].contains(&true) && !order.iter().any(|row| row[i]))
                        {
                            return Err(format!("undeclared resource in {locks}"));
                        }
                        if ids.windows(2).any(|p| !order[p[0]][p[1]]) {
                            return Err(format!("out-of-order acquisition {locks}"));
                        }
                        let resources = ids
                            .iter()
                            .map(|&i| format!("Resource::{}", LOCKS[i]))
                            .collect::<Vec<_>>()
                            .join(",");
                        format!("ctx.decide(Guard::{guard}, S::{to}, Effect::{effect}, &[{resources}], AfterCommit::{post})")
                    }
                    _ => {
                        return Err(
                            "invalid target, guard, effects, transaction or after_commit".into(),
                        )
                    }
                };
                writeln!(
                    self.arms,
                    "(S::{}, E::{}) => {result},",
                    states.join(" | S::"),
                    events.join(" | E::")
                )
                .unwrap();
            }
            _ => return Err("invalid machine directive".into()),
        }
        Ok(())
    }

    fn emit(self, out: &mut String) -> Result<(), String> {
        if !self.stale {
            return Err("missing stale -> Ignore".into());
        }
        if self.seen.is_empty() || self.seen.len() != self.states.len() * self.events.len() {
            return Err(format!("non-exhaustive transitions in {}", self.name));
        }
        for (suffix, variants) in [("State", self.states), ("Event", self.events)] {
            writeln!(
                out,
                "#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum {}{} {{ {} }}",
                self.name,
                suffix,
                variants.join(",")
            )
            .unwrap();
        }
        writeln!(
            out,
            "impl {0}State {{
            pub fn reduce(self,event:{0}Event,ctx:Context)->Decision<Self> {{
                use {0}State as S;
                use {0}Event as E;
                if ctx.generation != ctx.event_generation {{ return Decision::Ignore; }}
                match (self,event) {{ {1} }}
            }}
        }}",
            self.name, self.arms
        )
        .unwrap();
        Ok(())
    }
}

pub fn compile(source: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut order = Order::default();
    let mut schema = false;
    let mut machines = BTreeSet::new();
    let mut projections = BTreeSet::new();
    let mut current: Option<Machine<'_>> = None;
    for (i, line) in source.lines().enumerate() {
        let words: Vec<_> = line.split('#').next().unwrap().split_whitespace().collect();
        let result = (|| -> Result<(), String> {
            match &words[..] {
                [] => (),
                ["end"] => current.take().ok_or("unmatched end")?.emit(&mut out)?,
                row if current.is_some() => current.as_mut().unwrap().line(row, &order)?,
                ["schema", "37"] if !schema => {
                    schema = true;
                    out.push_str("pub const SCHEMA: i64 = 37;\n");
                }
                ["schema", ..] => return Err("expected one schema 37 tag".into()),
                ["resource", chain @ ..] => resource(&mut order, chain)?,
                ["projection", name, "max_bytes", limit] => {
                    names(&[name])?;
                    let id = name.to_ascii_uppercase();
                    if !projections.insert(id.clone()) {
                        return Err("duplicate projection".into());
                    }
                    let max = limit
                        .parse::<u32>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("unbounded projection")?;
                    writeln!(out, "pub const {id}_MAX_BYTES: usize = {max};").unwrap();
                }
                ["projection", ..] => return Err("unbounded projection".into()),
                ["machine", name] if machines.insert(*name) => {
                    names(&[name])?;
                    current = Some(Machine {
                        name,
                        ..Default::default()
                    });
                }
                _ => return Err("invalid or duplicate directive".into()),
            }
            Ok(())
        })();
        result.map_err(|e| format!("line {}: {e}", i + 1))?;
    }
    if current.is_some() || !schema || projections.is_empty() || machines.is_empty() {
        return Err("incomplete schema, projection or machine".into());
    }
    Ok(out)
}
