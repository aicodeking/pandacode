use crate::{providers::ProcessGroup, Result};

use serde_json::{json, Value};

use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};

const OUTPUT: usize = 24 * 1024;

const EDIT_BYTES: usize = 2 * 1024 * 1024;

const SCAN_FILES: usize = 4000;

const COMMAND_BYTES: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    Read,
    Write,
    Edit,
    List,
    Grep,
    Command,
}

impl Tool {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "read_file" => Self::Read,
            "write_file" => Self::Write,
            "edit_file" => Self::Edit,
            "list_dir" => Self::List,
            "grep_search" => Self::Grep,
            "run_command" => Self::Command,
            _ => return None,
        })
    }

    pub fn mutates(self) -> bool {
        matches!(self, Self::Write | Self::Edit | Self::Command)
    }

    pub fn report_name(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::Write => "Write",
            Self::Edit => "Edit",
            Self::List => "List directory",
            Self::Grep => "Grep",
            Self::Command => "Bash",
        }
    }
}

pub(super) fn definitions(mode: &str) -> Vec<Value> {
    let string = json!({"type":"string"});
    let integer = json!({"type":"integer"});
    let function = |name, description, properties, required: &[&str]| {
        json!({
            "type":"function","function":{"name":name,"description":description,"parameters":{
                "type":"object","properties":properties,"required":required
            }}
        })
    };
    [
        function(
            "read_file",
            "Read numbered lines.",
            json!({"path":string,"startLine":integer,"endLine":integer}),
            &["path"],
        ),
        function(
            "write_file",
            "Create or replace a file.",
            json!({"path":string,"content":string}),
            &["path", "content"],
        ),
        function(
            "edit_file",
            "Replace a unique exact match.",
            json!({"path":string,"oldText":string,"newText":string}),
            &["path", "oldText", "newText"],
        ),
        function(
            "list_dir",
            "List a directory. Use . for root.",
            json!({"path":string}),
            &["path"],
        ),
        function(
            "grep_search",
            "Search text for a case-sensitive literal.",
            json!({"path":string,"query":string}),
            &["query"],
        ),
        function(
            "run_command",
            "Run a shell command without network access.",
            json!({"command":string,"cwd":string}),
            &["command"],
        ),
    ]
    .into_iter()
    .enumerate()
    .filter_map(|(index, tool)| {
        (matches!(index, 0 | 3 | 4) || matches!(mode, "ask" | "auto" | "full")).then_some(tool)
    })
    .collect()
}

fn secret_overlap(secrets: &[String]) -> usize {
    secrets.iter().map(String::len).max().unwrap_or(0)
}

/// Match through the lookahead, but only publish bytes that began inside the output budget.
const CREDENTIAL_LOOKAHEAD: usize = 4096;

pub(super) fn redacted_prefix<'a>(
    text: &str,
    limit: usize,
    secrets: impl IntoIterator<Item = &'a str>,
    truncated: bool,
) -> String {
    let limit = text.floor_char_boundary(text.len().min(limit));
    let mut matches = super::hosts::credential_ranges(text, truncated);
    matches.retain(|(start, _)| *start < limit);
    for secret in secrets.into_iter().filter(|secret| !secret.is_empty()) {
        let mut offset = 0;
        while let Some(start) = text[offset..].find(secret).map(|start| start + offset) {
            if start >= limit {
                break;
            }
            matches.push((start, start + secret.len()));
            offset = text.ceil_char_boundary(start + 1);
        }
    }
    matches.sort_unstable();
    let mut output = String::new();
    let mut end = 0;
    for (start, stop) in matches {
        if start < end {
            end = end.max(stop);
        } else {
            output.push_str(&text[end..start]);
            output.push_str("[redacted]");
            end = stop;
        }
    }
    if end < limit {
        output.push_str(&text[end..limit]);
    }
    output
}

fn append_line(out: &mut String, line: &str) -> bool {
    let room = OUTPUT.saturating_sub(out.len());
    if line.len() >= room {
        if room > 40 {
            out.push_str(&line[..line.floor_char_boundary(room - 32)]);
            out.push_str("\n[Output limit reached]\n");
        }
        return false;
    }
    out.push_str(line);
    out.push('\n');
    true
}

#[cfg(any(target_os = "linux", all(unix, test)))]
mod bubblewrap_protection;

#[cfg(any(target_os = "linux", all(unix, test)))]
use bubblewrap_protection::BubblewrapProtectedGuard;

mod git;
pub(super) use git::*;
mod fs_ops;
pub(super) use fs_ops::*;
mod shell;
pub(super) use shell::*;
mod review;
pub(super) use review::*;
mod fs_platform;
pub(super) use fs_platform::*;
mod search;
use search::*;
#[cfg(target_os = "macos")]
mod seatbelt;
#[cfg(target_os = "macos")]
use seatbelt::sandbox_command;
#[cfg(any(target_os = "linux", all(unix, test)))]
mod bubblewrap;
#[cfg(any(target_os = "linux", all(unix, test)))]
use bubblewrap::*;
#[cfg(test)]
mod tests;
