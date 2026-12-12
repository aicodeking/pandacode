//! Computer-use eval cases (`evals/cases.json`): an app, a goal and steps written as the
//! agent's tool calls (status, snapshot, act, app) with what each result must show.
//!
//! - Always: every case parses, names an existing tool and passes the tools' own argument
//!   check (`tools::validate`).
//! - Live (macOS, Accessibility granted to the test runner, ignored by default):
//!   `cargo test --lib computer::evals -- --ignored --nocapture`
//!   runs every case through the native layer the run module drives (`mac::target`,
//!   `mac::read`, `act::Run`, `act::settle`, the app policy) and prints a table: pass/fail,
//!   time, tool calls and the median latency per action. The user's approval prompt and the
//!   window events need the app, so they are skipped: the runner is the user.
//!   `PANDACODE_EVAL_BROWSER="Google Chrome"` runs the browser cases in Chrome (default Safari);
//!   `PANDACODE_EVAL_CASE=<id>` runs one case.
use serde::Deserialize;
use serde_json::Value;

const CASES: &str = include_str!("evals/cases.json");
/// The tools a step may name (`tools::catalog`, without the prefix); handoff needs a person.
const STEP_TOOLS: [&str; 4] = ["status", "snapshot", "act", "app"];
const SETUPS: [&str; 3] = ["textedit-doc", "finder-dir", "browser-window"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub id: String,
    pub app: String,
    pub goal: String,
    #[serde(default)]
    pub setup: Option<String>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub tool: String,
    pub args: Value,
    pub expect: Expect,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    /// Text the result must hold.
    #[serde(default)]
    pub contains: Vec<String>,
    /// Text the result must not hold.
    #[serde(default)]
    pub absent: Vec<String>,
    /// The call must be refused (`Refused: …`); otherwise it must succeed.
    #[serde(default)]
    pub refused: bool,
}

pub fn cases() -> Result<Vec<Case>, String> {
    serde_json::from_str(CASES).map_err(|e| format!("evals/cases.json: {e}"))
}

/// `args` with the placeholders filled: `$doc` (the setup's window), `$browser` and
/// `$find:<text>` (the ref of the last tree line holding `<text>`, through `find`).
fn fill(args: &Value, doc: &str, browser: &str, find: &dyn Fn(&str) -> Option<String>) -> Result<Value, String> {
    Ok(match args {
        Value::String(s) if s == "$doc" => Value::String(doc.into()),
        Value::String(s) if s == "$browser" => Value::String(browser.into()),
        Value::String(s) => match s.strip_prefix("$find:") {
            Some(needle) => Value::String(find(needle).ok_or_else(|| format!("no tree line holds {needle:?}"))?),
            None => args.clone(),
        },
        Value::Array(items) => Value::Array(items.iter().map(|v| fill(v, doc, browser, find)).collect::<Result<_, _>>()?),
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| fill(v, doc, browser, find).map(|v| (k.clone(), v))).collect::<Result<_, _>>()?),
        _ => args.clone(),
    })
}

/// The ref (`e12`) of the newest line in `trees` that holds `needle`.
fn ref_of(trees: &str, needle: &str) -> Option<String> {
    trees.lines().rev().filter(|line| line.contains(needle)).find_map(|line| {
        let token = line.split_whitespace().next()?;
        (token.len() > 1 && token.starts_with('e') && token[1..].bytes().all(|b| b.is_ascii_digit())).then(|| token.to_string())
    })
}

/// Whether a result (Ok text or Err message) meets `expect`; the reason when it does not.
fn judge(result: &Result<String, String>, expect: &Expect) -> Result<(), String> {
    let text = match (result, expect.refused) {
        (Ok(text), false) => text,
        (Err(error), true) if error.starts_with(super::activity::REFUSED) => error,
        (Ok(_), true) => return Err("expected a refusal, the call succeeded".into()),
        (Err(error), _) => return Err(format!("failed: {}", error.lines().next().unwrap_or_default())),
    };
    if let Some(missing) = expect.contains.iter().find(|needle| !text.contains(needle.as_str())) {
        return Err(format!("missing {missing:?}"));
    }
    match expect.absent.iter().find(|needle| text.contains(needle.as_str())) {
        Some(found) => Err(format!("still holds {found:?}")),
        None => Ok(()),
    }
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    Some(if values.len().is_multiple_of(2) { (values[mid - 1] + values[mid]) / 2.0 } else { values[mid] })
}

#[cfg(target_os = "macos")]
mod live;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_case_parses_and_uses_real_tools_and_arguments() {
        let cases = cases().unwrap();
        assert!(cases.len() >= 8, "{} cases", cases.len());
        let catalog: Vec<String> = super::super::tools::catalog().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        let mut ids = std::collections::HashSet::new();
        for case in &cases {
            assert!(ids.insert(case.id.as_str()), "duplicate id {}", case.id);
            assert!(!case.goal.trim().is_empty() && !case.steps.is_empty(), "{}", case.id);
            assert!(case.setup.as_deref().is_none_or(|s| SETUPS.contains(&s)), "{}: setup {:?}", case.id, case.setup);
            assert!(case.steps.iter().any(|s| s.expect.refused || !s.expect.contains.is_empty() || !s.expect.absent.is_empty()), "{}: nothing is checked", case.id);
            for (index, step) in case.steps.iter().enumerate() {
                assert!(STEP_TOOLS.contains(&step.tool.as_str()), "{} step {index}: {}", case.id, step.tool);
                let name = format!("pandacode_computer_{}", step.tool);
                assert!(catalog.iter().any(|n| n.ends_with(&name)), "{name} is not in the catalog");
                let args = fill(&step.args, "doc.txt", "Safari", &|_| Some("e1".into())).unwrap();
                super::super::tools::validate(&name, &args).unwrap_or_else(|e| panic!("{} step {index}: {e}", case.id));
            }
        }
        let apps: std::collections::HashSet<&str> = cases.iter().map(|c| c.app.as_str()).collect();
        for app in ["TextEdit", "Finder", "Calculator", "System Settings", "$browser"] {
            assert!(apps.contains(app), "no case for {app}");
        }
    }

    #[test]
    fn refs_and_judging() {
        let trees = "e1 window \"Doc\"\n e4 textarea =\"\"\n e9 button \"Press me\"\n";
        assert_eq!(ref_of(trees, "textarea").as_deref(), Some("e4"));
        assert_eq!(ref_of(trees, "Press me").as_deref(), Some("e9"));
        assert_eq!(ref_of(trees, "missing"), None);
        assert_eq!(ref_of("No changes.\n", "changes"), None, "only ref lines");
        let find = |needle: &str| ref_of(trees, needle);
        assert_eq!(fill(&serde_json::json!({"app":"$browser","window":"$doc","actions":[{"ref":"$find:textarea"}]}), "d", "Safari", &find).unwrap(), serde_json::json!({"app":"Safari","window":"d","actions":[{"ref":"e4"}]}));
        assert!(fill(&serde_json::json!({"ref":"$find:nope"}), "d", "b", &find).is_err());
        let want = Expect { contains: vec!["42".into()], absent: vec!["beta".into()], refused: false };
        assert!(judge(&Ok("= 42".into()), &want).is_ok());
        assert!(judge(&Ok("= 41".into()), &want).is_err());
        assert!(judge(&Ok("42 beta".into()), &want).is_err());
        assert!(judge(&Err("Failed".into()), &want).is_err());
        let refused = Expect { refused: true, ..Expect::default() };
        assert!(judge(&Err("Refused: protected".into()), &refused).is_ok());
        assert!(judge(&Err("Not done: stopped".into()), &refused).is_err());
        assert!(judge(&Ok("ran".into()), &refused).is_err());
        assert_eq!(median(vec![3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(vec![4.0, 1.0, 2.0, 3.0]), Some(2.5));
        assert_eq!(median(Vec::new()), None);
    }
}
