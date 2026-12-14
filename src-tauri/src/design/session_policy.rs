//! Which design tools a turn is offered, by who drives the thread.
//!
//! Policy (pinned by the tests below):
//! - Cloud turns get none: their checkout is on another machine.
//! - Chat threads (a scratch chat folder, not a project) get none: there is no project
//!   whose designs they could be working on.
//! - Bot threads run unattended from a chat channel, so Design is not offered by default:
//!   the design tools are mounted only when the bot's checkout already has a design folder
//!   (`.pandacode/design`, the project explicitly uses Design). Even then a bot below Full
//!   access gets only the read tools, and not `pandacode_design_screenshot` (each call is an
//!   offline Chrome render holding one of the shared render slots), like other cross-thread
//!   actions a non-Full bot cannot take (`agent_tools::allow_cross_thread_team`), and a Full
//!   bot's write tools stay in the host's approval set (`with_design` adds `MUTATING_TOOLS`
//!   to it), as for every thread. The folder probe never follows a link at any component
//!   (`has_design_folder`), so a linked `.pandacode` does not count.
//! - A bot's team workers are bot threads too: the owner is looked up through the team lead
//!   they report to (`bots::owner_through_team`), so they get the bot's gating and its
//!   always-ask design writes (`providers::host_tools::asks_in_full_mode`).
//! - Fail closed: when the thread's bot owner cannot be looked up (a poisoned store lock, a
//!   database error, an unreadable team chain), the thread may be a bot's, so it gets no
//!   design tools at all.
//! - Every other thread gets them all, read-only for read-only team workers.

/// The design tools a turn is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DesignTools {
    None,
    ReadOnly,
    /// The read tools without `pandacode_design_screenshot`: bot threads below Full.
    ReadOnlyWithoutScreenshots,
    Full,
}

impl DesignTools {
    /// Whether the write tools (write, patch, resolve, system writes) are withheld.
    pub(crate) fn read_only(self) -> bool {
        self != Self::Full
    }

    /// Whether `pandacode_design_screenshot` is offered.
    pub(crate) fn screenshots(self) -> bool {
        matches!(self, Self::ReadOnly | Self::Full)
    }
}

/// Who drives the thread a turn runs for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DesignSession<'a> {
    pub(crate) cloud: bool,
    pub(crate) chat: bool,
    /// The owning bot's mode (`"full"`, `"ask"`, …), when a bot owns the thread.
    pub(crate) bot_mode: Option<&'a str>,
    /// The bot-owner lookup failed, so whether a bot drives the thread is unknown.
    pub(crate) owner_unknown: bool,
    /// Whether the checkout already has a design folder.
    pub(crate) has_design: bool,
    pub(crate) read_only_worker: bool,
}

pub(crate) fn design_tools_for(session: DesignSession<'_>) -> DesignTools {
    if session.cloud || session.chat || session.owner_unknown {
        return DesignTools::None;
    }
    let read_only = match session.bot_mode {
        Some(_) if !session.has_design => return DesignTools::None,
        Some(mode) if mode != "full" => return DesignTools::ReadOnlyWithoutScreenshots,
        Some(_) => session.read_only_worker,
        None => session.read_only_worker,
    };
    if read_only {
        DesignTools::ReadOnly
    } else {
        DesignTools::Full
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> DesignSession<'static> {
        DesignSession {
            cloud: false,
            chat: false,
            bot_mode: None,
            owner_unknown: false,
            has_design: false,
            read_only_worker: false,
        }
    }

    #[test]
    fn ordinary_threads_get_every_design_tool() {
        assert_eq!(design_tools_for(session()), DesignTools::Full);
        let worker = DesignSession { read_only_worker: true, ..session() };
        assert_eq!(design_tools_for(worker), DesignTools::ReadOnly);
    }

    #[test]
    fn cloud_and_chat_threads_get_no_design_tools() {
        for has_design in [false, true] {
            let cloud = DesignSession { cloud: true, has_design, ..session() };
            let chat = DesignSession { chat: true, has_design, ..session() };
            assert_eq!(design_tools_for(cloud), DesignTools::None);
            assert_eq!(design_tools_for(chat), DesignTools::None);
        }
    }

    #[test]
    fn bot_threads_get_design_tools_only_in_a_project_that_uses_design() {
        for mode in ["full", "ask", "auto", "plan"] {
            let bot = DesignSession { bot_mode: Some(mode), ..session() };
            assert_eq!(design_tools_for(bot), DesignTools::None, "{mode}");
        }
        let full = DesignSession { bot_mode: Some("full"), has_design: true, ..session() };
        assert_eq!(design_tools_for(full), DesignTools::Full);
        for mode in ["ask", "auto", "plan", ""] {
            let bot = DesignSession { bot_mode: Some(mode), has_design: true, ..session() };
            let tools = design_tools_for(bot);
            assert_eq!(tools, DesignTools::ReadOnlyWithoutScreenshots, "{mode}");
            // Below Full a bot gets neither the write tools nor screenshot renders.
            assert!(tools.read_only() && !tools.screenshots(), "{mode}");
        }
        assert!(DesignTools::Full.screenshots() && !DesignTools::Full.read_only());
        assert!(DesignTools::ReadOnly.screenshots() && DesignTools::ReadOnly.read_only());
    }

    #[test]
    fn a_failed_bot_owner_lookup_gets_no_design_tools() {
        // The thread may be a bot's: fail closed rather than treat it as an ordinary
        // thread with every tool, whatever else is known about it.
        for has_design in [false, true] {
            for read_only_worker in [false, true] {
                let unknown = DesignSession {
                    owner_unknown: true,
                    has_design,
                    read_only_worker,
                    ..session()
                };
                assert_eq!(design_tools_for(unknown), DesignTools::None);
            }
        }
    }
}
