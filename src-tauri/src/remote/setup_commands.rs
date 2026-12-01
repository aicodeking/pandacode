//! The remote commands and `ssh` identity options of Set up this server (server_setup.rs re-exports them): `sudo`, the
//! Grant levels, PandaCode's pinned key, and `own-relay on` run so a dropped SSH connection cannot kill it.
//!
//! `own-relay on` ends in `nixos-rebuild switch`, which takes minutes. Run straight under the SSH session, a hangup
//! (Wi-Fi drops, the laptop sleeps) takes the rebuild down with it: its next write to the closed channel kills it with
//! SIGPIPE, halfway through a switch. So the root shell starts it apart from the session and only follows it:
//!
//! - With systemd (PandaOS): a transient unit, `systemd-run --unit=panda-own-relay-<id> --wait --collect`, whose output
//!   goes to a private log file (`mktemp`, so never a path another user could plant). systemd owns the unit: a hangup
//!   ends only the SSH side. `--wait` makes `systemd-run` exit with the command's own exit code.
//! - Without it: `nohup`, output to the same log file, so the command never writes to the channel and ignores SIGHUP.
//!
//! Either way `tail -f` streams the log back over SSH as it grows (PandaCode reads the `Step …` lines as progress; with
//! GNU tail's `--pid` it also ends once the shell is gone), and the shell exits with the command's exit code. If the connection drops, the rebuild finishes on its own; running
//! Set up this server again then finds the relay already on.
use crate::Result;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The key files `ssh` offers by default (`~/.ssh/id_*`, ssh_config(5) `IdentityFile`), kept with `IdentitiesOnly`.
const DEFAULT_IDENTITY_FILES: [&str; 5] = ["id_ed25519", "id_ecdsa", "id_ed25519_sk", "id_ecdsa_sk", "id_rsa"];

/// This computer's own default key files that exist: still offered after PandaCode's key, so a server that only knows
/// the user's usual key keeps working. Keys that live only in the agent under other names are not (see [`pinned_identity`]).
pub(crate) fn default_identities() -> Vec<PathBuf> {
    let Some(ssh_dir) = dirs::home_dir().map(|home| home.join(".ssh")) else { return Vec::new() };
    DEFAULT_IDENTITY_FILES.iter().map(|name| ssh_dir.join(name)).filter(|path| path.is_file()).collect()
}

/// `-o IdentitiesOnly=yes -i <key> [-i <other>…]`: `ssh` offers PandaCode's key first, then `others`, and none of the
/// agent's other keys, so a long agent list cannot use up the server's `MaxAuthTries` first ("Too many authentication
/// failures"). Keys named for the host in `~/.ssh/config` are still offered (OpenSSH counts them as configured).
pub(crate) fn pinned_identity(key: &Path, others: &[PathBuf]) -> Vec<String> {
    let mut args = vec!["-o".to_owned(), "IdentitiesOnly=yes".to_owned(), "-i".to_owned(), key.display().to_string()];
    for other in others {
        args.extend(["-i".to_owned(), other.display().to_string()]);
    }
    args
}

/// `own-relay check` runs as the SSH user (no root), in the C locale so its words are English.
pub(crate) const CHECK_COMMAND: &str = "env LC_ALL=C panda-connect own-relay check";

/// A root command through `sudo`: `-S` reads the password from standard input (never a terminal,
/// argv or env), `-k` ignores a cached sign-in so the password line is always what sudo reads, `-p ''`
/// prints no prompt. Without a password, `-n` fails instead of waiting. `exec … </dev/null`: the
/// command itself never reads standard input, even when sudo needed no password and left the line there.
pub(crate) fn sudo_command(command: &str, with_password: bool) -> String {
    let mode = if with_password { "-k -S -p ''" } else { "-n" };
    format!("env LC_ALL=C sudo {mode} -- sh -c 'exec {command} </dev/null'")
}

/// `own-relay on` as root, detached from the SSH session as transient unit `unit` ([`detached_script`]): a hangup ends only
/// the SSH side, the rebuild goes on, and its output still streams back with its exit code. `login` is the SSH user
/// (`SshTarget::user`, empty when ssh picks it): `own-relay on --user <login>` adds it to the relay's connect users.
pub(crate) fn own_relay_on_command(with_password: bool, unit: &str, login: &str) -> Result<String> {
    let script = detached_script(&["own-relay", "on"], unit, connect_login(login)).ok_or("PandaCode could not build the root command.")?;
    let mode = if with_password { "-k -S -p ''" } else { "-n" };
    Ok(format!("env LC_ALL=C sudo {mode} -- sh -c '{script}'"))
}

/// The levels the Done step's Grant panel offers (grants.rs: Control follows and steers existing tasks; Full can
/// start new ones under Run on). Anything else from the dialog is refused here, before any `ssh`.
pub(crate) const GRANT_LEVELS: [&str; 2] = ["control", "full"];

/// `level` if it is one of [`GRANT_LEVELS`].
pub(crate) fn grant_level(level: &str) -> Result<&'static str> {
    GRANT_LEVELS.iter().copied().find(|known| *known == level).ok_or_else(|| "PandaCode can grant Control or Full only.".into())
}

/// `Control` / `Full`, for messages.
pub(crate) fn level_name(level: &str) -> &'static str {
    if level == "full" {
        "Full"
    } else {
        "Control"
    }
}

/// `grant <device-id> <level>`; the id is checked as `pandacode serve --grant` checks it, the level against [`GRANT_LEVELS`].
pub(crate) fn grant_command(device_id: &str, level: &str, with_password: bool) -> Result<String> {
    let level = grant_level(level)?;
    let id = super::grants::admin::device_id(device_id).map_err(|_| "This computer's device id is not valid.".to_string())?;
    Ok(sudo_command(&format!("panda-connect grant {id} {level}"), with_password))
}

/// The prefix of the transient unit's name (`panda-own-relay-<id>`, see [`unit_name`]).
pub(crate) const UNIT_PREFIX: &str = "panda-own-relay-";

/// A fresh unit name: [`UNIT_PREFIX`] and 12 lowercase hex characters (never shell metacharacters).
pub(crate) fn unit_name() -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("{UNIT_PREFIX}{}", &id[..12])
}

/// Whether `unit` is a name [`unit_name`] could make: only those reach the remote shell.
pub(crate) fn valid_unit(unit: &str) -> bool {
    unit.strip_prefix(UNIT_PREFIX).is_some_and(|id| !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
}

/// The longest login [`connect_login`] passes (Linux `LOGIN_NAME_MAX` for useradd's default).
const MAX_LOGIN: usize = 32;

/// `user` if panda-connect.sh would add it to the relay's connect users: a login name as its `invoking_user` checks it
/// (`[a-z_][a-z0-9_-]*`, at most [`MAX_LOGIN`]) and not root. Anything else (empty: ssh picks the login) is `None`, and
/// the root shell falls back to sudo's own `SUDO_USER` under the same check ([`detached_script`]).
pub(crate) fn connect_login(user: &str) -> Option<&str> {
    let bytes = user.as_bytes();
    let first = bytes.first().is_some_and(|b| b.is_ascii_lowercase() || *b == b'_');
    let rest = bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'));
    (first && rest && bytes.len() <= MAX_LOGIN && user != "root").then_some(user)
}

/// The root shell script that runs `panda-connect <args>` detached from the SSH session and follows its log. `args` are
/// fixed words (no quotes, no metacharacters); `unit` is a [`valid_unit`] name. The script holds no single quote, so it
/// fits in one `sh -c '…'` word.
///
/// `login` ([`connect_login`]; `None` uses sudo's `SUDO_USER`) is the SSH user behind sudo. A systemd unit starts with a
/// clean environment, so without it `SUDO_USER` is gone and panda-connect could not tell who asked: the script passes
/// it explicitly as `--user <login>` (and as `SUDO_USER` in the unit's environment), after the same login check in the
/// shell, so only a plain login name ever reaches the command line.
pub(crate) fn detached_script(args: &[&str], unit: &str, login: Option<&str>) -> Option<String> {
    let plain = |word: &str| !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !valid_unit(unit) || !args.iter().all(|word| plain(word)) || login.is_some_and(|login| connect_login(login).is_none()) {
        return None;
    }
    let args = args.join(" ");
    let who = login.map_or_else(|| "u=${SUDO_USER:-}".to_owned(), |login| format!("u={login}"));
    let mut script = String::new();
    // Nothing reads standard input (sudo -S already took the password line); `c` is resolved here, in the shell that
    // has the user's PATH, since a systemd unit's own PATH may not hold it.
    let _ = write!(
        script,
        "exec </dev/null; umask 077; c=$(command -v panda-connect) || {{ echo \"panda-connect: command not found\" >&2; exit 127; }}; \
         {who}; case $u in \"\" | root | [!a-z_]* | *[!a-z0-9_-]*) u= ;; esac; \
         log=$(mktemp \"${{TMPDIR:-/tmp}}/{unit}.XXXXXX\") || exit 1; \
         f=; tail --pid=$$ -n 0 /dev/null >/dev/null 2>&1 && f=--pid=$$; tail $f -n +1 -f \"$log\" & t=$!; \
         if command -v systemd-run >/dev/null 2>&1; then \
         systemd-run --unit={unit} --quiet --collect --wait --service-type=exec -p StandardOutput=append:\"$log\" -p StandardError=append:\"$log\" \
         -E LC_ALL=C -E PATH=\"$PATH\" -E HOME=\"${{HOME:-/root}}\" ${{u:+-E}} ${{u:+SUDO_USER=$u}} \"$c\" {args} ${{u:+--user}} ${{u:+$u}}; rc=$?; \
         else nohup env LC_ALL=C ${{u:+SUDO_USER=$u}} \"$c\" {args} ${{u:+--user}} ${{u:+$u}} >>\"$log\" 2>&1 & p=$!; wait $p; rc=$?; fi; \
         sleep 1; kill $t 2>/dev/null; rm -f \"$log\"; exit $rc"
    );
    Some(script)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_names_are_fresh_and_plain() {
        let (a, b) = (unit_name(), unit_name());
        assert_ne!(a, b);
        assert!(valid_unit(&a) && valid_unit(&b), "{a} {b}");
        for bad in ["panda-own-relay-", "panda-own-relay-ABC", "panda-own-relay-a;b", "other-1234", "panda-own-relay-$(id)"] {
            assert!(!valid_unit(bad), "{bad}");
        }
    }

    #[test]
    fn the_script_detaches_follows_the_log_and_keeps_the_exit_code() {
        let script = detached_script(&["own-relay", "on"], "panda-own-relay-0123456789ab", None).unwrap();
        assert!(!script.contains('\''), "fits in one single-quoted word");
        assert!(script.contains("systemd-run --unit=panda-own-relay-0123456789ab --quiet --collect --wait"));
        assert!(script.contains("StandardOutput=append:\"$log\""), "the unit never writes to the SSH channel");
        assert!(script.contains("nohup env LC_ALL=C ${u:+SUDO_USER=$u} \"$c\" own-relay on ${u:+--user} ${u:+$u} >>\"$log\" 2>&1"), "the fallback ignores a hangup");
        assert!(script.contains("tail $f -n +1 -f \"$log\""), "progress still streams");
        assert!(script.contains("mktemp"), "a private log, never a fixed path in /tmp");
        assert!(script.ends_with("exit $rc"));
        assert!(detached_script(&["own-relay", "on;reboot"], "panda-own-relay-0123456789ab", None).is_none());
        assert!(detached_script(&["own-relay", "on"], "panda-own-relay-x y", None).is_none());
    }

    #[test]
    fn the_ssh_login_reaches_own_relay_on_as_user() {
        let unit = "panda-own-relay-0123456789ab";
        // Named login: passed literally, as --user and as the unit's SUDO_USER (systemd-run starts a clean environment).
        let named = detached_script(&["own-relay", "on"], unit, Some("alice")).unwrap();
        assert!(named.contains("u=alice;"), "{named}");
        assert!(named.contains("-E HOME=\"${HOME:-/root}\" ${u:+-E} ${u:+SUDO_USER=$u} \"$c\" own-relay on ${u:+--user} ${u:+$u};"), "{named}");
        // No login given (ssh picked it): sudo's own SUDO_USER, under the same check in the shell.
        let unnamed = detached_script(&["own-relay", "on"], unit, None).unwrap();
        assert!(unnamed.contains("u=${SUDO_USER:-};"), "{unnamed}");
        for script in [&named, &unnamed] {
            assert!(script.contains("case $u in \"\" | root | [!a-z_]* | *[!a-z0-9_-]*) u= ;; esac;"), "{script}");
            assert!(!script.contains('\''));
        }
        // Only a plain login name is ever spliced in.
        assert!(detached_script(&["own-relay", "on"], unit, Some("a;reboot")).is_none());
        assert!(own_relay_on_command(true, unit, "bob").unwrap().contains("u=bob;"));
        assert!(own_relay_on_command(true, unit, "").unwrap().contains("u=${SUDO_USER:-};"));
        assert!(own_relay_on_command(true, unit, "Bad.User").unwrap().contains("u=${SUDO_USER:-};"), "an unaddable login is not spliced");
    }

    #[test]
    fn connect_logins_are_strict() {
        for good in ["panda", "alice", "_svc", "a-b_c9", &"a".repeat(MAX_LOGIN)] {
            assert_eq!(connect_login(good), Some(good), "{good}");
        }
        for bad in ["", "root", "Alice", "9lives", "-l", "a.b", "a b", "a;b", "$(id)", "a'b", "a\nb", &"a".repeat(MAX_LOGIN + 1)] {
            assert_eq!(connect_login(bad), None, "{bad:?}");
        }
    }
}
