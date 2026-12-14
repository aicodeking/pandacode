use super::*;

pub(super) async fn search(
    root: &Path,
    app_data: &Path,
    start: PathBuf,
    query: &str,
    secrets: &[String],
) -> Result<String> {
    let mut remaining = vec![start];
    let mut output = String::new();
    let mut seen = 0;
    while let Some(path) = remaining.pop() {
        if root.join(&path).starts_with(app_data) {
            continue;
        }
        if seen >= SCAN_FILES {
            append_line(&mut output, "[Search limit reached]");
            break;
        }
        seen += 1;
        if seen % 8 == 0 {
            tokio::task::yield_now().await;
        }
        let Some(name) = path.to_str() else { continue };
        match list_entries(
            root,
            name,
            SCAN_FILES.saturating_sub(remaining.len() + seen),
        ) {
            Ok(entries) => {
                for (entry, _) in entries {
                    if !matches!(
                        entry.to_str(),
                        Some(".git" | "node_modules" | "target" | ".venv")
                    ) {
                        remaining.push(path.join(entry));
                    }
                }
            }
            Err(error) => match open_text(root, name) {
                Ok(file) => {
                    let Ok(text) = read_text(file, OUTPUT * 8, false, secrets) else {
                        continue;
                    };
                    for (index, line) in text
                        .lines()
                        .enumerate()
                        .filter(|(_, line)| line.contains(query))
                    {
                        let name = name.strip_prefix("./").unwrap_or(name);
                        let name = redacted_prefix(
                            name,
                            name.len(),
                            secrets.iter().map(String::as_str),
                            false,
                        );
                        if !append_line(&mut output, &format!("{name}:{}: {line}", index + 1)) {
                            return Ok(output);
                        }
                    }
                }
                Err(_) if seen == 1 => return Err(error),
                Err(_) => (),
            },
        }
    }
    Ok(output)
}
