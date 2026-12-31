//! AI-written commit messages: one bounded run of the chosen agent's own CLI,
//! fed the patch and this repository's recent subjects.
//!
//! Nothing here commits. The agent returns text, the Changes view puts it in its
//! box where the user edits it, and `workspace::git_commit` still commits what
//! the user asked for.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::providers;
use crate::workspace;

/// Bytes of patch the agent reads: a normal change in full, a huge one cut short.
const PATCH_LIMIT: usize = 12 * 1024;
/// What `workspace::git_commit` accepts, and what an agent may write back.
const MESSAGE_LIMIT: usize = 16 * 1024;
const OUTPUT_LIMIT: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(90);
/// Recent subjects sent as a style sample.
const SUBJECTS: usize = 20;
const CUT: &str = "\n[The patch was cut here: more changed than fits in one message.]\n";

/// Providers whose CLI answers one prompt in print mode, read-only. The Settings
/// picker offers exactly these; the rest have no one-shot entry point, and
/// `src/commit-message.ts` keeps the same list.
pub(crate) const SUPPORTED: [&str; 7] = [
    "claude",
    "codex",
    "opencode",
    "antigravity",
    "glm",
    "mimo",
    "alibaba",
];

/// A commit message for the repository at `root`, written by `provider`'s CLI
/// with `model`, describing the index (`staged`) or the working tree.
pub(crate) fn generate(root: &Path, provider: &str, model: &str, staged: bool) -> Result<String, String> {
    let name = provider_name(provider);
    if !SUPPORTED.contains(&provider) {
        return Err(format!("{name} cannot write commit messages. Choose another agent in Settings → Git."));
    }
    let patch = if staged {
        workspace::git_diff(root, None, true, workspace::Trust::Desktop)?
    } else {
        // The whole working tree: the index against HEAD, then the working tree
        // against the index (which also previews untracked files). A file changed
        // in both shows both diffs, and together they are everything since HEAD.
        let index = workspace::git_diff(root, None, true, workspace::Trust::Desktop)?;
        let working = workspace::git_diff(root, None, false, workspace::Trust::Desktop)?;
        format!("{index}{working}")
    };
    let patch = cut(&patch);
    if patch.trim().is_empty() {
        return Err(if staged {
            "Stage some changes first.".into()
        } else {
            "There are no changes to describe.".into()
        });
    }
    let files = changed_files(root, staged);
    let subjects = workspace::git_recent_subjects(root, SUBJECTS);
    let prompt = prompt(&patch, &files, &subjects, staged);
    let raw = run(provider, model, root, &prompt)?;
    let message = clean(&raw);
    if message.is_empty() {
        return Err(format!("{name} returned an empty message. Try again."));
    }
    Ok(message)
}

fn cut(patch: &str) -> String {
    if patch.len() <= PATCH_LIMIT {
        return patch.to_string();
    }
    let mut end = PATCH_LIMIT;
    while !patch.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{CUT}", &patch[..end])
}

/// The changed paths as `path (status)`, so a cut patch still names everything.
fn changed_files(root: &Path, staged: bool) -> Vec<String> {
    let Ok(status) = workspace::git_status(root, workspace::Trust::Desktop) else {
        return Vec::new();
    };
    status
        .files
        .into_iter()
        .filter(|file| {
            let index = !matches!(file.index.as_str(), " " | "?" | "!" | ".");
            let working = !matches!(file.working.as_str(), " " | "!" | ".");
            if staged {
                index
            } else {
                index || working
            }
        })
        .map(|file| {
            let index = !matches!(file.index.as_str(), " " | "?" | "!" | ".");
            let code = if index { file.index } else { file.working };
            format!("{} ({code})", file.path)
        })
        .collect()
}

fn prompt(patch: &str, files: &[String], subjects: &[String], staged: bool) -> String {
    let mut out = String::with_capacity(patch.len() + 2048);
    out.push_str("Write the Git commit message for the changes below.\n\n");
    out.push_str("- First line: one subject, 72 characters at most, imperative mood (\"Add\", not \"Added\"), no trailing period.\n");
    out.push_str("- Add a blank line and a short body only when the change needs explaining; wrap it at 72 characters.\n");
    out.push_str("- Say what changed and why, in plain language.\n");
    out.push_str("- Reply with the message alone: no quotes, no code fences, no preamble, and no signature, trailer or mention of an AI.\n");
    if !subjects.is_empty() {
        out.push_str("\nRecent commit subjects in this repository, to match its style:\n");
        for subject in subjects {
            out.push_str("- ");
            out.push_str(subject);
            out.push('\n');
        }
    }
    if !files.is_empty() {
        out.push_str(if staged {
            "\nFiles staged for commit:\n"
        } else {
            "\nFiles changed in the working tree:\n"
        });
        for file in files {
            out.push_str("- ");
            out.push_str(file);
            out.push('\n');
        }
    }
    out.push_str("\nPatch:\n");
    out.push_str(patch);
    out
}

/// The one-shot print-mode arguments for a provider, or None when it has none.
fn invocation(provider: &str, model: &str, prompt: &str) -> Option<Vec<String>> {
    let model = model.trim();
    let named = !model.is_empty() && model != "default";
    let mut args: Vec<String> = Vec::new();
    match provider {
        // Claude Code, and the plans that run through its CLI.
        "claude" | "glm" | "mimo" | "alibaba" => {
            // No tools at all: the run may only read the prompt and answer it.
            args.extend(["-p".into(), prompt.into(), "--output-format".into(), "text".into(), "--tools".into(), String::new()]);
            if named {
                args.extend(["--model".into(), model.into()]);
            }
        }
        "codex" => {
            args.extend(["exec".into(), "--skip-git-repo-check".into(), "--sandbox".into(), "read-only".into(), "--color".into(), "never".into(), "--json".into()]);
            if named {
                args.extend(["-m".into(), model.into()]);
            }
            args.push(prompt.into());
        }
        "opencode" => {
            args.extend(["run".into(), "--format".into(), "default".into()]);
            if named {
                // `run --model` wants provider/model; a bare id belongs to opencode.
                let id = if model.contains('/') { model.to_string() } else { format!("opencode/{model}") };
                args.extend(["--model".into(), id]);
            }
            args.push(prompt.into());
        }
        "antigravity" => {
            args.extend(["-p".into(), prompt.into(), "--output-format".into(), "text".into(), "--sandbox".into()]);
            if named {
                args.extend(["--model".into(), model.into()]);
            }
        }
        _ => return None,
    }
    Some(args)
}

fn run(provider: &str, model: &str, root: &Path, prompt: &str) -> Result<String, String> {
    let name = provider_name(provider);
    let args = invocation(provider, model, prompt)
        .ok_or_else(|| format!("{name} cannot write commit messages. Choose another agent in Settings → Git."))?;
    let path = executable(provider).ok_or_else(|| {
        format!("{name} is not installed. Install it, or choose another agent in Settings → Git.")
    })?;
    let command = command(provider, &path, root, &args, providers::configure_relay)?;
    let output = workspace::run_process(command, name, OUTPUT_LIMIT, TIMEOUT)?;
    if !output.status.success() {
        return Err(failed(name, &output));
    }
    let text = String::from_utf8_lossy(&output.stdout.bytes).into_owned();
    // Codex's print mode is a JSONL event stream; the last agent message is the answer.
    Ok(if provider == "codex" { codex_text(&text).unwrap_or(text) } else { text })
}

/// The one-shot process for `provider`: its saved environment, then (through `relay`) a
/// Claude-compatible plan's endpoint and key, then the print-mode arguments. OpenCode runs
/// with every tool denied, so the run can only read the prompt and answer it.
fn command(
    provider: &str,
    path: &Path,
    root: &Path,
    args: &[String],
    relay: impl FnOnce(&str, &mut tokio::process::Command) -> Result<(), String>,
) -> Result<std::process::Command, String> {
    let mut command = providers::provider_command(provider, path, true)?;
    relay(provider, &mut command)?;
    let mut command = command.into_std();
    command.args(args).current_dir(root);
    match provider {
        // A background update notice would land in the message.
        "antigravity" => {
            command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
        }
        "opencode" => {
            let inherited = command
                .get_envs()
                .find(|(name, _)| *name == "OPENCODE_CONFIG_CONTENT")
                .and_then(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
                .or_else(|| std::env::var("OPENCODE_CONFIG_CONTENT").ok());
            command.env("OPENCODE_CONFIG_CONTENT", opencode_no_tools(inherited.as_deref()));
        }
        _ => {}
    }
    Ok(command)
}

/// OpenCode's inline config for a commit message: the user's inline settings with every
/// permission denied, for the default agent and both built-in agents, so `run` cannot read,
/// edit or execute anything (inline settings have the highest documented precedence).
fn opencode_no_tools(inherited: Option<&str>) -> String {
    let deny = serde_json::json!({"*": "deny"});
    let mut inline = inherited
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    inline["permission"] = deny.clone();
    if !inline["agent"].is_object() {
        inline["agent"] = serde_json::json!({});
    }
    let agents: Vec<String> = inline["agent"].as_object().map(|agents| agents.keys().cloned().collect()).unwrap_or_default();
    for agent in agents.iter().map(String::as_str).chain(["build", "plan"]) {
        if !inline["agent"][agent].is_object() {
            inline["agent"][agent] = serde_json::json!({});
        }
        inline["agent"][agent]["permission"] = deny.clone();
    }
    inline.to_string()
}

fn executable(provider: &str) -> Option<PathBuf> {
    if provider == "antigravity" {
        // The ACP server binary must never run in print mode.
        return crate::agent_usage_providers::select_antigravity_cli(providers::executable("antigravity"), || providers::executable("agy"));
    }
    providers::executable(provider)
}

fn failed(name: &str, output: &workspace::GitOutput) -> String {
    let status = output.status.code().map(|code| format!("exit {code}")).unwrap_or_else(|| "stopped".into());
    let detail = String::from_utf8_lossy(&output.stderr.bytes);
    let line = detail.lines().map(str::trim).rfind(|line| !line.is_empty()).unwrap_or("");
    if line.is_empty() || leaks_credentials(line) {
        format!("{name} could not write a message ({status}). Check that it is signed in, then try again.")
    } else {
        let line: String = line.chars().take(240).collect();
        format!("{name} could not write a message ({status}): {line}")
    }
}

/// A CLI's own error line is useful; one carrying a key or token is not shown.
fn leaks_credentials(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    ["sk-", "bearer ", "api_key", "api-key", "token=", "secret"].iter().any(|marker| lower.contains(marker))
}

fn codex_text(jsonl: &str) -> Option<String> {
    let mut message = None;
    for line in jsonl.lines() {
        let Ok(event) = serde_json::from_str::<serde_json::Value>(line.trim()) else { continue };
        if event["type"] != "item.completed" || event["item"]["type"] != "agent_message" {
            continue;
        }
        if let Some(text) = event["item"]["text"].as_str() {
            message = Some(text.to_string());
        }
    }
    message
}

fn provider_name(provider: &str) -> &str {
    match provider {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "opencode" => "OpenCode",
        "antigravity" => "Antigravity",
        "glm" => "GLM Coding Plan",
        "mimo" => "MiMo Token Plan",
        "alibaba" => "Alibaba Token Plan",
        other => other,
    }
}

/// The agent's answer as a commit message: no fence, preamble, quotes or stray
/// blank lines, and no longer than `workspace::git_commit` accepts.
pub(crate) fn clean(raw: &str) -> String {
    let mut text = raw.trim().to_string();
    if let Some(rest) = text.strip_prefix("```") {
        // The fence's language tag ends at the first newline; a one-line fence has none.
        let body = rest.split_once('\n').map(|(_, body)| body).unwrap_or(rest);
        text = body.trim_end().trim_end_matches("```").trim().to_string();
    }
    if let Some((first, rest)) = text.split_once('\n') {
        // Only a line that ends in a colon can be a preamble: a subject never does.
        let head = first.trim();
        let lower = head.trim_end_matches(':').to_ascii_lowercase();
        let preamble = ["here is", "here's", "sure", "commit message", "the commit message", "i've written", "i wrote"];
        if head.ends_with(':') && !rest.trim().is_empty() && head.len() < 80 && preamble.iter().any(|start| lower.starts_with(start)) {
            text = rest.trim().to_string();
        }
    }
    for quote in ['"', '\''] {
        if text.len() > 2 && text.starts_with(quote) && text.ends_with(quote) {
            text = text[1..text.len() - 1].trim().to_string();
        }
    }
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            // Never more than one blank line between paragraphs.
            if lines.last().is_some_and(|last| last.is_empty()) {
                continue;
            }
            lines.push("");
        } else {
            lines.push(line.trim_end());
        }
    }
    let mut text = lines.join("\n").trim().to_string();
    if text.len() > MESSAGE_LIMIT {
        let mut end = MESSAGE_LIMIT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text = text.trim_end().to_string();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_fences_preambles_and_quotes() {
        assert_eq!(clean("```\nfeat: add a thing\n```\n"), "feat: add a thing");
        assert_eq!(clean("```text\nfeat: add a thing\n```"), "feat: add a thing");
        assert_eq!(clean("```feat: one line```"), "feat: one line");
        assert_eq!(clean("Here is the commit message:\n\nfix: stop the leak\n"), "fix: stop the leak");
        assert_eq!(clean("\"chore: tidy the build\"\n"), "chore: tidy the build");
        assert_eq!(clean("feat: a\n\n\n\nbody\n\n\n"), "feat: a\n\nbody");
        assert_eq!(clean("   \n"), "");
    }

    #[test]
    fn keeps_a_plain_subject_and_body() {
        let text = "fix: keep the queue in order\n\nThe retry path pushed a finished turn back to the front.\n";
        assert_eq!(clean(text), "fix: keep the queue in order\n\nThe retry path pushed a finished turn back to the front.");
    }

    #[test]
    fn a_subject_that_starts_like_a_preamble_stays() {
        // No blank line after it, so it is a subject, not a preamble.
        assert_eq!(clean("commit message handling\n\nbody"), "commit message handling\n\nbody");
    }

    #[test]
    fn cuts_the_message_to_what_git_commit_accepts() {
        let long = "a".repeat(MESSAGE_LIMIT + 500);
        assert_eq!(clean(&long).len(), MESSAGE_LIMIT);
    }

    #[test]
    fn every_supported_provider_has_one_shot_arguments() {
        for provider in SUPPORTED {
            let args = invocation(provider, "some-model", "the prompt").unwrap_or_else(|| panic!("{provider} has no arguments"));
            assert!(args.iter().any(|arg| arg == "the prompt"), "{provider} does not pass the prompt");
            // OpenCode qualifies a bare id as `opencode/some-model`.
            assert!(args.iter().any(|arg| arg.contains("some-model")), "{provider} does not name the model");
        }
        assert!(invocation("kimi", "x", "p").is_none());
    }

    fn env_of(command: &std::process::Command, name: &str) -> Option<String> {
        command
            .get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
    }

    #[test]
    fn claude_compatible_plans_run_through_their_own_relay() {
        let exe = std::env::current_exe().unwrap();
        let root = std::env::temp_dir();
        for provider in ["glm", "mimo", "alibaba", "claude", "codex"] {
            let mut relayed = None;
            let command = command(provider, &exe, &root, &["-p".into()], |name, command| {
                relayed = Some(name.to_owned());
                command.env("ANTHROPIC_BASE_URL", format!("https://{name}.example"));
                Ok(())
            })
            .unwrap();
            assert_eq!(relayed.as_deref(), Some(provider), "every run passes through the relay hook");
            assert_eq!(env_of(&command, "ANTHROPIC_BASE_URL").as_deref(), Some(format!("https://{provider}.example").as_str()));
        }
        // A plan with no usable key fails instead of running Claude on the user's own login.
        let error = command("glm", &exe, &root, &[], |_, _| Err("Add your Z.AI Coding Plan API key.".into())).unwrap_err();
        assert!(error.contains("Z.AI"));
        // The real hook leaves other providers alone.
        let mut plain = tokio::process::Command::new(&exe);
        providers::configure_relay("claude", &mut plain).unwrap();
        assert!(plain.as_std().get_envs().all(|(key, _)| key != "ANTHROPIC_BASE_URL"));
    }

    #[test]
    fn opencode_runs_with_every_tool_denied() {
        let exe = std::env::current_exe().unwrap();
        let command = command("opencode", &exe, &std::env::temp_dir(), &[], |_, _| Ok(())).unwrap();
        let config: serde_json::Value = serde_json::from_str(&env_of(&command, "OPENCODE_CONFIG_CONTENT").unwrap()).unwrap();
        assert_eq!(config["permission"], serde_json::json!({"*": "deny"}));
        for agent in ["build", "plan"] {
            assert_eq!(config["agent"][agent]["permission"], serde_json::json!({"*": "deny"}));
        }
        // The user's inline settings stay, but nothing they say re-opens a tool.
        let merged: serde_json::Value = serde_json::from_str(&opencode_no_tools(Some(r#"{"model":"opencode/x","permission":{"*":"allow"},"agent":{"review":{"permission":{"bash":"allow"}},"build":{"model":"y"}}}"#))).unwrap();
        assert_eq!(merged["model"], "opencode/x");
        assert_eq!(merged["permission"], serde_json::json!({"*": "deny"}));
        assert_eq!(merged["agent"]["review"]["permission"], serde_json::json!({"*": "deny"}));
        assert_eq!(merged["agent"]["build"], serde_json::json!({"model": "y", "permission": {"*": "deny"}}));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&opencode_no_tools(Some("not json"))).unwrap()["permission"], serde_json::json!({"*": "deny"}));
    }

    #[test]
    fn a_default_model_is_not_named() {
        let args = invocation("claude", "default", "p").unwrap();
        assert!(!args.iter().any(|arg| arg == "--model"));
    }

    #[test]
    fn opencode_models_keep_their_provider() {
        let bare = invocation("opencode", "claude-sonnet", "p").unwrap();
        assert!(bare.iter().any(|arg| arg == "opencode/claude-sonnet"));
        let named = invocation("opencode", "opencode/gpt-5", "p").unwrap();
        assert!(named.iter().any(|arg| arg == "opencode/gpt-5"));
    }

    #[test]
    fn reads_the_last_agent_message_from_codex_events() {
        let jsonl = concat!(
            "{\"type\":\"thread.started\"}\n",
            "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"first\"}}\n",
            "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"feat: last\"}}\n",
            "{\"type\":\"turn.completed\"}\n"
        );
        assert_eq!(codex_text(jsonl).as_deref(), Some("feat: last"));
        assert!(codex_text("not json").is_none());
    }

    #[test]
    fn the_prompt_names_the_scope_and_the_style_sample() {
        let text = prompt("diff --git a/x b/x", &["x (M)".into()], &["feat: one".into()], true);
        assert!(text.contains("Files staged for commit:"));
        assert!(text.contains("feat: one"));
        assert!(text.contains("diff --git a/x b/x"));
        let working = prompt("p", &[], &[], false);
        assert!(!working.contains("Files changed in the working tree:"));
        assert!(working.contains("Patch:\np"));
    }

    #[test]
    fn a_cut_patch_ends_on_a_character_boundary() {
        let patch = "é".repeat(PATCH_LIMIT);
        let cut = cut(&patch);
        assert!(cut.ends_with(CUT));
        assert!(cut.len() <= PATCH_LIMIT + CUT.len());
        assert!(std::str::from_utf8(cut.as_bytes()).is_ok());
    }
}
