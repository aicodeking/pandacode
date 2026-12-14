//! Reading and saving the stored design system (`tokens.json`, `tokens.css`, `system.md`)
//! as one revisioned snapshot and one recoverable transaction.
use super::*;
use crate::design::design_doc::{read_design_doc_unlocked, DesignDocSnapshot};

pub(in crate::design) fn apply_design_doc(
    payload: &mut DesignSystemPayload,
    doc: DesignDocSnapshot,
) {
    payload.has_design_doc = doc.exists;
    payload.design_doc = (doc.exists && !doc.unverified).then_some(doc.content);
    payload.design_doc_modified = doc.modified;
    payload.design_doc_valid = doc.valid;
    payload.design_doc_unverified = doc.unverified;
    payload.design_doc_warning = doc.warning;
}

#[cfg(test)]
pub(in crate::design) fn save_design_text(root: &Path, name: &str, text: &str) -> Result<()> {
    if text.len() as u64 > MAX_SYSTEM || text.contains('\0') {
        return Err("Design data is too large or contains NUL.".into());
    }
    let dir = design_dir(root, true)?.ok_or("Design folder is unavailable.")?;
    dir.write_atomic(name, text.as_bytes())
}

/// Refusal for a `system.md` save holding [`has_disallowed_invisible`] characters.
pub(in crate::design) const RULES_HIDDEN: &str =
    "Design constitution cannot contain hidden or control characters.";
/// Warning when a stored `system.md` read had hidden characters removed.
pub(in crate::design) const RULES_STRIPPED: &str = "Removed hidden or control characters from system.md.";

pub(in crate::design) const SYSTEM_FILES: [&str; 3] = ["tokens.json", "tokens.css", "system.md"];
pub(in crate::design) const MAX_SYSTEM_SNAPSHOT: u64 = MAX_SYSTEM * 2;

#[cfg(test)]
pub(in crate::design) fn system_modified(root: &Path) -> Result<u64> {
    let dir = open_design_dir_read(root)?;
    system_modified_in(dir.as_ref())
}

pub(in crate::design) fn system_modified_in(dir: Option<&DesignDir>) -> Result<u64> {
    let read = |name| {
        let (fingerprint, content) = read_system_file(open_snapshot(dir, name)?, name)?;
        if fingerprint.is_none() {
            content?;
        }
        Ok::<_, String>(fingerprint)
    };
    Ok(system_revision([
        read(SYSTEM_FILES[0])?,
        read(SYSTEM_FILES[1])?,
        read(SYSTEM_FILES[2])?,
    ]))
}

pub(in crate::design) fn system_revision(files: [Option<u64>; 3]) -> u64 {
    if files.iter().all(Option::is_none) {
        return 0;
    }
    js_revision(fnv1a(files.into_iter().flat_map(|file| {
        std::iter::once(u8::from(file.is_some())).chain(file.unwrap_or_default().to_le_bytes())
    })))
}

pub fn system_read(root: &Path) -> Result<DesignSystemPayload> {
    with_design_read_lock(root, || system_read_unlocked(root))
}

// Caller must hold the non-reentrant checkout lock throughout the snapshot read.
pub(in crate::design) fn system_read_unlocked(root: &Path) -> Result<DesignSystemPayload> {
    let dir = open_design_dir_read(root)?;
    let mut system = system_read_in(dir.as_ref())?;
    apply_design_doc(&mut system, read_design_doc_unlocked(root)?);
    system.checkout_id = Some(checkout_token(root)?);
    Ok(system)
}

// The inner result represents recoverable content errors. Filesystem errors and
// unstable reads fail the snapshot before any revision is returned.
pub(in crate::design) fn read_system_file(
    file: Option<fs::File>,
    name: &str,
) -> Result<(Option<u64>, Result<Option<String>>)> {
    let Some(file) = file else {
        return Ok((None, Ok(None)));
    };
    let metadata = checked_read_metadata(&file)?;
    // Keep oversized files recoverable without offering a CAS revision unless
    // we can verify their full contents within the snapshot read limit.
    if metadata.len() > MAX_SYSTEM_SNAPSHOT {
        return Ok((None, Err(oversized_read(name, MAX_SYSTEM))));
    }
    let bytes = read_stable_bytes(&file, name, MAX_SYSTEM_SNAPSHOT, &metadata)?;
    let fingerprint = file_fingerprint(&bytes, &metadata)?;
    let content = if bytes.len() as u64 > MAX_SYSTEM {
        Err(oversized_read(name, MAX_SYSTEM))
    } else {
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| "Design files must be UTF-8 text.".into())
    };
    Ok((Some(fingerprint), content))
}

/// Which stored system files a partial write cannot safely reuse. A missing file uses
/// its defaults.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::design) struct SystemDamage {
    /// `tokens.json` is unreadable, oversized, not UTF-8 or not a valid token set.
    pub(in crate::design) tokens: bool,
    has_valid_tokens: bool,
    /// The reason to refuse reusing an unreadable or sanitized `system.md`.
    rules_refusal: Option<&'static str>,
}

/// Refusal for a rules-only `pandacode_design_system` write over a damaged `tokens.json`.
pub(in crate::design) const TOKENS_DAMAGED_REFUSAL: &str =
    "tokens.json is unreadable; supply tokens explicitly or repair tokens.json before saving rules.";
/// Refusal for a tokens-only `pandacode_design_system` write over a damaged `system.md`.
pub(in crate::design) const RULES_DAMAGED_REFUSAL: &str =
    "system.md is unreadable; supply rules explicitly or repair system.md before saving tokens.";
const RULES_STRIPPED_REFUSAL: &str = "system.md contains hidden or control characters; supply rules explicitly or repair system.md before saving tokens.";

/// Save only the supplied system files under the caller's checkout lock. The caller
/// attaches the DESIGN.md snapshot or publishes its validated replacement separately.
pub(in crate::design) fn system_save_partial_unlocked(
    root: &Path,
    tokens: Option<DesignTokens>,
    rules: Option<&str>,
    expected_modified: Option<u64>,
    system_committed: &mut bool,
) -> Result<DesignSystemPayload> {
    if let (Some(tokens), Some(rules)) = (tokens.as_ref(), rules) {
        let dir = design_dir_for_write(root, true)?.ok_or("Design folder is unavailable.")?;
        check_system_save_revision(Some(&dir), expected_modified, false)?;
        return system_save_in_reporting(
            root, &dir, tokens.clone(), rules, write_system_file, system_committed,
        );
    }
    let dir = design_dir_for_write(root, tokens.is_some() || rules.is_some())?;
    let (mut current, damage) = system_read_with_damage_in(dir.as_ref())?;
    if tokens.is_none() && rules.is_none() {
        check_system_save_revision(dir.as_ref(), expected_modified, false)?;
        current.checkout_id = Some(checkout_token(root)?);
        return Ok(current);
    }
    if tokens.is_none() && damage.tokens {
        return Err(TOKENS_DAMAGED_REFUSAL.into());
    }
    if let Some(refusal) = damage.rules_refusal.filter(|_| rules.is_none()) {
        return Err(refusal.into());
    }
    check_system_save_revision(dir.as_ref(), expected_modified, false)?;
    let dir = dir.ok_or("Design folder is unavailable.")?;
    if let Some(tokens) = tokens {
        let (json, css) = encode_system_tokens(&tokens)?;
        save_system_files(
            &dir,
            &[(SYSTEM_FILES[0], &json), (SYSTEM_FILES[1], &css)],
            write_system_file,
        )?;
    } else if let Some(rules) = rules {
        check_rules(rules)?;
        save_system_files(&dir, &[(SYSTEM_FILES[2], rules)], write_system_file)?;
    }
    *system_committed = true;
    let mut saved = system_read_in(Some(&dir))?;
    saved.checkout_id = Some(checkout_token(root)?);
    Ok(saved)
}

pub(in crate::design) fn system_read_in(dir: Option<&DesignDir>) -> Result<DesignSystemPayload> {
    system_read_with_damage_in(dir).map(|(system, _)| system)
}

impl DesignSystemPayload {
    /// The foundation gate uses verified, compilable tokens from disk.
    pub(in crate::design) fn has_valid_tokens_in(dir: Option<&DesignDir>) -> Result<bool> {
        system_read_with_damage_in(dir).map(|(_, damage)| damage.has_valid_tokens)
    }
}

pub(in crate::design) fn system_read_with_damage_in(
    dir: Option<&DesignDir>,
) -> Result<(DesignSystemPayload, SystemDamage)> {
    let read = |name, recover_permission_denied| match dir {
        Some(dir) => match dir.open_file_with_io_error(name)? {
            Ok(file) => read_system_file(file, name),
            // Preserve recovery without assigning a pathname revision to
            // bytes we could not open and verify.
            Err(error)
                if recover_permission_denied
                    && error.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                // A denied open could also be a link on Windows. Verify entry safety first.
                #[cfg(unix)]
                dir.stat_file(name)?;
                #[cfg(not(unix))]
                return Err(error.to_string());
                #[cfg(unix)]
                Ok((None, Err(error.to_string())))
            }
            Err(error) => Err(error.to_string()),
        },
        None => Ok((None, Ok(None))),
    };
    let (tokens_stat, raw) = read(SYSTEM_FILES[0], true)?;
    // The stylesheet is a cache. Verify its read for the revision and use the
    // stylesheet compiled from validated tokens for the preview.
    let (css_stat, css) = read(SYSTEM_FILES[1], true)?;
    let (rules_stat, rules) = read(SYSTEM_FILES[2], true)?;
    let has_system =
        tokens_stat.is_some() || raw.is_err() || rules_stat.is_some() || rules.is_err();
    let unverified = (tokens_stat.is_none() && raw.is_err())
        || (css_stat.is_none() && css.is_err())
        || (rules_stat.is_none() && rules.is_err());
    let (raw, read_warning) = match raw {
        Ok(raw) => (raw, None),
        Err(error) => (
            None,
            Some(format!(
                "Invalid tokens.json; using default foundations: {error}"
            )),
        ),
    };
    // Warnings about the stored file are fixed host messages: a parse error names only its
    // line and column, never a field name or value from the file.
    let parsed = raw
        .map(|text| {
            let tokens: DesignTokens = serde_json::from_str(&text).map_err(|error| {
                format!(
                    "Invalid tokens.json (not a valid token set at line {}, col {}); using \
                     default foundations.",
                    error.line(),
                    error.column()
                )
            })?;
            let css = compile_tokens(&tokens).map_err(|error| {
                // Only the fixed size message is kept; others may name a stored token.
                if error == SYSTEM_TOO_LARGE {
                    format!("Invalid tokens.json ({SYSTEM_TOO_LARGE}); using default foundations.")
                } else {
                    "Invalid tokens.json (a token name or value is not allowed); using default \
                     foundations."
                        .to_owned()
                }
            })?;
            Ok::<_, String>((tokens, css))
        })
        .transpose();
    let has_valid_tokens = tokens_stat.is_some() && matches!(&parsed, Ok(Some(_)));
    let (tokens, tokens_css, warning) = match parsed {
        Ok(Some((tokens, css))) => (tokens, css, None),
        other => {
            let tokens = DesignTokens::default();
            let css = compile_tokens(&tokens)?;
            let warning = other.err();
            (tokens, css, warning)
        }
    };
    // A present file that failed to read or validate; a missing one is not damaged.
    let tokens_damaged = warning.is_some() || read_warning.is_some();
    let mut warnings: Vec<String> = warning.into_iter().chain(read_warning).collect();
    if css_stat.is_none() {
        if let Err(error) = css {
            warnings.push(format!(
                "Unreadable tokens.css; using compiled tokens: {error}"
            ));
        }
    }
    let (rules, rules_refusal) = match rules {
        // An externally edited or merged system.md stays readable, but never carries
        // hidden instructions to an agent or the Studio.
        Ok(Some(rules)) => {
            let (cleaned, stripped) = strip_disallowed_invisible(&rules, true);
            if stripped {
                warnings.push(RULES_STRIPPED.into());
            }
            (cleaned, stripped.then_some(RULES_STRIPPED_REFUSAL))
        }
        Ok(None) => (DEFAULT_RULES.into(), None),
        Err(error) => {
            warnings.push(format!(
                "Unreadable system.md; using default rules: {error}"
            ));
            (DEFAULT_RULES.into(), Some(RULES_DAMAGED_REFUSAL))
        }
    };
    let payload = DesignSystemPayload {
        modified: if unverified {
            0
        } else {
            system_revision([tokens_stat, css_stat, rules_stat])
        },
        unverified,
        checkout_id: None,
        has_system,
        tokens,
        tokens_css,
        rules,
        sources: None,
        warning: (!warnings.is_empty()).then(|| warnings.join("\n")),
        saved: None,
        has_design_doc: false,
        design_doc: None,
        design_doc_modified: 0,
        design_doc_valid: false,
        design_doc_unverified: false,
        design_doc_warning: None,
    };
    let damage = SystemDamage {
        tokens: tokens_damaged,
        has_valid_tokens,
        rules_refusal,
    };
    Ok((payload, damage))
}
#[cfg(test)]
pub fn system_save(root: &Path, tokens: DesignTokens, rules: &str) -> Result<DesignSystemPayload> {
    system_save_checked(root, tokens, rules, None)
}
#[cfg(test)]
pub(in crate::design) fn system_save_checked(
    root: &Path,
    tokens: DesignTokens,
    rules: &str,
    expected_modified: Option<u64>,
) -> Result<DesignSystemPayload> {
    system_save_checked_with_repair(root, tokens, rules, expected_modified, false)
}
#[cfg(test)]
pub(in crate::design) fn system_save_checked_with_repair(
    root: &Path,
    tokens: DesignTokens,
    rules: &str,
    expected_modified: Option<u64>,
    repair_unverified: bool,
) -> Result<DesignSystemPayload> {
    with_checkout_lock(root, || {
        let mut saved = system_save_repair_unlocked(
            root, tokens, rules, expected_modified, repair_unverified, &mut false,
        )?;
        apply_design_doc(&mut saved, read_design_doc_unlocked(root)?);
        Ok(saved)
    })
}
pub(in crate::design) const SYSTEM_UNVERIFIED_CONFLICT: &str =
    "Design system conflict: existing system files could not be verified because one or more files are unreadable or oversized. Inspect and repair them before saving.";

fn check_system_save_revision(
    dir: Option<&DesignDir>,
    expected_modified: Option<u64>,
    repair_unverified: bool,
) -> Result<()> {
    const CONFLICT: &str =
        "Design system conflict: it changed since this edit began. Reload before saving.";
    let current = system_read_in(dir)?;
    if repair_unverified {
        if !current.unverified || expected_modified.is_some_and(|expected| expected != 0) {
            return Err(CONFLICT.into());
        }
        return Ok(());
    }
    if current.unverified {
        return Err(SYSTEM_UNVERIFIED_CONFLICT.into());
    }
    if let Some(expected) = expected_modified {
        if current.modified != expected {
            return Err(CONFLICT.into());
        }
    }
    Ok(())
}
pub(in crate::design) fn system_save_repair_unlocked(
    root: &Path,
    tokens: DesignTokens,
    rules: &str,
    expected_modified: Option<u64>,
    repair_unverified: bool,
    system_committed: &mut bool,
) -> Result<DesignSystemPayload> {
    let dir = design_dir_for_write(root, true)?.ok_or("Design folder is unavailable.")?;
    check_system_save_revision(Some(&dir), expected_modified, repair_unverified)?;
    system_save_in_reporting(root, &dir, tokens, rules, write_system_file, system_committed)
}

#[cfg(test)]
pub(in crate::design) fn system_save_with_writer(
    root: &Path,
    tokens: DesignTokens,
    rules: &str,
    writer: impl FnMut(&DesignDir, &str, &[u8]) -> std::result::Result<(), WriteError>,
) -> Result<DesignSystemPayload> {
    let dir = design_dir_for_write(root, true)?.ok_or("Design folder is unavailable.")?;
    system_save_in(root, &dir, tokens, rules, writer)
}

pub(in crate::design) fn write_system_file(
    dir: &DesignDir,
    name: &str,
    bytes: &[u8],
) -> std::result::Result<(), WriteError> {
    dir.write_atomic_reporting(name, bytes, None)
}

pub(in crate::design) fn system_save_in(
    root: &Path,
    dir: &DesignDir,
    tokens: DesignTokens,
    rules: &str,
    writer: impl FnMut(&DesignDir, &str, &[u8]) -> std::result::Result<(), WriteError>,
) -> Result<DesignSystemPayload> {
    let mut saved = system_save_in_reporting(root, dir, tokens, rules, writer, &mut false)?;
    apply_design_doc(&mut saved, read_design_doc_unlocked(root)?);
    Ok(saved)
}

fn system_save_in_reporting(
    root: &Path,
    dir: &DesignDir,
    tokens: DesignTokens,
    rules: &str,
    writer: impl FnMut(&DesignDir, &str, &[u8]) -> std::result::Result<(), WriteError>,
    system_committed: &mut bool,
) -> Result<DesignSystemPayload> {
    let (json, tokens_css) = encode_system_tokens(&tokens)?;
    check_rules(rules)?;
    save_system_files(
        dir,
        &[
            (SYSTEM_FILES[0], &json),
            (SYSTEM_FILES[1], &tokens_css),
            (SYSTEM_FILES[2], rules),
        ],
        writer,
    )?;
    *system_committed = true;
    Ok(DesignSystemPayload {
        modified: system_modified_in(Some(dir))?,
        unverified: false,
        checkout_id: Some(checkout_token(root)?),
        has_system: true,
        tokens,
        tokens_css,
        rules: rules.into(),
        sources: None,
        warning: None,
        saved: None,
        has_design_doc: false,
        design_doc: None,
        design_doc_modified: 0,
        design_doc_valid: false,
        design_doc_unverified: false,
        design_doc_warning: None,
    })
}

fn check_rules(rules: &str) -> Result<()> {
    if rules.len() as u64 > MAX_SYSTEM || rules.contains('\0') {
        return Err("Design rules are too large or contain NUL.".into());
    }
    if has_disallowed_invisible(rules, true) {
        return Err(RULES_HIDDEN.into());
    }
    Ok(())
}

fn encode_system_tokens(tokens: &DesignTokens) -> Result<(String, String)> {
    let css = compile_tokens(tokens)?;
    let json = serde_json::to_string_pretty(tokens).map_err(|e| e.to_string())? + "\n";
    if json.len() as u64 > MAX_SYSTEM {
        return Err(SYSTEM_TOO_LARGE.into());
    }
    Ok((json, css))
}

/// Replaces the requested members of the design system as one recoverable transaction.
fn save_system_files(
    dir: &DesignDir,
    files: &[(&str, &str)],
    mut writer: impl FnMut(&DesignDir, &str, &[u8]) -> std::result::Result<(), WriteError>,
) -> Result<()> {
    sweep_stale_leftovers(dir);
    let transaction = dir.begin_transaction(files)?;
    dir.run_transaction(transaction, || {
        files.iter().try_for_each(|(name, contents)| {
            writer(dir, name, contents.as_bytes()).map_err(String::from)
        })
    })
}
