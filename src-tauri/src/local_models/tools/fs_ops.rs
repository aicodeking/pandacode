use super::*;

pub(super) fn write_path(root: &Path, app_data: &Path, path: &str) -> Result<()> {
    validate_path(path)?;
    let denied = || "Permission denied: workspace tools cannot modify protected Git metadata, configuration, or hooks.".to_owned();
    if path
        .split('/')
        .any(|part| part.eq_ignore_ascii_case(".git") || is_git_sensitive_component(part))
    {
        return Err(denied());
    }
    let target = workspace_path(root, path, true)?;
    let git = GitMetadata::scan(root, app_data)?;
    if git.paths.iter().any(|git_path| target.starts_with(git_path))
        || git.is_protected_config_or_hook(root, path, &|name| std::env::var_os(name))
    {
        return Err(denied());
    }
    Ok(())
}

/// Reject traversal, platform-specific alternate path syntax and all symlink components.
/// Canonical paths are rechecked when a tool runs, including after approval.
pub(in crate::local_models) fn workspace_path(root: &Path, path: &str, create: bool) -> Result<PathBuf> {
    validate_path(path)?;
    let mut candidate = root.to_path_buf();
    let mut components = Path::new(path).components().peekable();
    while let Some(component) = components.next() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part) => candidate.push(part),
            _ => return Err("Paths may not leave the workspace.".into()),
        }
        match fs::symlink_metadata(&candidate) {
            Ok(metadata) if linked(&metadata) => {
                return Err("Workspace tools do not follow symbolic links.".into())
            }
            Ok(_) => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && create
                    && components.peek().is_none() =>
            {
                let parent = candidate
                    .parent()
                    .ok_or("The workspace root cannot be replaced.")?;
                let parent = parent.canonicalize().map_err(message)?;
                if !parent.starts_with(root) {
                    return Err("Paths may not leave the workspace.".into());
                }
                return Ok(parent.join(candidate.file_name().ok_or("Missing file name.")?));
            }
            Err(error) => return Err(message(error)),
        }
    }
    let real = candidate.canonicalize().map_err(message)?;
    if !real.starts_with(root) {
        return Err("Paths may not leave the workspace.".into());
    }
    Ok(real)
}

pub(super) fn validate_path(path: &str) -> Result<()> {
    if path.is_empty() || path.len() > 4096 || path.contains(['\\', ':', '\0']) {
        return Err("Use a workspace-relative path.".into());
    }
    #[cfg(windows)]
    if path
        .split('/')
        .any(|part| !matches!(part, "." | "..") && part.ends_with(['.', ' ']))
    {
        return Err("Workspace paths may not end with a dot or a space.".into());
    }
    Ok(())
}

pub(super) fn linked(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

pub(in crate::local_models) async fn execute(
    root: &Path,
    app_data: &Path,
    tool: Tool,
    args: &Value,
    secrets: &[String],
) -> Result<String> {
    let path = || arg(args, "path");
    if tool != Tool::Command && (app_data.starts_with(root) || root.starts_with(app_data)) {
        let hint = if tool == Tool::Grep {
            args["path"].as_str().unwrap_or(".")
        } else {
            path()?
        };
        require_public_path(root, app_data, hint, tool == Tool::Write)?;
    }
    match tool {
        Tool::Read => {
            let start = args["startLine"].as_u64().unwrap_or(1).max(1);
            let end = args["endLine"].as_u64().unwrap_or(u64::MAX);
            if end < start {
                return Err("endLine must be at or after startLine.".into());
            }
            let text = read_text(open_text(root, path()?)?, EDIT_BYTES, false, secrets)?;
            let mut result = String::new();
            for (line, text) in text
                .lines()
                .enumerate()
                .skip((start - 1).min(usize::MAX as u64) as usize)
            {
                if line as u64 >= end || !append_line(&mut result, &format!("{}: {text}", line + 1))
                {
                    break;
                }
            }
            Ok(result)
        }
        Tool::List => {
            let mut entries: Vec<_> = list_entries(root, path()?, 500)?
                .into_iter()
                .filter(|(name, _)| {
                    root.join(args["path"].as_str().unwrap_or(".")).join(name) != app_data
                })
                .map(|(name, directory)| {
                    let suffix = if directory { "/" } else { "" };
                    let name = name.to_string_lossy();
                    format!(
                        "{}{suffix}",
                        redacted_prefix(
                            &name,
                            name.len(),
                            secrets.iter().map(String::as_str),
                            false
                        )
                        .escape_debug()
                    )
                })
                .collect();
            entries.sort_unstable();
            let mut result = String::new();
            for line in &entries {
                if !append_line(&mut result, line) {
                    break;
                }
            }
            Ok(result)
        }
        Tool::Grep => {
            let query = arg(args, "query")?;
            if query.is_empty() || query.len() > 4096 {
                return Err("Enter a search query of 1–4096 bytes.".into());
            }
            let start = args["path"].as_str().unwrap_or(".");
            validate_path(start)?;
            search(root, app_data, PathBuf::from(start), query, secrets).await
        }
        Tool::Write | Tool::Edit => {
            let hint = path()?;
            let workspace = root.to_owned();
            let private = app_data.to_owned();
            let destination = hint.to_owned();
            crate::blocking(move || write_path(&workspace, &private, &destination)).await?;
            let mut expected = None;
            let content = match tool {
                Tool::Write => arg(args, "content")?.to_owned(),
                _ => {
                    let file = open_text(root, hint)?;
                    expected = Some(file.metadata().map_err(message)?);
                    let content = read_text(file, EDIT_BYTES, true, &[])?;
                    edit_content(&content, arg(args, "oldText")?, arg(args, "newText")?)?
                }
            };
            check_file_unicode(root, app_data, hint, &content)?;
            write_atomic(root, hint, &content, expected.as_ref(), false)?;
            if tool == Tool::Write {
                Ok(format!("Wrote {} bytes to {hint}.", content.len()))
            } else {
                Ok(format!("Edited {hint}."))
            }
        }
        Tool::Command => {
            let (cwd, script) = prepare_command(root, args)?;
            run_command(root, app_data, &cwd, script, secrets).await
        }
    }
}

pub(in crate::local_models) fn require_public_path(
    root: &Path,
    app_data: &Path,
    path: &str,
    create: bool,
) -> Result<()> {
    if (app_data.starts_with(root) || root.starts_with(app_data))
        && (root.join(path).starts_with(app_data)
            || workspace_path(root, path, create).is_ok_and(|path| path.starts_with(app_data)))
    {
        return Err("Workspace tools cannot access PandaCode's private app data.".into());
    }
    Ok(())
}

pub(super) fn message(error: std::io::Error) -> String {
    format!("Workspace operation failed: {error}")
}

pub(in crate::local_models) fn arg<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .ok_or_else(|| format!("Provide a string for {key}."))
}
