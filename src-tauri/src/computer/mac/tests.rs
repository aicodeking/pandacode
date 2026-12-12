//! Tests of the macOS driver's reads, refs and diffs (no Accessibility needed).
use super::*;
use objc2_application_services::AXError;

/// A window of `count` rows with distinct elements as keys (no Accessibility needed).
fn rows(count: i32) -> Node<Element> {
    let node = |pid: i32, role: &str, title: String, children| Node { key: Element::application(pid), role: role.into(), subrole: String::new(), title, value: String::new(), chars: None, enabled: true, focused: false, frame: Some([0.0, 0.0, 10.0, 10.0]), other_app: false, children };
    node(1_000_000, "AXWindow", "w".into(), (1..=count).map(|pid| node(pid, "AXStaticText", format!("row {pid}"), Vec::new())).collect())
}

#[test]
fn each_element_keeps_its_nearest_web_area() {
    let node = |pid: i32, role: &str, children| Node { key: Element::application(pid), role: role.into(), subrole: String::new(), title: String::new(), value: String::new(), chars: None, enabled: true, focused: false, frame: None, other_app: false, children };
    // window > page > (link, frame > button); window > toolbar button.
    let tree = node(1, "AXWindow", vec![node(2, "AXWebArea", vec![node(3, "AXLink", Vec::new()), node(4, "AXWebArea", vec![node(5, "AXButton", Vec::new())])]), node(6, "AXButton", Vec::new())]);
    let mut areas = HashMap::new();
    seen::note_areas(&tree, &mut areas);
    let area = |pid: i32| areas[&Element::application(pid)].clone();
    assert!(area(1).is_none());
    assert!(area(6).is_none(), "a native button: no URL to re-check");
    assert!(area(3) == Some(Element::application(2)));
    assert!(area(5) == Some(Element::application(4)), "the nearest one: an iframe's own");
    assert!(area(2) == Some(Element::application(2)), "a web area is checked by its own URL");
    record("areas-test", "com.example.app", &tree, 50, Shape::default(), true, Filter::default());
    assert!(!in_walled_page("areas-test", "com.example.app", &Element::application(6)), "known and outside any page: no IPC");
}

#[test]
fn a_tree_already_at_the_cap_is_not_waited_for() {
    let sleeps = std::cell::Cell::new(0);
    let sleep = |_: Duration| sleeps.set(sleeps.get() + 1);
    wait_for_growth(|| TREE_CAP, Instant::now() + WAKE_WAIT, sleep);
    assert_eq!(sleeps.get(), 0, "no sleep when the first count is {TREE_CAP}");
    let counts = std::cell::Cell::new(10);
    wait_for_growth(|| { counts.set(counts.get() + 5); counts.get() }, Instant::now() + WAKE_WAIT, sleep);
    assert_eq!(sleeps.get(), 1, "a growing tree: one poll");
}

#[test]
fn a_woken_tree_that_never_grows_waits_once_and_is_bounded() {
    let wait = Duration::from_millis(200);
    let sleeps = std::cell::Cell::new(0);
    let sleep = |time: Duration| {
        sleeps.set(sleeps.get() + 1);
        std::thread::sleep(time);
    };
    let deadline = Instant::now() + wait;
    wait_for_growth(|| 10, deadline, sleep);
    // Shared CI runners are slow: allow scheduling slack; the sleep count below proves the bound.
    assert!(Instant::now() < deadline + Duration::from_secs(1), "returns by the deadline");
    assert!(sleeps.get() <= (wait.as_millis() / GROW_POLL.as_millis()) as usize + 1, "{} sleeps", sleeps.get());
    // The wake is noted, so the next read does not wake (or wait) again, without IPC.
    let pid = 999_991;
    let app = super::apps::App { name: "Stub".into(), bundle_id: "com.example.stub".into(), pid, active: false, hidden: false };
    note_wake(pid, true);
    assert!(!wake_web_tree(&app, &|| false), "the second read skips the wait");
}

#[test]
fn only_a_busy_app_or_missing_permission_is_woken_again() {
    assert!(wake_settled(AXError::Success));
    assert!(wake_settled(AXError::AttributeUnsupported), "not Electron: never asked again");
    assert!(wake_settled(AXError::Failure));
    assert!(!wake_settled(AXError::CannotComplete), "busy: asked on the next call");
    assert!(!wake_settled(AXError::APIDisabled));
}

#[test]
fn the_wake_stops_at_the_deadline() {
    use std::cell::{Cell, RefCell};
    // Each call takes 250 ms (the quick timeout) of a 600 ms deadline.
    let (clock, calls) = (Cell::new(0), RefCell::new(Vec::new()));
    let call = |name: &str| {
        calls.borrow_mut().push(name.to_string());
        clock.set(clock.get() + 250);
    };
    let late = || clock.get() >= 600;
    let is_on = |name: &str| {
        call(name);
        false
    };
    let set = |name: &str| {
        call(name);
        AXError::CannotComplete
    };
    let woke = wake_steps(true, is_on, set, &late);
    assert_eq!(woke, Wake::Asked(AXError::CannotComplete), "not settled: asked again by the next read");
    assert_eq!(calls.borrow().len(), 3, "the fourth call would pass the deadline: {:?}", calls.borrow());
    let (never, on) = (|| false, |name: &str| name == "AXEnhancedUserInterface");
    assert_eq!(wake_steps(true, on, |_: &str| panic!("not set when already on"), &never), Wake::AlreadyOn);
    assert_eq!(wake_steps(false, |_: &str| false, |_: &str| AXError::AttributeUnsupported, &never), Wake::Asked(AXError::AttributeUnsupported), "not Electron");
}

#[test]
fn bigger_reads_get_more_time_up_to_three_seconds() {
    assert_eq!(read_deadline(20), DEADLINE);
    assert_eq!(read_deadline(DEFAULT_NODES), DEADLINE);
    assert_eq!(read_deadline(600), Duration::from_millis(2250));
    assert_eq!(read_deadline(1500), MAX_DEADLINE);
}

#[test]
fn reads_after_an_act_use_the_default_cap_not_a_raised_one() {
    let tree = rows(449);
    let snapshot = record("max-test", "com.example.app", &tree, 450, Shape::default(), true, Filter::default());
    assert_eq!((snapshot.lines.len(), snapshot.dropped), (450, 0));
    // The settle read after an act: `read` with max None.
    let capped = record("max-test", "com.example.app", &tree, DEFAULT_NODES, Shape::default(), false, Filter::default());
    assert_eq!(capped.max, DEFAULT_NODES);
    let text = read_text(&capped, false, Default::default());
    assert!(!text.lines().any(|l| l.starts_with("- ")), "nodes past the smaller cap are not reported as removed: {text}");
    assert!(text.contains("(50 nodes past the cap"), "{text}");
    assert!(!text.contains("raise maxNodes"), "act has no maxNodes: {text}");
}

#[test]
fn a_capped_read_does_not_report_the_tail_as_removed() {
    let snapshot = record("tail-test", "com.example.app", &rows(9), 10, Shape::default(), true, Filter::default());
    assert_eq!((snapshot.lines.len(), snapshot.dropped), (10, 0));
    let mut grown = rows(9);
    let new_row = Node { title: "new row".into(), ..grown.children[0].clone() };
    grown.children.insert(0, Node { key: Element::application(2_000_000), ..new_row });
    let after = record("tail-test", "com.example.app", &grown, 10, Shape::default(), false, Filter::default());
    assert_eq!(after.dropped, 1);
    let text = read_text(&after, false, Default::default());
    assert!(text.contains("+ e11 statictext \"new row\""), "{text}");
    assert!(!text.contains("- e10"), "row 9 fell past the cap, it was not removed: {text}");
    assert!(text.contains("(1 nodes past the cap"), "{text}");
}

#[test]
fn a_partial_read_becomes_a_partial_baseline() {
    let baseline = record("partial-test", "com.example.app", &rows(5), 50, Shape::default(), true, Filter::default());
    let partial = record("partial-test", "com.example.app", &rows(2), 50, Shape { partial: true, ..Default::default() }, true, Filter::default());
    assert_eq!(partial.last.as_deref(), Some(&baseline.lines), "a partial read is diffed against the full one");
    assert!(!partial.last_partial);
    let text = read_text(&partial, false, Default::default());
    assert!(text.starts_with(PARTIAL) && !text.contains("- "), "what it did not reach is not gone: {text}");
    let mut edited = rows(5);
    edited.children[1].title = "edited".into();
    let next = record("partial-test", "com.example.app", &edited, 50, Shape::default(), true, Filter::default());
    assert_eq!(next.last.as_deref(), Some(&partial.lines), "the partial read is the baseline now");
    assert!(next.last_partial, "marked partial");
    let text = read_text(&next, false, Default::default());
    assert!(text.contains("~ e3 statictext \"edited\""), "{text}");
    assert!(!text.contains("+ ") && !text.contains("- "), "rows the partial read missed are neither new nor gone: {text}");
    assert!(text.contains("The last read was partial") && text.contains("3 nodes it did not reach"), "and the result says so: {text}");
    let again = record("partial-test", "com.example.app", &edited, 50, Shape::default(), true, Filter::default());
    assert!(!again.last_partial && read_text(&again, false, Default::default()).contains("No changes."), "a whole read is the next baseline");
}

#[test]
fn short_action_names_drop_the_ax_prefix_and_custom_actions() {
    let names = ["AXPress", "AXShowMenu", "AXScrollToVisible", "Name:Copy\nTarget:0x0\nSelector:(null)", "AX", "Custom"].map(String::from);
    assert_eq!(short_actions(&names), "Press,ShowMenu,ScrollToVisible");
    assert_eq!(short_actions(&[]), "");
}

#[test]
fn a_partial_read_with_the_same_start_is_a_diff() {
    record("partial-diff", "com.example.app", &rows(40), 100, Shape::default(), true, Filter::default());
    // A heavy app: the deadline cut the read after 12 rows; row 3 changed meanwhile.
    let mut cut = rows(12);
    cut.children[2].title = "edited".into();
    let partial = record("partial-diff", "com.example.app", &cut, 100, Shape { partial: true, ..Default::default() }, false, Filter::default());
    let text = read_text(&partial, false, Default::default());
    assert!(text.starts_with(PARTIAL), "{text}");
    assert!(text.contains("Changes since the last read:\n~ e4 statictext \"edited\""), "{text}");
    assert!(text.contains("(28 nodes past the cap were not compared"), "the rest is counted: {text}");
    assert!(!text.contains("- "), "{text}");
    let next = record("partial-diff", "com.example.app", &rows(40), 100, Shape::default(), false, Filter::default());
    assert!(read_text(&next, false, Default::default()).contains("No changes."), "the old baseline was kept");
}

#[test]
fn snapshots_narrow_by_role_and_page_by_offset() {
    let mut tree = rows(30);
    tree.children[4].role = "AXButton".into();
    let roles = ["button".to_string()];
    let buttons = record("narrow-test", "com.example.app", &tree, 50, Shape::default(), true, Filter { roles: &roles, ..Default::default() });
    assert_eq!(buttons.lines.len(), 1);
    assert!(buttons.lines[0].text.contains("button \"row 5\""), "{:?}", buttons.lines);
    assert!(buttons.last.is_none() && buttons.narrow.is_some(), "a narrowed read is not diffed");
    let page = record("narrow-test", "com.example.app", &tree, 10, Shape::default(), true, Filter { offset: 25, ..Default::default() });
    assert_eq!(page.lines.len(), 6, "lines 25 to 30 of 31");
    assert!(page.lines[0].text.contains("\"row 25\""), "{:?}", page.lines[0]);
    let slider = ["slider".to_string()];
    let none = record("narrow-test", "com.example.app", &tree, 10, Shape::default(), false, Filter { roles: &slider, ..Default::default() });
    assert_eq!(read_text(&none, false, Default::default()), "Nothing matches roles [slider].\n");
    let whole = record("narrow-test", "com.example.app", &tree, 50, Shape::default(), false, Filter::default());
    assert!(whole.last.is_none(), "narrowed reads were not remembered: no baseline yet");
}

#[test]
fn queries_search_the_whole_read_and_notes_say_what_is_missing() {
    let tree = rows(600);
    let found = record("query-test", "com.example.app", &tree, 20, Shape { truncated: true, outside: 3, ..Default::default() }, true, Filter { query: Some("row 599"), ..Default::default() });
    assert_eq!(found.lines.len(), 1, "a match past the line cap is found");
    assert!(found.lines[0].text.contains("\"row 599\""));
    let text = read_text(&found, false, Default::default());
    assert!(text.starts_with(TRUNCATED) && text.contains("3 elements outside the window"), "{text}");
    let none = record("query-test", "com.example.app", &tree, 20, Shape::default(), false, Filter { query: Some("nothing like it"), ..Default::default() });
    assert_eq!(read_text(&none, false, Default::default()), "Nothing matches \"nothing like it\".\n");
}

#[test]
fn a_ref_under_a_web_area_whose_url_cannot_be_read_is_walled() {
    let node = |pid: i32, role: &str, children| Node { key: Element::application(pid), role: role.into(), subrole: String::new(), title: String::new(), value: String::new(), chars: None, enabled: true, focused: false, frame: None, other_app: false, children };
    // No such processes: the web area's AXURL read fails, so its URL is unknown.
    let tree = node(2_000_001, "AXWindow", vec![node(2_000_002, "AXWebArea", vec![node(2_000_003, "AXButton", Vec::new())]), node(2_000_004, "AXButton", Vec::new())]);
    record("unknown-url-test", "com.example.browser", &tree, 50, Shape::default(), true, Filter::default());
    assert!(Element::application(2_000_002).url().is_none(), "a failed read is unknown, not empty");
    assert!(in_walled_page("unknown-url-test", "com.example.browser", &Element::application(2_000_003)), "the button under it is walled");
    assert!(!in_walled_page("unknown-url-test", "com.example.browser", &Element::application(2_000_004)), "a native button outside any page is not");
}

#[test]
fn an_unknown_page_is_noted_in_the_read() {
    let tree = rows(2);
    let read = Read { unknown_page: true, ..record("unknown-page-note", "com.example.app", &tree, 50, Shape::default(), false, Filter::default()) };
    assert!(read_text(&read, true, tree::Show::default()).contains(UNKNOWN_PAGE));
}

/// No `extern` block under src/computer declares a private (`_`-prefixed) function: one that a
/// future macOS drops would stop PandaCode from launching. Look those up with dlsym.
#[test]
fn no_private_symbol_is_linked_at_load_time() {
    fn scan(dir: &std::path::Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                let mut depth = 0usize;
                for line in source.lines() {
                    let trimmed = line.trim();
                    if depth == 0 && trimmed.contains("extern \"") && trimmed.ends_with('{') && !trimmed.contains("fn ") {
                        depth = 1;
                        continue;
                    }
                    if depth > 0 {
                        if trimmed.contains("fn _") {
                            found.push(format!("{}: {trimmed}", path.display()));
                        }
                        depth = (depth + trimmed.matches('{').count()).saturating_sub(trimmed.matches('}').count());
                    }
                }
            }
        }
    }
    let mut found = Vec::new();
    scan(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/computer"), &mut found);
    assert!(found.is_empty(), "private symbols linked at load time: {found:?}");
}

#[test]
fn a_recheck_fails_closed() {
    let urls = |list: &[Option<&str>]| list.iter().map(|u| u.map(String::from)).collect::<Vec<_>>();
    let known = [1, 2];
    assert_eq!(recheck_result(urls(&[Some("https://a/"), Some("")]), None, &known), (vec!["https://a/".to_string(), String::new()], true), "no search: the URLs");
    assert!(recheck_result(urls(&[Some("https://a/"), Some("")]), Some(Ok(vec![2, 1])), &known).1, "the search finds only known areas");
    assert!(!recheck_result(urls(&[Some("https://a/"), None]), None, &known).1, "a URL that did not answer");
    assert!(!recheck_result(urls(&[Some("https://a/")]), Some(Ok(vec![3])), &known).1, "a new web area");
    assert!(!recheck_result(urls(&[Some("https://a/")]), Some(Err(())), &known).1, "the search did not answer");
}

#[test]
fn a_baseline_is_a_whole_remembered_read() {
    assert!(!has_baseline("baseline-test", "com.example.app"), "nothing read yet");
    let tree = rows(2);
    record("baseline-test", "com.example.app", &tree, 50, Shape::default(), true, Filter::default());
    assert!(has_baseline("baseline-test", "com.example.app"));
    record("baseline-test-partial", "com.example.app", &tree, 50, Shape { partial: true, ..Shape::default() }, true, Filter::default());
    assert!(!has_baseline("baseline-test-partial", "com.example.app"), "a partial read is no baseline");
}

#[test]
fn describe_fails_without_an_answer() {
    assert!(Element::application(2_000_009).describe().is_none(), "no such process: the batched call fails");
}

fn app(pid: i32, bundle: &str) -> App {
    App { pid, bundle_id: bundle.into(), name: bundle.into(), active: false, hidden: false }
}

#[test]
fn an_unknown_front_app_refuses() {
    let refused = front_refusal(None).expect("no front app read: refused");
    assert!(refused.message.starts_with("Not done: "), "{}", refused.message);
    assert!(front_refusal(Some(app(2, "com.apple.TextEdit"))).is_none());
    assert!(front_refusal(Some(app(2, "com.1password.1password"))).is_some());
}

#[test]
fn an_unreadable_focused_window_owner_refuses() {
    let target = app(10, "com.apple.TextEdit");
    let never = |_: i32| false;
    let nobody = |_: i32| -> Option<App> { None };
    assert!(owner_refusal(&target, None, never, nobody).is_none(), "no focused window (hidden app)");
    assert!(owner_refusal(&target, Some(Some(10)), never, |_| panic!("the app's own window: no lookup")).is_none());
    let unread = owner_refusal(&target, Some(None), never, nobody).expect("an unreadable pid refuses");
    assert!(unread.message.starts_with("Not done: "), "{}", unread.message);
    assert!(owner_refusal(&target, Some(Some(11)), never, nobody).is_some(), "an owner that can't be looked up refuses");
    assert!(owner_refusal(&target, Some(Some(11)), never, |pid| Some(app(pid, "com.apple.Safari"))).is_none(), "an unprotected owner");
    assert!(owner_refusal(&target, Some(Some(11)), |pid| pid == 11, |pid| Some(app(pid, "com.example.own"))).is_some(), "this process's window");
}

#[test]
fn a_normal_snapshot_does_not_read_the_window_list() {
    let reads = std::cell::Cell::new(0);
    let windows = ["Inbox".to_string(), "Draft".to_string()];
    let list = || {
        reads.set(reads.get() + 1);
        &windows[..]
    };
    let title = |w: &String| w.clone();
    assert_eq!(choose(None, || Some("Draft".to_string()), list, title, || false), Ok(Some("Draft".into())));
    assert_eq!(reads.get(), 0, "the focused window is used as it is");
    assert_eq!(choose(None, || None, list, title, || false), Ok(Some("Inbox".into())), "no focused or main window: the first");
    assert_eq!(choose(Some("draft"), || panic!("a query never asks for the front window"), list, title, || false), Ok(Some("Draft".into())));
    assert_eq!(choose(Some("1"), || None, list, title, || false), Ok(Some("Draft".into())));
    assert_eq!(reads.get(), 3, "the list only for the fallback and queries");
    assert_eq!(choose(None, || None, list, title, || true), Ok(None), "a hung app: no list read after the timeout");
    assert_eq!(reads.get(), 3);
    let empty = || &[][..];
    assert_eq!(choose(Some("x"), || None, empty, title, || true), Err(()), "late with no windows: not answering");
}


#[test]
fn an_objective_c_exception_becomes_an_error() {
    use objc2_foundation::{NSException, NSString};
    let raised = guarded(|| -> u8 {
        // SAFETY: a plain NSException with no user info.
        let exception = unsafe { NSException::exceptionWithName_reason_userInfo(&NSString::from_str("NSRangeException"), Some(&NSString::from_str("index 3 beyond bounds")), None) };
        exception.raise()
    });
    assert_eq!(raised, Err("macOS raised an error: NSRangeException: index 3 beyond bounds".into()));
    assert_eq!(guarded(|| 7), Ok(7), "no exception: the value");
}

#[test]
fn a_runs_first_read_is_whole_and_later_reads_diff() {
    let (session, bundle) = ("run-test", "com.example.app");
    record(session, bundle, &rows(3), 50, Shape::default(), true, Filter::default());
    let e1 = element(session, bundle, "e1").expect("run 1's ref");
    new_run(session);
    new_run("run-test-other");
    assert!(kept_tree(session, bundle).is_none() && baseline_window(session, bundle).is_none(), "no baseline from run 1");
    let whole = record(session, bundle, &rows(4), 50, Shape::default(), true, Filter::default());
    let text = read_text(&whole, false, Default::default());
    assert!(!text.starts_with("Changes since the last read"), "{text}");
    assert!(text.contains("row 1") && text.contains("row 4"), "{text}");
    assert!(element(session, bundle, "e1").ok() == Some(e1), "refs carry across runs");
    let next = record(session, bundle, &rows(5), 50, Shape::default(), true, Filter::default());
    let text = read_text(&next, false, Default::default());
    assert!(text.starts_with("Changes since the last read"), "{text}");
}

#[test]
fn forgetting_a_session_drops_only_it() {
    for session in ["forget-a", "forget-b"] {
        record(session, "com.example.app", &rows(2), 50, Shape::default(), true, Filter::default());
    }
    forget_session("forget-a");
    assert!(element("forget-a", "com.example.app", "e1").is_err());
    assert!(!has_baseline("forget-a", "com.example.app"));
    assert!(element("forget-b", "com.example.app", "e1").is_ok());
    assert!(has_baseline("forget-b", "com.example.app"));
}
