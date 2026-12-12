//! Key combos and keyboard layouts. A character key is posted by its virtual key code, which
//! the app turns back into a character through the user's keyboard layout: on AZERTY code 12
//! (US "q") is "a". So characters go to codes through the current layout (`Layout`, read by
//! `mac::layout` and pinned for one action with `with_layout`), and every check (menu chords,
//! log out, paste) looks at the character that layout gives the code that will be posted.
use std::{cell::RefCell, sync::Arc};

/// Modifier bits, the same values as CGEventFlags.
pub const SHIFT: u64 = 1 << 17;
pub const CONTROL: u64 = 1 << 18;
pub const OPTION: u64 = 1 << 19;
pub const COMMAND: u64 = 1 << 20;
pub const FN: u64 = 1 << 23;

/// Virtual key codes a layout is read for (the whole ANSI/ISO keyboard).
pub const CODES: usize = 128;

/// US layout characters by key code, NUL where no character key sits. The fallback for tests
/// and builds without a Mac layout.
#[cfg_attr(all(target_os = "macos", not(test)), allow(dead_code))]
const US: &str = "asdfhgzxcv\u{0}bqweryt123465=97-80]ou[ip\u{0}lj'k;\\,/nm.\u{0}\u{0}`";

/// The characters a keyboard layout gives each key code with no modifier (`plain`) and with
/// Command held (`command`: differs on layouts such as "Dvorak – QWERTY ⌘").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub plain: [Option<char>; CODES],
    pub command: [Option<char>; CODES],
}

impl Layout {
    /// A layout from one table used with and without Command.
    pub fn same(table: [Option<char>; CODES]) -> Self {
        Layout { plain: table, command: table }
    }
    /// The US layout (`US`).
    #[cfg_attr(all(target_os = "macos", not(test)), allow(dead_code))]
    pub fn us() -> Self {
        let mut table = [None; CODES];
        for (code, c) in US.chars().enumerate().filter(|(_, c)| *c != '\u{0}') {
            table[code] = Some(c);
        }
        Layout::same(table)
    }
    /// No character keys at all: a layout that could not be read. Character chords are then
    /// refused; named keys (return, arrows…) still go.
    pub fn unreadable() -> Self {
        Layout::same([None; CODES])
    }
    fn table(&self, flags: u64) -> &[Option<char>; CODES] {
        if flags & COMMAND != 0 { &self.command } else { &self.plain }
    }
    /// The character key `code` gives with `flags`, lowercase as typed.
    pub fn char_of(&self, code: u16, flags: u64) -> Option<char> {
        *self.table(flags).get(usize::from(code))?
    }
    /// The lowest key code that gives `c` (any case) with `flags`.
    pub fn code_of(&self, c: char, flags: u64) -> Option<u16> {
        let wanted = lower(c);
        self.table(flags).iter().position(|k| k.is_some_and(|k| lower(k) == wanted)).map(|code| code as u16)
    }
}

fn lower(c: char) -> char {
    single(c.to_lowercase()).unwrap_or(c)
}
fn upper(c: char) -> char {
    single(c.to_uppercase()).unwrap_or(c)
}
fn single(mut chars: impl Iterator<Item = char>) -> Option<char> {
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

thread_local! {
    static PINNED: RefCell<Option<Arc<Layout>>> = const { RefCell::new(None) };
}

/// Runs `f` with `layout` as the layout every key function on this thread uses, so one
/// action's checks and the code it posts agree (and the layout is read once).
pub fn with_layout<T>(layout: Arc<Layout>, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Arc<Layout>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            PINNED.set(self.0.take());
        }
    }
    let _restore = Restore(PINNED.replace(Some(layout)));
    f()
}

/// The pinned layout, else the current one (US in tests and off macOS).
pub fn layout() -> Arc<Layout> {
    PINNED.with_borrow(Clone::clone).unwrap_or_else(current)
}

#[cfg(all(target_os = "macos", not(test)))]
fn current() -> Arc<Layout> {
    crate::computer::mac::layout::current()
}
#[cfg(not(all(target_os = "macos", not(test))))]
fn current() -> Arc<Layout> {
    Arc::new(Layout::us())
}

/// The character a menu shortcut (`AXMenuItemCmdChar`) shows for key `code` with `flags`,
/// uppercase, in the current layout.
pub fn key_char(code: u16, flags: u64) -> Option<char> {
    let named = match code {
        36 => '\r',
        48 => '\t',
        49 => ' ',
        51 => '\u{8}',
        53 => '\u{1b}',
        117 => '\u{7f}',
        _ => return layout().char_of(code, flags).map(upper),
    };
    Some(named)
}

/// Codes of keys that are not characters; the same on every layout.
fn named_key(name: &str) -> Option<u16> {
    Some(match name {
        "return" | "enter" => 36,
        "tab" => 48,
        "space" => 49,
        "delete" | "backspace" => 51,
        "escape" | "esc" => 53,
        "forwarddelete" | "del" => 117,
        "home" => 115,
        "end" => 119,
        "pageup" => 116,
        "pagedown" => 121,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        "f1" => 122,
        "f2" => 120,
        "f3" => 99,
        "f4" => 118,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f8" => 100,
        "f9" => 101,
        "f10" => 109,
        "f11" => 103,
        "f12" => 111,
        _ => return None,
    })
}

/// A key name's single character, if it is one (not a control character).
fn single_char(name: &str) -> Option<char> {
    single(name.chars()).filter(|c| !c.is_control() && !c.is_whitespace())
}

/// A modifier name's flag.
fn modifier(name: &str) -> Result<u64, String> {
    Ok(match name {
        "cmd" | "command" | "meta" | "super" => COMMAND,
        "shift" => SHIFT,
        "alt" | "option" | "opt" => OPTION,
        "ctrl" | "control" => CONTROL,
        "fn" => FN,
        other => return Err(format!("unknown modifier {other:?}")),
    })
}

/// Click modifiers (["cmd","shift"]) as event flags.
pub fn modifier_flags(names: &[String]) -> Result<u64, String> {
    if names.len() > 5 {
        return Err("at most 5 modifiers".into());
    }
    names.iter().try_fold(0, |flags, name| Ok(flags | modifier(&name.trim().to_lowercase())?))
}

/// Modifier flags as a combo prefix ("cmd+shift+"), in a fixed order.
pub fn flag_names(flags: u64) -> String {
    [(COMMAND, "cmd"), (CONTROL, "ctrl"), (OPTION, "opt"), (SHIFT, "shift"), (FN, "fn")].iter().filter(|(flag, _)| flags & flag != 0).map(|(_, name)| format!("{name}+")).collect()
}

/// A bare modifier key ("shift", "cmd"…) for `hold`: its flag and left-hand key code.
pub fn bare_modifier(key: &str) -> Option<(u64, u16)> {
    let flag = modifier(&key.trim().to_lowercase()).ok()?;
    let code = match flag {
        COMMAND => 55,
        SHIFT => 56,
        OPTION => 58,
        CONTROL => 59,
        _ => 63,
    };
    Some((flag, code))
}

/// "cmd+shift+s" split into its flags and key name, lowercase.
fn split_combo(combo: &str) -> Result<(u64, String), String> {
    let lower = combo.trim().to_lowercase();
    let parts: Vec<&str> = lower.split('+').map(str::trim).collect();
    let (key, modifiers) = match parts.split_last() {
        Some((key, modifiers)) if !key.is_empty() => (key, modifiers),
        // "cmd++" is the plus key's neighbour "="+shift; keep it simple and ask for "=".
        _ => return Err(format!("bad key combo {combo:?}")),
    };
    let flags = modifiers.iter().try_fold(0, |flags, name| Ok::<_, String>(flags | modifier(name)?))?;
    Ok((flags, key.to_string()))
}

/// Checks a combo's shape without a layout: modifiers known, the key a named key or one
/// character. Whether the current layout has that character is checked when it is sent.
pub fn valid_combo(combo: &str) -> Result<(), String> {
    let (_, key) = split_combo(combo)?;
    if named_key(&key).is_some() || single_char(&key).is_some() {
        Ok(())
    } else {
        Err(format!("unknown key {key:?}"))
    }
}

/// "cmd+shift+s" → (flags, key code) in the current layout. One key, any modifiers.
pub fn parse_combo(combo: &str) -> Result<(u64, u16), String> {
    let (flags, key) = split_combo(combo)?;
    let code = named_key(&key).or_else(|| layout().code_of(single_char(&key)?, flags));
    code.map(|code| (flags, code)).ok_or_else(|| format!("unknown key {key:?}"))
}

/// Why a valid combo cannot be sent in the current layout: its character is on no key.
pub fn unresolved(combo: &str) -> Option<String> {
    let key = split_combo(combo).ok()?.1;
    parse_combo(combo).is_err().then(|| format!("{key:?} is not on a key of the current keyboard layout, so {combo} was not sent. Use a key the layout has, or type the text."))
}

/// Whether a key combo pastes: ⌘V with Shift and/or Option (paste and match style and the
/// like), never with Control.
pub fn pastes(flags: u64, code: u16) -> bool {
    flags & COMMAND != 0 && flags & CONTROL == 0 && key_char(code, flags) == Some('V')
}

/// French AZERTY for tests: A/Q, Z/W and M move from their US places; digits need Shift.
#[cfg(test)]
pub fn azerty() -> Arc<Layout> {
    let mut table = Layout::us().plain;
    for (code, c) in [(0, 'q'), (12, 'a'), (6, 'w'), (13, 'z'), (41, 'm'), (46, ','), (18, '&'), (19, 'é'), (29, 'à')] {
        table[code] = Some(c);
    }
    Arc::new(Layout::same(table))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_combos() {
        assert_eq!(parse_combo("cmd+s"), Ok((COMMAND, 1)));
        assert_eq!(parse_combo("Cmd+Shift+Z"), Ok((COMMAND | SHIFT, 6)));
        assert_eq!(parse_combo("return"), Ok((0, 36)));
        assert_eq!(parse_combo("ctrl+opt+left"), Ok((CONTROL | OPTION, 123)));
        assert_eq!(parse_combo("v"), Ok((0, 9)));
        assert_eq!(parse_combo("b"), Ok((0, 11)));
        assert_eq!(parse_combo("l"), Ok((0, 37)));
        assert_eq!(parse_combo("."), Ok((0, 47)));
        assert_eq!(parse_combo("0"), Ok((0, 29)));
        assert_eq!(parse_combo("`"), Ok((0, 50)));
        assert_eq!(parse_combo("f12"), Ok((0, 111)));
        assert!(parse_combo("cmd+ü").is_err() && valid_combo("cmd+ü").is_ok(), "valid, but on no US key");
        assert!(unresolved("cmd+ü").unwrap().contains("keyboard layout") && unresolved("cmd+a").is_none());
        assert!(valid_combo("cmd+hyper").is_err() && valid_combo("hyper+a").is_err());
    }

    #[test]
    fn chords_resolve_through_the_current_layout() {
        with_layout(azerty(), || {
            assert_eq!(parse_combo("cmd+a"), Ok((COMMAND, 12)), "AZERTY's a is at US q");
            assert_eq!(parse_combo("cmd+q"), Ok((COMMAND, 0)), "never code 12 for q");
            assert_eq!(parse_combo("cmd+z"), Ok((COMMAND, 13)));
            assert_eq!(parse_combo("cmd+é"), Ok((COMMAND, 19)));
            assert_eq!(key_char(12, COMMAND), Some('A'));
            assert_eq!(key_char(0, COMMAND), Some('Q'));
            assert_eq!(key_char(19, 0), Some('É'));
            assert!(parse_combo("cmd+1").is_err(), "1 needs Shift on AZERTY: not on a plain key");
            assert!(pastes(COMMAND, 9));
        });
        assert_eq!(parse_combo("cmd+a"), Ok((COMMAND, 0)), "the pin ends with its call");
        // A layout with its own Command table ("Dvorak – QWERTY ⌘").
        let mut dvorak = Layout::us();
        dvorak.plain[9] = Some('.');
        dvorak.plain[47] = Some('v');
        with_layout(Arc::new(dvorak), || {
            assert_eq!(parse_combo("cmd+v"), Ok((COMMAND, 9)), "with Command the QWERTY table");
            assert_eq!(parse_combo("v"), Ok((0, 47)));
            assert!(pastes(COMMAND, 9) && !pastes(COMMAND, 47));
        });
        with_layout(Arc::new(Layout::unreadable()), || {
            assert!(unresolved("cmd+a").is_some() && unresolved("cmd+left").is_none(), "named keys need no layout");
        });
    }

    #[test]
    fn bare_modifiers_and_flag_names() {
        assert_eq!(bare_modifier("Shift"), Some((SHIFT, 56)));
        assert_eq!(bare_modifier("cmd"), Some((COMMAND, 55)));
        assert_eq!(bare_modifier("option"), Some((OPTION, 58)));
        assert_eq!(bare_modifier("ctrl"), Some((CONTROL, 59)));
        assert_eq!(bare_modifier("fn"), Some((FN, 63)));
        assert_eq!(bare_modifier("shift+a"), None);
        assert_eq!(flag_names(SHIFT | COMMAND), "cmd+shift+");
        assert_eq!(flag_names(0), "");
    }
}
