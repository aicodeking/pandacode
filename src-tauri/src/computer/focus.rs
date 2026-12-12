//! Focus guard: an app the agent drives in the background sometimes comes to the front by
//! itself (a launch, a dialog). Then the user's app is put back, at most `MAX_RESTORES`
//! times per session. Pure decisions; the macOS side reads and changes the front app.
use std::{collections::HashMap, sync::Mutex};

/// After this many restores in one session, an app that keeps coming forward stays in front.
pub const MAX_RESTORES: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Keep,
    /// The user moved to another app: it is the one to put back from now on.
    Adopt,
    Restore,
}

/// What to do when `front` is in front after an action on `target`, `previous` being the
/// user's app. `user_switched`: the user clicked or held Command just now, so a change of
/// front app is theirs.
pub fn decide(previous: Option<i32>, front: Option<i32>, target: i32, user_switched: bool, restores: u32) -> Move {
    let Some(front) = front.filter(|front| Some(*front) != previous) else { return Move::Keep };
    if front != target || previous.is_none() || user_switched {
        return Move::Adopt;
    }
    if restores < MAX_RESTORES { Move::Restore } else { Move::Adopt }
}

static RESTORES: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);

pub fn restores(session: &str) -> u32 {
    RESTORES.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|map| map.get(session).copied()).unwrap_or(0)
}
pub fn count_restore(session: &str) {
    let mut guard = RESTORES.lock().unwrap_or_else(|p| p.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    if map.len() >= 4096 {
        map.clear();
    }
    *map.entry(session.to_string()).or_insert(0) += 1;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_only_when_the_target_took_the_front_by_itself() {
        let (user, target, other) = (1, 2, 3);
        assert_eq!(decide(Some(user), Some(user), target, false, 0), Move::Keep);
        assert_eq!(decide(Some(user), None, target, false, 0), Move::Keep);
        assert_eq!(decide(Some(user), Some(target), target, false, 0), Move::Restore);
        assert_eq!(decide(Some(user), Some(target), target, true, 0), Move::Adopt, "the user switched to it");
        assert_eq!(decide(Some(user), Some(other), target, false, 0), Move::Adopt, "another app: the user's doing");
        assert_eq!(decide(None, Some(target), target, false, 0), Move::Adopt);
        assert_eq!(decide(Some(user), Some(target), target, false, MAX_RESTORES), Move::Adopt, "capped per session");
        assert_eq!(restores("focus-test"), 0);
        count_restore("focus-test");
        count_restore("focus-test");
        assert_eq!((restores("focus-test"), restores("focus-other")), (2, 0));
    }
}
