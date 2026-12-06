use super::*;

pub(super) fn edit_content(content: &str, old: &str, new: &str) -> Result<String> {
    if old.is_empty() || content.matches(old).take(2).count() != 1 {
        return Err("oldText must match exactly once. Read the file for a larger unique match.".into());
    }
    Ok(content.replacen(old, new, 1))
}

pub(in crate::local_models) struct ReviewedFileChange {
    pub(super) hint: String,
    pub(super) target: PathBuf,
    operation: &'static str,
    pub(super) preview: String,
    replacement: String,
    previous: Option<fs::Metadata>,
}

impl ReviewedFileChange {
    pub fn approval(&self) -> (String, Value) {
        let path = crate::local_models::unicode::escape_hidden_unicode(&self.target.to_string_lossy());
        let action = format!("{} {}\n\n{}", self.operation, path, self.preview);
        (action.clone(), json!({"toolName": self.operation, "path": path, "action": action}))
    }

    pub fn apply(self, root: &Path, app_data: &Path) -> Result<String> {
        write_path(root, app_data, &self.hint)?;
        if workspace_path(root, &self.hint, true)? != self.target {
            return Err("The workspace path changed during approval.".into());
        }
        check_file_unicode(root, app_data, &self.hint, &self.replacement)?;
        write_atomic(root, &self.hint, &self.replacement, self.previous.as_ref(), self.previous.is_none())?;
        Ok(format!("{} ({} bytes).", self.operation, self.replacement.len()))
    }
}

pub(in crate::local_models) fn review_file_change(root: &Path, app_data: &Path, tool: Tool, args: &Value) -> Result<ReviewedFileChange> {
    let hint = arg(args, "path")?;
    write_path(root, app_data, hint)?;
    let target = workspace_path(root, hint, tool == Tool::Write)?;
    let file = match target.symlink_metadata() {
        Ok(_) => Some(open_text(root, hint)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && tool == Tool::Write => None,
        Err(error) => return Err(message(error)),
    };
    let previous = file.as_ref().map(fs::File::metadata).transpose().map_err(message)?;
    if previous.as_ref().is_some_and(|metadata| metadata.len() > EDIT_BYTES as u64) {
        return Err(FILE_REVIEW_LIMIT.into());
    }
    let current = file.map(|file| read_text(file, EDIT_BYTES, true, &[])).transpose()?;
    let (operation, replacement) = if tool == Tool::Edit {
        let old = arg(args, "oldText")?;
        let new = arg(args, "newText")?;
        let replacement = edit_content(current.as_deref().ok_or("Choose a file to edit.")?, old, new)?;
        ("Edit file", replacement)
    } else {
        let content = arg(args, "content")?;
        let operation = if previous.is_some() { "Overwrite file" } else { "Create file" };
        (operation, content.to_owned())
    };
    if replacement.len() > EDIT_BYTES {
        return Err(FILE_REVIEW_LIMIT.into());
    }
    check_file_unicode(root, app_data, hint, &replacement)?;
    let preview = file_diff(hint, current.as_deref(), &replacement)?;
    Ok(ReviewedFileChange { hint: hint.to_owned(), target, operation, preview, replacement, previous })
}

pub(super) fn check_file_unicode(root: &Path, app_data: &Path, hint: &str, content: &str) -> Result<()> {
    use crate::local_models::unicode::{first_hidden_unicode, reject_hidden_unicode};
    if first_hidden_unicode(content).is_none() && first_hidden_unicode(hint).is_none() {
        return Ok(());
    }
    let target = root.join(hint);
    let executable = content.starts_with("#!")
        || target.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
            ["sh", "bash", "zsh", "fish", "ps1", "bat", "cmd"]
                .iter().any(|script| ext.eq_ignore_ascii_case(script))
        });
    #[cfg(unix)]
    let executable = executable || {
        use std::os::unix::fs::PermissionsExt;
        target.metadata().is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
    };
    if executable || requires_approval(root, app_data, "auto", Tool::Write, hint) {
        reject_hidden_unicode(hint)?;
        reject_hidden_unicode(content)?;
    }
    Ok(())
}

pub(super) const FILE_REVIEW_LIMIT: &str = "Protected file change exceeds the approval review limit; split it into smaller targeted edits so every changed line can be reviewed.";

pub(super) fn file_diff(path: &str, before: Option<&str>, after: &str) -> Result<String> {
    const LIMIT: usize = 64 * 1024;
    let path: String = crate::local_models::unicode::escape_hidden_unicode(path).escape_debug().collect();
    let old_path = before.map_or_else(|| "/dev/null".to_owned(), |_| format!("a/{path}"));
    let mut diff = format!("--- {old_path}\n+++ b/{path}\n");
    let old: Vec<_> = before.unwrap_or_default().split_inclusive('\n').collect();
    let new: Vec<_> = after.split_inclusive('\n').collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..].iter().rev().zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b).count();
    let old = &old[prefix..old.len() - suffix];
    let new = &new[prefix..new.len() - suffix];
    if old.is_empty() && new.is_empty() {
        return Ok(diff);
    }
    let old_start = prefix + usize::from(!old.is_empty());
    let new_start = prefix + usize::from(!new.is_empty());
    diff.push_str(&format!("@@ -{old_start},{} +{new_start},{} @@\n", old.len(), new.len()));
    for (marker, lines) in [('-', old), ('+', new)] {
        for line in lines {
            let ending = if line.ends_with('\n') { "" } else { "\n\\ No newline at end of file\n" };
            let line = crate::local_models::unicode::escape_hidden_unicode(line);
            if diff.len() + 1 + line.len() + ending.len() > LIMIT {
                return Err(FILE_REVIEW_LIMIT.into());
            }
            diff.push(marker);
            diff.push_str(&line);
            diff.push_str(ending);
        }
    }
    Ok(diff)
}

#[test]
pub(super) fn review_escapes_unicode_and_rejects_it_in_protected_writes() {
    let temp = crate::local_models::tests::Temp::new();
    let private = temp.0.join("private");
    for path in ["pandacode-run.sh", ".husky/pre-commit", ".githooks/pre-commit", ".gitattributes"] {
        assert!(check_file_unicode(&temp.0, &private, path, "echo \u{202E}danger").unwrap_err().contains("U+202E"));
    }
    let diff = file_diff("notes\u{200B}.txt", Some("older\u{202E}\n"), "newer\u{2069}\n").unwrap();
    assert!(diff.contains("notes⟦U+200B⟧.txt"));
    assert!(diff.contains("-older⟦U+202E⟧\n+newer⟦U+2069⟧\n"));
    let (prompt, view) = crate::local_models::runner::command_approval(&temp.0, "echo \u{200D}hidden");
    assert!(prompt.contains("⟦U+200D⟧"));
    assert!(view["action"].as_str().unwrap().contains("⟦U+200D⟧"));
}
