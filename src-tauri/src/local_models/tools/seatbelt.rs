use super::*;

#[cfg(target_os = "macos")]
pub(super) fn sandbox_command(
    root: &Path,
    app_data: &Path,
    cwd: &Path,
    script: &str,
) -> Result<tokio::process::Command> {
    let git = GitMetadata::scan(root, app_data)?;
    let preflight = workspace_sandbox_preflight(root, app_data, &git, false)?;
    let workspace = root
        .to_str()
        .ok_or("The workspace path is not valid UTF-8.")?;
    let mut command = tokio::process::Command::new("/usr/bin/sandbox-exec");
    // Treat the workspace as a profile parameter so it cannot alter the policy. Only
    // the workspace and system/runtime files are readable and only the workspace is writable.
    const PROFILE: &str = r#"(version 1)
(deny default)
(allow process-fork)
(allow process-exec (subpath (param "WORKSPACE")) (subpath "/bin") (subpath "/usr/bin")
  (subpath "/usr/sbin") (subpath "/opt/homebrew/Cellar") (subpath "/usr/local/bin")
  (subpath "/System/Library") (subpath "/System/Cryptexes")
  (subpath "/Library/Developer/CommandLineTools") (subpath "/Applications/Xcode.app"))
(allow file-read* (literal "/") (subpath (param "WORKSPACE")) (subpath "/bin")
  (subpath "/usr/bin") (subpath "/usr/sbin") (subpath "/usr/lib") (subpath "/usr/libexec")
  (subpath "/usr/share") (subpath "/usr/local/bin") (subpath "/usr/local/lib")
  (subpath "/opt/homebrew/bin") (subpath "/opt/homebrew/lib") (subpath "/opt/homebrew/Cellar")
  (subpath "/System/Library") (subpath "/System/Cryptexes")
  (subpath "/System/Volumes/Preboot/Cryptexes/OS/System") (subpath "/Library/Developer/CommandLineTools")
  (subpath "/Applications/Xcode.app") (literal "/dev/null") (literal "/dev/urandom"))
(allow file-write* (subpath (param "WORKSPACE")) (literal "/dev/null"))
(deny file-write-create (vnode-type FIFO))
(deny file-read* file-write* (vnode-type FIFO))
(allow sysctl-read)
(allow mach-lookup (global-name "com.apple.system.logger"))
"#;
    let mut profile = PROFILE.to_owned();
    let mut metadata: std::collections::BTreeSet<_> = preflight.git_paths.into_keys().collect();
    metadata.retain(|path| path.starts_with(root));
    metadata.insert(root.join(".git"));
    let mut parents = std::collections::BTreeSet::new();
    command.args(["-D", &format!("WORKSPACE={workspace}")]);
    let app_data_value = app_data
        .to_str()
        .ok_or("The private app data path is not valid UTF-8.")?;
    command.args(["-D", &format!("APP_DATA={app_data_value}")]);
    profile.push_str("(deny file-read* file-write* (subpath (param \"APP_DATA\")) (literal (param \"APP_DATA\")))\n");
    parents.extend(
        app_data
            .ancestors()
            .skip(1)
            .take_while(|parent| parent.starts_with(root)),
    );
    for (index, path) in metadata.iter().enumerate() {
        let key = format!("GIT_{index}");
        let value = path
            .to_str()
            .ok_or("The Git metadata path is not valid UTF-8.")?;
        command.args(["-D", &format!("{key}={value}")]);
        profile.push_str(&format!(
            "(deny file-write* (subpath (param \"{key}\")) (literal (param \"{key}\")))\n"
        ));
        parents.extend(
            path.ancestors()
                .skip(1)
                .take_while(|parent| parent.starts_with(root)),
        );
    }
    for (index, path) in parents.into_iter().enumerate() {
        let key = format!("GIT_PARENT_{index}");
        let value = path
            .to_str()
            .ok_or("The Git metadata parent path is not valid UTF-8.")?;
        command.args(["-D", &format!("{key}={value}")]);
        profile.push_str(&format!(
            "(deny file-write-unlink (literal (param \"{key}\")))\n"
        ));
    }
    command
        .args(["-p", &profile, "/bin/sh", "-c", script])
        .env_clear()
        .env(
            "PATH",
            "/usr/bin:/bin:/usr/sbin:/opt/homebrew/bin:/usr/local/bin",
        )
        .env("HOME", root)
        .env("TMPDIR", root)
        .current_dir(cwd);
    Ok(command)
}
