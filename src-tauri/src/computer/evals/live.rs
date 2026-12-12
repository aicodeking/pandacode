//! The live eval runner: each step as the run module does it, minus the approval prompt and
//! window events (no app here). `cargo test --lib computer::evals -- --ignored --nocapture`
use serde_json::{json, Value};
use std::time::{Duration, Instant};

use super::super::mac::{self, act, apps};
use super::super::{actions, activity::Failure, policy, tree};
use super::{fill, judge, median, ref_of, Case};

/// A case's own window (TextEdit document or Finder folder) and how to tidy it away.
struct Setup {
    doc: String,
    path: Option<std::path::PathBuf>,
}

fn open(args: &[&str]) -> Result<(), String> {
    let status = std::process::Command::new("/usr/bin/open").args(args).status().map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err(format!("open {args:?} failed")) }
}

/// Waits until `app` shows a window whose title holds `title`.
fn wait_window(app: &str, title: &str) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if apps::find(app).and_then(|a| mac::target(a, Some(title), None).ok()).is_some_and(|t| t.title.contains(title)) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!("{app} did not show {title:?}"))
}

fn setup(kind: Option<&str>, browser: &str) -> Result<Setup, String> {
    let name = format!("pandacode-eval-{}", uuid::Uuid::new_v4().simple());
    match kind {
        Some("textedit-doc") => {
            let path = std::env::temp_dir().join(format!("{name}.txt"));
            std::fs::write(&path, "").map_err(|e| e.to_string())?;
            open(&["-g", "-a", "TextEdit", &path.to_string_lossy()])?;
            wait_window("com.apple.TextEdit", &name)?;
            Ok(Setup { doc: name, path: Some(path) })
        }
        Some("finder-dir") => {
            let path = std::env::temp_dir().join(&name);
            std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            for file in ["eval-a.txt", "eval-b.txt"] {
                std::fs::write(path.join(file), "eval").map_err(|e| e.to_string())?;
            }
            open(&["-g", &path.to_string_lossy()])?;
            wait_window("com.apple.finder", &name)?;
            Ok(Setup { doc: name, path: Some(path) })
        }
        Some("browser-window") => {
            open(&["-g", "-a", browser, "about:blank"])?;
            std::thread::sleep(Duration::from_millis(1500));
            Ok(Setup { doc: String::new(), path: None })
        }
        _ => Ok(Setup { doc: String::new(), path: None }),
    }
}

fn teardown(setup: Setup, app: &str) {
    if let Some(target) = (!setup.doc.is_empty()).then(|| apps::find(app).and_then(|a| mac::target(a, Some(&setup.doc), None).ok())).flatten() {
        if let Some(close) = target.window.element("AXCloseButton") {
            let _ = close.perform_quick("AXPress");
        }
    }
    if let Some(path) = setup.path {
        let _ = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
    }
}

fn string(args: &Value, key: &str) -> Option<String> {
    args[key].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// The running app, behind the policy (`run::allowed`).
fn resolve(query: &str) -> Result<apps::App, String> {
    let app = apps::find(query).ok_or_else(|| mac::not_running(query))?;
    match policy::denied(&app.bundle_id, app.pid as u32 == std::process::id(), false) {
        Some(reason) => Err(Failure::refused(reason).message),
        None => Ok(app),
    }
}

fn snapshot(session: &str, args: &Value) -> Result<String, String> {
    let target = mac::target(resolve(&string(args, "app").unwrap_or_default())?, string(args, "window").as_deref(), None)?;
    let query = string(args, "query");
    let roles: Vec<String> = args["roles"].as_array().map(|l| l.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    let narrow = mac::Narrow { filter: mac::Filter { query: query.as_deref(), roles: &roles, ..Default::default() }, ..Default::default() };
    let read = mac::read(session, &target, Some(mac::DEFAULT_NODES), true, &narrow, &|| false, None);
    Ok(mac::header(&target) + &mac::read_text(&read, args["full"].as_bool() == Some(true), tree::Show::default()))
}

/// One batch and its settled read, as `run::run_act` does; also the number of actions.
fn act_batch(session: &str, args: &Value) -> (Result<String, String>, usize) {
    let parsed = actions::parse(&args["actions"]);
    let count = parsed.as_ref().map_or(0, Vec::len);
    let result = parsed.and_then(|actions| {
        let target = mac::target(resolve(&string(args, "app").unwrap_or_default())?, string(args, "window").as_deref(), None)?;
        let check = || mac::guard(&target.app, false).map(|_| ());
        let run = act::Run { session, target: &target, stopped: &|| None, guard: &check, point: &|_, _| {}, after: &|| None, windows: Default::default() };
        let (done, failure) = run.all(&actions);
        let mut text: String = done.iter().enumerate().map(|(i, r)| format!("{i}. {r}\n")).collect();
        if let Some((index, error)) = failure {
            return Err(format!("{}\nAction {index} did not finish.\n{text}", error.message));
        }
        let never = || false;
        let read = act::settle(target.app.pid, &never, || mac::ax::fingerprint(target.app.pid, &target.window), || mac::read(session, &target, None, false, &mac::Narrow::default(), &never, None));
        mac::remember(session, &target.app.bundle_id, &read);
        text += &mac::read_text(&read, false, tree::Show::default());
        Ok(text)
    });
    (result, count)
}

fn app_action(args: &Value) -> Result<String, String> {
    let query = string(args, "app").unwrap_or_default();
    match string(args, "action").as_deref() {
        Some("list") => Ok(json!(apps::list().iter().map(|a| &a.name).collect::<Vec<_>>()).to_string()),
        Some("launch") => {
            let (bundle, name) = apps::find(&query).map(|a| (a.bundle_id, a.name)).or_else(|| apps::installed_bundle(&query)).ok_or_else(|| format!("No app named {query}."))?;
            if let Some(reason) = policy::denied(&bundle, false, false) {
                return Err(Failure::refused(reason).message);
            }
            apps::launch(&bundle, false).map(|a| format!("{name} ({}) is running.", a.bundle_id))
        }
        Some("quit") => resolve(&query).and_then(|a| apps::quit(a.pid)).map(|()| "Asked to quit.".into()),
        other => Err(format!("The eval runner does not run app action {other:?}.")),
    }
}

struct Row {
    id: String,
    passed: Result<(), String>,
    time: Duration,
    calls: usize,
}

fn run_case(case: &Case, browser: &str, per_action: &mut Vec<f64>) -> Row {
    let started = Instant::now();
    let app = if case.app == "$browser" { browser } else { case.app.as_str() };
    let mut calls = 0;
    let passed = setup(case.setup.as_deref(), browser).and_then(|ready| {
        let session = format!("eval-{}", case.id);
        let mut trees = String::new();
        let mut outcome = Ok(());
        for (index, step) in case.steps.iter().enumerate() {
            let args = match fill(&step.args, &ready.doc, browser, &|needle| ref_of(&trees, needle)) {
                Ok(args) => args,
                Err(error) => {
                    outcome = Err(format!("step {index}: {error}"));
                    break;
                }
            };
            calls += 1;
            let call = Instant::now();
            let result = match step.tool.as_str() {
                "snapshot" => snapshot(&session, &args),
                "act" => {
                    let (result, count) = act_batch(&session, &args);
                    per_action.extend(std::iter::repeat_n(call.elapsed().as_secs_f64() * 1000.0 / count.max(1) as f64, count));
                    result
                }
                "app" => app_action(&args),
                _ => Ok(json!(apps::list().iter().map(|a| &a.name).collect::<Vec<_>>()).to_string()),
            };
            if let Ok(text) = &result {
                trees += text;
            }
            if let Err(why) = judge(&result, &step.expect) {
                outcome = Err(format!("step {index} ({}): {why}", step.tool));
                break;
            }
        }
        teardown(ready, app);
        outcome
    });
    Row { id: case.id.clone(), passed, time: started.elapsed(), calls }
}

#[test]
#[ignore = "drives real apps; needs Accessibility for the test runner"]
fn live_evals() {
    assert!(mac::ax::trusted(false), "grant Accessibility to the app running the tests");
    let browser = std::env::var("PANDACODE_EVAL_BROWSER").unwrap_or_else(|_| "Safari".into());
    let only = std::env::var("PANDACODE_EVAL_CASE").ok();
    let mut per_action = Vec::new();
    let rows: Vec<Row> = super::cases().unwrap().iter().filter(|c| only.as_deref().is_none_or(|id| id == c.id)).map(|c| run_case(c, &browser, &mut per_action)).collect();
    println!("\n| case | result | time | tool calls |\n|---|---|---|---|");
    for row in &rows {
        let result = match &row.passed {
            Ok(()) => "pass".to_string(),
            Err(why) => format!("FAIL: {}", why.replace('|', "/").replace('\n', " ")),
        };
        println!("| {} | {result} | {} ms | {} |", row.id, row.time.as_millis(), row.calls);
    }
    let total: Duration = rows.iter().map(|r| r.time).sum();
    let passed = rows.iter().filter(|r| r.passed.is_ok()).count();
    let median = median(per_action).map_or("n/a".into(), |ms| format!("{ms:.0} ms"));
    println!("\n{passed}/{} passed, {} ms total, {} tool calls, median {median} per action ({browser} for browser cases)", rows.len(), total.as_millis(), rows.iter().map(|r| r.calls).sum::<usize>());
    assert_eq!(passed, rows.len(), "some eval cases failed");
}
