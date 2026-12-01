//! "Set up this server" in Connect to PandaOS (docs/pandaos.md, docs/ipc.md): makes a PandaOS
//! server ready for its own relay from the dialog, with no terminal on either end.
//!
//! 1. [`remote_relay_setup_key`]: PandaCode's own ed25519 key for PandaOS servers, made once with
//!    `ssh-keygen` in the app data directory (`pandaos-ssh/id_ed25519`, `0700` directory, `0600` key).
//!    Every later `ssh` to a PandaOS server (this module and the relay tunnel, [`identity_args`]) offers it.
//! 2. [`remote_relay_setup_install`]: appends that key's public line to the SSH user's
//!    `~/.ssh/authorized_keys`, idempotently ([`install_command`]). It signs in with the keys this
//!    computer already has when they work; otherwise with the password typed in the dialog, once,
//!    which is written to `ssh`'s own password prompt on a private pseudo-terminal ([`password_login`]).
//! 3. [`remote_relay_setup_relay`]: `panda-connect own-relay check`, then `sudo -S panda-connect
//!    own-relay on`, signed in with the key from step 2. The rebuild runs apart from the SSH session
//!    (setup_commands.rs), so a dropped connection cannot kill `nixos-rebuild` halfway.
//! 4. [`remote_relay_setup_grant`]: after the browser approval, first [`introduce`] this computer to the
//!    server's own host over the relay (one `host.hello`: the host records a device only once it has asked
//!    it something, grants.rs `note_pending`, and `grant` refuses a device it has never seen), then
//!    `sudo -S panda-connect grant <device-id> <control|full>` (the level the user chose, [`super::setup_commands::GRANT_LEVELS`]):
//!    the root command the relay requires for a host grant (the approval page has only Approve and Deny
//!    and grants nothing).
//!
//! Keys: every `ssh` here and in the tunnel passes `-o IdentitiesOnly=yes` with PandaCode's key ([`pinned_identity`]),
//! so an agent holding many keys cannot use up the server's `MaxAuthTries` before PandaCode's key is tried (OpenSSH
//! then stops with "Too many authentication failures"). Only step 2 tries the agent's other keys too, once PandaCode's
//! own key was refused (it is not on the server yet), and a refusal there leads to the password like any other.
//!
//! Secrets: the password ([`Secret`]) travels from the dialog to this module over IPC and goes only to
//! `ssh`'s password prompt (on the pseudo-terminal) or to `sudo -S` on standard input. It is never in a
//! process's arguments or environment, never written to disk, never logged (diagnostics get fixed
//! strings only) and scrubbed from any text that comes back ([`scrub`]); it is wiped when dropped.
//! Host keys: `StrictHostKeyChecking=yes` on every `ssh`, so an unknown or changed host key stops with
//! `host_key_unknown` / `host_key_changed` and the dialog's host-key flow (host_key.rs) confirms it with
//! the user first. Nothing here ever accepts a new key (`accept-new`) or a changed one.
use super::config::{self, SshTarget};
use super::tunnel;
pub(crate) use super::setup_commands::{
    default_identities, grant_command, grant_level, own_relay_on_command, pinned_identity, CHECK_COMMAND,
};
use super::setup_commands::level_name;
use super::setup_login::password_login;
use crate::Result;
use serde::Deserialize;
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Error kinds the dialog tells apart (`<kind>: <text>`, as tunnel.rs's).
/// Key sign-in failed and no password was given: the dialog asks for one.
pub(crate) const PASSWORD_NEEDED: &str = "setup_password_needed";
/// The server never asked for a password: it accepts SSH keys only (PandaOS's default).
pub(crate) const PASSWORD_REFUSED: &str = "setup_password_refused";
/// The server asked for the password and refused the one given.
pub(crate) const PASSWORD_WRONG: &str = "setup_password_wrong";
/// `sudo` refused the password.
pub(crate) const SUDO_WRONG: &str = "sudo_password_wrong";
/// `sudo` needs a password and none was given.
pub(crate) const SUDO_NEEDED: &str = "sudo_password_needed";
/// The SSH user may not use `sudo` (or the server has none).
pub(crate) const SUDO_DENIED: &str = "sudo_denied";
/// `own-relay check`: the server's PandaCode lacks own-relay support (it needs a newer build).
pub(crate) const OWN_RELAY_UNSUPPORTED: &str = "own_relay_unsupported";
/// The server has no `panda-connect own-relay` (not PandaOS, or a revision without relay support).
pub(crate) const OWN_RELAY_MISSING: &str = "own_relay_missing";
/// `own-relay on` ran and failed (the rebuild, say).
pub(crate) const OWN_RELAY_FAILED: &str = "own_relay_failed";
/// `grant`: the server's host has not seen this computer yet (it grants only a device that asked it
/// something over the relay; grants/admin.rs `This host has no device …`).
pub(crate) const GRANT_NOT_SEEN: &str = "grant_not_seen";
/// Anything else a setup step reports.
pub(crate) const SETUP_FAILED: &str = "setup_failed";

/// Where the key lives under the app data directory, and what its public line is called.
const KEY_DIR: &str = "pandaos-ssh";
const KEY_FILE: &str = "id_ed25519";
const KEY_COMMENT: &str = "pandacode-pandaos";
/// How long a sign-in plus a short remote command may take.
const QUICK: Duration = Duration::from_secs(45);
/// `own-relay on` rebuilds the server (`nixos-rebuild switch`): minutes, sometimes many.
const REBUILD: Duration = Duration::from_secs(40 * 60);
/// What the remote install prints, so its outcome never depends on the exit code alone.
const MARK_ADDED: &str = "pandacode-key=added";
const MARK_PRESENT: &str = "pandacode-key=present";
/// The most output kept from a remote command (its tail explains a failure).
pub(super) const OUTPUT_MAX: usize = 64 * 1024;
/// [`introduce`]: tries, the wait for each `host.hello` answer, and the pause between tries. Right after
/// the switch the relay socket may still be connecting, or the host may not have the new device in its
/// presence list yet, so it tries for a while (about 30 seconds at most) before granting anyway.
const INTRODUCE_TRIES: u32 = 6;
const INTRODUCE_WAIT: Duration = Duration::from_secs(4);
const INTRODUCE_PAUSE: Duration = Duration::from_millis(1500);
/// What `grant` prints (stderr) for a device the host never recorded, or one recorded without a key
/// (grants/admin.rs `apply`; `has not opened` is older wording). server_setup_tests.rs checks these
/// against the source.
pub(crate) const NOT_SEEN_TEXTS: [&str; 3] = ["has no device", "no key on record", "has not opened"];

/// A password from the dialog. `Debug` never shows it and it is wiped when dropped. Only
/// [`password_login`] (to `ssh`'s prompt) and [`run_key`] (to `sudo -S` on stdin) read it.
#[derive(Deserialize, Default)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    #[cfg(test)]
    pub(crate) fn new(text: &str) -> Self {
        Self(text.to_owned())
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// The password and a newline, as a prompt or `sudo -S` reads one line. Wiped by the caller.
    fn line(&self) -> Vec<u8> {
        let mut line = Vec::with_capacity(self.0.len() + 1);
        line.extend_from_slice(self.0.as_bytes());
        line.push(b'\n');
        line
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(std::mem::take(&mut self.0).into_bytes());
    }
}

fn wipe(mut bytes: Vec<u8>) {
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

/// Replaces every copy of `secret` in `text` (a server that echoes what it read, say).
pub(crate) fn scrub(text: &str, secret: Option<&Secret>) -> String {
    match secret {
        Some(secret) if !secret.is_empty() => text.replace(secret.0.as_str(), "••••"),
        _ => text.to_owned(),
    }
}

pub(super) fn kind_error(kind: &str, text: &str) -> String {
    format!("{kind}: {text}")
}

/* ---------- PandaCode's key ---------- */

/// PandaCode's PandaOS key: its private file and its public line (`ssh-ed25519 <base64> pandacode-pandaos`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AppKey {
    pub path: PathBuf,
    pub public: String,
    pub fingerprint: String,
}

fn key_dir() -> Result<PathBuf> {
    crate::secret_store::dir().map(|dir| dir.join(KEY_DIR)).ok_or_else(|| "PandaCode's app data is not ready yet. Try again in a moment.".into())
}

/// The identity options for an `ssh` to a PandaOS server, once [`ensure_key`] made the key ([`pinned_identity`] with
/// this computer's default key files); nothing before, so `ssh` then offers what it always does.
pub(crate) fn identity_args() -> Vec<String> {
    match key_dir().map(|dir| dir.join(KEY_FILE)) {
        Ok(path) if path.is_file() => pinned_identity(&path, &default_identities()),
        _ => Vec::new(),
    }
}

/// A public key line PandaCode made: `ssh-ed25519`, a well-formed ed25519 blob, any comment. Returns the
/// line as it is installed (comment [`KEY_COMMENT`]) and its fingerprint. Only base64 and the fixed
/// comment reach the remote command, so it holds no shell metacharacters.
pub(crate) fn normalize_public(line: &str) -> Option<(String, String)> {
    let mut words = line.split_whitespace();
    let (kind, encoded) = (words.next()?, words.next()?);
    if kind != "ssh-ed25519" || !encoded.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)) {
        return None;
    }
    let key = super::host_key::HostKey::parse(kind, encoded)?;
    Some((format!("{kind} {encoded} {KEY_COMMENT}"), key.fingerprint()))
}

/// The key in `dir`, made with `ssh-keygen` (no passphrase: PandaCode signs in unattended) when missing
/// or unreadable. One caller at a time, so two dialogs never race `ssh-keygen`.
pub(crate) fn ensure_key(dir: &Path) -> Result<AppKey> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    private_dir(dir)?;
    let path = dir.join(KEY_FILE);
    if path.is_file() {
        if let Some((public, fingerprint)) = derive_public(&path) {
            return Ok(AppKey { path, public, fingerprint });
        }
    }
    let fresh = dir.join(format!("{KEY_FILE}.new"));
    let fresh_pub = dir.join(format!("{KEY_FILE}.new.pub"));
    let _ = std::fs::remove_file(&fresh);
    let _ = std::fs::remove_file(&fresh_pub);
    let mut command = std::process::Command::new(keygen_program());
    crate::child_env::sanitize(&mut command);
    command.args(["-q", "-t", "ed25519", "-N", "", "-C", KEY_COMMENT, "-f"]).arg(&fresh).stdin(std::process::Stdio::null());
    let output = command.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            kind_error(tunnel::SSH_MISSING, "Making PandaCode's SSH key needs ssh-keygen, which was not found. Install the OpenSSH client, then try again.")
        } else {
            format!("Could not start ssh-keygen: {e}")
        }
    })?;
    let _ = std::fs::remove_file(&fresh_pub);
    if !output.status.success() || !fresh.is_file() {
        let _ = std::fs::remove_file(&fresh);
        return Err("ssh-keygen could not make PandaCode's SSH key.".into());
    }
    tighten(&fresh);
    std::fs::rename(&fresh, &path).map_err(|_| "Could not save PandaCode's SSH key.".to_string())?;
    let (public, fingerprint) = derive_public(&path).ok_or("ssh-keygen made a key PandaCode cannot read.")?;
    super::diagnostics::record("relay.setup", "Made PandaCode's SSH key for PandaOS servers");
    Ok(AppKey { path, public, fingerprint })
}

/// The public line of the private key at `path` (`ssh-keygen -y`), also saved beside it as `.pub`.
fn derive_public(path: &Path) -> Option<(String, String)> {
    let mut command = std::process::Command::new(keygen_program());
    crate::child_env::sanitize(&mut command);
    command.arg("-y").arg("-f").arg(path).stdin(std::process::Stdio::null());
    let output = command.output().ok().filter(|o| o.status.success())?;
    let (public, fingerprint) = normalize_public(String::from_utf8_lossy(&output.stdout).trim())?;
    let _ = std::fs::write(path.with_extension("pub"), format!("{public}\n"));
    Some((public, fingerprint))
}

fn private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).map_err(|_| "Could not make the folder for PandaCode's SSH key.".to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn tighten(_file: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(_file, std::fs::Permissions::from_mode(0o600));
    }
}

fn keygen_program() -> &'static str {
    if cfg!(windows) {
        "ssh-keygen.exe"
    } else {
        "ssh-keygen"
    }
}

/* ---------- Remote commands ---------- */

/// The command that adds `public` (a [`normalize_public`] line) to the user's `authorized_keys` once:
/// `~/.ssh` (0700) and the file (0600) are made when missing, a key already there (matched by its
/// blob, whatever its comment) is left alone, and a last line without a newline gets one first. Run
/// by `sh -c`, so the user's login shell (bash, zsh, fish…) only has to pass one quoted word.
pub(crate) fn install_command(public: &str) -> Result<String> {
    let (line, _) = normalize_public(public).ok_or("PandaCode's SSH key is not readable.")?;
    let blob = line.split(' ').take(2).collect::<Vec<_>>().join(" ");
    let script = format!(
        "umask 077; d=\"$HOME/.ssh\"; f=\"$d/authorized_keys\"; mkdir -p \"$d\" && chmod 700 \"$d\" && touch \"$f\" && chmod 600 \"$f\" || exit 3; \
         if grep -qF \"{blob}\" \"$f\"; then echo {MARK_PRESENT}; exit 0; fi; \
         if [ -s \"$f\" ] && [ -n \"$(tail -c 1 \"$f\")\" ]; then echo >> \"$f\"; fi; \
         echo \"{line}\" >> \"$f\" && echo {MARK_ADDED}"
    );
    Ok(format!("sh -c '{script}'"))
}

/* ---------- ssh ---------- */

/// Options every setup `ssh` shares: never accept an unknown or changed host key, give up on a dead
/// server, and `--` before the destination so it is never read as an option.
fn common_args(target: &SshTarget) -> Vec<String> {
    ["-o", "StrictHostKeyChecking=yes", "-o", "ConnectTimeout=15", "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=4", "-p"]
        .into_iter()
        .map(str::to_owned)
        .chain(std::iter::once(target.port.to_string()))
        .collect()
}

/// Signed in with keys only (`BatchMode`: never a prompt), offering `identity` (PandaCode's key) too.
pub(crate) fn key_argv(target: &SshTarget, identity: &[String], remote: &str) -> Vec<String> {
    let mut args = vec!["-o".to_owned(), "BatchMode=yes".to_owned()];
    args.extend(identity.iter().cloned());
    args.extend(common_args(target));
    args.extend(["--".to_owned(), tunnel::destination(target), remote.to_owned()]);
    args
}

/// Signed in with a password only, asked once: no keys (they already failed), one prompt.
pub(crate) fn password_argv(target: &SshTarget, remote: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-o", "BatchMode=no", "-o", "PubkeyAuthentication=no", "-o", "GSSAPIAuthentication=no",
        "-o", "PreferredAuthentications=keyboard-interactive,password", "-o", "NumberOfPasswordPrompts=1",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    args.extend(common_args(target));
    args.extend(["--".to_owned(), tunnel::destination(target), remote.to_owned()]);
    args
}

/// What one remote command did.
#[derive(Debug, Default)]
pub(crate) struct Outcome {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `program` (ssh) with `args`; `secret` (a sudo password) goes to its standard input, then the
/// input is closed. `progress` sees each stdout line as it comes (already scrubbed).
pub(crate) async fn run_key(program: &OsStr, args: &[String], secret: Option<&Secret>, limit: Duration, progress: &(dyn Fn(&str) + Sync)) -> Result<Outcome> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    let mut command = tokio::process::Command::new(program);
    crate::child_env::sanitize(&mut command);
    command.env_remove("SSH_ASKPASS").env_remove("SSH_ASKPASS_REQUIRE");
    command.args(args).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    command.stdin(if secret.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() });
    let mut child = command.spawn().map_err(tunnel::spawn_error)?;
    if let (Some(secret), Some(mut stdin)) = (secret, child.stdin.take()) {
        let line = secret.line();
        // A command that never reads (it failed first) closes the pipe: that is its own error below.
        let _ = stdin.write_all(&line).await;
        wipe(line);
        drop(stdin);
    }
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let work = async {
        let read_out = async {
            let mut kept = String::new();
            if let Some(stdout) = stdout {
                let mut lines = tokio::io::BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let line = scrub(&line, secret);
                    progress(&line);
                    push_capped(&mut kept, &line);
                }
            }
            kept
        };
        let read_err = async {
            let mut bytes = Vec::new();
            if let Some(mut stderr) = stderr {
                let _ = stderr.read_to_end(&mut bytes).await;
            }
            bytes
        };
        let (out, err) = tokio::join!(read_out, read_err);
        let status = child.wait().await.ok();
        (out, err, status)
    };
    let (stdout, stderr, status) = tokio::time::timeout(limit, work).await.map_err(|_| kind_error(SETUP_FAILED, "The server did not finish in time. Check it, then try again."))?;
    let stderr = scrub(&String::from_utf8_lossy(&stderr[stderr.len().saturating_sub(OUTPUT_MAX)..]), secret);
    Ok(Outcome { code: status.and_then(|s| s.code()), stdout, stderr })
}

fn push_capped(kept: &mut String, line: &str) {
    kept.push_str(line);
    kept.push('\n');
    if kept.len() > OUTPUT_MAX {
        let mut cut = kept.len() - OUTPUT_MAX;
        while !kept.is_char_boundary(cut) {
            cut += 1;
        }
        kept.drain(..cut);
    }
}

/// The last few non-empty lines of `text`, printable characters only, for an error's detail.
pub(crate) fn tail(text: &str) -> String {
    let lines: Vec<String> = text
        .lines()
        .map(|line| line.chars().filter(|c| !c.is_control()).take(240).collect::<String>().trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect();
    lines[lines.len().saturating_sub(3)..].join(" ")
}

/// What OpenSSH prints when the server refused every key it was offered: "Permission denied (publickey…)", or
/// "Too many authentication failures" when the offers ran past the server's `MaxAuthTries` first.
pub(crate) fn keys_refused(stderr: &str) -> bool {
    stderr.contains("Permission denied") || stderr.contains("Too many authentication failures")
}

/// Why `ssh` itself failed (exit 255: sign-in, network, host key). `keys_only`: a key sign-in, whose
/// refusal ([`keys_refused`]) means the server wants something else (the dialog then asks for the password).
pub(crate) fn ssh_failure(stderr: &str, keys_only: bool) -> String {
    if let Some(kind) = tunnel::host_key_kind(stderr) {
        return kind_error(kind, if kind == tunnel::HOST_KEY_CHANGED {
            "The server's SSH host key is not the one this computer saved, so SSH stopped before signing in."
        } else {
            "This computer has not seen the server's SSH host key yet, so SSH stopped before signing in."
        });
    }
    if keys_only && keys_refused(stderr) {
        return kind_error(PASSWORD_NEEDED, "The server did not accept this computer's SSH keys. Enter your password once, and PandaCode adds its own key.");
    }
    let detail = tail(stderr);
    if detail.is_empty() {
        kind_error(SETUP_FAILED, "SSH could not reach the server.")
    } else {
        kind_error(SETUP_FAILED, &format!("SSH could not reach the server: {}", detail.trim_end_matches('.')))
    }
}

/// Why a `sudo` command failed, if sudo (not the command) refused. Its words are the C locale's
/// (`env LC_ALL=C`).
pub(crate) fn sudo_failure(stderr: &str) -> Option<String> {
    let has = |text: &str| stderr.contains(text);
    if has("incorrect password") || has("Sorry, try again") {
        return Some(kind_error(SUDO_WRONG, "sudo did not accept the password. Check it (it is your password on the server), then try again."));
    }
    if has("not in the sudoers") || has("not allowed to run sudo") || has("may not run sudo") || has("is not allowed to execute") {
        return Some(kind_error(SUDO_DENIED, "This SSH user may not use sudo on the server. Sign in as panda (PandaOS's own account), or give this user sudo rights on the server."));
    }
    if has("sudo: command not found") || has("sudo: not found") {
        return Some(kind_error(SUDO_DENIED, "The server has no sudo command, so PandaCode cannot run the root step. Run it on the server instead."));
    }
    if has("a password is required") || has("no password was provided") {
        return Some(kind_error(SUDO_NEEDED, "sudo on the server needs your password. Enter it, then try again."));
    }
    if has("a terminal is required") {
        return Some(kind_error(SUDO_DENIED, "sudo on the server insists on a terminal, so PandaCode cannot run the root step. Run it on the server instead."));
    }
    None
}

/// What an older `panda-connect` without `own-relay` prints before it exits 2 (`usage: panda-connect …`,
/// lowercase in panda-connect.sh; compared case-insensitively). server_setup_tests.rs checks it against
/// PandaOS's source when `PANDAOS_CHECKOUT` is set.
pub(crate) const USAGE_TEXT: &str = "usage:";

/// No `panda-connect`, or one without `own-relay` (it prints its usage and exits 2).
pub(crate) fn own_relay_missing(outcome: &Outcome) -> bool {
    let text = format!("{}\n{}", outcome.stdout, outcome.stderr);
    outcome.code == Some(127)
        || text.contains("panda-connect: command not found")
        || text.contains("panda-connect: not found")
        || (outcome.code == Some(2) && text.to_ascii_lowercase().contains(USAGE_TEXT))
}

fn missing_error() -> String {
    kind_error(OWN_RELAY_MISSING, "This server's PandaOS has no own relay yet (panda-connect has no own-relay command). Point it at a PandaOS revision with relay support first.")
}

fn unsupported_error(outcome: &Outcome) -> String {
    let detail = tail(&outcome.stdout);
    let detail = if detail.is_empty() { tail(&outcome.stderr) } else { detail };
    kind_error(OWN_RELAY_UNSUPPORTED, format!("The server's PandaCode needs a newer build for its own relay. {detail}").trim())
}

/* ---------- The steps ---------- */

/// Installed key, and how this call signed in.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Installed {
    pub added: bool,
    pub with_password: bool,
}

/// Step 2: key sign-in first, the password only when that is refused. Keys in two tries: PandaCode's own and this
/// computer's default key files with `IdentitiesOnly` ([`pinned_identity`]), then, only if those were refused, every
/// key the agent holds too (the user's own key may live only there). `program` is `ssh` (a fake one in tests).
pub(crate) async fn install(program: &OsStr, target: &SshTarget, key: &AppKey, password: Option<&Secret>) -> Result<Installed> {
    let remote = install_command(&key.public)?;
    let pinned = pinned_identity(&key.path, &default_identities());
    let mut outcome = run_key(program, &key_argv(target, &pinned, &remote), None, QUICK, &|_| {}).await?;
    if outcome.code == Some(255) && ssh_failure(&outcome.stderr, true).starts_with(PASSWORD_NEEDED) {
        let agent = vec!["-i".to_owned(), key.path.display().to_string()];
        outcome = run_key(program, &key_argv(target, &agent, &remote), None, QUICK, &|_| {}).await?;
    }
    if outcome.code != Some(255) {
        return installed(&outcome.stdout, &outcome.stderr, outcome.code == Some(0), false);
    }
    let failure = ssh_failure(&outcome.stderr, true);
    let password = match password {
        Some(password) if !password.is_empty() && failure.starts_with(PASSWORD_NEEDED) => password,
        _ => return Err(failure),
    };
    let program = program.to_owned();
    let args = password_argv(target, &remote);
    let line = password.line();
    let scrub_with = Secret(password.0.clone());
    let joined = tokio::task::spawn_blocking(move || {
        let result = password_login(&program, &args, &line, QUICK);
        wipe(line);
        result
    })
    .await
    .map_err(|_| "The SSH sign-in stopped unexpectedly.".to_string())?;
    let login = joined.map_err(|error| scrub(&error, Some(&scrub_with)))?;
    let output = scrub(&login.output, Some(&scrub_with));
    if !login.prompted {
        if keys_refused(&output) {
            return Err(kind_error(PASSWORD_REFUSED, "The server accepts only SSH keys, never a password (PandaOS's default), so PandaCode cannot add its key this way. Add the key on the server's console instead."));
        }
        return Err(ssh_failure(&output, false));
    }
    if login.asked_again || (login.code != Some(0) && output.contains("Permission denied")) {
        return Err(kind_error(PASSWORD_WRONG, "The server did not accept that password. Check it and the SSH user, then try again."));
    }
    if login.code == Some(255) {
        return Err(ssh_failure(&output, false));
    }
    installed(&output, "", login.code == Some(0), true)
}

fn installed(stdout: &str, stderr: &str, ok: bool, with_password: bool) -> Result<Installed> {
    if ok && stdout.contains(MARK_ADDED) {
        super::diagnostics::record("relay.setup", "Added PandaCode's key to the server user's authorized keys");
        return Ok(Installed { added: true, with_password });
    }
    if ok && stdout.contains(MARK_PRESENT) {
        return Ok(Installed { added: false, with_password });
    }
    let detail = tail(&format!("{stdout}\n{stderr}"));
    Err(kind_error(SETUP_FAILED, format!("Adding PandaCode's key on the server failed. {detail}").trim()))
}

/// Whether the relay was already on, or `own-relay on` turned it on.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Relay {
    AlreadyOn,
    TurnedOn,
}

/// What step 3 did, and the warnings `own-relay on` printed that the user must see at that step (see [`WARNING_TEXTS`]).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RelayDone {
    pub state: Relay,
    pub warnings: Vec<String>,
}

/// Lines of `own-relay on` that are not progress (`Step …`) but still matter at that step: panda-connect.sh says
/// "<user> is not a connect user and was not added: …" when the relay was already on by hand and it could not add the
/// SSH user to the relay's connect users. Shown there, not later as a refused relay socket (`relay_permission`).
pub(crate) const WARNING_TEXTS: [&str; 1] = ["was not added"];

/// The warning lines in `own-relay on`'s output, printable characters only, each once.
pub(crate) fn relay_warnings(stdout: &str) -> Vec<String> {
    let mut warnings: Vec<String> = Vec::new();
    for line in stdout.lines() {
        let line = line.chars().filter(|c| !c.is_control()).take(600).collect::<String>().trim().to_owned();
        if !line.starts_with("Step ") && WARNING_TEXTS.iter().any(|text| line.contains(text)) && !warnings.contains(&line) {
            warnings.push(line);
        }
    }
    warnings
}

/// Step 3: `own-relay check` (as the user), then `own-relay on` (root, with `sudo -S`), detached from the SSH session.
pub(crate) async fn relay_on(program: &OsStr, target: &SshTarget, identity: &[String], sudo: Option<&Secret>, progress: &(dyn Fn(&str) + Sync)) -> Result<RelayDone> {
    let check = run_key(program, &key_argv(target, identity, CHECK_COMMAND), None, QUICK, &|_| {}).await?;
    match check.code {
        Some(0) => {}
        Some(255) => return Err(ssh_failure(&check.stderr, true)),
        _ if own_relay_missing(&check) => return Err(missing_error()),
        _ if check.stdout.contains("lacks own-relay support") || check.code == Some(1) => return Err(unsupported_error(&check)),
        _ => return Err(kind_error(SETUP_FAILED, format!("Checking the server's relay support failed. {}", tail(&format!("{}\n{}", check.stdout, check.stderr))).trim())),
    }
    progress("Step 0/3: this server's PandaCode has own-relay support");
    let with_password = sudo.is_some_and(|s| !s.is_empty());
    let remote = own_relay_on_command(with_password, &super::setup_commands::unit_name())?;
    let on = run_key(program, &key_argv(target, identity, &remote), sudo.filter(|_| with_password), REBUILD, &|line| {
        if line.starts_with("Step ") || WARNING_TEXTS.iter().any(|text| line.contains(text)) {
            progress(line);
        }
    })
    .await?;
    let warnings = relay_warnings(&on.stdout);
    // The detached command's own errors come back in its log, on stdout: sudo's stay on stderr.
    let both = format!("{}
{}", on.stdout, on.stderr);
    match on.code {
        Some(0) if on.stdout.contains("already runs its own relay") => Ok(RelayDone { state: Relay::AlreadyOn, warnings }),
        Some(0) => {
            super::diagnostics::record("relay.setup", "Turned on the server's own relay");
            Ok(RelayDone { state: Relay::TurnedOn, warnings })
        }
        Some(255) => Err(ssh_failure(&on.stderr, true)),
        _ => Err(sudo_failure(&on.stderr).unwrap_or_else(|| {
            if own_relay_missing(&on) {
                return missing_error();
            }
            if both.contains("needs a PandaCode build") || both.contains("lacks own-relay support") {
                return unsupported_error(&Outcome { code: on.code, stdout: both.clone(), stderr: String::new() });
            }
            kind_error(OWN_RELAY_FAILED, format!("Turning on the server's own relay failed. {}", tail(&both)).trim())
        })),
    }
}

/// Step 4: `grant <device-id> <level>` as root (`level`: one of [`super::setup_commands::GRANT_LEVELS`]).
pub(crate) async fn grant(program: &OsStr, target: &SshTarget, identity: &[String], device_id: &str, level: &str, sudo: Option<&Secret>) -> Result<()> {
    let with_password = sudo.is_some_and(|s| !s.is_empty());
    let remote = grant_command(device_id, level, with_password)?;
    let name = level_name(level);
    let outcome = run_key(program, &key_argv(target, identity, &remote), sudo.filter(|_| with_password), QUICK, &|_| {}).await?;
    match outcome.code {
        Some(0) => {
            super::diagnostics::record("relay.setup", if name == "Full" { "Granted this computer Full on the server's host" } else { "Granted this computer Control on the server's host" });
            Ok(())
        }
        Some(255) => Err(ssh_failure(&outcome.stderr, true)),
        _ => Err(sudo_failure(&outcome.stderr).unwrap_or_else(|| {
            if NOT_SEEN_TEXTS.iter().any(|text| outcome.stderr.contains(text)) {
                return kind_error(GRANT_NOT_SEEN, "The server's PandaCode host has not seen this computer yet, and it can grant only a computer that has reached it over the relay. PandaCode could not reach it just now.");
            }
            if own_relay_missing(&outcome) {
                return missing_error();
            }
            kind_error(SETUP_FAILED, format!("Granting {name} on the server failed. {}", tail(&outcome.stderr)).trim())
        })),
    }
}

/// Whether a `host.hello` reply came from the server's host itself, so its grants check ran there and
/// recorded this computer (as waiting, if it was new): an answer, or the host's own refusal (grants.rs
/// `waiting_for_approval` / `refusal`). A local error (not signed in yet, the host not listed or offline,
/// no answer in time) means the request never reached it.
pub(crate) fn host_answered(reply: &Result<Value>) -> bool {
    match reply {
        Ok(_) => true,
        Err(error) => error.starts_with("Waiting for approval on ") || error.starts_with("This device ") || error.ends_with(" has blocked this device."),
    }
}

/// Grant's first step: asks the server's host once over the relay (`hello`: `host.hello`) so it
/// records this computer, retrying up to `tries` times `pause` apart while the request does not reach it.
/// True once the host answered; false leaves the grant to say the host has not seen this computer.
pub(crate) async fn introduce<F, Fut>(hello: F, tries: u32, pause: Duration) -> bool
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    for attempt in 0..tries {
        if host_answered(&hello().await) {
            return true;
        }
        if attempt + 1 < tries {
            tokio::time::sleep(pause).await;
        }
    }
    false
}

/* ---------- Commands ---------- */

fn target_of(endpoint: Value) -> Result<SshTarget> {
    match serde_json::from_value::<config::Endpoint>(endpoint) {
        Ok(config::Endpoint::Ssh(target)) => config::validate_ssh(&target),
        _ => Err("Setting up the server needs its SSH host, user and port.".into()),
    }
}

fn ssh() -> &'static OsStr {
    OsStr::new(tunnel::ssh_program())
}

async fn app_key() -> Result<AppKey> {
    let dir = key_dir()?;
    tokio::task::spawn_blocking(move || ensure_key(&dir)).await.map_err(|_| "Making PandaCode's SSH key stopped unexpectedly.".to_string())?
}

/// `{ publicKey, fingerprint }` of PandaCode's PandaOS key, made on first use.
#[tauri::command]
pub async fn remote_relay_setup_key() -> Result<Value> {
    let key = app_key().await?;
    Ok(json!({ "publicKey": key.public, "fingerprint": key.fingerprint }))
}

/// Adds PandaCode's key to the SSH user's `authorized_keys` (once). `password` is used only when the
/// server refuses this computer's keys. Reply: `{ key: "added" | "present", signedInWith: "key" | "password",
/// publicKey, fingerprint }`.
#[tauri::command]
pub async fn remote_relay_setup_install(endpoint: Value, password: Option<Secret>) -> Result<Value> {
    let target = target_of(endpoint)?;
    let key = app_key().await?;
    let done = install(ssh(), &target, &key, password.as_ref()).await?;
    Ok(json!({
        "key": if done.added { "added" } else { "present" },
        "signedInWith": if done.with_password { "password" } else { "key" },
        "publicKey": key.public,
        "fingerprint": key.fingerprint,
    }))
}

/// `own-relay check`, then `sudo -S panda-connect own-relay on`. While it rebuilds, its step lines go
/// out as `remote://relay-setup` events (`{ line }`). Reply: `{ relay: "on" | "already-on", warnings: [line…] }`
/// (`warnings`: [`relay_warnings`], e.g. the SSH user was not added to the relay's connect users).
#[tauri::command]
pub async fn remote_relay_setup_relay(app: tauri::AppHandle, endpoint: Value, sudo_password: Option<Secret>) -> Result<Value> {
    use tauri::Emitter;
    let target = target_of(endpoint)?;
    let key = app_key().await?;
    let identity = pinned_identity(&key.path, &default_identities());
    let progress = move |line: &str| {
        let _ = app.emit("remote://relay-setup", json!({ "line": line }));
    };
    let done = relay_on(ssh(), &target, &identity, sudo_password.as_ref(), &progress).await?;
    Ok(json!({ "relay": if done.state == Relay::AlreadyOn { "already-on" } else { "on" }, "warnings": done.warnings }))
}

/// `sudo -S panda-connect grant <deviceId> <level>` on the server, after [`introduce`] reached its host
/// `hostId` (the finish reply's `serverHost.id`) over the relay, so the host has recorded this computer.
/// Without `hostId` (an older relay names no host) it only grants. `level`: `control` (the default) or `full`,
/// checked against [`super::setup_commands::GRANT_LEVELS`] before anything runs. Reply: `{ granted: <level> }`.
#[tauri::command]
pub async fn remote_relay_setup_grant(app: tauri::AppHandle, endpoint: Value, device_id: String, host_id: Option<String>, level: Option<String>, sudo_password: Option<Secret>) -> Result<Value> {
    let level = grant_level(level.as_deref().unwrap_or("control"))?;
    let target = target_of(endpoint)?;
    let key = app_key().await?;
    let identity = pinned_identity(&key.path, &default_identities());
    if let Some(host) = host_id.as_deref().filter(|id| !id.is_empty() && id.len() <= 64) {
        let app = &app;
        let hello = move || super::client::call_within(app, host, "host.hello", json!({}), INTRODUCE_WAIT);
        if !introduce(hello, INTRODUCE_TRIES, INTRODUCE_PAUSE).await {
            super::diagnostics::record("relay.setup", "Grant could not reach the server's host over the relay first");
        }
    }
    grant(ssh(), &target, &identity, &device_id, level, sudo_password.as_ref()).await?;
    Ok(json!({ "granted": level }))
}

#[cfg(all(test, unix))]
#[path = "server_setup_tests.rs"]
mod tests;
