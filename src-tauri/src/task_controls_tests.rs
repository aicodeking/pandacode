//! Plan mode changes between turns: a running Codex process keeps the tool gates it launched
//! with, so `set_task_preference` refuses to turn Plan on or off for it (`PLAN_WHILE_RUNNING`).
use super::*;

fn plan(enabled: bool) -> TaskPreference {
    TaskPreference::Plan { enabled }
}

#[test]
fn plan_mode_waits_for_the_agent_to_stop_while_speed_stays_live() {
    for request in [plan(true), plan(false)] {
        let error = plan_toggle_while_running(true, &request).err().unwrap();
        assert_eq!(error, PLAN_WHILE_RUNNING, "on or off, a running agent keeps the mode it launched with");
        assert!(error.contains("Stop the agent"), "the message names what to do: {error}");
        assert!(plan_toggle_while_running(false, &request).is_ok(), "an idle task changes between turns");
    }
    for request in [TaskPreference::Fast { enabled: true }, TaskPreference::Fast { enabled: false }, TaskPreference::Speed { tier: Some("fast".into()) }, TaskPreference::Speed { tier: None }] {
        assert!(plan_toggle_while_running(true, &request).is_ok(), "nothing in a launch reads the speed");
        assert!(plan_toggle_while_running(false, &request).is_ok());
    }
}

/// The refusal stands between reading whether the agent runs and anything the command changes:
/// a running task's Plan toggle never reaches Codex (`live_request`) or the saved settings
/// (`save_preference`), so the task cannot read Plan while its tools still allow what Plan refuses.
#[test]
fn a_running_tasks_plan_toggle_changes_neither_codex_nor_the_saved_settings() {
    let source = include_str!("task_controls.rs").replace("\r\n", "\n");
    let body = &source[source.find("fn set_task_preference(").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let position = |needle: &str| body.find(needle).unwrap_or_else(|| panic!("{needle} is in set_task_preference"));
    let refused = position("plan_toggle_while_running(running, &request)?");
    assert!(position(".contains_key(&session_id)") < refused, "the agent is known to run first");
    assert!(refused < position("live_request("), "refused before Codex is told");
    assert!(refused < position("save_preference("), "refused before anything is saved");
    assert!(refused < position("TaskLease::acquire("), "a running task takes no lease");
}
