use super::*;
use question::{asking, held_back, question_answered, question_opens};

/// One test, because the answer is kept for the whole process.
#[test]
fn a_refused_version_waits_for_the_users_own_press() {
    assert!(held_back("0.3.200", true).is_none(), "nothing was refused");
    question_opens();
    assert!(asking() && matches!(held_back("0.3.200", false), Some(InstallOutcome::Busy { .. })), "nothing installs under the open question");
    question_answered("0.3.200", true);
    assert!(!asking() && held_back("0.3.200", true).is_none(), "a yes refuses nothing");

    question_opens();
    question_answered("0.3.200", false);
    assert!(!asking() && matches!(held_back("0.3.200", true), Some(InstallOutcome::Held)));
    assert!(matches!(held_back("0.3.99", true), Some(InstallOutcome::Held)), "nor does an older one install by itself");
    assert!(held_back("0.3.200", false).is_none(), "the user's own press");
    assert!(held_back("0.3.201", true).is_none() && held_back("0.4.0", true).is_none(), "a newer version");
}

/// The page can ask at any moment: the refusal is there before the question counts as closed, and
/// the install reads them in the other order.
#[test]
fn the_refusal_is_kept_before_the_question_closes() {
    let source = include_str!("../question.rs");
    let body = |name: &str| { let at = source.split_once(name).unwrap().1; at[..at.find("\n}\n").unwrap()].to_owned() };
    let answer = body("fn question_answered(");
    assert!(answer.find("REFUSED.lock()").unwrap() < answer.find("ASKING.store(false").unwrap());
    let held = body("fn held_back(");
    assert!(held.find("asking()").unwrap() < held.find("REFUSED.lock()").unwrap());
}

/// Both updaters, the page's and `page_fallback`'s, are built from this configuration.
#[test]
fn the_shipped_updater_requires_a_signed_version() {
    let config: Value = serde_json::from_str(include_str!("../../../tauri.conf.json")).unwrap();
    let updater: tauri_plugin_updater::Config = serde_json::from_value(config["plugins"]["updater"].clone()).unwrap();
    assert!(updater.require_signed_version);
}

/// A newer version that fails to download must leave the ready one installable.
#[test]
fn a_ready_download_is_freed_only_after_the_newer_one_is_complete() {
    let command = include_str!("../../app_updates.rs").split_once("pub async fn app_update_download(").unwrap().1;
    let command = &command[..command.find("\n}\n").unwrap()];
    assert!(command.find(".await?;").unwrap() < command.find("take::<Download>(old)").unwrap());
}
