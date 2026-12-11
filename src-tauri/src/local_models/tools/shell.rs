use super::*;

pub(in crate::local_models) fn prepare_command<'a>(root: &Path, args: &'a Value) -> Result<(PathBuf, &'a str)> {
    let script = arg(args, "command")?;
    if script.is_empty() || script.len() > COMMAND_BYTES || script.contains('\0') {
        return Err(format!("Enter a shell command of 1–{COMMAND_BYTES} bytes."));
    }
    crate::local_models::unicode::reject_hidden_unicode(script)?;
    let cwd = workspace_path(root, args["cwd"].as_str().unwrap_or("."), false)?;
    if !cwd.is_dir() {
        return Err("cwd must be a directory.".into());
    }
    Ok((cwd, script))
}

pub(in crate::local_models) async fn run_command(
    root: &Path,
    app_data: &Path,
    cwd: &Path,
    script: &str,
    secrets: &[String],
) -> Result<String> {
    if cwd.starts_with(app_data) {
        return Err("Workspace tools cannot access PandaCode's private app data.".into());
    }
    let (root, app_data, cwd, script) = (
        root.to_owned(),
        app_data.to_owned(),
        cwd.to_owned(),
        script.to_owned(),
    );
    let prepared = crate::blocking(move || sandbox_command(&root, &app_data, &cwd, &script)).await?;
    #[cfg(target_os = "linux")]
    let (mut command, git_guard) = prepared;
    #[cfg(not(target_os = "linux"))]
    let mut command = prepared;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().map_err(message)?;
    let group = ProcessGroup::register(child.id());
    let out = child
        .stdout
        .take()
        .ok_or("Could not capture command output.")?;
    let err = child
        .stderr
        .take()
        .ok_or("Could not capture command errors.")?;
    let result = tokio::time::timeout(Duration::from_secs(60), async {
        tokio::try_join!(
            child.wait(),
            bounded_output(out, secrets),
            bounded_output(err, secrets)
        )
    })
    .await;
    drop(group);
    #[cfg(target_os = "linux")]
    {
        if !matches!(&result, Ok(Ok(_))) {
            // Stop and reap the sandbox before inspecting its writes on all exit paths.
            let _ = child.kill().await;
        }
        crate::blocking(move || git_guard.finish()).await?;
    }
    let (status, out, err) = result.map_err(|_| "The workspace command timed out.")?.map_err(message)?;
    let mut text = format!("Process {status}\n{out}");
    if !err.is_empty() {
        text.push_str(&format!("\nStderr:\n{err}"));
    }
    if status.success() {
        Ok(text)
    } else {
        Err(text)
    }
}

pub(super) async fn bounded_output(
    mut pipe: impl tokio::io::AsyncRead + Unpin,
    secrets: &[String],
) -> std::io::Result<String> {
    use tokio::io::AsyncReadExt;
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    let cap = OUTPUT / 2;
    let read_limit = cap
        .saturating_add(secret_overlap(secrets).max(CREDENTIAL_LOOKAHEAD))
        .saturating_add(4);
    loop {
        let n = pipe.read(&mut buffer).await?;
        if n == 0 {
            break;
        }
        let keep = n.min(read_limit.saturating_sub(bytes.len()));
        bytes.extend_from_slice(&buffer[..keep]);
    }
    let decoded = String::from_utf8_lossy(&bytes);
    let mut text = redacted_prefix(
        &decoded,
        cap,
        secrets.iter().map(String::as_str),
        bytes.len() == read_limit,
    );
    if bytes.len() > cap || text.len() > cap {
        text.truncate(text.floor_char_boundary(cap.min(text.len())));
        text.push_str("\n[Output limit reached]");
    }
    Ok(text)
}

#[cfg(any(target_os = "macos", target_os = "linux", all(unix, test)))]
pub(super) type FileInode = (u64, u64);

#[cfg(any(target_os = "macos", target_os = "linux", all(unix, test)))]
pub(super) fn hard_linked_protected_inodes(
    paths: impl IntoIterator<Item = PathBuf>,
) -> Result<std::collections::HashSet<FileInode>> {
    use std::os::unix::fs::MetadataExt;

    let mut pending = Vec::new();
    for path in paths {
        match path.canonicalize() {
            Ok(path) => pending.push(path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(message(error)),
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut inodes = std::collections::HashSet::new();
    while let Some(path) = pending.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        if seen.len() > 200_000 {
            return Err("The protected paths exceed the workspace hard link scan limit.".into());
        }
        let metadata = path.symlink_metadata().map_err(message)?;
        if metadata.is_dir() {
            for entry in fs::read_dir(path).map_err(message)? {
                pending.push(entry.map_err(message)?.path());
            }
        } else {
            let metadata = if metadata.is_symlink() {
                match path.metadata() {
                    Ok(metadata) => metadata,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(message(error)),
                }
            } else {
                metadata
            };
            if metadata.is_file() && metadata.nlink() > 1 {
                inodes.insert((metadata.dev(), metadata.ino()));
            }
        }
    }
    Ok(inodes)
}

#[cfg(any(target_os = "macos", target_os = "linux", all(unix, test)))]
#[derive(Debug)]
pub(super) struct SandboxPreflight {
    #[cfg(any(target_os = "linux", test))]
    pub(super) sockets: Vec<PathBuf>,
    pub(super) git_paths: std::collections::BTreeMap<PathBuf, GitMountKind>,
}

#[cfg(any(target_os = "macos", target_os = "linux", all(unix, test)))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GitMountKind { File, Directory }

#[cfg(any(target_os = "macos", target_os = "linux", all(unix, test)))]
pub(super) fn workspace_sandbox_preflight(
    root: &Path,
    app_data: &Path,
    git: &GitMetadata,
    mask_sockets: bool,
) -> Result<SandboxPreflight> {
    workspace_sandbox_preflight_with_git_env(root, app_data, git, mask_sockets, &|name| std::env::var_os(name))
}

#[cfg(any(target_os = "macos", target_os = "linux", all(unix, test)))]
pub(super) fn workspace_sandbox_preflight_with_git_env(
    root: &Path,
    app_data: &Path,
    git: &GitMetadata,
    mask_sockets: bool,
    env: &impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<SandboxPreflight> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    const MAX_ENTRIES: usize = 200_000;
    const MAX_SOCKETS: usize = 64;
    let mut pending = vec![root.to_owned()];
    let mut sockets = Vec::new();
    let mut visited = 0;
    let private = hard_linked_protected_inodes([app_data.to_owned()])?;
    if !private.is_empty() {
        return Err("Workspace shell blocked: a private PandaCode file has a hard link.".into());
    }
    let mut links = std::collections::HashMap::<FileInode, (u64, u64)>::new();
    let mut protected = std::collections::HashSet::new();
    while let Some(dir) = pending.pop() {
        let metadata = dir.symlink_metadata().map_err(message)?;
        if !metadata.is_dir() {
            return Err(
                "A directory changed while checking workspace sandbox files.".into(),
            );
        }
        for entry in fs::read_dir(dir).map_err(message)? {
            let entry = entry.map_err(message)?;
            visited += 1;
            if visited > MAX_ENTRIES {
                return Err("The workspace exceeds the sandbox file scan limit.".into());
            }
            let path = entry.path();
            if path == app_data {
                continue; // The private app directory gets a separate tmpfs mask.
            }
            let metadata = path.symlink_metadata().map_err(message)?;
            let file_type = metadata.file_type();
            if file_type.is_dir() {
                pending.push(path);
            } else if file_type.is_file() && metadata.nlink() > 1 {
                let inode = (metadata.dev(), metadata.ino());
                let (inside, total) = links.entry(inode).or_default();
                *inside += 1;
                *total = (*total).max(metadata.nlink());
                if path.strip_prefix(root).is_ok_and(|relative| relative.components().any(|part| {
                    part.as_os_str().to_str().is_some_and(is_git_sensitive_component)
                })) {
                    protected.insert(inode);
                }
            } else if file_type.is_fifo() {
                return Err("Workspace shell blocked: the workspace contains a named pipe (FIFO).".into());
            } else if mask_sockets && file_type.is_socket() {
                if sockets.len() == MAX_SOCKETS {
                    return Err(
                        "The workspace has too many Unix sockets to sandbox (maximum 64).".into(),
                    );
                }
                sockets.push(
                    path.strip_prefix(root)
                        .map_err(|_| "Invalid socket path.")?
                        .to_owned(),
                );
            }
        }
    }
    if links.values().any(|(inside, total)| inside < total) {
        return Err("Workspace shell blocked: a workspace file has a hard link outside the workspace.".into());
    }
    let git_paths = git.protected_paths_for_shell(root, env)?;
    if !links.is_empty() {
        protected.extend(hard_linked_protected_inodes(git_paths.keys().cloned())?);
        if links.keys().any(|inode| protected.contains(inode)) {
            return Err("Workspace shell blocked: a workspace file has a hard link to protected Git metadata, configuration, or hooks.".into());
        }
    }
    Ok(SandboxPreflight {
        #[cfg(any(target_os = "linux", test))]
        sockets,
        git_paths,
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn sandbox_command(_: &Path, _: &Path, _: &Path, _: &str) -> Result<tokio::process::Command> {
    Err("Sandboxed workspace commands are unavailable on this platform.".into())
}
