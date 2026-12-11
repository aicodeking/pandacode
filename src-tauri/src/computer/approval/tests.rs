use super::*;
use crate::computer::{tests::recorder, PENDING_TESTS};

fn is_pending(id: &str) -> bool {
    pending().as_ref().is_some_and(|m| m.contains_key(id))
}

#[tokio::test]
async fn decisions_parse_and_session_grants_are_scoped() {
    // Turning computer use off clears grants: tests that touch them run one at a time.
    let _serial = PENDING_TESTS.lock().await;
    assert_eq!(Decision::parse("once"), Some(Decision::Once));
    assert_eq!(Decision::parse("always"), Some(Decision::Always));
    assert_eq!(Decision::parse("yes"), None);
    allow_session("s1", "com.apple.TextEdit", Scope::Act);
    assert!(session_allowed("s1", "com.apple.TextEdit", Scope::Act));
    assert!(session_allowed("s1", "com.apple.TextEdit", Scope::View), "act implies view");
    assert!(!session_allowed("s2", "com.apple.TextEdit", Scope::View));
    assert!(!session_allowed("s1", "com.apple.Safari", Scope::View));
    allow_session("s1", "com.apple.Notes", Scope::View);
    assert!(session_allowed("s1", "com.apple.Notes", Scope::View));
    assert!(!session_allowed("s1", "com.apple.Notes", Scope::Act), "view does not imply act");
    allow_session("s1", "com.apple.Notes", Scope::Act);
    allow_session("s1", "com.apple.Notes", Scope::View);
    assert!(session_allowed("s1", "com.apple.Notes", Scope::Act), "a later view grant does not narrow an act grant");
    assert_eq!(serde_json::to_value(Scope::View).unwrap(), "view");
    assert_eq!(serde_json::to_value(Scope::Act).unwrap(), "act");
}

#[tokio::test]
async fn concurrent_requests_for_one_app_share_a_prompt() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, _) = recorder();
    let (first, mut a, opened, expires) = join_for_test("coalesce", "com.apple.TextEdit", "TextEdit", &emit);
    let (second, mut b, again, same_expiry) = join_for_test("coalesce", "com.apple.TextEdit", "TextEdit", &emit);
    let (other, _c, other_opened, _) = join_for_test("coalesce-2", "com.apple.TextEdit", "TextEdit", &emit);
    assert!(opened && !again && other_opened);
    assert_eq!(first, second, "one prompt for the session and app");
    assert_eq!(expires, same_expiry, "a joined call ends with the prompt");
    assert_ne!(first, other, "another session asks on its own");
    deliver(take(&first).unwrap(), Decision::Session);
    assert_eq!(wait_for(&mut a, TIMEOUT, || false).await, Outcome::Answer(Decision::Session));
    assert_eq!(wait_for(&mut b, TIMEOUT, || false).await, Outcome::Answer(Decision::Session));
    assert!(take(&first).is_none(), "answered once");

    let (id, a, _, _) = join_for_test("coalesce-3", "com.apple.Safari", "Safari", &emit);
    let (_, b, _, _) = join_for_test("coalesce-3", "com.apple.Safari", "Safari", &emit);
    drop(a);
    assert!(!leave(&id), "one call still waits");
    drop(b);
    assert!(leave(&id), "the last one closes the prompt");
    assert!(take(&id).is_none());
    assert!(take(&other).is_some());
}

#[tokio::test]
async fn a_dropped_wait_closes_its_prompt_and_tells_the_window() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let joined = join("drop-test", "com.apple.Notes", Scope::Act, "Notes", TIMEOUT, &emit);
    let id = joined.id.clone();
    let mut waiting = Waiting { id: id.clone(), receiver: Some(joined.receiver), emit: emit.clone() };
    // The host's timeout or a cancel drops the tool call's future mid-wait.
    let call = async move { waiting.wait(joined.deadline, || false).await };
    assert!(tokio::time::timeout(Duration::from_millis(30), call).await.is_err(), "still waiting");
    assert!(!is_pending(&id), "the prompt is gone");
    assert_eq!(events.lock().unwrap().as_slice(), [(DONE.to_string(), json!({"id": id}))]);
}

#[tokio::test]
async fn a_stale_prompt_is_replaced_not_joined() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let (old, receiver, _, _) = join_for_test("stale-test", "com.apple.Maps", "Maps", &emit);
    drop(receiver); // its caller is gone, but no guard closed the prompt
    let (new, _receiver, opened, _) = join_for_test("stale-test", "com.apple.Maps", "Maps", &emit);
    assert!(opened && new != old, "a new prompt is shown");
    assert!(!is_pending(&old) && is_pending(&new));
    assert_eq!(events.lock().unwrap().as_slice(), [(DONE.to_string(), json!({"id": old}))]);
    take(&new);
    // Past its deadline with a call still on it: that call is not told the user denied.
    let expired = join("stale-test-2", "com.apple.Maps", Scope::Act, "Maps", Duration::ZERO, &emit);
    let mut waiting = expired.receiver;
    let fresh = join("stale-test-2", "com.apple.Maps", Scope::Act, "Maps", TIMEOUT, &emit);
    assert!(fresh.opened && fresh.id != expired.id);
    assert_eq!(wait_for(&mut waiting, TIMEOUT, || false).await, Outcome::Stopped, "closed unanswered: not done, not denied");
    take(&fresh.id);
}

#[tokio::test]
async fn an_answer_applies_its_grant_once_even_without_a_waiter() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let (id, receiver, _, _) = join_for_test("late-test", "com.apple.Music", "Music", &emit);
    drop(receiver); // the waiting call is giving up
    let saves = std::cell::Cell::new(0);
    answer_with(&emit, &id, Decision::Always, |bundle, _, scope| {
        saves.set(saves.get() + 1);
        assert_eq!((bundle, scope), ("com.apple.Music", Scope::Act));
        Ok(())
    })
    .unwrap();
    assert_eq!(saves.get(), 1, "always is saved once");
    assert!(session_allowed("late-test", "com.apple.Music", Scope::Act), "the grant is not lost");
    assert!(events.lock().unwrap().contains(&(DONE.to_string(), json!({"id": id}))));
    assert!(answer_with(&emit, &id, Decision::Once, |_, _, _| Ok(())).is_err(), "answered once");

    let (id, mut receiver, _, _) = join_for_test("late-test-2", "com.apple.Music", "Music", &emit);
    answer_with(&emit, &id, Decision::Session, |_, _, _| panic!("session is not saved")).unwrap();
    assert_eq!(receiver.try_recv(), Ok(Decision::Session));
    assert!(session_allowed("late-test-2", "com.apple.Music", Scope::Act));
}

#[tokio::test]
async fn a_failed_always_save_answers_before_the_prompt_closes() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let (id, mut receiver, _, _) = join_for_test("save-fail", "com.apple.Music", "Music", &emit);
    let error = answer_with(&emit, &id, Decision::Always, |_, _, _| Err("disk full".into())).unwrap_err();
    assert!(error.contains("disk full"), "{error}");
    assert_eq!(receiver.try_recv(), Ok(Decision::Always), "the decision still applies");
    assert!(session_allowed("save-fail", "com.apple.Music", Scope::Act));
    assert!(events.lock().unwrap().is_empty(), "no done event: the window keeps the prompt to show the error");
}

#[tokio::test]
async fn an_act_grant_answers_the_same_tasks_view_prompt() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let view = join("cover-test", "com.apple.Notes", Scope::View, "Notes", TIMEOUT, &emit);
    let other = join("cover-test-2", "com.apple.Notes", Scope::View, "Notes", TIMEOUT, &emit);
    let act = join("cover-test", "com.apple.Notes", Scope::Act, "Notes", TIMEOUT, &emit);
    let mut view_answer = view.receiver;
    answer_with(&emit, &act.id, Decision::Session, |_, _, _| Ok(())).unwrap();
    assert_eq!(view_answer.try_recv(), Ok(Decision::Session), "the view prompt is answered too");
    assert!(!is_pending(&view.id) && is_pending(&other.id), "another task's prompt still asks");
    assert!(events.lock().unwrap().contains(&(DONE.to_string(), json!({"id": view.id}))));
    let once = join("cover-test-3", "com.apple.Notes", Scope::View, "Notes", TIMEOUT, &emit);
    let act_once = join("cover-test-3", "com.apple.Notes", Scope::Act, "Notes", TIMEOUT, &emit);
    answer_with(&emit, &act_once.id, Decision::Once, |_, _, _| Ok(())).unwrap();
    assert!(is_pending(&once.id), "a one-time OK covers only its own call");
    take(&once.id);
    take(&other.id);
}

#[tokio::test]
async fn turning_off_ends_waits_as_not_done() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let never = || false;
    let call = gate_with(&emit, "off-gate", "com.apple.Notes", "Notes", None, Scope::Act, &never, Instant::now() + TIMEOUT, false, async { (None, "Agent".to_string()) });
    let off = async {
        while events.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        deny_all(&emit);
    };
    let (error, ()) = tokio::join!(call, off);
    assert_eq!(error.unwrap_err().outcome, crate::computer::activity::Outcome::NotDone, "not the user's deny");
}

#[test]
fn someone_is_present_only_with_recent_input_on_an_unlocked_screen() {
    assert!(present(0.0, false));
    assert!(present(299.9, false));
    assert!(!present(300.0, false), "5 minutes idle");
    assert!(!present(1.0, true), "screen locked");
    assert!(!present(f64::INFINITY, false));
}

#[tokio::test]
async fn turning_off_forgets_session_grants() {
    let _serial = PENDING_TESTS.lock().await;
    allow_session("clear-test", "com.apple.TextEdit", Scope::Act);
    clear_sessions();
    assert!(!session_allowed("clear-test", "com.apple.TextEdit", Scope::View));
}

#[tokio::test]
async fn a_grant_without_anyone_present_still_asks() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let labels = async { (Some("Nightly".to_string()), "Claude Code".to_string()) };
    let never = || false;
    let later = Instant::now() + TIMEOUT;
    assert!(gate_with(&emit, "presence-test", "com.apple.Notes", "Notes", None, Scope::Act, &never, later, true, labels).await.is_ok(), "granted and present: no prompt");
    assert!(events.lock().unwrap().is_empty());

    // Granted but nobody at the Mac: the normal prompt shows and the call waits on it.
    let labels = async { (Some("Nightly".to_string()), "Claude Code".to_string()) };
    let call = gate_with(&emit, "presence-test", "com.apple.Notes", "Notes", None, Scope::View, &never, later, false, labels);
    assert!(tokio::time::timeout(Duration::from_millis(60), call).await.is_err(), "waits for an answer instead of Ok");
    {
        let events = events.lock().unwrap();
        let (event, payload) = &events[0];
        assert_eq!(event, "computer-approval");
        assert_eq!((payload["app"].as_str(), payload["agent"].as_str(), payload["taskTitle"].as_str(), payload["scope"].as_str()), (Some("Notes"), Some("Claude Code"), Some("Nightly"), Some("view")));
        assert_eq!(events[1], (DONE.to_string(), json!({"id": payload["id"]})), "the dropped call closed its prompt");
    }

    // A stop ends the wait as a denial.
    let stopped = || true;
    let error = gate_with(&emit, "presence-test-2", "com.apple.Notes", "Notes", None, Scope::Act, &stopped, later, false, async { (None, "Agent".to_string()) }).await.unwrap_err();
    assert_eq!(error.outcome, crate::computer::activity::Outcome::NotDone, "a stop is not a denial");
    assert!(error.message.contains("Stopped while waiting for the user's OK to use Notes"), "{error:?}");
}

#[tokio::test]
async fn a_stop_after_the_call_arrived_refuses_without_a_prompt() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    // The generation is read when the call arrives; the hotkey is pressed before the gate.
    let generation = crate::computer::stop_generation();
    crate::computer::stop_all();
    let stopped = || crate::computer::stop_generation() != generation;
    let error = gate_with(&emit, "race-gate", "com.apple.Notes", "Notes", None, Scope::Act, &stopped, Instant::now() + TIMEOUT, true, async { (None, "Agent".to_string()) }).await.unwrap_err();
    assert_eq!(error.outcome, crate::computer::activity::Outcome::NotDone);
    assert!(events.lock().unwrap().is_empty(), "no prompt was shown");
}

#[tokio::test]
async fn the_wait_ends_with_the_calls_deadline() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let never = || false;
    let soon = Instant::now() + Duration::from_millis(50);
    let error = gate_with(&emit, "deadline-gate", "com.apple.Notes", "Notes", None, Scope::Act, &never, soon, false, async { (None, "Agent".to_string()) }).await.unwrap_err();
    assert_eq!(error.outcome, crate::computer::activity::Outcome::NotDone, "the call's deadline is not a denial");
    assert!(error.message.starts_with("Not done: ") && error.message.contains("ran out of time"), "{error:?}");
    let events = events.lock().unwrap();
    let expires = events[0].1["expiresAt"].as_u64().unwrap();
    assert!(expires <= crate::computer::expires_at(Duration::from_secs(1)), "the prompt says it ends with the call, not in 120 s");
}

#[tokio::test]
async fn only_the_users_deny_is_denied() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let never = || false;
    let later = Instant::now() + TIMEOUT;
    let call = gate_with(&emit, "deny-test", "com.apple.Notes", "Notes", None, Scope::Act, &never, later, false, async { (None, "Agent".to_string()) });
    let answer = async {
        loop {
            let id = events.lock().unwrap().first().map(|(_, payload)| payload["id"].as_str().unwrap().to_string());
            if let Some(id) = id {
                return answer_with(&emit, &id, Decision::Deny, |_, _, _| Ok(()));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let (error, answered) = tokio::join!(call, answer);
    answered.unwrap();
    let error = error.unwrap_err();
    assert_eq!(error.outcome, crate::computer::activity::Outcome::Denied);
    assert!(error.message.contains("did not allow driving Notes"), "{error:?}");
}

#[tokio::test]
async fn a_call_dropped_during_the_label_lookup_leaves_the_joiner_a_visible_prompt() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let never = || false;
    let later = Instant::now() + TIMEOUT;
    // The first call's lookup never ends: it is dropped mid-lookup by the host's timeout.
    let first = gate_with(&emit, "race-label", "com.apple.Notes", "Notes", None, Scope::Act, &never, later, false, std::future::pending());
    let second = gate_with(&emit, "race-label", "com.apple.Notes", "Notes", None, Scope::Act, &never, later, false, async { (None, "Agent".to_string()) });
    let both = async { tokio::join!(first, second) };
    assert!(tokio::time::timeout(Duration::from_millis(60), both).await.is_err(), "the second call waits on its prompt");
    let events = events.lock().unwrap();
    assert_eq!(events[0].0, "computer-approval", "the call left waiting has a prompt on screen: {events:?}");
    assert_eq!(events.iter().filter(|(event, _)| event == "computer-approval").count(), 1);
}

#[tokio::test]
async fn after_a_stop_an_always_grant_asks_again_in_a_later_turn() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    // "Always" for TextEdit also grants the task for the session.
    let (id, _receiver, _, _) = join_for_test("latch-test", "com.apple.TextEdit", "TextEdit", &emit);
    answer_with(&emit, &id, Decision::Always, |_, _, _| Ok(())).unwrap();
    crate::computer::STOPPED_SINCE.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(granted_now("latch-test", "com.apple.TextEdit", Scope::View), "granted before the stop");
    crate::computer::stop_all();
    // A turn that starts after the stop: a fresh host, a fresh generation.
    let generation = crate::computer::stop_generation();
    let stopped = || crate::computer::stop_generation() != generation;
    let skip = granted_now("latch-test", "com.apple.TextEdit", Scope::View);
    assert!(!skip, "the stop latches until computer use is turned on again");
    events.lock().unwrap().clear();
    let call = gate_with(&emit, "latch-test", "com.apple.TextEdit", "TextEdit", None, Scope::View, &stopped, Instant::now() + TIMEOUT, skip, async { (None, "Agent".to_string()) });
    assert!(tokio::time::timeout(Duration::from_millis(60), call).await.is_err(), "the snapshot waits on a prompt instead of passing");
    assert_eq!(events.lock().unwrap()[0].0, "computer-approval");
    crate::computer::STOPPED_SINCE.store(false, std::sync::atomic::Ordering::SeqCst);
    clear_sessions();
}

#[tokio::test]
async fn a_grant_made_after_a_stop_skips_the_next_prompt() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    allow_session("after-stop", "com.apple.Notes", Scope::Act);
    crate::computer::stop_all();
    assert!(!granted_now("after-stop", "com.apple.Notes", Scope::Act), "a task grant from before the stop is gone");
    let never = || false;
    let call = gate_with(&emit, "after-stop", "com.apple.Notes", "Notes", None, Scope::Act, &never, Instant::now() + TIMEOUT, false, async { (None, "Agent".to_string()) });
    let answer = async {
        loop {
            let prompt = events.lock().unwrap().first().map(|(_, payload)| payload.clone());
            if let Some(prompt) = prompt {
                assert_eq!(prompt["afterStop"], true, "the window is told the prompt comes after a stop");
                return answer_with(&emit, prompt["id"].as_str().unwrap(), Decision::Session, |_, _, _| Ok(()));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let (allowed, answered) = tokio::join!(call, answer);
    answered.unwrap();
    allowed.unwrap();
    assert!(granted_now("after-stop", "com.apple.Notes", Scope::Act), "'Allow for this task' given after the stop is honored");
    crate::computer::STOPPED_SINCE.store(false, std::sync::atomic::Ordering::SeqCst);
    clear_sessions();
}

#[tokio::test]
async fn a_read_only_deny_says_reading() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let never = || false;
    let call = gate_with(&emit, "view-deny", "com.apple.Notes", "Notes", None, Scope::View, &never, Instant::now() + TIMEOUT, false, async { (None, "Agent".to_string()) });
    let answer = async {
        loop {
            let id = events.lock().unwrap().first().map(|(_, payload)| payload["id"].as_str().unwrap().to_string());
            if let Some(id) = id {
                return answer_with(&emit, &id, Decision::Deny, |_, _, _| Ok(()));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let (error, answered) = tokio::join!(call, answer);
    answered.unwrap();
    assert_eq!(error.unwrap_err().message, "Denied: The user did not allow reading Notes. Do not retry it without asking.");
}

#[tokio::test]
async fn an_always_answer_announces_the_change_before_the_prompt_closes() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let (id, _receiver, _, _) = join_for_test("order-test", "com.apple.Notes", "Notes", &emit);
    // What `answer` passes: `allow_always`, which saves and then emits computer-changed.
    answer_with(&emit, &id, Decision::Always, |_, _, _| {
        emit("computer-changed", serde_json::Value::Null);
        Ok(())
    })
    .unwrap();
    let names: Vec<String> = events.lock().unwrap().iter().map(|(event, _)| event.clone()).collect();
    assert_eq!(names, ["computer-changed", DONE], "the window refreshes the list before the prompt settles");
    clear_sessions();
}

#[tokio::test]
async fn a_call_joining_a_prompt_cut_short_asks_again_with_its_own_time() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let never = || false;
    // The opener has 80 ms left; the joiner has the full time.
    let first = gate_with(&emit, "short-join", "com.apple.Notes", "Notes", None, Scope::Act, &never, Instant::now() + Duration::from_millis(80), false, async { (None, "Agent".to_string()) });
    let second = async {
        tokio::time::sleep(Duration::from_millis(10)).await;
        gate_with(&emit, "short-join", "com.apple.Notes", "Notes", None, Scope::Act, &never, Instant::now() + TIMEOUT, false, async { (None, "Agent".to_string()) }).await
    };
    let answer = async {
        loop {
            let prompts: Vec<serde_json::Value> = events.lock().unwrap().iter().filter(|(event, _)| event == "computer-approval").map(|(_, payload)| payload.clone()).collect();
            if prompts.len() == 2 {
                assert!(prompts[1]["expiresAt"].as_u64() > prompts[0]["expiresAt"].as_u64(), "the second prompt carries the joiner's time");
                let id = prompts[1]["id"].as_str().unwrap().to_string();
                return answer_with(&emit, &id, Decision::Once, |_, _, _| Ok(()));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let (first, second, answered) = tokio::join!(first, second, answer);
    answered.unwrap();
    assert_eq!(first.unwrap_err().outcome, crate::computer::activity::Outcome::NotDone, "the opener ends with its own deadline");
    assert!(second.is_ok(), "the joiner kept waiting on a prompt the user could see, and got the answer");
}

#[tokio::test]
async fn waits_end_on_answer_timeout_or_stop() {
    let (sender, mut receiver) = oneshot::channel();
    sender.send(Decision::Session).unwrap();
    assert_eq!(wait_for(&mut receiver, TIMEOUT, || false).await, Outcome::Answer(Decision::Session));
    let (_sender, mut receiver) = oneshot::channel::<Decision>();
    assert_eq!(wait_for(&mut receiver, Duration::ZERO, || false).await, Outcome::TimedOut);
    assert_eq!(wait_for(&mut receiver, TIMEOUT, || true).await, Outcome::Stopped);
    let (sender, mut receiver) = oneshot::channel::<Decision>();
    drop(sender);
    assert_eq!(wait_for(&mut receiver, TIMEOUT, || false).await, Outcome::Stopped);
}

#[tokio::test]
async fn an_answer_after_a_stop_grants_nothing_past_its_call() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    // The prompt opened; the user stops; the click lands right after.
    let (id, mut receiver, _, _) = join_for_test("stop-race", "com.apple.Notes", "Notes", &emit);
    crate::computer::stop_all();
    let saves = std::cell::Cell::new(0);
    answer_with(&emit, &id, Decision::Session, |_, _, _| Ok(())).unwrap();
    assert_eq!(receiver.try_recv(), Ok(Decision::Once), "counted once");
    assert!(!session_allowed("stop-race", "com.apple.Notes", Scope::View), "no session grant survives the stop");
    let (id, _receiver, _, _) = join_for_test("stop-race-2", "com.apple.Notes", "Notes", &emit);
    crate::computer::stop_all();
    answer_with(&emit, &id, Decision::Always, |_, _, _| {
        saves.set(saves.get() + 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(saves.get(), 0, "always is not saved");
    assert!(!session_allowed("stop-race-2", "com.apple.Notes", Scope::View));
    // A prompt opened before the stop is not joined by a call after it.
    let (old, _old_receiver, _, _) = join_for_test("stop-race-3", "com.apple.Notes", "Notes", &emit);
    crate::computer::stop_all();
    let (new, _new_receiver, opened, _) = join_for_test("stop-race-3", "com.apple.Notes", "Notes", &emit);
    assert!(opened && new != old);
    assert!(events.lock().unwrap().contains(&(DONE.to_string(), json!({"id": old}))));
    take(&new);
    crate::computer::STOPPED_SINCE.store(false, std::sync::atomic::Ordering::SeqCst);
    clear_sessions();
}

#[tokio::test]
async fn a_stop_while_a_session_grant_is_made_takes_it_back() {
    let _serial = PENDING_TESTS.lock().await;
    let pending = |session: &str| Pending { senders: Vec::new(), session: session.into(), bundle_id: "com.apple.Notes".into(), scope: Scope::Act, name: "Notes".into(), deadline: Instant::now() + TIMEOUT, expires_at: 0, generation: crate::computer::stop_generation(), shown: None };
    // The answer passed the generation check; the stop lands as the grant goes in.
    grant_session(&pending("race-test"), crate::computer::stop_all);
    assert!(!granted_for_test("race-test", "com.apple.Notes"), "no grant from before the stop survives it");
    grant_session(&pending("race-ok"), || {});
    assert!(granted_for_test("race-ok", "com.apple.Notes"), "without a stop the grant stays");
    crate::computer::STOPPED_SINCE.store(false, std::sync::atomic::Ordering::SeqCst);
    clear_sessions();
}

#[test]
fn a_stated_purpose_is_cleaned_and_capped() {
    assert_eq!(purpose(None), None);
    assert_eq!(purpose(Some(" \n\t\u{7}")), None, "only whitespace and controls");
    assert_eq!(purpose(Some("  Save\nthe\u{0}draft\u{202E}now  ")).as_deref(), Some("Save the draft now"), "controls and bidi become one space");
    assert_eq!(purpose(Some("<b>x</b>")).as_deref(), Some("<b>x</b>"), "markup is kept: the window escapes it");
    let long = "é".repeat(200);
    assert_eq!(purpose(Some(&long)).unwrap().chars().count(), MAX_PURPOSE, "characters, not bytes");
}

#[tokio::test]
async fn the_prompt_carries_the_stated_purpose() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let never = || false;
    let call = gate_with(&emit, "purpose-test", "com.apple.Notes", "Notes", Some("Save the draft"), Scope::Act, &never, Instant::now() + TIMEOUT, false, async { (None, "Agent".to_string()) });
    assert!(tokio::time::timeout(Duration::from_millis(60), call).await.is_err());
    assert_eq!(events.lock().unwrap()[0].1["purpose"], "Save the draft");
}

#[tokio::test]
async fn the_prompt_carries_the_bundle_id_and_a_cleaned_app_name() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let never = || false;
    let call = gate_with(&emit, "name-test", "com.example.spoof", "Notes\u{202E}txt.exe\u{200B}", None, Scope::Act, &never, Instant::now() + TIMEOUT, false, async { (None, "Agent".to_string()) });
    assert!(tokio::time::timeout(Duration::from_millis(60), call).await.is_err());
    let call = gate_with(&emit, "name-test-2", "com.example.blank", "\u{2066}\u{FEFF}", None, Scope::Act, &never, Instant::now() + TIMEOUT, false, async { (None, "Agent".to_string()) });
    assert!(tokio::time::timeout(Duration::from_millis(60), call).await.is_err());
    let events = events.lock().unwrap();
    let shown: Vec<_> = events.iter().filter(|(event, _)| event == "computer-approval").map(|(_, p)| (p["app"].clone(), p["bundleId"].clone())).collect();
    assert_eq!(shown, [(json!("Notes txt.exe"), json!("com.example.spoof")), (json!("com.example.blank"), json!("com.example.blank"))], "a name with nothing left shows the bundle id");
}

#[test]
fn the_task_title_is_cleaned_and_capped_for_the_prompt() {
    assert_eq!(shown_title("Fix\u{202E}lmth.exe\u{200B}\n the  login").as_deref(), Some("Fix lmth.exe the login"));
    assert_eq!(shown_title(&"t".repeat(500)).map(|t| t.chars().count()), Some(MAX_TITLE));
    assert_eq!(shown_title("\u{202E}\u{FEFF} "), None, "nothing left: no title");
}

#[tokio::test]
async fn an_open_prompt_is_listed_for_a_reloaded_window_until_answered_or_timed_out() {
    let _serial = PENDING_TESTS.lock().await;
    let (emit, events) = recorder();
    let never = || false;
    let listed = |id: &str| shown().iter().any(|p| p["id"] == id);
    // Answered: listed with the event's payload while open, gone after.
    let call = gate_with(&emit, "replay-answer", "com.apple.Safari", "Safari", None, Scope::Act, &never, Instant::now() + TIMEOUT, false, async { (None, "Agent".to_string()) });
    let answering = async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        let event = events.lock().unwrap()[0].1.clone();
        let id = event["id"].as_str().unwrap().to_string();
        assert_eq!(shown().into_iter().find(|p| p["id"] == id.as_str()), Some(event), "the same payload as the event");
        answer_with(&emit, &id, Decision::Once, |_, _, _| Ok(())).unwrap();
        id
    };
    let (outcome, id) = tokio::join!(call, answering);
    assert!(outcome.is_ok());
    assert!(!listed(&id), "answered: no longer listed");
    // Timed out: gone once the wait ends.
    events.lock().unwrap().clear();
    let call = gate_with(&emit, "replay-timeout", "com.apple.Safari", "Safari", None, Scope::Act, &never, Instant::now() + Duration::from_millis(40), false, async { (None, "Agent".to_string()) });
    let watching = async {
        tokio::time::sleep(Duration::from_millis(15)).await;
        let id = events.lock().unwrap()[0].1["id"].as_str().unwrap().to_string();
        assert!(listed(&id), "listed while open");
        id
    };
    let (outcome, id) = tokio::join!(call, watching);
    assert!(outcome.is_err());
    assert!(!listed(&id), "timed out: no longer listed");
}
