//! Tests of `run`: stops, deadlines, busy edges, handoff results, and live TextEdit runs.
use super::*;
use std::time::Duration;

fn stop(generation: u64, deadline: Instant) -> Stop {
    Stop { task: Arc::new(AtomicBool::new(false)), dropped: Arc::new(AtomicBool::new(false)), generation, takeover: crate::computer::takeover::generation(), bundle: Default::default(), deadline }
}

#[test]
fn a_call_stops_working_before_its_host_gives_up() {
    // Another test's stop hotkey would move the generation under `running`.
    let _serial = crate::computer::PENDING_TESTS.blocking_lock();
    let start = Instant::now();
    assert_eq!(call_deadline("pandacode_computer_act", start, start) - start, Duration::from_secs(140));
    let late = start + Duration::from_secs(200);
    assert_eq!(call_deadline("pandacode_computer_act", start, late) - late, Duration::from_secs(90), "the harness's approval wait comes out of the call's 290 s");
    let generation = crate::computer::stop_generation();
    let running = stop(generation, start + Duration::from_secs(60));
    assert!(!running.hit(), "running");
    assert!(stop(generation, start).hit(), "past the deadline, the batch stops (approval wait included)");
    running.task.store(true, Ordering::SeqCst);
    assert!(running.hit(), "the task stopped");
}

#[test]
fn a_stop_between_arrival_and_the_batch_still_stops_it() {
    let _serial = crate::computer::PENDING_TESTS.blocking_lock();
    // The generation is read when the call arrives; the hotkey is pressed before the batch starts.
    let generation = crate::computer::stop_generation();
    crate::computer::stop_all();
    let stop = stop(generation, Instant::now() + Duration::from_secs(60));
    let pid = std::process::id() as i32;
    let app = App { name: "Tests".into(), bundle_id: "com.example.tests".into(), pid, active: false, hidden: false };
    let target = mac::Target { app, window: mac::ax::Element::application(pid), title: String::new(), frame: [0.0, 0.0, 100.0, 100.0] };
    let (why, ok, point, after) = (|| stop.why(), || Ok(()), |_: f64, _: f64| {}, || None);
    let run = act::Run { session: "race-test", target: &target, stopped: &why, guard: &ok, point: &point, after: &after, windows: Default::default() };
    let (done, failure) = run.all(&crate::computer::actions::parse(&json!([{"type":"wait","ms":0}])).unwrap());
    assert!(done.is_empty());
    let (index, failure) = failure.unwrap();
    assert_eq!((index, failure.outcome), (0, Outcome::NotDone));
    assert_eq!(failure.message, format!("Not done: {}", crate::computer::tools::STOPPED), "the user's stop, said as one");
}

#[test]
fn running_out_of_time_is_not_a_user_stop() {
    let _serial = crate::computer::PENDING_TESTS.blocking_lock();
    let late = stop(crate::computer::stop_generation(), Instant::now() - Duration::from_millis(1));
    let error = late.check().unwrap_err().message;
    assert!(error.starts_with("Not done: ") && !error.contains("The user stopped"), "{error}");
    assert_eq!(late.why(), Some(OUT_OF_TIME));
    let pid = std::process::id() as i32;
    let app = App { name: "Tests".into(), bundle_id: "com.example.tests".into(), pid, active: false, hidden: false };
    let target = mac::Target { app, window: mac::ax::Element::application(pid), title: String::new(), frame: [0.0, 0.0, 100.0, 100.0] };
    let (why, ok, point, after) = (|| late.why(), || Ok(()), |_: f64, _: f64| {}, || None);
    let run = act::Run { session: "deadline-test", target: &target, stopped: &why, guard: &ok, point: &point, after: &after, windows: Default::default() };
    let (_, failure) = run.all(&crate::computer::actions::parse(&json!([{"type":"wait","ms":0}])).unwrap());
    let message = failure.unwrap().1.message;
    assert_eq!(message, format!("Not done: {OUT_OF_TIME}"));
    assert!(message.contains("fewer actions") && !message.contains("The user stopped"));
    let user = stop(crate::computer::stop_generation(), Instant::now() - Duration::from_millis(1));
    user.task.store(true, Ordering::SeqCst);
    assert_eq!(user.why(), Some(crate::computer::tools::TASK_STOPPED), "a user stop wins over the deadline");
}

#[test]
fn busy_edges_pair_on_error_panic_and_drop() {
    let edges = |events: &crate::computer::tests::Events| events.lock().unwrap().iter().map(|(event, payload)| (event.clone(), payload["busy"].clone())).collect::<Vec<_>>();
    let pair = vec![("computer-busy".to_string(), json!(true)), ("computer-busy".to_string(), json!(false))];
    let (emit, events) = crate::computer::tests::recorder();
    let failed = || -> Result<(), String> {
        let _busy = Busy::start(emit.clone(), "Codex".into(), "Notes", "com.apple.Notes");
        Err("failed".into())
    };
    assert!(failed().is_err());
    assert_eq!(edges(&events), pair, "an error");
    let first = events.lock().unwrap()[0].1.clone();
    assert!(first["id"].is_u64(), "the guard id, for the UI to dedupe: {first}");
    assert_eq!(first, json!({"id": first["id"], "app": "Notes", "agent": "Codex", "busy": true}));
    assert_eq!(events.lock().unwrap()[1].1["id"], first["id"], "the end carries the same id");

    let (emit, events) = crate::computer::tests::recorder();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _busy = Busy::start(emit.clone(), "Codex".into(), "Notes", "com.apple.Notes");
        panic!("the batch panicked");
    }));
    assert!(panicked.is_err());
    assert_eq!(edges(&events), pair, "a panic");

    let (emit, events) = crate::computer::tests::recorder();
    let call = async move {
        let _busy = Busy::start(emit, "Codex".into(), "Notes", "com.apple.Notes");
        std::future::pending::<()>().await;
    };
    use std::future::Future;
    let mut call = Box::pin(call);
    let waker = std::task::Waker::noop();
    assert!(call.as_mut().poll(&mut std::task::Context::from_waker(waker)).is_pending());
    drop(call);
    assert_eq!(edges(&events), pair, "a dropped future");
}

#[test]
fn busy_is_listed_while_it_runs_and_cleared_on_drop() {
    let mine = || busy_now().into_iter().filter(|entry| entry["app"] == "BusyListTest").collect::<Vec<_>>();
    let (emit, _events) = crate::computer::tests::recorder();
    let first = Busy::start(emit.clone(), "Codex".into(), "BusyListTest", "com.example.BusyListTest");
    let second = Busy::start(emit, "Claude".into(), "BusyListTest", "com.example.BusyListTest2");
    let (first_id, second_id) = (first.id, second.id);
    assert_eq!(mine(), [json!({"id": first_id, "app": "BusyListTest", "agent": "Codex"}), json!({"id": second_id, "app": "BusyListTest", "agent": "Claude"})]);
    let bundles = || busy_bundles().into_iter().filter(|(_, app)| app == "BusyListTest").map(|(bundle, _)| bundle).collect::<Vec<_>>();
    assert_eq!(bundles(), ["com.example.BusyListTest", "com.example.BusyListTest2"], "Take over holds the busy bundles, not their shared name");
    drop(first);
    assert_eq!(bundles(), ["com.example.BusyListTest2"]);
    assert_eq!(mine(), [json!({"id": second_id, "app": "BusyListTest", "agent": "Claude"})], "only the ended one goes");
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _second = second;
        panic!("the batch panicked");
    }));
    assert!(panicked.is_err());
    assert!(mine().is_empty(), "cleared on a panic too");
}

#[test]
fn acts_and_app_actions_are_refused_while_the_screen_is_locked() {
    for (name, action) in [("pandacode_computer_act", None), ("pandacode_computer_app", Some("launch")), ("pandacode_computer_app", Some("activate")), ("pandacode_computer_app", Some("quit")), ("pandacode_computer_app", None)] {
        let refused = locked_refusal(name, action, || true).unwrap_err();
        assert_eq!(refused, Failure::refused(LOCKED), "{name} {action:?}");
        assert!(refused.message.starts_with("Refused: The screen is locked"), "{}", refused.message);
        assert!(locked_refusal(name, action, || false).is_ok(), "{name} {action:?} while present");
    }
    for (name, action) in [("pandacode_computer_status", None), ("pandacode_computer_snapshot", None), ("pandacode_computer_handoff", None), ("pandacode_computer_app", Some("list"))] {
        assert!(locked_refusal(name, action, || panic!("reads never ask")).is_ok(), "{name} {action:?}");
    }
}

#[test]
fn handoff_out_of_its_own_time_is_not_a_user_stop() {
    let _serial = crate::computer::PENDING_TESTS.blocking_lock();
    let late = stop(crate::computer::stop_generation(), Instant::now() - Duration::from_millis(1));
    // The wait checks the stop before its timeout, so the deadline ends it as Stopped.
    let told = handoff_told(approval::Outcome::Stopped, late.why(), Duration::from_secs(42));
    assert!(told.starts_with("Not done: ") && !told.contains("stopped"), "{told}");
    assert!(told.contains("no answer in 42 s") && told.contains("pandacode_computer_handoff again"), "{told}");
    let dropped = Stop { dropped: Arc::new(AtomicBool::new(true)), ..late.clone() };
    assert_eq!(handoff_told(approval::Outcome::Stopped, dropped.why(), Duration::ZERO), format!("Not done: {CANCELLED}"));
    late.task.store(true, Ordering::SeqCst);
    assert!(handoff_told(approval::Outcome::Stopped, late.why(), Duration::ZERO).contains("User stopped"), "the user's stop still says so");
    assert!(handoff_told(approval::Outcome::Stopped, None, Duration::ZERO).contains("User stopped"), "turned off");
    assert!(handoff_told(approval::Outcome::Answer(true), late.why(), Duration::ZERO).starts_with("User finished"));
}

/// Source scan: every act batch and app action holds the app's lease and this task's turn
/// (`lease::exclusive`) until its blocking work ends; a snapshot holds the turn.
#[test]
fn acts_app_actions_and_snapshots_hold_the_turn() {
    let run = include_str!("../run.rs");
    let leased = &run[run.find("async fn leased(").unwrap()..];
    assert!(leased[..leased.find("\n}\n").unwrap()].contains("turn(session, stop, target).await"), "leased takes the turn");
    let branch = |name: &str| {
        let at = &run[run.find(&format!("\"{name}\" => {{")).unwrap()..];
        at[..at.find("\n        }\n").unwrap()].to_string()
    };
    let act = branch("pandacode_computer_act");
    assert!(act.contains("leased(&app, &session, &stop, \"act\", &target).await?") && act.contains("let _held = held;\n                run_act("), "{act}");
    let snapshot = branch("pandacode_computer_snapshot");
    assert!(snapshot.contains("turn(&session, &stop, &target).await?") && snapshot.contains("let _held = held;\n                snapshot("), "{snapshot}");
    let app = include_str!("app.rs");
    assert!(app.contains("leased(app, session, stop, \"app\", &target).await?") && app.contains("let _held = held;\n        present("), "app actions");
}

#[test]
fn a_take_over_during_a_handoff_says_taken_over() {
    let _serial = crate::computer::PENDING_TESTS.blocking_lock();
    let waiting = stop(crate::computer::stop_generation(), Instant::now() + Duration::from_secs(60));
    crate::computer::takeover::take_over(&[]);
    assert_eq!(waiting.why(), Some(crate::computer::takeover::TAKEN_OVER));
    let told = handoff_told(approval::Outcome::Stopped, waiting.why(), Duration::from_secs(42));
    assert_eq!(told, format!("Not done: {}", crate::computer::takeover::TAKEN_OVER));
    assert!(!told.contains("User stopped"), "{told}");
    crate::computer::takeover::hand_back();
}

#[test]
fn a_refused_or_stopped_step_makes_the_call_an_error() {
    let actions = crate::computer::actions::parse(&json!([{"type":"click","ref":"e1"},{"type":"type","text":"hunter2"},{"type":"key","keys":"return"}])).unwrap();
    let done = vec!["AXPress e1".to_string()];
    let refused = (1, Failure::refused("The focused field is a password field."));
    let error = reports(&actions, &done, Some(&refused)).unwrap_err();
    assert!(error.starts_with("Refused: The focused field is a password field.\nAction 1 (type) did not run."), "{error}");
    assert!(error.ends_with("Actions before it:\n0. AXPress e1\n"), "{error}");
    let stopped = (0, Failure::not_done(OUT_OF_TIME));
    assert!(reports(&actions, &[], Some(&stopped)).unwrap_err().starts_with("Not done: Ran out of time"));
    let failed = (1, Failure::from("e9 has no position on screen."));
    let text = reports(&actions, &done, Some(&failed)).unwrap();
    assert_eq!(text, "0. AXPress e1\nAction 1 failed: e9 has no position on screen.\nActions after it did not run.\n", "a real failure keeps the result");
    assert_eq!(reports(&actions, &done, None).unwrap(), "0. AXPress e1\n");
}

#[test]
fn snapshot_false_skips_the_read_after_a_batch() {
    assert_eq!(after_batch(&json!({"snapshot": false})), AfterBatch::Skip);
    assert_eq!(after_batch(&json!({"snapshot": false, "screenshot": true})), AfterBatch::Skip, "the reports only, no screenshot either");
    assert_eq!(after_batch(&json!({})), AfterBatch::Read);
    assert_eq!(after_batch(&json!({"snapshot": true})), AfterBatch::Read);
    assert_eq!(after_batch(&json!({"screenshot": true})), AfterBatch::ReadAndScreenshot);
}

#[test]
fn the_read_after_a_batch_is_skipped_only_when_nothing_changed() {
    assert!(unchanged(Some(0), Some(&1), &1, true, || true), "no notification, a baseline and the same print");
    assert!(!unchanged(Some(1), Some(&1), &1, true, || panic!("a notification needs no print")), "something notified");
    assert!(!unchanged(None, Some(&1), &1, true, || panic!("unknown needs no print")), "no armed, whole observer: cannot tell");
    assert!(!unchanged(Some(0), None, &1, true, || panic!("no baseline needs no print")), "nothing to say \"No changes.\" against");
    assert!(!unchanged(Some(0), Some(&1), &1, true, || false), "the fingerprint moved without a notification");
    let web_click = Batch { synthetic: true, web: true };
    assert!(!unchanged(Some(0), Some(&1), &1, web_click.may_skip(), || panic!("never skipped")), "synthetic input to a web engine is always read");
    assert!(!web_click.sync_ax() && !Batch { synthetic: true, web: false }.sync_ax() && !Batch { synthetic: false, web: true }.sync_ax());
    assert!(Batch { synthetic: false, web: false }.sync_ax(), "AX actions in a native app may end early");
    assert!(Batch { synthetic: true, web: false }.may_skip() && Batch { synthetic: false, web: true }.may_skip());
    assert_eq!(NO_CHANGES, "Changes since the last read:\nNo changes.\n", "what read_text says for an empty diff");
}

#[test]
fn the_screenshot_after_check_reuses_the_areas_found_before() {
    let found = vec!["area"];
    let reused = after_check(Some(&found), |areas| (areas.len(), "recheck"), || panic!("no second walk when areas were found"));
    assert_eq!(reused, (1, "recheck"));
    assert_eq!(after_check(None::<&Vec<&str>>, |_| panic!("nothing to recheck"), || (0, "full")), (0, "full"), "none found: the whole check again");
}

#[test]
fn a_screenshot_after_a_skipped_read_rechecks_the_kept_areas_without_a_walk() {
    let walks = std::cell::Cell::new(0);
    let walk = || {
        walks.set(walks.get() + 1);
        (vec!["https://walked.example".to_string()], true, Some(9))
    };
    let kept = wall_route(Some(7), |_| (vec!["https://kept.example".to_string()], true), walk);
    assert_eq!(kept, (vec!["https://kept.example".to_string()], true, Some(7)));
    assert_eq!(walks.get(), 0, "the kept web areas were re-checked: no walk");
    assert_eq!(wall_route(Some(7), |_| (Vec::new(), false), walk).2, Some(9), "an incomplete re-check walks");
    assert_eq!(wall_route(None, |_: &i32| panic!("nothing kept"), walk).2, Some(9), "nothing kept (or another window): walks");
    assert_eq!(walks.get(), 2);
}

#[test]
fn unreadable_walls_refuse_apps_that_may_show_a_page() {
    let unread = Failure::not_done(WALLS_UNKNOWN);
    let refused = walls_known(Some(&unread), true).unwrap_err();
    assert_eq!(refused.outcome, Outcome::NotDone);
    assert!(refused.message.starts_with("Not done: "), "{}", refused.message);
    assert!(walls_known(Some(&unread), false).is_ok(), "an app that shows no web page needs no walls");
    assert!(walls_known(None, true).is_ok());
}

#[test]
fn a_page_that_changes_during_the_capture_discards_it() {
    let before = vec!["https://a.example/".to_string(), "https://b.example/".to_string()];
    assert!(changed_meanwhile("Safari", &before, (vec!["https://b.example/".into(), "https://a.example/".into()], true)).is_none(), "the same pages, in any order");
    for (after, complete) in [
        (vec!["https://a.example/".to_string()], true),
        (vec!["https://a.example/".into(), "https://c.example/".into()], true),
        (vec!["https://a.example/".into(), "chrome://settings/passwords".into()], true),
        (vec!["https://a.example/".into(), "http://127.0.0.1:47321/chat/x".into()], true),
        (before.clone(), false),
    ] {
        let refused = changed_meanwhile("Safari", &before, (after.clone(), complete)).expect("refused");
        assert!(refused.message.starts_with("Refused: ") && refused.outcome == Outcome::Denied, "{after:?}: {}", refused.message);
    }
}

#[test]
fn dropping_a_call_raises_its_cancel_flag() {
    let cancel = Cancel::default();
    let flag = cancel.0.clone();
    let call = async move {
        let _held = cancel;
        std::future::pending::<()>().await;
    };
    assert!(!flag.load(Ordering::SeqCst));
    drop(call);
    assert!(flag.load(Ordering::SeqCst), "the host dropped the call: its batch sees the flag");
    let held = stop(crate::computer::stop_generation(), Instant::now() + Duration::from_secs(60));
    let dropped = Stop { dropped: flag, ..held };
    assert!(dropped.hit());
}

/// Opens a fresh empty document in TextEdit without bringing it forward; returns its
/// window, its path and the app that was in front.
fn open_textedit() -> (mac::Target, std::path::PathBuf, Option<String>) {
    assert!(mac::ax::trusted(false), "grant Accessibility to the app running the tests");
    let name = format!("pandacode-cu-{}.txt", uuid::Uuid::new_v4().simple());
    let path = std::env::temp_dir().join(&name);
    std::fs::write(&path, "").unwrap();
    let front = mac::apps::frontmost().map(|a| a.bundle_id);
    std::process::Command::new("/usr/bin/open").args(["-g", "-a", "TextEdit"]).arg(&path).status().unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let found = mac::apps::find("com.apple.TextEdit").and_then(|app| mac::target(app, Some(&name), None).ok());
        match found {
            Some(target) if target.title.contains(&name) => return (target, path, front),
            _ if Instant::now() > deadline => panic!("TextEdit did not open {name}"),
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn close(target: &mac::Target, path: &std::path::Path) {
    if let Some(close) = target.window.element("AXCloseButton") {
        let _ = close.perform_quick("AXPress");
    }
    let _ = std::fs::remove_file(path);
}

/// Runs one batch and the settle read the way `run_act` does; returns the diff text, the
/// tree reads the settle took and the time.
fn act_once(target: &mac::Target, batch: Value) -> (String, usize, Duration) {
    act_once_in(target, "live", batch)
}

fn act_once_in(target: &mac::Target, session: &str, batch: Value) -> (String, usize, Duration) {
    let never = || false;
    let running = || None;
    let actions = crate::computer::actions::parse(&batch).unwrap();
    let point = |_: f64, _: f64| {};
    let check = || mac::guard(&target.app, false).map(|_| ());
    let after = || None;
    let run = act::Run { session, target, stopped: &running, guard: &check, point: &point, after: &after, windows: Default::default() };
    let started = Instant::now();
    let (_, failure) = run.all(&actions);
    assert!(failure.is_none(), "{failure:?}");
    let reads = std::cell::Cell::new(0);
    let read = act::settle_after(
        target.app.pid,
        !mac::input::posted_since(started),
        &never,
        || mac::ax::fingerprint(target.app.pid, &target.window),
        None,
        || {
            reads.set(reads.get() + 1);
            mac::read(session, target, None, false, &mac::Narrow::default(), &never, None)
        },
    );
    mac::remember(session, &target.app.bundle_id, &read);
    (mac::read_text(&read, false, Default::default()), reads.get(), started.elapsed())
}

/// Snapshot TextEdit, type into it in the background, read the diff, close the document.
/// `cargo test --lib computer::run::tests::live -- --ignored --nocapture`
#[test]
#[ignore]
fn live_snapshot_and_type_into_textedit() {
    let (target, path, front) = open_textedit();
    let started = Instant::now();
    let never = || false;
    let read = mac::read("live", &target, Some(400), true, &mac::Narrow::default(), &never, None);
    println!("snapshot: {} lines in {:?}\n{}", read.lines.len(), started.elapsed(), mac::read_text(&read, true, Default::default()));
    let area = read.lines.iter().find(|l| l.text.contains("textarea")).expect("a text area");
    let (diff, reads, time) = act_once(&target, json!([{"type":"type","ref":format!("e{}", area.id),"text":"hello from PandaCode"}]));
    println!("act + settle ({reads} reads) in {time:?}\n{diff}");
    assert!(diff.contains("hello from PandaCode"), "{diff}");
    let (again, _, _) = act_once(&target, json!([{"type":"wait","ms":0}]));
    assert!(again.ends_with("No changes.\n"), "the reported tree is the next baseline: {again}");
    assert_eq!(mac::apps::frontmost().map(|a| a.bundle_id), front, "TextEdit was not brought forward");
    close(&target, &path);
}

/// Clicks TextEdit's text area by window point (a synthetic, window-addressed click, not
/// an AX action), types, and checks the text arrived while TextEdit stayed behind.
/// `cargo test --lib computer::run::tests::live_coordinate -- --ignored --nocapture`
#[test]
#[ignore]
fn live_coordinate_click_in_background_textedit() {
    let (target, path, front) = open_textedit();
    let never = || false;
    let read = mac::read("live-xy", &target, Some(400), true, &mac::Narrow::default(), &never, None);
    let area = read.lines.iter().find(|l| l.text.contains("textarea")).expect("a text area");
    let element = mac::element("live-xy", &target.app.bundle_id, &format!("e{}", area.id)).unwrap();
    let [x, y, w, h] = element.frame().expect("the text area's frame");
    let (wx, wy) = (x - target.frame[0] + w / 2.0, y - target.frame[1] + h.min(40.0) / 2.0);
    let (diff, _, _) = act_once_in(&target, "live-xy", json!([{"type":"click","x":wx,"y":wy},{"type":"type","text":"typed after an x,y click"}]));
    println!("{diff}");
    let value = element.string("AXValue");
    assert!(value.contains("typed after an x,y click"), "text area holds {value:?}");
    assert_eq!(mac::apps::frontmost().map(|a| a.bundle_id), front, "TextEdit stayed in the background");
    close(&target, &path);
}

/// Prints ms and tree reads per snapshot, act and screenshot against TextEdit.
/// `cargo test --lib computer::run::tests::live_benchmark -- --ignored --nocapture`
#[test]
#[ignore]
fn live_benchmark_textedit() {
    let (target, path, _) = open_textedit();
    let never = || false;
    let started = Instant::now();
    let read = mac::read("bench", &target, Some(DEFAULT_NODES), true, &mac::Narrow::default(), &never, None);
    let full = mac::read_text(&read, true, Default::default());
    println!("snapshot: 1 read, {} lines, {} chars, {:?}", read.lines.len(), full.len(), started.elapsed());
    mac::read("live", &target, Some(DEFAULT_NODES), true, &mac::Narrow::default(), &never, None);
    let area = read.lines.iter().find(|l| l.text.contains("textarea")).expect("a text area");
    let area = format!("e{}", area.id);
    for (label, batch) in [
        ("type", json!([{"type":"type","ref":area,"text":"benchmark line\n"}])),
        ("key", json!([{"type":"key","keys":"cmd+a"}])),
        ("click ref", json!([{"type":"click","ref":area}])),
        ("hover", json!([{"type":"hover","ref":area}])),
        ("no-op", json!([{"type":"wait","ms":0}])),
    ] {
        let (diff, reads, time) = act_once(&target, batch);
        println!("act {label}: {reads} settle reads, {time:?}, diff {} chars", diff.len());
    }
    if mac::capture::allowed() {
        for _ in 0..3 {
            let started = Instant::now();
            let shot = mac::screenshot(&target, None, &|| false);
            let bytes = shot.as_ref().map(|(jpeg, _)| jpeg.len()).unwrap_or(0);
            println!("screenshot: {:?}, {bytes} JPEG bytes, ok={}", started.elapsed(), shot.is_ok());
        }
    } else {
        println!("screenshot: skipped, Screen Recording is not granted to the test runner");
    }
    close(&target, &path);
}

/// Runs one batch the way `run_act` does, through the real `settled` (skip, merge or full
/// read); returns the diff text and the time.
fn act_settled(target: &mac::Target, session: &str, batch: Value) -> (String, Duration) {
    let never = || false;
    let running = || None;
    let actions = crate::computer::actions::parse(&batch).unwrap();
    let (point, after) = (|_: f64, _: f64| {}, || None);
    let check = || mac::guard(&target.app, false).map(|_| ());
    let web = mac::may_show_web(&target.app.bundle_id, Some(target.app.pid));
    let print = (!(web && actions.iter().any(surely_synthetic))).then(|| mac::ax::fingerprint(target.app.pid, &target.window));
    let run = act::Run { session, target, stopped: &running, guard: &check, point: &point, after: &after, windows: Default::default() };
    let started = Instant::now();
    let (_, failure) = run.all(&actions);
    assert!(failure.is_none(), "{failure:?}");
    let batch = Batch { synthetic: mac::input::posted_since(started), web: mac::may_show_web(&target.app.bundle_id, Some(target.app.pid)) };
    let shown = run.shown();
    let read = settled(session, target, &never, shown.as_deref(), print, batch);
    let text = read.as_ref().map_or_else(|| NO_CHANGES.to_string(), |read| mac::read_text(read, false, Default::default()));
    (text, started.elapsed())
}

fn settle_counts() -> [usize; 3] {
    SETTLE_READS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// Prints, per act through the real settle path, whether it was skipped, merged or read in
/// full and its time: TextEdit typing by ref, then Calculator's 9 presses in one batch
/// (T3 Code PR #51076 reports 0.8 s for that).
/// `cargo test --lib computer::run::tests::live_settled -- --ignored --nocapture`
#[test]
#[ignore]
fn live_settled_benchmark() {
    let (target, path, _) = open_textedit();
    let never = || false;
    let read = mac::read("settled", &target, Some(DEFAULT_NODES), true, &mac::Narrow::default(), &never, None);
    let area = format!("e{}", read.lines.iter().find(|l| l.text.contains("textarea")).expect("a text area").id);
    for (label, batch) in [
        ("type", json!([{"type":"type","ref":area,"text":"settled line\n"}])),
        ("type again", json!([{"type":"type","ref":area,"text":"more"}])),
        ("click ref", json!([{"type":"click","ref":area}])),
        ("no-op", json!([{"type":"wait","ms":0}])),
    ] {
        let before = settle_counts();
        let (diff, time) = act_settled(&target, "settled", batch);
        let after = settle_counts();
        println!("TextEdit {label}: {time:?} skipped/merged/full +{:?}, diff {} chars", [0, 1, 2].map(|i| after[i] - before[i]), diff.len());
    }
    close(&target, &path);

    std::process::Command::new("/usr/bin/open").args(["-g", "-a", "Calculator"]).status().unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let target = loop {
        match mac::apps::find("com.apple.calculator").and_then(|app| mac::target(app, None, None).ok()) {
            Some(target) => break target,
            None if Instant::now() > deadline => panic!("Calculator did not open"),
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    let started = Instant::now();
    let read = mac::read("calc", &target, Some(DEFAULT_NODES), true, &mac::Narrow::default(), &never, None);
    println!("Calculator snapshot: {} lines, {:?}", read.lines.len(), started.elapsed());
    let digit = |d: char| read.lines.iter().find(|l| l.text.contains("button") && l.text.contains(&format!("\"{d}\""))).map(|l| format!("e{}", l.id));
    let presses: Vec<Value> = "123456789".chars().filter_map(|d| digit(d).map(|r| json!({"type":"click","ref":r}))).collect();
    assert_eq!(presses.len(), 9, "Calculator's digit buttons:\n{}", mac::read_text(&read, true, Default::default()));
    let before = settle_counts();
    let (diff, time) = act_settled(&target, "calc", Value::Array(presses));
    let after = settle_counts();
    println!("Calculator 9 presses: {time:?} skipped/merged/full +{:?}\n{diff}", [0, 1, 2].map(|i| after[i] - before[i]));
}

#[test]
fn take_over_ends_a_batch_without_the_stop_latch() {
    let _serial = crate::computer::PENDING_TESTS.blocking_lock();
    let (generation, latched) = (crate::computer::stop_generation(), crate::computer::stopped_since_enabled());
    let stop = stop(generation, Instant::now() + Duration::from_secs(60));
    crate::computer::takeover::take_over(&[]);
    let pid = std::process::id() as i32;
    let app = App { name: "Tests".into(), bundle_id: "com.example.tests".into(), pid, active: false, hidden: false };
    let target = mac::Target { app, window: mac::ax::Element::application(pid), title: String::new(), frame: [0.0, 0.0, 100.0, 100.0] };
    let (why, ok, point, after) = (|| stop.why(), || Ok(()), |_: f64, _: f64| {}, || None);
    let run = act::Run { session: "takeover-test", target: &target, stopped: &why, guard: &ok, point: &point, after: &after, windows: Default::default() };
    let (done, failure) = run.all(&crate::computer::actions::parse(&json!([{"type":"wait","ms":0}])).unwrap());
    assert!(done.is_empty());
    assert_eq!(failure.unwrap().1.message, "Not done: the user took over the app. Wait for them to hand it back or ask.");
    assert_eq!(crate::computer::stop_generation(), generation, "the turn's host is not latched (`tools::latched`)");
    assert_eq!(crate::computer::stopped_since_enabled(), latched, "Always allow is not paused");
}

#[test]
fn the_handoff_activity_line_quotes_its_reason_for_redaction() {
    let line = handoff_summary("Handoff done", "Code 4711\u{202E} now");
    assert_eq!(line, "Handoff done: “Code 4711 now”");
    assert_eq!(activity::redacted(&line), "Handoff done: “…”", "the log keeps no reason");
    assert_eq!(handoff_summary("Handoff not done", "\u{202E}"), "Handoff not done: “”");
}

#[test]
fn window_change_is_not_no_changes() {
    // The baseline is of window 1; after the batch the app shows window 2 (or a `window`
    // query read another one): nothing notified and the prints match, yet it is read.
    assert!(!unchanged(Some(0), Some(&1), &2, true, || panic!("another window needs no print")), "a baseline of another window");
    assert!(unchanged(Some(0), Some(&2), &2, true, || true), "the same window still skips");
}

#[test]
fn a_failed_merge_leaves_the_full_read_a_whole_read_time() {
    // The merge runs to its own cap (`baseline::SUBTREE_TIME`, 250 ms) and fails; the full
    // read of a 400-node window at 3 ms a node (1.2 s) must still come back complete.
    let merge = |deadline: Instant| {
        std::thread::sleep((deadline - Instant::now()).min(Duration::from_millis(250)));
        None
    };
    let full = |deadline: Instant| {
        let left = deadline.saturating_duration_since(Instant::now());
        (left.as_millis() / 3).min(400)
    };
    assert_eq!(merge_or_read(merge, full), 400, "a full read with its own time is not cut");
    assert_eq!(merge_or_read(|_| Some(7), |_| panic!("no full read after a merge")), 7);
}

#[test]
fn takeover_of_one_app_keeps_other_calls() {
    let _serial = crate::computer::PENDING_TESTS.blocking_lock();
    let in_app = |bundle: &str| {
        let call = stop(crate::computer::stop_generation(), Instant::now() + Duration::from_secs(60));
        call.bundle.set(bundle.to_string()).unwrap();
        call
    };
    let (safari, textedit) = (in_app("com.apple.Safari"), in_app("com.apple.TextEdit"));
    let unknown = stop(crate::computer::stop_generation(), Instant::now() + Duration::from_secs(60));
    crate::computer::takeover::take_over(&["com.apple.Safari".to_string()]);
    assert_eq!(safari.why(), Some(crate::computer::takeover::TAKEN_OVER), "the held app's call ends");
    assert_eq!(textedit.why(), None, "a call into another app goes on");
    assert_eq!(unknown.why(), Some(crate::computer::takeover::TAKEN_OVER), "a call whose app is not known yet ends");
    crate::computer::takeover::hand_back();
}

#[test]
fn web_synthetic_batches_take_no_print_before() {
    let parse = |batch: Value| crate::computer::actions::parse(&batch).unwrap();
    assert!(parse(json!([{"type":"key","keys":"return"}])).iter().any(surely_synthetic));
    assert!(parse(json!([{"type":"click","x":5,"y":5}])).iter().any(surely_synthetic));
    assert!(!parse(json!([{"type":"click","ref":"e1"},{"type":"set_value","ref":"e2","text":"a"}])).iter().any(surely_synthetic), "Accessibility paths may take no input at all");
}
