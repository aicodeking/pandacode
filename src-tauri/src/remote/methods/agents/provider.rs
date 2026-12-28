//! What differs between the harnesses another computer can sign in, in one table: both sides read
//! it, the host (`methods/agents.rs`) and the computer that asks (`remote/agent_login.rs`).
use crate::account_sign_in::{allowed, github_code_shaped, Cli, GITHUB_DEVICE};

pub(crate) struct Provider {
    /// Its id in `agents.signIn.*` calls and replies.
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    /// Which CLI signs it in, and so how its output is read.
    pub(crate) cli: Cli,
    /// The login command's arguments.
    pub(crate) login_args: &'static [&'static str],
    /// Whether a one-time code has the shape this provider's have.
    pub(crate) code_shaped: fn(&str) -> bool,
    /// A link, if it is this provider's own sign-in page (exact scheme, host and path).
    pub(crate) sign_in_link: fn(&str) -> Option<String>,
    /// Why it takes no pasted code; `None` for the one that does (Claude Code).
    pub(crate) no_code: Option<&'static str>,
    pub(crate) can_sign_out: bool,
    /// Shown when a sign-in was refused, and when the CLI is too old.
    pub(crate) rejected: &'static str,
    pub(crate) outdated: &'static str,
}

/// A pasted code for GitHub.
pub(super) const GITHUB_NO_CODE: &str = "GitHub takes no pasted code. Enter its one-time code on GitHub's device page.";
/// A pasted code for Codex.
pub(super) const CODEX_NO_CODE: &str = "Only Claude Code takes a pasted code. Enter Codex's one-time code on its sign-in page.";
const REJECTED: &str = "The sign-in wasn't accepted. Start again to get a new code.";

pub(crate) static PROVIDERS: [Provider; 3] = [
    Provider {
        id: "claude",
        name: "Claude Code",
        cli: Cli::Agent,
        login_args: &["auth", "login", "--claudeai"],
        code_shaped: agent_code_shaped,
        sign_in_link: |link| own_page(link, |host, path, _| matches!((host, path), ("claude.ai", "/oauth/authorize") | ("claude.com", "/cai/oauth/authorize"))),
        no_code: None,
        can_sign_out: false,
        rejected: "Claude didn't accept that code. Start again and paste the new code.",
        outdated: "Update Claude Code on that computer (on PandaOS: `sudo panda-update run`; on T3 boxes, update it in `/etc/pandaos/agents.nix` instead, see the PandaOS guide), then try again.",
    },
    Provider {
        id: "codex",
        name: "Codex",
        cli: Cli::Agent,
        // Its default flow waits on a localhost callback the caller's browser cannot reach.
        login_args: &["login", "--device-auth"],
        code_shaped: agent_code_shaped,
        sign_in_link: |link| own_page(link, |host, path, query| host == "auth.openai.com" && path == "/codex/device" && query.is_none()),
        no_code: Some(CODEX_NO_CODE),
        can_sign_out: false,
        rejected: REJECTED,
        outdated: "Update Codex on that computer (on PandaOS: `sudo panda-update run`; on T3 boxes, update it in `/etc/pandaos/agents.nix` instead, see the PandaOS guide), then try again.",
    },
    Provider {
        id: "github",
        name: "GitHub",
        cli: Cli::Github,
        // Without a terminal gh prints its one-time code and device page instead of opening a browser.
        login_args: &["auth", "login", "--hostname", super::github::GITHUB_HOST, "--git-protocol", "https", "--web"],
        code_shaped: github_code_shaped,
        sign_in_link: |link| (link == GITHUB_DEVICE).then(|| link.to_owned()),
        no_code: Some(GITHUB_NO_CODE),
        can_sign_out: true,
        rejected: REJECTED,
        outdated: "Update the GitHub CLI (gh) on that computer (on PandaOS: `sudo panda-update run`), then try again.",
    },
];

pub(crate) fn provider(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|provider| provider.id == id)
}

/// Whether `id` signs in through gh: the one whose status, sign-out and environment are gh's.
pub(super) fn uses_gh(id: &str) -> bool {
    provider(id).is_some_and(|provider| provider.cli == Cli::Github)
}

/// Codex's one-time codes (Claude Code shows none).
fn agent_code_shaped(text: &str) -> bool {
    (4..=32).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// `link` when it is on the allowlist, has no fragment and `page` takes its host, path and query.
fn own_page(link: &str, page: fn(&str, &str, Option<&str>) -> bool) -> Option<String> {
    let checked = allowed(link)?;
    let url = tauri::Url::parse(&checked).ok()?;
    (page(url.host_str()?, url.path(), url.query()) && url.fragment().is_none()).then_some(checked)
}
