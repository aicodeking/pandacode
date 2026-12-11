//! The password sign-in of Set up this server (server_setup.rs step 2, re-exported there): `ssh` on a private
//! pseudo-terminal, the password typed once at its own prompt, never in arguments, environment or a log.
use super::server_setup::{kind_error, OUTPUT_MAX, SETUP_FAILED};
use super::tunnel;
use crate::Result;
use std::ffi::OsStr;
use std::time::Duration;

/// What [`password_login`] saw: whether `ssh` asked for the password, its exit code and its output.
#[derive(Debug)]
pub(crate) struct Login {
    pub prompted: bool,
    pub code: Option<i32>,
    pub output: String,
    /// `ssh` asked for the password a second time: the first one was refused.
    pub asked_again: bool,
}

/// Runs `ssh` on a private pseudo-terminal (it reads passwords only from a terminal) and types `line`
/// (the password and a newline) at its first password prompt, once. `ssh` turns echo off before it
/// prints the prompt, so the password is never echoed back. Blocking: call from a blocking thread.
pub(crate) fn password_login(program: &OsStr, args: &[String], line: &[u8], limit: Duration) -> Result<Login> {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    use std::io::{Read, Write};
    let pty = native_pty_system()
        .openpty(PtySize { rows: 24, cols: 200, pixel_width: 0, pixel_height: 0 })
        .map_err(|_| "Could not open a terminal for the SSH sign-in.".to_string())?;
    let mut command = CommandBuilder::new(program);
    command.args(args);
    crate::child_env::sanitize(&mut command);
    command.env_remove("SSH_ASKPASS");
    command.env_remove("SSH_ASKPASS_REQUIRE");
    command.env("LC_ALL", "C");
    let mut child = pty.slave.spawn_command(command).map_err(|e| {
        let text = e.to_string();
        let kind = if text.contains("No such file") || text.contains("not found") { std::io::ErrorKind::NotFound } else { std::io::ErrorKind::Other };
        tunnel::spawn_error(std::io::Error::new(kind, text))
    })?;
    drop(pty.slave);
    let mut reader = pty.master.try_clone_reader().map_err(|_| "Could not read the SSH sign-in.".to_string())?;
    let mut writer = pty.master.take_writer().map_err(|_| "Could not answer the SSH sign-in.".to_string())?;
    let (sender, chunks) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 1024];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || sender.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let deadline = std::time::Instant::now() + limit;
    let (mut seen, mut prompted, mut asked_again, mut exited_at) = (Vec::<u8>::new(), false, false, None::<std::time::Instant>);
    let code = loop {
        match chunks.recv_timeout(Duration::from_millis(100)) {
            Ok(chunk) => {
                seen.extend_from_slice(&chunk);
                if seen.len() > OUTPUT_MAX {
                    seen.drain(..seen.len() - OUTPUT_MAX);
                }
                if at_prompt(&seen) {
                    if prompted {
                        // Asked again: the password was refused (a server ignoring NumberOfPasswordPrompts).
                        let _ = child.kill();
                        asked_again = true;
                        break Some(255);
                    }
                    prompted = true;
                    writer.write_all(line).and_then(|()| writer.flush()).map_err(|_| "Could not answer the SSH password prompt.".to_string())?;
                    // Later prompts are told apart from this one by what comes after it.
                    seen.clear();
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break child.wait().ok().map(exit_code),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Ok(Some(status)) = child.try_wait() {
            // Output may still be in flight: drain briefly, then stop (some systems never close the reader).
            let at = *exited_at.get_or_insert_with(std::time::Instant::now);
            if at.elapsed() > Duration::from_millis(300) {
                break Some(exit_code(status));
            }
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            return Err(kind_error(SETUP_FAILED, "The SSH sign-in did not finish in time. Check the host and port, then try again."));
        }
    };
    drop(writer);
    let output = String::from_utf8_lossy(&seen).replace('\r', "");
    Ok(Login { prompted, code, output, asked_again })
}

fn exit_code(status: portable_pty::ExitStatus) -> i32 {
    i32::try_from(status.exit_code()).unwrap_or(255)
}

/// Whether the terminal ends at a password prompt (`panda@host's password: `, `(panda@host) Password: `);
/// never a key passphrase prompt.
pub(crate) fn at_prompt(seen: &[u8]) -> bool {
    let text = String::from_utf8_lossy(seen);
    let last = text.rsplit(['\n', '\r']).next().unwrap_or("").to_ascii_lowercase();
    let last = last.trim_end();
    last.ends_with(':') && last.contains("password") && !last.contains("passphrase")
}
