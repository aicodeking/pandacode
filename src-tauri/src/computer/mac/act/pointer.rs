//! Pointer actions for an `act` batch: click (an Accessibility press first), drag, scroll and
//! hover, and the agent cursor that shows them.
use super::concealed;
use super::{Down, Run};
use crate::computer::actions::{described_refused, modifier_flags, Button, PasteChecks, Target as Place};
use crate::computer::activity::Failure;
use crate::computer::mac::{
    ax::{Described, Element, Performed},
    capture, input,
};

impl Run<'_> {
    /// Moves the agent cursor to a screen point, when the user can see the target there.
    pub(super) fn pointer(&self, x: f64, y: f64) {
        let mut cached = self.windows.borrow_mut();
        if capture::visible_in(cached.get_or_insert_with(capture::on_screen), self.pid(), (x, y)) {
            (self.point)(x, y);
        }
    }

    /// The agent cursor after an Accessibility press, from one window list taken after it.
    /// The list is handed on to the settle read only when it shows one of the app's menus
    /// (the press opened it): with none, a menu that opens a moment later must not be missed,
    /// so the read lists again. True when the list is handed on.
    fn pointer_after_press(&self, center: Option<(f64, f64)>) -> bool {
        let Some((x, y)) = center else { return false };
        let shown = capture::on_screen();
        if capture::visible_in(&shown, self.pid(), (x, y)) {
            (self.point)(x, y);
        }
        let keep = capture::menu_open(&capture::owned(&shown, self.pid()));
        if keep {
            self.windows.replace(Some(shown));
        }
        keep
    }

    /// A click (with the batch's `held` modifiers too); with whether the window list it
    /// leaves is current after it (`pointer_after_press`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn click(&self, reference: &Option<String>, x: Option<f64>, y: Option<f64>, button: Button, count: u8, modifiers: &[String], held: u64) -> Result<(String, bool), Failure> {
        // An Accessibility press cannot carry modifiers: with them the click is synthetic.
        let flags = modifier_flags(modifiers)? | held;
        if let Some(r) = reference {
            // Two AX calls past the ref's checks: role, names and frame in one batched read,
            // and the action itself. An element that does not answer is not pressed.
            let element = self.element(r)?;
            let described = element.describe().ok_or_else(|| Failure::from(format!("{r} did not answer Accessibility, so it was not clicked; take a new snapshot.")))?;
            self.described_allowed(&element, &described)?;
            let center = described.frame.map(|[x, y, w, h]| (x + w / 2.0, y + h / 2.0));
            let wanted = match (button, count, flags) {
                (Button::Left, 1, 0) => Some("AXPress"),
                (Button::Right, 1, 0) => Some("AXShowMenu"),
                _ => None,
            };
            // Elements without a frame (collapsed menus) can still be pressed.
            if let Some(action) = wanted {
                let done = element.try_perform_quick(action)?;
                if done != Performed::Unsupported {
                    let kept = self.pointer_after_press(center);
                    return Ok((format!("{action} {r}{}", done.note()), kept));
                }
            }
            let (sx, sy) = center.ok_or_else(|| format!("{r} has no position on screen."))?;
            // The point may be covered by one of the app's menus: `window_at` checks it.
            let window = self.window_at((sx, sy))?;
            self.pointer(sx, sy);
            input::click(self.pid(), &window, sx, sy, button, count, flags)?;
            return Ok((format!("clicked ({count}) {r} at {},{}{}", sx.round(), sy.round(), held_names(modifiers)), false));
        }
        let (sx, sy) = self.place(reference, x, y)?;
        let window = self.window_at((sx, sy))?;
        self.pointer(sx, sy);
        input::click(self.pid(), &window, sx, sy, button, count, flags)?;
        Ok((format!("clicked ({}) at {},{}{}", count, sx.round(), sy.round(), held_names(modifiers)), false))
    }

    /// `menu_item_allowed` from the click's batched read (`Element::describe`): the same
    /// refusals, with no further read unless the element is a menu item.
    fn described_allowed(&self, element: &Element, described: &Described) -> Result<(), Failure> {
        let secure = || self.focused_secure();
        let named = || (if described.title.is_empty() { described.description.clone() } else { described.title.clone() }, described.identifier.clone());
        described_refused(element, described.role.clone(), named, &PasteChecks { clipboard_concealed: &concealed, focused_secure: &secure }).map_or(Ok(()), |reason| Err(Failure::refused(reason)))
    }

    /// A drag through `points` with `button`. Every point has a press's checks
    /// (`press_point`: on one of the app's windows, a ref not a refused menu item), and no other
    /// app's window may cover the last one, where the drop lands. Events go to the first
    /// point's window.
    pub(super) fn drag(&self, points: &[Place], button: Button, modifiers: &[String], held: u64) -> Result<String, Failure> {
        let flags = modifier_flags(modifiers)? | held;
        let mut path = Vec::with_capacity(points.len());
        let mut window = None;
        for point in points {
            let (at, under) = self.press_point(&point.reference, point.x, point.y)?;
            window.get_or_insert(under);
            path.push(at);
        }
        let (Some(window), Some(&start), Some(&end)) = (window, path.first(), path.last()) else { return Err("A drag needs points.".into()) };
        self.drop_allowed(end, "The drag would end", "Nothing was sent.")?;
        self.pointer(start.0, start.1);
        input::drag(self.pid(), &window, &path, button, flags)?;
        self.pointer(end.0, end.1);
        Ok(format!("dragged{}", held_names(modifiers)))
    }

    pub(super) fn scroll(&self, reference: &Option<String>, x: Option<f64>, y: Option<f64>, (dx, dy): (f64, f64), modifiers: &[String], held: u64) -> Result<String, Failure> {
        let flags = modifier_flags(modifiers)? | held;
        let (sx, sy) = self.place(reference, x, y)?;
        let window = self.window_at((sx, sy))?;
        self.pointer(sx, sy);
        Ok(input::scroll(self.pid(), &window, sx, sy, dx, dy, flags).map(|()| format!("scrolled {dx},{dy}{}", held_names(modifiers)))?)
    }

    /// A pointer move; while a button is down (`mouse_down`) it drags that button there.
    pub(super) fn hover(&self, reference: &Option<String>, x: Option<f64>, y: Option<f64>, down: &Down) -> Result<String, Failure> {
        let (sx, sy) = self.place(reference, x, y)?;
        let window = self.window_at((sx, sy))?;
        self.pointer(sx, sy);
        let pressed = down.buttons.borrow().last().copied();
        let Some(press) = pressed else {
            return Ok(input::hover(self.pid(), &window, sx, sy, down.flags()).map(|()| format!("hovered at {},{}", sx.round(), sy.round()))?);
        };
        input::drag_to(self.pid(), &press.window, press.now, (sx, sy), press.button, down.flags())?;
        down.buttons.borrow_mut().iter_mut().for_each(|p| p.now = (sx, sy));
        Ok(format!("moved {:?} to {},{}", press.button, sx.round(), sy.round()).to_lowercase())
    }
}

/// " holding cmd+shift" for a report, or nothing.
fn held_names(modifiers: &[String]) -> String {
    if modifiers.is_empty() { String::new() } else { format!(" holding {}", modifiers.join("+")) }
}
