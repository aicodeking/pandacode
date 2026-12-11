//! Tests for `server_setup.rs`. No real host is ever contacted: a fake `ssh` (a shell script) records
//! its arguments and environment, asks for a password on the pseudo-terminal like OpenSSH does, and
//! runs the remote command here under a throwaway `$HOME`, with a fake `sudo` and `panda-connect`
//! first on its `PATH`. Passwords are inert fixtures.
use super::*;
use super::super::setup_commands::{sudo_command, GRANT_LEVELS};
use super::super::setup_login::at_prompt;
use std::path::PathBuf;

const PASSWORD: &str = "inert-fixture-Pa55word!";
const SUDO_PASSWORD: &str = "inert-sudo-fixture-9x";
const OTHER_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHVzZXJzLW93bi1rZXktZm9yLXRlc3RzLW9ubHkwMDAw me@laptop";

/// A fresh, empty directory removed when dropped.
struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pandacode-setup-{name}-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn touch(&self, name: &str) {
        std::fs::write(self.path(name), "").unwrap();
    }
    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap_or_default()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The remote side's `PATH` after the fake `bin`: this host's `PATH`, except that a host with systemd (a Linux CI
/// runner) gets a directory linking every tool but `systemd-run`. The setup script prefers `systemd-run` when it is
/// there, and the host's real one refuses an unprivileged caller ("Interactive authentication required"), so only
/// the test that installs its own stand-in in `bin` takes the systemd path.
fn host_path_without_systemd(s: &Scratch) -> String {
    let host = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&host).collect();
    if !dirs.iter().any(|dir| dir.join("systemd-run").exists()) {
        return host.to_string_lossy().into_owned();
    }
    let tools = s.path("host-tools");
    std::fs::create_dir_all(&tools).unwrap();
    for entry in dirs.iter().filter_map(|dir| std::fs::read_dir(dir).ok()).flatten().flatten() {
        let link = tools.join(entry.file_name());
        // The first directory on PATH wins, as it would in the shell.
        if entry.file_name() != "systemd-run" && link.symlink_metadata().is_err() {
            std::os::unix::fs::symlink(entry.path(), link).unwrap();
        }
    }
    tools.display().to_string()
}

/// The fake `ssh`: `BatchMode=yes` signs in only once `key-ok` exists; `agent-ok` signs in only without
/// `IdentitiesOnly=yes` (a key only the agent holds), and `too-many` stops such a sign-in with OpenSSH's "Too many
/// authentication failures" (an agent offering more keys than `MaxAuthTries`). Otherwise it
/// asks for the password on the terminal, with echo off, and compares it with `expected`. A wrong one
/// is echoed back on purpose (the caller must scrub it). `mode` `keys-only` never asks (a PandaOS
/// server), `hostkey` stops at the host key. Every argument and the environment go to logs.
fn fake_server(name: &str) -> Scratch {
    let s = Scratch::new(name);
    std::fs::create_dir_all(s.path("home")).unwrap();
    std::fs::create_dir_all(s.path("bin")).unwrap();
    std::fs::write(s.path("expected"), PASSWORD).unwrap();
    std::fs::write(s.path("sudo-expected"), SUDO_PASSWORD).unwrap();
    std::fs::write(s.path("mode"), "password").unwrap();
    std::fs::write(s.path("host-path"), host_path_without_systemd(&s)).unwrap();
    let dir = s.0.display().to_string();
    executable(&s.path("ssh"), &format!(r#"#!/bin/sh
dir='{dir}'
printf '%s\n' "$@" >> "$dir/argv.log"
env >> "$dir/env.log"
for a; do last=$a; done
mode=$(cat "$dir/mode")
if [ "$mode" = hostkey ]; then echo "Host key verification failed." >&2; exit 255; fi
case " $* " in
  *" BatchMode=yes "*)
    pinned=no; case " $* " in *" IdentitiesOnly=yes "*) pinned=yes ;; esac
    if [ -f "$dir/key-ok" ]; then :
    elif [ "$pinned" = no ] && [ -f "$dir/agent-ok" ]; then :
    elif [ "$pinned" = no ] && [ -f "$dir/too-many" ]; then echo "Received disconnect from 10.0.0.2 port 22:2: Too many authentication failures" >&2; echo "Disconnected from 10.0.0.2 port 22" >&2; exit 255
    else echo "panda@box: Permission denied (publickey,password)." >&2; exit 255; fi ;;
  *)
    if [ "$mode" = keys-only ]; then echo "panda@box: Permission denied (publickey)." >&2; exit 255; fi
    if [ "$mode" = ask-again ]; then printf "panda@box's password: "; IFS= read -r pw; printf "\npanda@box's password: "; IFS= read -r pw; exit 255; fi
    printf "panda@box's password: "
    stty -echo 2>/dev/null
    IFS= read -r pw
    stty echo 2>/dev/null
    printf '\n'
    if [ "$pw" != "$(cat "$dir/expected")" ]; then echo "got $pw" >&2; echo "panda@box: Permission denied (password)." >&2; exit 255; fi ;;
esac
DIR="$dir" HOME="$dir/home" PATH="$dir/bin:$(cat "$dir/host-path")" exec sh -c "$last"
"#));
    executable(&s.path("bin/sudo"), r#"#!/bin/sh
stdin=no
while [ $# -gt 0 ]; do case "$1" in -k|-n) shift ;; -S) stdin=yes; shift ;; -p) shift 2 ;; --) shift; break ;; *) break ;; esac; done
if [ -f "$DIR/no-sudo" ]; then echo "panda is not in the sudoers file.  This incident will be reported." >&2; exit 1; fi
if [ -f "$DIR/nopasswd" ]; then exec "$@"; fi
if [ "$stdin" = no ]; then echo "sudo: a password is required" >&2; exit 1; fi
IFS= read -r pw || pw=
if [ "$pw" != "$(cat "$DIR/sudo-expected")" ]; then echo "Sorry, try again." >&2; echo "sudo: 1 incorrect password attempt" >&2; exit 1; fi
printf '%s\n' "$@" >> "$DIR/sudo-argv.log"
exec "$@"
"#);
    // What the real panda-connect prints (checked against the sources by `classifier_texts_match_the_real_sources`):
    // `pandacode serve --grant`'s "This host has no device …" (grants/admin.rs) for a device the host never saw,
    // and a lowercase `usage:` (panda-connect.sh) from a revision without `own-relay` (the `old` file).
    executable(&s.path("bin/panda-connect"), r#"#!/bin/sh
echo "$*" >> "$DIR/pc.log"
usage() { echo "usage: panda-connect sign-in [--self] [--device-name NAME] [--no-wait]" >&2; exit 2; }
if [ -f "$DIR/old" ] && [ "$1" = own-relay ]; then usage; fi
case "$1 $2" in
  "own-relay check")
    if [ -f "$DIR/unsupported" ]; then echo "This server's PandaCode (1.0) lacks own-relay support: own-relay on needs a newer (custom) PandaCode build first; see /etc/pandaos-docs/agents.md"; exit 1; fi
    echo "This server's PandaCode (2.0) has own-relay support: sudo panda-connect own-relay on" ;;
  "own-relay on")
    if [ -f "$DIR/by-hand" ]; then
      echo 'panda-connect: this server already runs its own relay (relay = "self"), set by hand, not by panda-connect own-relay on; nothing changed.'
      echo 'alice is not a connect user and was not added: to let alice pair devices over SSH, add "alice" to services.panda-relay.connectUsers in your configuration, then: sudo nixos-rebuild switch --flake /etc/pandaos#pandaos'
      exit 0
    fi
    if [ -f "$DIR/relay-on" ]; then echo 'panda-connect: this server already runs its own relay (relay = "self"); nothing to change.'; exit 0; fi
    echo "Step 1/3: checking that this server's PandaCode (2.0) has own-relay support"
    if [ -f "$DIR/rebuild-fails" ]; then echo "panda-connect: the rebuild failed and nothing was switched" >&2; exit 1; fi
    if [ -f "$DIR/slow" ]; then sleep 2; fi
    echo "Step 2/3: adding services.pandacode-host.relay = \"self\" to /etc/pandaos/extra.nix"
    echo "Step 3/3: nixos-rebuild switch --flake /etc/pandaos#pandaos (this takes a few minutes)"
    touch "$DIR/relay-on" ;;
  grant*)
    if [ -f "$DIR/seen" ]; then echo "granted $2 $3"; exit 0; fi
    if [ -f "$DIR/no-key" ]; then echo "Device \`$2\` has no key on record, so it cannot be granted. Connect to this server from that device again." >&2; exit 1; fi
    echo "This host has no device \`$2\`. Connect to this server from that device first: it then shows as pending in \`sudo panda-connect devices\` on PandaOS (or \`pandacode serve --devices\`)." >&2; exit 1 ;;
  *) usage ;;
esac
"#);
    s
}

fn target() -> SshTarget {
    SshTarget { host: "box.example".into(), user: "panda".into(), port: 2222, socket: None }
}

fn program(s: &Scratch) -> std::ffi::OsString {
    s.path("ssh").into_os_string()
}

fn identity(key: &AppKey) -> Vec<String> {
    pinned_identity(&key.path, &[])
}

/// Nothing secret in what any fake process was given or printed.
fn assert_never_leaked(s: &Scratch, secrets: &[&str]) {
    for log in ["argv.log", "env.log", "sudo-argv.log", "pc.log"] {
        let text = s.read(log);
        for secret in secrets {
            assert!(!text.contains(secret), "{log} must never hold a password");
        }
    }
}

fn kind(error: &str) -> &str {
    error.split(':').next().unwrap_or_default()
}

#[test]
fn install_command_adds_the_key_once_and_keeps_the_keys_already_there() {
    let key = format!("{} anything", OTHER_KEY.replace("me@laptop", "").trim());
    // A different, valid ed25519 blob for PandaCode's key.
    let ours = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFBhbmRhQ29kZS1rZXktZm9yLXRlc3RzLW9ubHkwMDAw old-comment";
    let command = install_command(ours).unwrap();
    assert!(command.starts_with("sh -c '") && command.ends_with('\''), "one quoted word for any login shell");
    assert!(!command[7..command.len() - 1].contains('\''), "the script holds no single quote");
    let run = |home: &Path| {
        let out = std::process::Command::new("sh").arg("-c").arg(&command).env("HOME", home).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    // No ~/.ssh yet: made private, key added, then left alone.
    let fresh = Scratch::new("install-fresh");
    assert_eq!(run(&fresh.0), MARK_ADDED);
    assert_eq!(run(&fresh.0), MARK_PRESENT);
    let file = fresh.path(".ssh/authorized_keys");
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text.matches("AAAAIFBhbmRhQ29kZS1rZXktZm9y").count(), 1, "added exactly once");
    assert!(text.ends_with(" pandacode-pandaos\n"), "installed with PandaCode's comment: {text}");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(fresh.path(".ssh")).unwrap().permissions().mode() & 0o777, 0o700);
    // An existing file whose last line has no newline keeps that line whole.
    let existing = Scratch::new("install-existing");
    std::fs::create_dir_all(existing.path(".ssh")).unwrap();
    std::fs::write(existing.path(".ssh/authorized_keys"), &key).unwrap();
    assert_eq!(run(&existing.0), MARK_ADDED);
    let text = existing.read(".ssh/authorized_keys");
    assert_eq!(text.lines().next().unwrap(), key, "the user's own key is untouched");
    assert_eq!(text.lines().count(), 2);
    // The same blob under another comment counts as present.
    let renamed = Scratch::new("install-renamed");
    std::fs::create_dir_all(renamed.path(".ssh")).unwrap();
    std::fs::write(renamed.path(".ssh/authorized_keys"), format!("{ours}\n")).unwrap();
    assert_eq!(run(&renamed.0), MARK_PRESENT);
    assert_eq!(renamed.read(".ssh/authorized_keys"), format!("{ours}\n"));
}

#[test]
fn only_wellformed_ed25519_lines_reach_the_remote_command() {
    let (line, fingerprint) = normalize_public(OTHER_KEY).unwrap();
    assert!(line.ends_with(" pandacode-pandaos"));
    assert!(fingerprint.starts_with("SHA256:"));
    for bad in [
        "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQ x",
        "ssh-ed25519 AAAA'$(touch /tmp/x)' x",
        "ssh-ed25519 notbase64! x",
        "ssh-ed25519",
        "",
    ] {
        assert!(normalize_public(bad).is_none(), "{bad}");
        assert!(install_command(bad).is_err(), "{bad}");
    }
}

#[test]
fn every_ssh_refuses_unknown_host_keys_and_ends_with_the_destination() {
    for args in [key_argv(&target(), &["-i".into(), "/k".into()], "true"), password_argv(&target(), "true")] {
        let at = args.iter().position(|a| a == "StrictHostKeyChecking=yes").expect("strict host keys");
        assert_eq!(args[at - 1], "-o");
        assert!(!args.iter().any(|a| a.contains("accept-new") || a == "StrictHostKeyChecking=no"), "never accept-new");
        assert_eq!(&args[args.len() - 3..], ["--", "panda@box.example", "true"]);
        assert_eq!(args[args.iter().position(|a| a == "-p").unwrap() + 1], "2222");
    }
    let keys = key_argv(&target(), &["-i".into(), "/k".into()], "true");
    assert!(keys.contains(&"BatchMode=yes".to_owned()));
    let password = password_argv(&target(), "true");
    for flag in ["PubkeyAuthentication=no", "NumberOfPasswordPrompts=1", "BatchMode=no"] {
        assert!(password.contains(&flag.to_owned()), "{flag}");
    }
}

#[test]
fn root_commands_take_the_password_on_stdin_and_never_pass_it_on() {
    let unit = "panda-own-relay-0123456789ab";
    let on = own_relay_on_command(true, unit, "panda").unwrap();
    assert!(on.starts_with("env LC_ALL=C sudo -k -S -p '' -- sh -c 'exec </dev/null;"), "{on}");
    assert!(on.ends_with("exit $rc'"), "{on}");
    assert_eq!(on.matches('\'').count(), 4, "one quoted prompt, one quoted script: {on}");
    assert!(own_relay_on_command(false, unit, "panda").unwrap().starts_with("env LC_ALL=C sudo -n -- sh -c '"));
    assert!(own_relay_on_command(true, "x;reboot", "panda").is_err());
    assert_eq!(sudo_command("true", false), "env LC_ALL=C sudo -n -- sh -c 'exec true </dev/null'");
    let id = "6f1c2a9e-0d4b-4c51-9a77-1b2c3d4e5f60";
    for level in GRANT_LEVELS {
        assert!(grant_command(id, level, true).unwrap().contains(&format!("panda-connect grant {id} {level}")));
    }
    for bad in ["", "-rf", "a b", "x;reboot", "$(id)", "a'b"] {
        assert!(grant_command(bad, "control", true).is_err(), "{bad}");
    }
    // Only the two levels the panel offers: never view, block or anything the dialog did not send.
    for bad in ["view", "block", "Full", "full;reboot", "", "control "] {
        assert!(grant_command(id, bad, true).is_err(), "{bad:?}");
        assert!(grant_level(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn secrets_are_redacted_and_scrubbed() {
    let secret = Secret::new(PASSWORD);
    assert_eq!(format!("{secret:?}"), "Secret(<redacted>)");
    assert_eq!(scrub(&format!("got {PASSWORD} twice {PASSWORD}"), Some(&secret)), "got •••• twice ••••");
    assert_eq!(scrub("nothing", None), "nothing");
    let parsed: Secret = serde_json::from_value(serde_json::json!(PASSWORD)).unwrap();
    assert!(!format!("{parsed:?}").contains(PASSWORD));
}

#[test]
fn password_prompts_are_recognised_and_passphrases_are_not() {
    assert!(at_prompt(b"panda@box.example's password: "));
    assert!(at_prompt(b"Warning: something\r\n(panda@box) Password:"));
    assert!(!at_prompt(b"Enter passphrase for key '/k': "));
    assert!(!at_prompt(b"password accepted\n"));
    assert!(!at_prompt(b""));
}

#[test]
fn the_app_key_is_made_once_and_reused() {
    let s = Scratch::new("key");
    let dir = s.path("pandaos-ssh");
    let first = ensure_key(&dir).unwrap();
    assert!(first.public.starts_with("ssh-ed25519 ") && first.public.ends_with(" pandacode-pandaos"));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&first.path).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    std::fs::remove_file(first.path.with_extension("pub")).unwrap();
    let again = ensure_key(&dir).unwrap();
    assert_eq!(first, again, "reused, and the public half is derived again from the private key");
}

#[tokio::test]
async fn a_password_sign_in_installs_the_key_and_the_password_goes_nowhere_else() {
    let s = fake_server("password");
    let key = ensure_key(&s.path("key")).unwrap();
    let password = Secret::new(PASSWORD);
    let done = install(&program(&s), &target(), &key, Some(&password)).await.unwrap();
    assert_eq!(done, Installed { added: true, with_password: true });
    let keys = s.read("home/.ssh/authorized_keys");
    assert_eq!(keys.lines().filter(|line| *line == key.public).count(), 1);
    assert_never_leaked(&s, &[PASSWORD]);
    // The key works from now on: no password, nothing added twice.
    s.touch("key-ok");
    let done = install(&program(&s), &target(), &key, None).await.unwrap();
    assert_eq!(done, Installed { added: false, with_password: false });
    assert_eq!(s.read("home/.ssh/authorized_keys"), keys);
    assert!(s.read("argv.log").contains(&key.path.display().to_string()), "PandaCode's key is offered");
}

#[tokio::test]
async fn sign_in_failures_are_told_apart_and_never_echo_the_password() {
    let s = fake_server("login");
    let key = ensure_key(&s.path("key")).unwrap();
    // No password yet: the dialog asks for one.
    let error = install(&program(&s), &target(), &key, None).await.unwrap_err();
    assert_eq!(kind(&error), PASSWORD_NEEDED);
    // A wrong one: refused, and the server's echo of it is scrubbed.
    let wrong = "inert-wrong-fixture-77";
    let error = install(&program(&s), &target(), &key, Some(&Secret::new(wrong))).await.unwrap_err();
    assert_eq!(kind(&error), PASSWORD_WRONG, "{error}");
    assert!(!error.contains(wrong));
    // A server that ignores NumberOfPasswordPrompts and asks again: the password was refused too.
    std::fs::write(s.path("mode"), "ask-again").unwrap();
    let error = install(&program(&s), &target(), &key, Some(&Secret::new(wrong))).await.unwrap_err();
    assert_eq!(kind(&error), PASSWORD_WRONG, "{error}");
    // A server that takes keys only (PandaOS's default) never asks.
    std::fs::write(s.path("mode"), "keys-only").unwrap();
    let error = install(&program(&s), &target(), &key, Some(&Secret::new(PASSWORD))).await.unwrap_err();
    assert_eq!(kind(&error), PASSWORD_REFUSED, "{error}");
    // An unknown host key stops before any sign-in, for the dialog's host-key check.
    std::fs::write(s.path("mode"), "hostkey").unwrap();
    let error = install(&program(&s), &target(), &key, Some(&Secret::new(PASSWORD))).await.unwrap_err();
    assert_eq!(kind(&error), tunnel::HOST_KEY_UNKNOWN);
    assert!(!s.read("home/.ssh/authorized_keys").contains("ssh-ed25519"), "nothing was installed");
    assert_never_leaked(&s, &[PASSWORD, wrong]);
}

#[tokio::test]
async fn own_relay_is_checked_then_turned_on_with_sudo_reading_stdin() {
    let s = fake_server("relay");
    s.touch("key-ok");
    let key = ensure_key(&s.path("key")).unwrap();
    let sudo = Secret::new(SUDO_PASSWORD);
    let lines = std::sync::Mutex::new(Vec::<String>::new());
    let progress = |line: &str| lines.lock().unwrap().push(line.to_owned());
    let state = relay_on(&program(&s), &target(), &identity(&key), Some(&sudo), &progress).await.unwrap();
    assert_eq!(state, RelayDone { state: Relay::TurnedOn, warnings: Vec::new() });
    let seen = lines.lock().unwrap().clone();
    assert_eq!(seen.len(), 4, "{seen:?}");
    assert!(seen[1].starts_with("Step 1/3") && seen[3].starts_with("Step 3/3"));
    // The SSH login reaches the detached command explicitly (systemd-run would drop sudo's SUDO_USER).
    assert_eq!(s.read("pc.log"), "own-relay check\nown-relay on --user panda\n", "check as the user first, then on as root for that user");
    let sudo_argv = s.read("sudo-argv.log");
    assert!(sudo_argv.starts_with("sh\n-c\nexec </dev/null;") && sudo_argv.contains("own-relay on"), "{sudo_argv}");
    assert!(s.read("argv.log").contains("IdentitiesOnly=yes"), "PandaCode's key only: no agent keys use up MaxAuthTries");
    let again = relay_on(&program(&s), &target(), &identity(&key), Some(&sudo), &|_| {}).await.unwrap();
    assert_eq!(again.state, Relay::AlreadyOn);
    assert_never_leaked(&s, &[SUDO_PASSWORD]);
}

#[tokio::test]
async fn relay_failures_are_told_apart() {
    let s = fake_server("relay-errors");
    s.touch("key-ok");
    let key = ensure_key(&s.path("key")).unwrap();
    let run = |sudo: Option<&'static str>| {
        let (program, identity) = (program(&s), identity(&key));
        async move {
            let sudo = sudo.map(Secret::new);
            relay_on(&program, &target(), &identity, sudo.as_ref(), &|_| {}).await.unwrap_err()
        }
    };
    let wrong = "inert-wrong-sudo-55";
    assert_eq!(kind(&run(Some(wrong)).await), SUDO_WRONG);
    assert_eq!(kind(&run(None).await), SUDO_NEEDED);
    s.touch("no-sudo");
    assert_eq!(kind(&run(Some(SUDO_PASSWORD)).await), SUDO_DENIED);
    std::fs::remove_file(s.path("no-sudo")).unwrap();
    s.touch("unsupported");
    let error = run(Some(SUDO_PASSWORD)).await;
    assert_eq!(kind(&error), OWN_RELAY_UNSUPPORTED, "{error}");
    assert!(error.contains("lacks own-relay support"), "the server's own words: {error}");
    std::fs::remove_file(s.path("unsupported")).unwrap();
    // A PandaOS revision whose panda-connect has no own-relay: it prints its lowercase usage and exits 2.
    s.touch("old");
    let error = run(Some(SUDO_PASSWORD)).await;
    assert_eq!(kind(&error), OWN_RELAY_MISSING, "{error}");
    std::fs::remove_file(s.path("old")).unwrap();
    std::fs::remove_file(s.path("bin/panda-connect")).unwrap();
    assert_eq!(kind(&run(Some(SUDO_PASSWORD)).await), OWN_RELAY_MISSING);
    assert!(!s.path("relay-on").exists(), "nothing was turned on");
    assert_never_leaked(&s, &[SUDO_PASSWORD, wrong]);
}

#[tokio::test]
async fn a_server_with_passwordless_sudo_needs_no_password() {
    let s = fake_server("nopasswd");
    s.touch("key-ok");
    s.touch("nopasswd");
    let key = ensure_key(&s.path("key")).unwrap();
    assert_eq!(relay_on(&program(&s), &target(), &identity(&key), None, &|_| {}).await.unwrap().state, Relay::TurnedOn);
    assert!(s.read("argv.log").contains("sudo -n --"), "sudo -n: never waits for a password");
}

#[tokio::test]
async fn grant_runs_as_root_and_says_when_the_server_has_not_seen_this_computer() {
    let s = fake_server("grant");
    s.touch("key-ok");
    let key = ensure_key(&s.path("key")).unwrap();
    let device = "6f1c2a9e-0d4b-4c51-9a77-1b2c3d4e5f60";
    let sudo = Secret::new(SUDO_PASSWORD);
    // Never seen: `pandacode serve --grant` says "This host has no device …".
    let error = grant(&program(&s), &target(), &identity(&key), device, "control", Some(&sudo)).await.unwrap_err();
    assert_eq!(kind(&error), GRANT_NOT_SEEN, "{error}");
    assert!(!error.contains("check the host"), "never the generic setup failure: {error}");
    // Seen, but without a key on record.
    s.touch("no-key");
    let error = grant(&program(&s), &target(), &identity(&key), device, "control", Some(&sudo)).await.unwrap_err();
    assert_eq!(kind(&error), GRANT_NOT_SEEN, "{error}");
    s.touch("seen");
    grant(&program(&s), &target(), &identity(&key), device, "control", Some(&sudo)).await.unwrap();
    assert!(s.read("pc.log").ends_with(&format!("grant {device} control\n")));
    let error = grant(&program(&s), &target(), &identity(&key), device, "control", Some(&Secret::new("inert-wrong-1"))).await.unwrap_err();
    assert_eq!(kind(&error), SUDO_WRONG);
    assert_never_leaked(&s, &[SUDO_PASSWORD, "inert-wrong-1"]);
}

#[test]
fn an_old_panda_connect_is_missing_own_relay_whatever_the_usage_case() {
    let usage = |text: &str| Outcome { code: Some(2), stdout: String::new(), stderr: text.to_owned() };
    assert!(own_relay_missing(&usage("usage: panda-connect sign-in [--self]")));
    assert!(own_relay_missing(&usage("Usage: panda-connect ...")));
    assert!(!own_relay_missing(&Outcome { code: Some(1), stdout: String::new(), stderr: "usage: x".into() }), "only exit 2 is a usage error");
    assert!(own_relay_missing(&Outcome { code: Some(127), ..Default::default() }));
}

/// The strings the error classifiers match must be what the real tools print: grants/admin.rs (in this
/// tree) for `grant`, and PandaOS's panda-connect.sh (its checkout in `PANDAOS_CHECKOUT`; skipped when unset,
/// as tests/pandaos-drift.test.mjs) for the usage line.
#[test]
fn classifier_texts_match_the_real_sources() {
    let admin = include_str!("grants/admin.rs");
    for text in NOT_SEEN_TEXTS.iter().filter(|text| **text != "has not opened") {
        assert!(admin.contains(text), "grants/admin.rs no longer prints {text:?}: update NOT_SEEN_TEXTS");
    }
    assert!(admin.contains("This host has no device `{id}`"), "the never-seen refusal grant_not_seen maps");
    // host_answered matches the host's own refusals (grants.rs `waiting_for_approval` / `refusal`).
    let grants = include_str!("grants.rs");
    for text in ["\"Waiting for approval on {host}.", "\"This device can only view tasks on {host}.", "\"This device is not allowed to do that on {host}", "\"{host} has blocked this device.\""] {
        assert!(grants.contains(text), "grants.rs no longer says {text}: update host_answered");
    }
    let Some(root) = std::env::var_os("PANDAOS_CHECKOUT").filter(|root| !root.is_empty()) else {
        eprintln!("skipped the panda-connect.sh check: PANDAOS_CHECKOUT is not set");
        return;
    };
    let script = std::path::Path::new(&root).join("components/pandacode-host/panda-connect.sh");
    let script = std::fs::read_to_string(&script).unwrap_or_else(|e| panic!("PANDAOS_CHECKOUT is set but {} is unreadable: {e}", script.display()));
    let usage = script.lines().find(|line| line.to_ascii_lowercase().trim_start().starts_with(USAGE_TEXT)).expect("panda-connect.sh prints a usage line");
    assert!(usage.trim_start().starts_with("usage: panda-connect"), "{usage}");
    assert!(script.contains("exit 2"), "panda-connect.sh exits 2 on a usage error");
}

#[tokio::test]
async fn grant_control_reaches_the_host_once_before_granting() {
    use std::sync::atomic::{AtomicU32, Ordering};
    // The host answers at once (its refusal while this computer waits for a grant): one try.
    let calls = AtomicU32::new(0);
    let pending = || async {
        calls.fetch_add(1, Ordering::SeqCst);
        Err::<Value, String>("Waiting for approval on Home NAS. Next: grant this device (ID x) there".into())
    };
    assert!(introduce(pending, 5, Duration::from_millis(1)).await);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // Right after the switch: not signed in yet, then the host not listed, then it answers.
    let calls = AtomicU32::new(0);
    let late = || async {
        match calls.fetch_add(1, Ordering::SeqCst) {
            0 => Err("Sign in to PandaCode Connect first.".to_string()),
            1 => Err("That computer is not on this account.".to_string()),
            _ => Ok(json!({"name": "Home NAS"})),
        }
    };
    assert!(introduce(late, 5, Duration::from_millis(1)).await);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    // A host that never answers: every try, then false (the grant then says it has not seen this computer).
    let calls = AtomicU32::new(0);
    let offline = || async {
        calls.fetch_add(1, Ordering::SeqCst);
        Err::<Value, String>("That computer is offline.".into())
    };
    assert!(!introduce(offline, 3, Duration::from_millis(1)).await);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[test]
fn only_the_hosts_own_replies_count_as_reaching_it() {
    assert!(host_answered(&Ok(json!({}))));
    for refusal in [
        "Waiting for approval on Home NAS. Next: grant this device (ID d) there",
        "This device can only view tasks on Home NAS. Next: …",
        "This device is not allowed to do that on Home NAS. Next: …",
        "Home NAS has blocked this device.",
    ] {
        assert!(host_answered(&Err(refusal.into())), "{refusal}");
    }
    for local in ["Sign in to PandaCode Connect first.", "That computer is not on this account.", "That computer is offline.", super::super::client::TIMED_OUT, super::super::client::LOST] {
        assert!(!host_answered(&Err(local.into())), "{local}");
    }
}

#[test]
fn pinned_identity_offers_pandacodes_key_first_and_no_agent_keys() {
    let args = pinned_identity(Path::new("/k/id_ed25519"), &[PathBuf::from("/home/me/.ssh/id_rsa")]);
    assert_eq!(args, ["-o", "IdentitiesOnly=yes", "-i", "/k/id_ed25519", "-i", "/home/me/.ssh/id_rsa"]);
    assert!(default_identities().iter().all(|path| path.is_file()), "only key files that exist");
    // Both of OpenSSH's key refusals lead to the password, never to a generic failure.
    for refused in ["panda@box: Permission denied (publickey).", "Received disconnect from 10.0.0.2 port 22:2: Too many authentication failures\nDisconnected from 10.0.0.2 port 22"] {
        assert_eq!(kind(&ssh_failure(refused, true)), PASSWORD_NEEDED, "{refused}");
        assert_eq!(kind(&ssh_failure(refused, false)), SETUP_FAILED, "{refused}");
    }
}

#[tokio::test]
async fn install_tries_the_agents_keys_only_after_pandacodes_and_too_many_failures_ask_for_the_password() {
    let s = fake_server("agent");
    let key = ensure_key(&s.path("key")).unwrap();
    // The user's own key lives only in the agent: the pinned try is refused, the second try (all agent keys) works.
    s.touch("agent-ok");
    let done = install(&program(&s), &target(), &key, None).await.unwrap();
    assert_eq!(done, Installed { added: true, with_password: false });
    let argv = s.read("argv.log");
    let first = argv.find("IdentitiesOnly=yes").expect("the first try is pinned to PandaCode's key");
    assert!(argv[first..].contains("BatchMode=yes"), "then a second key try");
    std::fs::remove_file(s.path("agent-ok")).unwrap();
    // An agent with more keys than MaxAuthTries: "Too many authentication failures" asks for the password like a refusal.
    let s = fake_server("too-many");
    let key = ensure_key(&s.path("key")).unwrap();
    s.touch("too-many");
    let error = install(&program(&s), &target(), &key, None).await.unwrap_err();
    assert_eq!(kind(&error), PASSWORD_NEEDED, "{error}");
    let done = install(&program(&s), &target(), &key, Some(&Secret::new(PASSWORD))).await.unwrap();
    assert_eq!(done, Installed { added: true, with_password: true });
    assert_never_leaked(&s, &[PASSWORD]);
}

#[tokio::test]
async fn own_relay_warnings_are_kept_for_that_step() {
    let s = fake_server("warnings");
    s.touch("key-ok");
    s.touch("by-hand");
    let key = ensure_key(&s.path("key")).unwrap();
    let lines = std::sync::Mutex::new(Vec::<String>::new());
    let progress = |line: &str| lines.lock().unwrap().push(line.to_owned());
    let done = relay_on(&program(&s), &target(), &identity(&key), Some(&Secret::new(SUDO_PASSWORD)), &progress).await.unwrap();
    assert_eq!(done.state, Relay::AlreadyOn);
    assert_eq!(done.warnings.len(), 1, "{:?}", done.warnings);
    assert!(done.warnings[0].starts_with("alice is not a connect user and was not added: "), "{:?}", done.warnings);
    assert!(lines.lock().unwrap().iter().any(|line| line.contains("was not added")), "it streams as it comes, too");
    assert_eq!(relay_warnings("Step 1/3: x was not added\nnoise\nb was not added\nb was not added\n"), ["b was not added"]);
}

#[tokio::test]
async fn a_failed_rebuild_says_why_from_the_detached_log() {
    let s = fake_server("rebuild-fails");
    s.touch("key-ok");
    s.touch("rebuild-fails");
    let key = ensure_key(&s.path("key")).unwrap();
    let error = relay_on(&program(&s), &target(), &identity(&key), Some(&Secret::new(SUDO_PASSWORD)), &|_| {}).await.unwrap_err();
    assert_eq!(kind(&error), OWN_RELAY_FAILED, "{error}");
    assert!(error.contains("the rebuild failed and nothing was switched"), "its own words, from the log: {error}");
}

#[tokio::test]
async fn own_relay_on_keeps_running_when_the_ssh_session_drops() {
    let s = fake_server("hangup");
    s.touch("key-ok");
    s.touch("slow");
    let key = ensure_key(&s.path("key")).unwrap();
    let sudo = Secret::new(SUDO_PASSWORD);
    // The SSH side ends (here: ssh is killed) once the rebuild has started, while it still runs.
    let started = tokio::sync::Notify::new();
    let progress = |line: &str| {
        if line.starts_with("Step 1/3") {
            started.notify_one();
        }
    };
    let (program, target, identity) = (program(&s), target(), identity(&key));
    tokio::select! {
        _ = relay_on(&program, &target, &identity, Some(&sudo), &progress) => panic!("finished before the session dropped"),
        _ = started.notified() => {}
        _ = tokio::time::sleep(Duration::from_secs(20)) => panic!("the rebuild never started"),
    }
    assert!(!s.path("relay-on").exists());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !s.path("relay-on").exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(s.path("relay-on").exists(), "the rebuild finished on its own");
    // Set up this server again then finds it on.
    assert_eq!(relay_on(&program, &target, &identity, Some(&sudo), &|_| {}).await.unwrap().state, Relay::AlreadyOn);
}

#[tokio::test]
async fn with_systemd_own_relay_on_runs_as_a_transient_unit_and_still_streams() {
    let s = fake_server("systemd");
    s.touch("key-ok");
    // A stand-in for systemd-run: records its arguments, sends the command's output to StandardOutput's file, exits with its code.
    executable(&s.path("bin/systemd-run"), r#"#!/bin/sh
echo "$*" >> "$DIR/systemd-run.log"
out=/dev/null
while [ $# -gt 0 ]; do case "$1" in
  --unit=*|--quiet|--collect|--wait|--service-type=*) shift ;;
  -p) case "$2" in StandardOutput=append:*) out=${2#StandardOutput=append:} ;; esac; shift 2 ;;
  -E) export "$2"; shift 2 ;;
  *) break ;;
esac; done
"$@" >>"$out" 2>&1
"#);
    let key = ensure_key(&s.path("key")).unwrap();
    let lines = std::sync::Mutex::new(Vec::<String>::new());
    let progress = |line: &str| lines.lock().unwrap().push(line.to_owned());
    let done = relay_on(&program(&s), &target(), &identity(&key), Some(&Secret::new(SUDO_PASSWORD)), &progress).await.unwrap();
    assert_eq!(done.state, Relay::TurnedOn);
    let units = s.read("systemd-run.log");
    assert!(units.contains("--unit=panda-own-relay-") && units.contains("--wait") && units.contains("--collect"), "{units}");
    assert!(units.contains("own-relay on"), "{units}");
    assert_eq!(lines.lock().unwrap().len(), 4, "every step line still streams: {:?}", lines.lock().unwrap());
    // A failing unit's exit code comes back too.
    std::fs::remove_file(s.path("relay-on")).unwrap();
    s.touch("rebuild-fails");
    let error = relay_on(&program(&s), &target(), &identity(&key), Some(&Secret::new(SUDO_PASSWORD)), &|_| {}).await.unwrap_err();
    assert_eq!(kind(&error), OWN_RELAY_FAILED, "{error}");
}

#[tokio::test]
async fn grant_full_runs_the_full_grant_and_unknown_levels_never_reach_the_server() {
    let s = fake_server("grant-full");
    s.touch("key-ok");
    s.touch("seen");
    let key = ensure_key(&s.path("key")).unwrap();
    let device = "6f1c2a9e-0d4b-4c51-9a77-1b2c3d4e5f60";
    let sudo = Secret::new(SUDO_PASSWORD);
    grant(&program(&s), &target(), &identity(&key), device, "full", Some(&sudo)).await.unwrap();
    assert!(s.read("pc.log").ends_with(&format!("grant {device} full\n")));
    let before = s.read("argv.log");
    assert!(grant(&program(&s), &target(), &identity(&key), device, "block", Some(&sudo)).await.is_err());
    assert_eq!(s.read("argv.log"), before, "an unknown level never starts ssh");
}
