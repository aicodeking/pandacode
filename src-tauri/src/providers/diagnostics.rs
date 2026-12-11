//! Keep the cause of a failed startup visible after noisy runtime warnings.

fn clean(text: &str) -> String {
    let mut clean = String::new();
    let mut escape = false;
    for ch in text.chars() {
        if escape {
            if ch.is_ascii_alphabetic() {
                escape = false;
            }
        } else if ch == '\u{1b}' {
            escape = true;
        } else if !ch.is_control() || ch == '\n' || ch == '\t' {
            clean.push(ch);
        }
    }
    clean
        .lines()
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            if lower.contains("bearer ")
                || [
                    "api_key",
                    "apikey",
                    "api-key",
                    "access_token",
                    "refresh_token",
                    "client_secret",
                    "password",
                    "authorization",
                    "auth_token",
                ]
                .iter()
                .any(|name| lower.contains(name) && (lower.contains('=') || lower.contains(':')))
            {
                "[Credential detail omitted]"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tail(text: &str, limit: usize) -> String {
    let start = text
        .char_indices()
        .rev()
        .nth(limit.saturating_sub(1))
        .map(|(i, _)| i)
        .unwrap_or(0);
    if start == 0 {
        text.to_owned()
    } else {
        format!("…{}", &text[start..])
    }
}

/// Cleanup lines a provider prints on every exit, never the cause of a failure:
/// Muse's sandbox-profile warning under `--disable-sandbox`, its record that
/// `muse serve` exited because the host closed stdin after the turn, and the
/// host's own SIGTERM teardown that Muse then reports.
fn benign(line: &str) -> bool {
    (line.contains("sandbox flags (")
        && line.contains("do not override the configured permission profile"))
        || line.contains("exit reason recorded: stdin_closed")
        || line.contains("exit reason recorded: signal SIGTERM from pid ")
        || line.contains("received SIGTERM; flushed session logs")
}

/// Caller redacts transport credentials before passing either value here.
pub(super) fn failure(error: &str, diagnostic: &str) -> String {
    let error = clean(error);
    let diagnostic = clean(diagnostic)
        .lines()
        .filter(|line| !benign(line))
        .collect::<Vec<_>>()
        .join("\n");
    // Muse reports a Keychain read timeout only on stderr, so an `authRequired`
    // without its own reason would otherwise show the generic sign-in hint. The
    // login is still saved, so point at retrying the turn instead. An error that
    // already carries Muse's reason is left alone.
    if error.trim() == super::muse::SIGN_IN {
        if let Some(reason) = super::muse::keychain_timeout(&diagnostic) {
            return format!("{}\nMuse Code said: {reason}", super::muse::KEYCHAIN_RETRY);
        }
    }
    let lines: Vec<_> = diagnostic
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let cause = lines.iter().rev().find(|line| {
        let lower = line.to_ascii_lowercase();
        !lower.contains("warning")
            && !lower.starts_with("at ")
            && !lower.starts_with("file ")
            && (lower.contains("error")
                || lower.contains("exception")
                || lower.contains("failed")
                || lower.contains("fatal"))
    });
    let mut result = error.trim().chars().take(1200).collect::<String>();
    if let Some(cause) = cause.filter(|cause| !error.contains(**cause)) {
        result.push('\n');
        result.push_str(&tail(cause, 800));
    }
    // Keep the end of stderr (exception details / Node error properties), not
    // the first several kilobytes of a warning or Python traceback.
    let details = tail(diagnostic.trim(), 2400);
    if !details.is_empty() && details != result && Some(details.as_str()) != cause.copied() {
        result.push_str("\nDetails:\n");
        result.push_str(&details);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_profile_warnings_are_omitted() {
        for flags in ["--disable-sandbox", "--disable-write --disable-shell"] {
            // Include an error keyword to prove the warning cannot become the cause.
            let warning = format!("muse: sandbox flags ({flags}) do not override the configured permission profile. Error context");
            assert_eq!(failure("Provider failed", &warning), "Provider failed");
        }
    }

    #[test]
    fn muse_stdin_closed_exit_records_are_not_shown_as_the_cause() {
        // Recorded in issue #562: the auth error must not carry cleanup noise as Details.
        let noise = "muse: sandbox flags (--disable-sandbox) do not override the configured permission profile.\nmuse serve: exit reason recorded: stdin_closed";
        assert_eq!(failure("Muse Code is not signed in.", noise), "Muse Code is not signed in.");
        assert_eq!(
            failure("Provider exited", &format!("runtime context\nError: real failure\n{noise}")),
            "Provider exited\nError: real failure\nDetails:\nruntime context\nError: real failure"
        );
    }

    #[test]
    fn muse_sigterm_teardown_is_not_shown_as_the_cause() {
        // Issue #667: the host SIGTERMs `muse serve` and the cleanup lines are noise.
        let noise = "muse serve: exit reason recorded: signal SIGTERM from pid 531\nreceived SIGTERM; flushed session logs";
        assert_eq!(failure("Turn failed", noise), "Turn failed");
        assert_eq!(
            failure("Provider exited", &format!("runtime context\nError: real failure\n{noise}")),
            "Provider exited\nError: real failure\nDetails:\nruntime context\nError: real failure"
        );
    }

    #[test]
    fn muse_keychain_timeout_replaces_the_generic_sign_in_hint() {
        // Issue #667: the login is saved; retrying the turn is the fix, not another login.
        let diagnostic = "muse serve: exit reason recorded: signal SIGTERM from pid 531\nreceived SIGTERM; flushed session logs\nmacOS Keychain didn't answer within 5 seconds, so Muse Code couldn't read your saved meta login. Your login is still saved; try again.";
        let result = failure(super::super::muse::SIGN_IN, diagnostic);
        assert_eq!(
            result,
            format!(
                "{}\nMuse Code said: macOS Keychain didn't answer within 5 seconds, so Muse Code couldn't read your saved meta login. Your login is still saved; try again.",
                super::super::muse::KEYCHAIN_RETRY
            )
        );
        assert!(!result.contains("muse login"));
        // A genuine missing login keeps the sign-in hint and never gets the retry wording.
        let genuine = failure(super::super::muse::SIGN_IN, "muse: not logged in");
        assert!(genuine.starts_with(super::super::muse::SIGN_IN));
        assert!(!genuine.contains(super::super::muse::KEYCHAIN_RETRY));
    }

    #[test]
    fn sandbox_profile_warning_does_not_hide_real_error() {
        let result = failure(
            "Provider exited",
            "runtime context\nError: real failure\nmuse: sandbox flags (--disable-sandbox) do not override the configured permission profile.",
        );
        assert_eq!(
            result,
            "Provider exited\nError: real failure\nDetails:\nruntime context\nError: real failure"
        );
    }

    #[test]
    fn partial_sandbox_profile_warning_fragments_are_preserved() {
        for line in [
            "Error: sandbox flags (--disable-sandbox) are invalid",
            "Error: options do not override the configured permission profile",
        ] {
            assert_eq!(
                failure("Provider exited", &format!("runtime context\n{line}")),
                format!("Provider exited\n{line}\nDetails:\nruntime context\n{line}")
            );
        }
    }

    #[test]
    fn startup_warnings_never_hide_the_final_exception() {
        let noise = "Python DeprecationWarning: startup compatibility warning\n".repeat(400);
        let result = failure("Provider exited before responding", &format!("{noise}Traceback (most recent call last):\n  File runtime.py, line 42\nValueError: invalid cwd \\\\?\\C:\\project\n"));
        assert!(result
            .lines()
            .nth(1)
            .unwrap()
            .starts_with("ValueError: invalid cwd"));
        assert!(result.ends_with("ValueError: invalid cwd \\\\?\\C:\\project"));
        assert!(result.chars().count() < 3500);
    }

    #[test]
    fn node_error_properties_and_structured_provider_error_are_preserved() {
        let result = failure("ACP session/new: Internal error", "\u{1b}[31mError: EISDIR: illegal operation on a directory, lstat 'C:'\u{1b}[0m\n at realpathSync (node:fs:2706)\n code: 'EISDIR',\n syscall: 'lstat',\n path: 'C:'\n");
        assert!(result.starts_with("ACP session/new: Internal error\nError: EISDIR:"));
        assert!(result.contains("path: 'C:'"));
        assert!(!result.contains('\u{1b}'));
        assert_eq!(
            failure("An explicit provider error", ""),
            "An explicit provider error"
        );
    }

    #[test]
    fn bounded_tail_is_unicode_safe_and_warnings_are_not_promoted() {
        assert_eq!(tail("😀éabc", 3), "…abc");
        let result = failure(
            "Provider failed",
            "DeprecationWarning: ErrorClass is deprecated",
        );
        assert!(result.starts_with("Provider failed\nDetails:"));
    }

    #[test]
    fn diagnostic_credentials_are_not_sent_to_the_ui() {
        let result = failure("Authentication failed", "Authorization: Bearer fixture-secret\napi_key=fixture-key\nrefresh_token: fixture-refresh\nError: credentials expired");
        assert!(!result.contains("fixture-"));
        assert!(result.contains("credentials expired"));
    }
}
