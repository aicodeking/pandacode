//! Services and Quick Actions: their menu titles in the main macOS languages, and the titles of
//! the services installed for this user, which context menus list inline (without a Services
//! parent) at their bottom.
use super::{menu_key, menu_title_matches, Shortcut};

/// "Services" in the main macOS languages.
const SERVICES_TITLES: [&str; 15] = ["Services", "Dienste", "Servicios", "Servizi", "サービス", "服务", "服務", "서비스", "Serviços", "Службы", "Usługi", "Diensten", "Tjänster", "Tjenester", "Palvelut"];
/// "Quick Actions" (Finder's context menu and Touch Bar submenu of services) in the same
/// languages, French too.
const QUICK_ACTIONS_TITLES: [&str; 16] = ["Quick Actions", "Schnellaktionen", "Acciones rápidas", "Azioni rapide", "クイックアクション", "快速操作", "快速動作", "빠른 동작", "Ações Rápidas", "Быстрые действия", "Szybkie czynności", "Snelle taken", "Snabbåtgärder", "Hurtighandlinger", "Pikatoiminnot", "Actions rapides"];

/// Whether a menu title is a Services or Quick Actions menu in any listed language.
pub fn services_title(title: &str) -> bool {
    SERVICES_TITLES.iter().chain(QUICK_ACTIONS_TITLES.iter()).any(|word| menu_title_matches(title, word))
}

/// The menu titles in a `pbs -dump_pboard` listing, as `menu_key`s: every value inside an
/// `NSMenuItem = { … };` block, and the last part of a "Submenu/Item" title too.
pub fn dumped_service_titles(dump: &str) -> Vec<String> {
    let (mut titles, mut inside) = (Vec::new(), false);
    for line in dump.lines().map(str::trim) {
        if line.starts_with("NSMenuItem =") {
            inside = true;
        } else if inside && line.starts_with('}') {
            inside = false;
        } else if let Some((_, value)) = line.split_once(" = ").filter(|_| inside) {
            let title = unquote(value.trim_end_matches(';').trim());
            let last = title.rsplit('/').next().unwrap_or_default().to_string();
            for title in [title, last] {
                let key = menu_key(&title);
                if !key.is_empty() && !titles.contains(&key) {
                    titles.push(key);
                }
            }
        }
    }
    titles
}

/// The key equivalents in a `pbs -dump_pboard` listing (every value inside an
/// `NSKeyEquivalent = { … };` block), as shortcuts: optional `@` Command, `$` Shift, `^`
/// Control, `~` Option, then the key. Command is always implied; an uppercase key means Shift.
pub fn dumped_service_shortcuts(dump: &str) -> Vec<Shortcut> {
    let (mut shortcuts, mut inside) = (Vec::<Shortcut>::new(), false);
    for line in dump.lines().map(str::trim) {
        if line.starts_with("NSKeyEquivalent =") {
            inside = true;
        } else if inside && line.starts_with('}') {
            inside = false;
        } else if let Some((_, value)) = line.split_once(" = ").filter(|_| inside) {
            let equivalent = unquote(value.trim_end_matches(';').trim());
            let Some(key) = equivalent.chars().last() else { continue };
            let marks = &equivalent[..equivalent.len() - key.len_utf8()];
            let bit = |mark: char, bit: i64| if marks.contains(mark) { bit } else { 0 };
            let shift = if key.is_uppercase() { 1 } else { bit('$', 1) };
            let shortcut = Shortcut { key: key.to_uppercase().collect(), modifiers: shift | bit('~', 2) | bit('^', 4), path: format!("Services (key equivalent {equivalent})") };
            if !shortcuts.contains(&shortcut) {
                shortcuts.push(shortcut);
            }
        }
    }
    shortcuts
}

/// The installed services' key equivalents; None when they could not be read (the caller
/// refuses Command-Shift chords, where services sit by default).
pub fn installed_service_shortcuts() -> Option<Vec<Shortcut>> {
    installed::read().map(|(_, shortcuts)| shortcuts)
}

/// An old-style property list string: `"…"` with `\"`, `\\`, `\n` and `\Uxxxx` escapes, or a
/// bare word.
fn unquote(value: &str) -> String {
    let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else { return value.to_string() };
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('U') => {
                let hex: String = chars.by_ref().take(4).collect();
                out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Whether `title` names an installed service: Some(true/false), None when the installed
/// services could not be read (the caller refuses).
pub fn installed_service(title: &str) -> Option<bool> {
    let key = menu_key(title);
    Some(!key.is_empty() && installed::read()?.0.contains(&key))
}

#[cfg(test)]
mod installed {
    /// Tests never read this Mac's services; they pass their own list to
    /// `menu_item_refused_with` and `shortcut_refused_with`.
    pub fn read() -> Option<(Vec<String>, Vec<super::Shortcut>)> {
        Some(Default::default())
    }
}

#[cfg(not(test))]
mod installed {
    use std::{
        process::Command,
        sync::Mutex,
        time::{Duration, Instant},
    };

    use super::Shortcut;

    /// Until when the last read is reused, and the titles and key equivalents it found.
    static CACHE: Mutex<Option<(Instant, Found)>> = Mutex::new(None);
    /// The titles and key equivalents one read found.
    type Found = (Vec<String>, Vec<Shortcut>);
    /// How long a read is reused: services change only when an app or workflow is installed.
    const TTL: Duration = Duration::from_secs(60);
    /// `pbs` answers in a few milliseconds; a hung one is refused, not waited for.
    const TIMEOUT: Duration = Duration::from_secs(2);
    /// The listing is a few hundred kilobytes at most; a cut one is not trusted.
    const LIMIT: usize = 4 * 1024 * 1024;

    /// The installed services' titles and key equivalents from the pasteboard server's list
    /// (`pbs -dump_pboard`, read-only), cached for `TTL`. None when it cannot be run, fails or
    /// is cut short; that is not cached, so the next item tries again.
    pub fn read() -> Option<Found> {
        let now = Instant::now();
        let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((_, found)) = cache.as_ref().filter(|(until, _)| now < *until) {
            return Some(found.clone());
        }
        let mut command = Command::new("/System/Library/CoreServices/pbs");
        command.arg("-dump_pboard");
        let output = crate::workspace::run_process(command, "pbs", LIMIT, TIMEOUT).map_err(|e| eprintln!("[computer] reading installed services failed: {e}")).ok()?;
        if !output.status.success() || output.stdout.truncated {
            eprintln!("[computer] reading installed services failed: status {}, cut {}", output.status, output.stdout.truncated);
            return None;
        }
        let dump = String::from_utf8_lossy(&output.stdout.bytes);
        let found = (super::dumped_service_titles(&dump), super::dumped_service_shortcuts(&dump));
        *cache = Some((now + TTL, found.clone()));
        Some(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_actions_count_as_services_in_every_listed_language() {
        for title in ["Quick Actions", "Schnellaktionen", "クイックアクション", "Actions rapides", "Services", "Dienste"] {
            assert!(services_title(title), "{title}");
        }
        assert!(!services_title("Quick Look"));
    }

    #[test]
    fn installed_service_titles_are_read_from_a_pbs_dump() {
        let dump = r#"(
        {
        NSBundlePath = "/Users/me/Library/Services/Run.workflow";
        NSMenuItem =         {
            default = "Run Shell Script\U2026";
        };
        NSMessage = runWorkflowAsService;
    },
        {
        NSMenuItem =         {
            default = "Pictures/Set Desktop Picture";
            de = "Bilder/Als Schreibtischhintergrund";
        };
        NSKeyEquivalent =         {
            default = "@*";
        };
    },
        {
        NSMenuItem =         {
            default = Summarize;
        };
    }
)"#;
        let titles = dumped_service_titles(dump);
        assert_eq!(titles, ["run shell script", "pictures/set desktop picture", "set desktop picture", "bilder/als schreibtischhintergrund", "als schreibtischhintergrund", "summarize"]);
        assert!(dumped_service_titles("garbage").is_empty());
    }
}
