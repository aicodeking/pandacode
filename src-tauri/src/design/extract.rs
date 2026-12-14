//! Extracting a starter design system from the repository's CSS.
use crate::checkout::{in_checkout, CheckoutDir, NOT_REGULAR};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;
use super::{audit, MAX_ARTBOARD, Result};
use super::file_io::{checked_read_metadata, read_stable_bytes};
use super::fs::DesignDir;
use super::system::{
    built_in_owns_extra, compile_tokens, safe_css_value, token_key, valid_extra_name, DEFAULT_RULES,
    DesignSystemPayload, DesignTokens, MAX_TOKENS_PER_GROUP,
};
#[cfg(not(unix))]
use crate::checkout::open_no_follow;
use std::fs;

/// Read only a fixed set of bounded, regular files with no linked path components.
#[cfg(test)]
pub(super) fn repo_source(root: &Path, relative: &str) -> Result<Option<String>> {
    in_checkout(root, |checkout| repo_source_in(checkout, relative))
}

fn read_repo_source_file(file: fs::File, relative: &str) -> Result<Option<String>> {
    let before = checked_read_metadata(&file)?;
    if before.len() > MAX_ARTBOARD {
        return Ok(None);
    }
    let bytes = read_stable_bytes(&file, relative, MAX_ARTBOARD, &before)?;
    Ok(String::from_utf8(bytes).ok())
}

pub(super) fn repo_source_in(checkout: &CheckoutDir, relative: &str) -> Result<Option<String>> {
    let parts: Vec<_> = relative.split('/').collect();
    for part in &parts {
        DesignDir::name(part)?;
    }
    #[cfg(unix)]
    {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        let mut fd: Option<OwnedFd> = None;
        for (index, part) in parts.iter().enumerate() {
            let part = DesignDir::name(part)?;
            let final_file = index + 1 == parts.len();
            let flags = libc::O_RDONLY
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | if final_file {
                    libc::O_NONBLOCK
                } else {
                    libc::O_DIRECTORY
                };
            let parent = fd.as_ref().unwrap_or(&checkout.fd).as_raw_fd();
            let raw = unsafe { libc::openat(parent, part.as_ptr(), flags) };
            if raw < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::NotFound
                    || matches!(e.raw_os_error(), Some(libc::ELOOP) | Some(libc::ENOTDIR))
                {
                    return Ok(None);
                }
                return Err(e.to_string());
            }
            fd = Some(unsafe { OwnedFd::from_raw_fd(raw) });
        }
        read_repo_source_file(fs::File::from(fd.ok_or(NOT_REGULAR)?), relative)
    }
    #[cfg(not(unix))]
    {
        #[cfg(windows)]
        let mut parent = &checkout.pin;
        #[cfg(windows)]
        let mut child = None;
        let mut path = checkout.canonical.clone();
        for (index, component) in parts.iter().enumerate() {
            let final_file = index + 1 == parts.len();
            path.push(component);
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.file_type().is_symlink() => return Ok(None),
                #[cfg(windows)]
                Ok(meta) => {
                    use std::os::windows::fs::MetadataExt;
                    if meta.file_attributes() & 0x400 != 0 || (!final_file && !meta.is_dir()) {
                        return Ok(None);
                    }
                }
                #[cfg(not(windows))]
                Ok(meta) => {
                    if !final_file && !meta.is_dir() {
                        return Ok(None);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.to_string()),
            }
            #[cfg(windows)]
            if !final_file {
                let pin = match parent.open_child(&path) {
                    Ok(pin) => pin,
                    Err(error) if error == NOT_REGULAR => return Ok(None),
                    Err(error) => return Err(error),
                };
                parent = child.insert(pin);
            }
        }
        let file = match open_no_follow(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if e.to_string() == NOT_REGULAR => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        #[cfg(windows)]
        if let Err(error) = parent.verify(&file) {
            if error == NOT_REGULAR {
                return Ok(None);
            }
            return Err(error);
        }
        read_repo_source_file(file, relative)
    }
}

/// Extraction indexes each category once, including its starter tokens. Lookups
/// preserve the original spelling when normalized names collide.
#[derive(Default)]
pub(super) struct ExtractionState {
    pub(super) keys: HashMap<&'static str, HashMap<String, String>>,
    pub(super) exact_colors: HashSet<(bool, String)>,
    pub(super) skipped: usize,
    pub(super) capped: usize,
}

pub(super) fn extraction_key(key: &str) -> Option<String> {
    if !key
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b' '))
    {
        return None;
    }
    let normalized = token_key(key);
    (!normalized.is_empty() && normalized.len() <= 100).then_some(normalized)
}

impl ExtractionState {
    pub(super) fn insert_token(
        &mut self,
        category: &'static str,
        group: &mut BTreeMap<String, String>,
        key: &str,
        value: String,
    ) {
        let Some(normalized) = extraction_key(key) else {
            self.skipped += 1;
            return;
        };
        let keys = self.keys.entry(category).or_insert_with(|| {
            group
                .keys()
                .map(|key| (token_key(key), key.clone()))
                .collect()
        });
        if let Some(existing) = keys.get(&normalized) {
            group.insert(existing.clone(), value);
        } else if group.len() < MAX_TOKENS_PER_GROUP {
            keys.insert(normalized, key.into());
            group.insert(key.into(), value);
        } else {
            self.capped += 1;
        }
    }

    pub(super) fn warning(&self) -> Option<String> {
        (self.skipped > 0 || self.capped > 0).then(|| format!(
            "Repository extraction: {} skipped (invalid names or values), {} capped at {MAX_TOKENS_PER_GROUP} entries per category.",
            self.skipped, self.capped,
        ))
    }
}

pub(super) fn extract_token(
    tokens: &mut DesignTokens,
    extraction: &mut ExtractionState,
    key: &str,
    value: &str,
    dark: bool,
) {
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if !safe_css_value(&value) {
        extraction.skipped += 1;
        return;
    }
    let key = key.strip_prefix("--").unwrap_or(key);
    let norm = extraction_key(key).unwrap_or_default();
    let valid_alias = valid_extra_name(key);
    if norm.is_empty() && !valid_alias {
        extraction.skipped += 1;
        return;
    }
    let color_key = norm.strip_prefix("color-").unwrap_or(&norm);
    let semantic = match color_key {
        "background" => "bg",
        "foreground" => "text",
        "muted-foreground" => "textMuted",
        "primary" => "accent",
        "primary-foreground" => "onAccent",
        "card" => "surface",
        other => other,
    };
    let is_color = norm.starts_with("color-")
        || audit::parse_color(&value).is_some()
        || norm.ends_with("-rgb")
        || [
            "bg",
            "surface",
            "text",
            "text-muted",
            "accent",
            "on-accent",
            "border",
            "background",
            "foreground",
            "muted-foreground",
            "primary",
            "primary-foreground",
            "card",
        ]
        .contains(&color_key);
    let raw_hsl = audit::parse_color(&value).is_none()
        && audit::parse_color(&format!("hsl({value})")).is_some();
    if !norm.is_empty() && is_color {
        let target = if dark {
            &mut tokens.colors.dark
        } else {
            &mut tokens.colors.light
        };
        let color = if raw_hsl {
            format!("hsl({value})")
        } else {
            value.clone()
        };
        let self_reference = format!("--color-{}", token_key(semantic));
        static REFERENCES: LazyLock<regex::Regex> =
            LazyLock::new(|| audit::re(r"var\(\s*(--[\w-]+)"));
        let references_self = REFERENCES
            .captures_iter(&color)
            .any(|c| c[1] == self_reference);
        let canonical = (dark, self_reference.trim_start_matches("--").to_owned());
        let case_variant = key != canonical.1 && key.eq_ignore_ascii_case(&canonical.1);
        if !(references_self || (case_variant && extraction.exact_colors.contains(&canonical))) {
            if key == canonical.1 {
                extraction.exact_colors.insert(canonical);
            }
            extraction.insert_token(
                if dark { "colors.dark" } else { "colors.light" },
                target,
                semantic,
                color,
            );
        }
    } else if !dark {
        if let Some(k) = norm
            .strip_prefix("text-")
            .or_else(|| norm.strip_prefix("font-size-"))
        {
            extraction.insert_token("type_scale", &mut tokens.type_scale, k, value.clone());
        } else if let Some(k) = norm.strip_prefix("font-") {
            extraction.insert_token("fonts", &mut tokens.fonts, k, value.clone());
        } else if let Some(k) = norm
            .strip_prefix("space-")
            .or_else(|| norm.strip_prefix("spacing-"))
        {
            extraction.insert_token("space", &mut tokens.space, k, value.clone());
        } else if let Some(k) = norm.strip_prefix("radius-") {
            extraction.insert_token("radius", &mut tokens.radius, k, value.clone());
        } else if norm == "radius" {
            extraction.insert_token("radius", &mut tokens.radius, "md", value.clone());
        } else if let Some(k) = norm.strip_prefix("shadow-") {
            extraction.insert_token("shadow", &mut tokens.shadow, k, value.clone());
        }
    }
    // Preserve original values (including raw HSL channels), never create reverse aliases:
    // --color-bg: var(--background) and --background: var(--color-bg) would cycle.
    let original = if dark {
        format!("dark.{key}")
    } else {
        key.into()
    };
    if !valid_alias {
        extraction.skipped += 1;
    } else if !built_in_owns_extra(tokens, &original) {
        if tokens.extra.len() < MAX_TOKENS_PER_GROUP || tokens.extra.contains_key(&original) {
            tokens.extra.insert(original, value);
        } else {
            extraction.capped += 1;
        }
    }
}
pub(super) fn remove_extracted_color_cycles(tokens: &mut DesignTokens) {
    let references = audit::re(r"var\(\s*--([\w-]+)");
    // Explicit DFS frames live on the heap. `active` is the visited set for the
    // current path; `done` caches both safe and cyclic tails across color roots.
    // Each node is pushed once and each edge advances once, bounding total steps
    // by the graph size even for long chains and shared cyclic dependencies.
    fn cyclic(start: usize, graph: &[Vec<usize>], done: &mut HashMap<usize, bool>) -> bool {
        if let Some(&cycle) = done.get(&start) {
            return cycle;
        }
        let mut active = HashSet::from([start]);
        let mut stack = vec![(start, 0)];
        while let Some((node, next)) = stack.last_mut() {
            let node = *node;
            if let Some(&child) = graph[node].get(*next) {
                *next += 1;
                if active.contains(&child) || done.get(&child) == Some(&true) {
                    for (ancestor, _) in stack {
                        done.insert(ancestor, true);
                    }
                    return true;
                }
                if !done.contains_key(&child) {
                    active.insert(child);
                    stack.push((child, 0));
                }
            } else {
                active.remove(&node);
                done.insert(node, false);
                stack.pop();
            }
        }
        false
    }
    let defaults = DesignTokens::default();
    for (dark, colors, fallback) in [
        (false, &mut tokens.colors.light, &defaults.colors.light),
        (true, &mut tokens.colors.dark, &defaults.colors.dark),
    ] {
        let mut declarations: BTreeMap<String, String> = tokens
            .extra
            .iter()
            .filter(|(k, _)| !k.starts_with("dark."))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if dark {
            for (k, v) in &tokens.extra {
                if let Some(key) = k.strip_prefix("dark.") {
                    declarations.insert(key.to_owned(), v.clone());
                }
            }
        }
        for (key, value) in colors.iter() {
            declarations.insert(format!("color-{}", token_key(key)), value.clone());
        }
        let ids: HashMap<&str, usize> = declarations
            .keys()
            .enumerate()
            .map(|(id, key)| (key.as_str(), id))
            .collect();
        let graph: Vec<Vec<usize>> = declarations
            .values()
            .map(|value| {
                references
                    .captures_iter(value)
                    .filter_map(|c| ids.get(&c[1]).copied())
                    .collect()
            })
            .collect();
        let mut done = HashMap::new();
        let affected: Vec<_> = colors
            .keys()
            .filter(|key| {
                let start = ids[format!("color-{}", token_key(key)).as_str()];
                cyclic(start, &graph, &mut done)
            })
            .cloned()
            .collect();
        for key in affected {
            if let Some(value) = fallback.get(&key) {
                colors.insert(key, value.clone());
            } else {
                colors.remove(&key);
            }
        }
    }
}

pub fn extract_system_from_repo(root: &Path) -> Result<DesignSystemPayload> {
    in_checkout(root, extract_system_from_repo_in)
}

pub(super) fn extract_system_from_repo_in(checkout: &CheckoutDir) -> Result<DesignSystemPayload> {
    let mut tokens = DesignTokens {
        name: "Extracted project foundations".into(),
        ..DesignTokens::default()
    };
    let mut sources = Vec::new();
    let mut extraction = ExtractionState::default();
    let declarations = audit::re(r"(--[^\s:;{}]+)\s*:\s*([^;{}]+)");
    let tailwind = audit::re(
        r#"(?:["']([^"']+)["']|\b([a-zA-Z0-9][\w.-]*))\s*:\s*(\[\s*)?["']([^"'\n]+)["']"#,
    );
    for file in [
        "src/design-system.css",
        "src/styles.css",
        "src/globals.css",
        "app/globals.css",
        "styles/globals.css",
        "tokens.css",
        "tailwind.config.ts",
        "tailwind.config.js",
        "tailwind.config.mjs",
    ] {
        let Some(source) = repo_source_in(checkout, file)? else {
            continue;
        };
        sources.push(file.to_owned());
        for rule in audit::source_blocks(&source, false) {
            for decl in declarations.captures_iter(&rule.body) {
                extract_token(
                    &mut tokens,
                    &mut extraction,
                    &decl[1],
                    &decl[2],
                    rule.theme == Some("dark"),
                );
            }
        }
        if file.starts_with("tailwind.") {
            for block in audit::source_blocks(&source, true) {
                let category = block
                    .header
                    .trim()
                    .trim_end_matches(':')
                    .trim()
                    .trim_matches(['\'', '"']);
                for c in tailwind.captures_iter(&block.body) {
                    let key = c.get(1).or_else(|| c.get(2)).unwrap().as_str();
                    let value = c.get(4).unwrap().as_str();
                    if key.contains('/') || !safe_css_value(value) {
                        continue;
                    }
                    // Only the direct colors.foreground semantic belongs to global text.
                    if key == "foreground" && category != "colors" {
                        continue;
                    }
                    if audit::parse_color(value).is_some() {
                        extract_token(&mut tokens, &mut extraction, key, value, false);
                    } else if key.to_ascii_lowercase().contains("radius") {
                        extraction.insert_token("radius", &mut tokens.radius, key, value.into());
                    }
                }
            }
            for (category, prefix) in [
                ("borderRadius", "radius-"),
                ("spacing", "space-"),
                ("fontSize", "text-"),
            ] {
                for block in audit::source_blocks(&source, true) {
                    if block
                        .header
                        .trim()
                        .trim_end_matches(':')
                        .trim()
                        .trim_matches(['\'', '"'])
                        != category
                    {
                        continue;
                    }
                    // Bracketed font-size tuples stay opaque to source_blocks;
                    // consume the entire tuple before visiting the next key.
                    let mut end = 0;
                    for c in tailwind.captures_iter(&block.body) {
                        let whole = c.get(0).unwrap();
                        if whole.start() < end {
                            continue;
                        }
                        let key = c.get(1).or_else(|| c.get(2)).unwrap().as_str();
                        if c.get(3).is_some() {
                            end = block.body[whole.end()..]
                                .find(']')
                                .map_or(block.body.len(), |i| whole.end() + i + 1);
                            if category != "fontSize" {
                                continue;
                            }
                        }
                        if !key.contains('/') {
                            extract_token(
                                &mut tokens,
                                &mut extraction,
                                &format!("{prefix}{key}"),
                                &c[4],
                                false,
                            );
                        }
                    }
                }
            }
            let family = audit::re(r#"(?s)fontFamily\s*:\s*\{([^}]*)\}"#);
            let arrays = audit::re(r#"(?s)["']?([\w-]+)["']?\s*:\s*\[([^]]+)\]"#);
            for f in family.captures_iter(&source) {
                for a in arrays.captures_iter(&f[1]) {
                    let key = match &a[1] {
                        "sans" => "body",
                        "serif" => "display",
                        other => other,
                    };
                    let fonts = a[2]
                        .split(',')
                        .map(str::trim)
                        .filter(|item| !item.starts_with("..."))
                        .filter_map(|item| {
                            let quote = item.chars().next()?;
                            if !matches!(quote, '\'' | '"') {
                                return None;
                            }
                            item.strip_prefix(quote)?
                                .strip_suffix(quote)
                                .map(|font| font.split_whitespace().collect::<Vec<_>>().join(" "))
                        })
                        .filter(|font| !font.is_empty())
                        .collect::<Vec<_>>()
                        .join(", ");
                    if safe_css_value(&fonts) {
                        extraction.insert_token("fonts", &mut tokens.fonts, key, fonts);
                    }
                }
            }
        }
    }
    // Later source files can promote a property into a built-in group.
    let mut extra = std::mem::take(&mut tokens.extra);
    extra.retain(|key, _| !built_in_owns_extra(&tokens, key));
    tokens.extra = extra;
    remove_extracted_color_cycles(&mut tokens);
    let rules = format!("{DEFAULT_RULES}\n## Repository sources\n\n{}\n\nPreserve the extracted project palette and typography. Extend semantic tokens before introducing new values.\n", if sources.is_empty() { "No token sources found; review the default foundations.".into() } else { sources.iter().map(|s|format!("- `{s}`")).collect::<Vec<_>>().join("\n") });
    let tokens_css = compile_tokens(&tokens)?;
    Ok(DesignSystemPayload {
        modified: 0,
        unverified: false,
        checkout_id: Some(checkout.token()),
        has_system: false,
        tokens,
        tokens_css,
        rules,
        sources: Some(sources),
        warning: extraction.warning(),
        saved: None,
        has_design_doc: false,
        design_doc: None,
        design_doc_modified: 0,
        design_doc_valid: false,
        design_doc_unverified: false,
        design_doc_warning: None,
    })
}
