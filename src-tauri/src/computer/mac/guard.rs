//! Who may be driven right now: the app itself, the front app and the owner of its focused
//! window, checked before every action and before reading the result.
use super::apps::{self, App};
use super::ax::Element;
use crate::computer::activity::Failure;

/// Why actions wait now: a protected app (password manager, security UI, System Settings) is
/// in front, or no app could be read as the front one (unknown refuses).
pub fn protected_front() -> Option<Failure> {
    front_refusal(apps::frontmost())
}
pub(super) fn front_refusal(front: Option<App>) -> Option<Failure> {
    let Some(front) = front else { return Some(Failure::not_done(NO_FRONT)) };
    crate::computer::policy::protected_app(&front.name, &front.bundle_id).then(|| Failure::refused(format!("{} ({}) is in front; computer use waits while protected apps are open.", front.name, front.bundle_id)))
}
pub(super) const NO_FRONT: &str = "Could not tell which app is in front, so nothing was done; try again in a moment.";

/// The check of who owns the app's focused window: `focused` is None when the app has no
/// focused window, Some(None) when the window's pid could not be read; `owner` looks up a
/// pid's app. Another process's window must be readable, not this process's and not
/// protected; unknown refuses.
pub(super) fn owner_refusal(app: &App, focused: Option<Option<i32>>, own: impl Fn(i32) -> bool, owner: impl Fn(i32) -> Option<App>) -> Option<Failure> {
    let unknown = || Some(Failure::not_done(format!("Could not tell which app owns {}'s focused window, so nothing was done; try again.", app.name)));
    let pid = match focused {
        None => return None,
        Some(None) => return unknown(),
        Some(Some(pid)) if pid == app.pid => return None,
        Some(Some(pid)) => pid,
    };
    let Some(owner) = owner(pid) else { return unknown() };
    (own(owner.pid) || crate::computer::policy::protected_app(&owner.name, &owner.bundle_id)).then(|| Failure::refused(format!("{}'s focused window belongs to {} ({}), which is protected.", app.name, owner.name, owner.bundle_id)))
}

/// The app is still the same process and allowed, and nothing protected (a password
/// manager, an authorization prompt, System Settings) is in front or owns its focused
/// window. Checked before every action and before reading the result.
/// Returns the app's focused window, read for the check (`target` reuses it).
#[cfg(test)]
pub fn guard(app: &App, allow_terminals: bool) -> Result<Option<Element>, Failure> {
    guard_with(app, allow_terminals, None)
}

/// `guard`; `front`: the front app as the caller just read it (Some(None): none could be
/// read), so it is not looked up twice; None looks it up.
pub fn guard_with(app: &App, allow_terminals: bool, front: Option<Option<App>>) -> Result<Option<Element>, Failure> {
    let own = |pid: i32| pid as u32 == std::process::id();
    let gone = || Failure::from(format!("{} is no longer running.", app.name));
    let now = apps::by_pid(app.pid).ok_or_else(gone)?;
    if now.bundle_id != app.bundle_id {
        return Err(gone());
    }
    if let Some(reason) = crate::computer::policy::denied_app(&now.name, &now.bundle_id, own(now.pid), allow_terminals) {
        return Err(Failure::refused(reason));
    }
    if let Some(refused) = front_refusal(front.unwrap_or_else(apps::frontmost)) {
        return Err(refused);
    }
    // One AX call per action: an app that does not answer in time stops the batch here, so a
    // hung app costs one timeout, not one per action.
    let focused = Element::application(app.pid).element_if_answering("AXFocusedWindow").ok_or_else(|| Failure::from(format!("{} is not responding to Accessibility; try again or pick another app.", app.name)))?;
    match owner_refusal(app, focused.as_ref().map(Element::pid), own, apps::by_pid) {
        Some(refused) => Err(refused),
        None => Ok(focused),
    }
}

/// Whether an element of process `pid`, inside the target's tree, is left out with its
/// subtree: PandaCode's own, an app that may never be driven (a password manager's autofill
/// panel, say), or an owner that cannot be read or has no bundle id (unknown is skipped).
/// The one predicate every tree read (`ax::read`, `mod::read`, `baseline`) skips by.
pub(super) fn foreign_denied(pid: i32) -> bool {
    pid as u32 == std::process::id() || foreign_owner_denied(apps::by_pid(pid).as_ref(), crate::computer::switches().allow_terminals)
}

/// `foreign_denied` for an owner already looked up (None: it could not be read).
pub(super) fn foreign_owner_denied(owner: Option<&App>, allow_terminals: bool) -> bool {
    // `denied_app` also refuses an empty bundle id.
    owner.is_none_or(|owner| crate::computer::policy::denied_app(&owner.name, &owner.bundle_id, false, allow_terminals).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, bundle: &str) -> App {
        App { name: name.into(), bundle_id: bundle.into(), pid: 42, active: false, hidden: false }
    }

    #[test]
    fn foreign_owner_unknown_is_skipped() {
        assert!(foreign_owner_denied(None, true));
        assert!(foreign_owner_denied(None, false));
    }

    #[test]
    fn owner_without_bundle_id_is_skipped() {
        assert!(foreign_owner_denied(Some(&app("Helper", "")), true));
    }

    #[test]
    fn foreign_owner_lists_apply() {
        assert!(!foreign_owner_denied(Some(&app("Finder", "com.apple.finder")), false));
        assert!(foreign_owner_denied(Some(&app("1Password", "com.1password.1password")), true));
        assert!(foreign_owner_denied(Some(&app("Step Two", "com.example.unknown")), true), "protected by name");
        assert!(foreign_owner_denied(Some(&app("Terminal", "com.apple.Terminal")), false));
        assert!(!foreign_owner_denied(Some(&app("Terminal", "com.apple.Terminal")), true));
    }

    #[test]
    fn front_and_owner_checks_match_protected_names() {
        assert!(front_refusal(Some(app("OTP Auth", "com.example.otp"))).is_some());
        let target = App { pid: 1, ..app("Safari", "com.apple.Safari") };
        assert!(owner_refusal(&target, Some(Some(42)), |_| false, |_| Some(app("2FAS", "com.example.twofas"))).is_some());
    }
}
