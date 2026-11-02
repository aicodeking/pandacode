use super::*;
use crate::design::{system_save, write as write_artboard, DesignTokens};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8};
use std::sync::{Arc, Mutex};

struct TempCheckout(PathBuf);
impl TempCheckout {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("pandacode-design-mode-test-{}", storage::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempCheckout {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const VALID_DESIGN_DOC_V1: &str = r#"# Product Design Specification

## Design Philosophy & Aesthetic Direction
Our visual philosophy centers on calm editorial precision, high signal-to-noise typography, and restrained tactile craft. Every surface communicates hierarchy without decorative clutter, keeping interactive focus unmistakable in both light and dark themes.

## Visual Foundations, Color Palette & Typography
- Surfaces: crisp neutral canvas tokens with subtle 1px hairline borders and soft diffused elevation.
- Color semantics: accessible primary accent, semantic success/warning/danger states, and high-contrast ink tokens.
- Typography: disciplined type scale with clear tabular numerals and readable measure.
- Spacing: 4px baseline rhythm across cards, rails, and dialogs.

## Components, Layout, Motion & Accessibility
- Layout grid adapts cleanly across desktop and narrow viewports with responsive gutters.
- Interactive components expose visible focus rings, keyboard navigation, and WCAG AA contrast.
- Motion uses short critically-damped transitions and honors reduced-motion preferences.
"#;

const VALID_DESIGN_DOC_V2: &str = r#"# Product Design Specification (Refined After Multi-Model Critique)

## Design Philosophy & Aesthetic Direction
Synthesized from multi-model exploration and critique: editorial precision paired with warmer neutral ink hierarchy, tighter toolbar rhythm, and unmistakable primary call-to-action affordances across both light and dark modes.

## Visual Foundations, Color Palette & Typography
- Surfaces: refined two-tier card/inner-card elevation tokens and hairline borders calibrated for dark contrast.
- Color semantics: tuned accent ink contrast and clear status tones for live agent progress.
- Typography: tightened heading tracking, tabular numeric counters, and clear 13px/15px body steps.
- Spacing: strict 8px/12px/16px layout grid with generous hit targets.

## Components, Layout, Motion & Accessibility
- Layout grid prevents panel crowding and preserves stable viewport framing at 390px and 1280px.
- Keyboard navigation, roving tabindex, ARIA live announcements, and AA/AAA contrast checks verified.
- Motion keeps transitions under 180ms with instant reduced-motion fallbacks.
"#;

fn write_design_doc(root: &Path, content: &str) {
    // Sleep briefly when updating so mtime/fingerprint changes deterministically even on coarse FS.
    if root.join("DESIGN.md").exists() {
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    std::fs::write(root.join("DESIGN.md"), content).unwrap();
}

fn write_tokens(root: &Path) {
    system_save(root, DesignTokens::default(), "# Design System\nToken architecture.\n").unwrap();
}

fn write_sample_board(root: &Path, name: &str) {
    write_artboard(
        root,
        name,
        "<!doctype html><html><head><style>body{font-family:system-ui;padding:24px}</style></head><body><main><h1>Artboard</h1></main></body></html>",
    )
    .unwrap();
}

fn multi_model_config(design_mode: Option<DesignModeConfig>) -> TeamConfig {
    TeamConfig {
        auto: false,
        roster_only: false,
        name: None,
        workers: vec![
            WorkerProfile {
                id: "m1".into(),
                name: "Claude Opus".into(),
                provider: "claude".into(),
                model: "claude-opus-4".into(),
                reasoning_effort: None,
            },
            WorkerProfile {
                id: "m2".into(),
                name: "Codex GPT-5".into(),
                provider: "codex".into(),
                model: "gpt-5".into(),
                reasoning_effort: None,
            },
            WorkerProfile {
                id: "m3".into(),
                name: "Kimi K2".into(),
                provider: "kimi".into(),
                model: "kimi-k2".into(),
                reasoning_effort: None,
            },
        ],
        catalog: Vec::new(),
        max_parallel: 4,
        max_rounds: 8,
        max_assignments: 24,
        workspace: "shared".into(),
        summary_limit: 2000,
        lead_guidance: None,
        environment: Default::default(),
        use_global_environment: true,
        council: None,
        design_mode,
    }
}

fn single_model_config(design_mode: Option<DesignModeConfig>) -> TeamConfig {
    let mut cfg = multi_model_config(design_mode);
    cfg.workers.truncate(1);
    cfg
}

fn setup_team(root: &Path, cfg: TeamConfig) -> (AppState, String) {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(root).unwrap();
    let parent = store
        .create_session(&project.id, "claude", "claude-opus-4", "ask")
        .unwrap();
    let mut team = new_team(parent.id.clone(), cfg);
    team.status = "running".into();
    team.generation = 1;
    team.round = 1;
    team.objective = "Redesign the workspace dashboard.".into();
    team.design_since = storage::now();
    save(&store, &mut team).unwrap();
    let state = AppState {
        store: Arc::new(Mutex::new(store)),
        agents: Arc::new(Mutex::new(HashMap::new())),
        terminals: Arc::new(Mutex::new(HashMap::new())),
        shutdown: AtomicU8::new(0),
    };
    (state, parent.id)
}

fn load_team(state: &AppState, sid: &str) -> TeamSnapshot {
    load(&state.store.lock().unwrap(), sid).unwrap().unwrap()
}

fn call_lead(state: &AppState, sid: &str, name: &str, args: Value) -> Result<Value> {
    let gen = load_team(state, sid).generation;
    dispatch_state(state, sid, gen, name, args, &AtomicBool::new(false)).map(|(v, _)| v)
}

fn complete_worker(state: &AppState, sid: &str, worker_id: &str) {
    let mut team = load_team(state, sid);
    let now = storage::now();
    let w = team.workers.iter_mut().find(|w| w.id == worker_id).unwrap();
    w.status = "completed".into();
    w.updated_at = now;
    w.summary = format!("Completed {}", w.name);
    if !w.read_only {
        w.wrote_at = now;
    }
    team.dispatch_revision += 1;
    w.result_revision = team.dispatch_revision;
    save(&state.store.lock().unwrap(), &mut team).unwrap();
}

fn record_change(state: &AppState, sid: &str, paths: &[&str], at: i64) {
    let files: Vec<_> = paths
        .iter()
        .map(|p| crate::turn_changes::ChangedFile {
            path: (*p).to_string(),
            old_path: None,
            status: "modified".into(),
            additions: Some(5),
            deletions: Some(1),
            binary: false,
            truncated: false,
        })
        .collect();
    let details: Vec<_> = paths
        .iter()
        .map(|p| crate::turn_changes::TurnChangeDiff {
            path: (*p).to_string(),
            old_path: None,
            patch: "+line\n".into(),
            binary: false,
            truncated: false,
            error: None,
        })
        .collect();
    let summary = crate::turn_changes::TurnChanges {
        id: uuid::Uuid::new_v4().to_string(),
        files,
        additions: paths.len() * 5,
        deletions: paths.len(),
        truncated: false,
        concurrent: false,
        attributed: true,
        error: None,
    };
    let checkout = {
        let store = state.store.lock().unwrap();
        store
            .session(sid)
            .ok()
            .and_then(|session| {
                crate::checkout::StoredCheckout::from_store(&store, &session.project_id, Some(sid)).ok()
            })
    };
    let checkout_token = checkout.and_then(|c| c.with_resolved(crate::checkout::checkout_token).ok());
    crate::turn_changes::persist_with_write_times(
        &state.store.lock().unwrap(),
        sid,
        crate::turn_changes::Captured { summary, details },
        crate::turn_changes::WriteTimes {
            last_write_at: at,
            own_path_times: None,
            checkout_token,
            own_path_tokens: None,
        },
    )
    .unwrap();
}

#[test]
fn config_validation_defaults_and_legacy_deserialization() {
    let default = DesignModeConfig::default();
    assert_eq!(
        default,
        DesignModeConfig {
            variations: 3,
            rounds: 2,
            implement: true
        }
    );
    assert!(default.validate().is_ok());

    for good in [
        DesignModeConfig { variations: 2, rounds: 1, implement: false },
        DesignModeConfig { variations: 6, rounds: 5, implement: true },
    ] {
        assert!(good.validate().is_ok(), "{good:?}");
    }
    for bad in [
        DesignModeConfig { variations: 0, rounds: 2, implement: true },
        DesignModeConfig { variations: 1, rounds: 2, implement: true },
        DesignModeConfig { variations: 7, rounds: 2, implement: true },
        DesignModeConfig { variations: 3, rounds: 0, implement: true },
        DesignModeConfig { variations: 3, rounds: 6, implement: true },
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }

    // Partial JSON fills defaults; unknown fields are rejected.
    let parsed: DesignModeConfig = serde_json::from_value(json!({"variations": 4})).unwrap();
    assert_eq!(parsed, DesignModeConfig { variations: 4, rounds: 2, implement: true });
    assert!(serde_json::from_value::<DesignModeConfig>(json!({"unknown": 1})).is_err());

    // Pre-Design-Mode TeamSnapshot JSON still parses cleanly.
    let dir = TempCheckout::new();
    let (state, sid) = setup_team(dir.path(), multi_model_config(None));
    let mut json_team = serde_json::to_value(load_team(&state, &sid)).unwrap();
    assert!(json_team["config"].get("designMode").is_none());
    let obj = json_team.as_object_mut().unwrap();
    for key in [
        "designSince",
        "designStatus",
        "designAccepted",
        "designSkipToImplement",
        "designSkipToImplementAt",
        "designDocBaselineRev",
        "designImplementedAt",
        "designPendingWake",
    ] {
        obj.remove(key);
    }
    let back: TeamSnapshot = serde_json::from_value(json_team).unwrap();
    assert!(back.config.design_mode.is_none());
    assert_eq!(back.design_since, 0);
    assert_eq!(back.design_implemented_at, 0);
}

#[test]
fn ipc_set_advance_accept_mirror_refusal_and_profile_stripping() {
    let dir = TempCheckout::new();
    let (state, sid) = setup_team(dir.path(), multi_model_config(None));
    {
        let mut team = load_team(&state, &sid);
        team.status = "ready".into();
        save(&state.store.lock().unwrap(), &mut team).unwrap();
    }

    // Validation on set.
    let bad = design_mode::set(
        &state,
        &sid,
        Some(DesignModeConfig { variations: 9, rounds: 2, implement: true }),
    );
    assert!(bad.is_err());

    // Turning on while idle initializes design_since and waiting status.
    let team = design_mode::set(&state, &sid, Some(DesignModeConfig::default())).unwrap();
    assert!(team.config.design_mode.is_some());
    assert!(team.design_since > 0);
    assert_eq!(team.design_status.as_ref().unwrap().stage, "waiting");

    // Profiles strip design_mode (both save_profile and remember).
    let setup = profiles::TeamSetup {
        architect: profiles::ModelSelection {
            provider: "claude".into(),
            model: "claude-opus-4".into(),
            reasoning_effort: None,
        },
        config: multi_model_config(Some(DesignModeConfig::default())),
    };
    {
        let store = state.store.lock().unwrap();
        let lib = profiles::save_profile(&store, None, "Designers".into(), setup.clone()).unwrap();
        assert!(lib.profiles[0].setup.config.design_mode.is_none());
        profiles::remember(&store, Some(setup.clone()), None).unwrap();
        let lib = profiles::read(&store).unwrap();
        assert!(lib.last_setup.unwrap().config.design_mode.is_none());
    }

    // architect_configure preserves active task's design_mode when new setup omits it.
    let configured = configure_state(
        &state,
        &sid,
        Some(multi_model_config(None)),
        None,
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(configured.config.design_mode, Some(DesignModeConfig::default()));

    // Mirror sessions refuse set / advance / accept.
    {
        let store = state.store.lock().unwrap();
        store
            .db
            .execute("UPDATE sessions SET remote_device='mac-mini' WHERE id=?1", [&sid])
            .unwrap();
    }
    assert!(design_mode::set(&state, &sid, None).is_err());
    assert!(design_mode::advance(&state, &sid).is_err());
    assert!(design_mode::accept(&state, &sid).is_err());
}

#[test]
fn dispatch_schema_validation_and_critique_forces_read_only() {
    assert_eq!(TOOL_CATALOG_VERSION, 14);
    let schema = dispatch_tool(false);
    let props = &schema["inputSchema"]["properties"]["assignments"]["items"]["properties"];
    assert_eq!(
        props["designPhase"]["enum"],
        json!(["philosophy", "system", "variation", "critique", "implement"])
    );
    assert_eq!(props["designLabel"]["type"], json!("string"));

    let dir = TempCheckout::new();
    // Design Mode off -> refuses designPhase & designLabel.
    let (state_off, sid_off) = setup_team(dir.path(), multi_model_config(None));
    let err = call_lead(
        &state_off,
        &sid_off,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"p1","profileId":"m1","name":"Phil","prompt":"Write DESIGN.md","files":["DESIGN.md"],"designPhase":"philosophy"
        }]}),
    )
    .unwrap_err();
    assert!(err.contains("Design Mode is off"), "{err}");

    // Design Mode on + Council on.
    let mut cfg = multi_model_config(Some(DesignModeConfig::default()));
    cfg.council = Some(CouncilConfig::default());
    let (state, sid) = setup_team(dir.path(), cfg);

    // Refuses combining councilLens + designPhase.
    let err = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"both","profileId":"m1","name":"Both","prompt":"Do both","files":[],"councilLens":"ux","designPhase":"philosophy"
        }]}),
    )
    .unwrap_err();
    assert!(err.contains("combine councilLens and designPhase"), "{err}");

    // Refuses invalid designLabel and label without phase.
    for bad_label in ["", "   ", &"x".repeat(81), "bad\nlabel"] {
        let err = call_lead(
            &state,
            &sid,
            "pandacode_dispatch_workers",
            json!({"assignments":[{
                "key":"lbl","profileId":"m1","name":"Phil","prompt":"Write DESIGN.md","files":["DESIGN.md"],"designPhase":"philosophy","designLabel":bad_label
            }]}),
        )
        .unwrap_err();
        assert!(err.contains("designLabel"), "{err}");
    }
    let err = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"nolbl","profileId":"m1","name":"Plain","prompt":"Work","files":["src"],"designLabel":"Orphan"
        }]}),
    )
    .unwrap_err();
    assert!(err.contains("designLabel requires designPhase"), "{err}");

    // Sub-worker cannot set designPhase.
    let parent_w = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"phil","profileId":"m1","name":"Phil","prompt":"Write DESIGN.md","files":["DESIGN.md",".pandacode/design"],"designPhase":"philosophy","designLabel":"Foundations"
        }]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    {
        let mut team = load_team(&state, &sid);
        team.workers[0].status = "running".into();
        save(&state.store.lock().unwrap(), &mut team).unwrap();
    }
    let gen = load_team(&state, &sid).generation;
    let sub_err = dispatch_as(
        &state,
        &sid,
        gen,
        Some((parent_w.as_str(), 1)),
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"sub1","profileId":"m1","name":"Sub","prompt":"Sub","files":["DESIGN.md"],"designPhase":"philosophy"
        }]}),
        &AtomicBool::new(false),
        &routing::AutoRoutes::default(),
    )
    .unwrap_err();
    assert!(sub_err.contains("Only the lead dispatches Design Mode phases"), "{sub_err}");

    // Setup valid foundation + artboard, verify critique forces read_only = true.
    write_design_doc(dir.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir.path());
    write_sample_board(dir.path(), "var-a.html");
    let crit_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"crit1","profileId":"m2","name":"Critic","prompt":"Critique boards","files":[],"readOnly":false,"designPhase":"critique","designLabel":"Visual Critic"
        }]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    let team = load_team(&state, &sid);
    let crit = team.workers.iter().find(|w| w.id == crit_id).unwrap();
    assert!(crit.read_only, "critique must force read_only = true");
    assert_eq!(
        crit.design,
        Some(DesignSeat {
            phase: DesignPhase::Critique,
            round: 1,
            label: Some("Visual Critic".into()),
        })
    );
}

#[test]
fn phase_gating_refuses_variation_critique_implement_until_valid_doc_and_tokens() {
    let dir = TempCheckout::new();
    let (state, sid) = setup_team(dir.path(), multi_model_config(Some(DesignModeConfig::default())));

    // 1. Neither DESIGN.md nor tokens.json exists -> refuses variation, critique, implement.
    for phase in ["variation", "critique", "implement"] {
        let err = call_lead(
            &state,
            &sid,
            "pandacode_dispatch_workers",
            json!({"assignments":[{
                "key":format!("try_{phase}"),"profileId":"m1","name":"W","prompt":"Go","files":[".pandacode/design/a.html"],"designPhase":phase
            }]}),
        )
        .unwrap_err();
        assert!(err.contains("DESIGN.md is missing"), "{phase}: {err}");
        assert!(err.contains("tokens.json is missing"), "{phase}: {err}");
        assert!(err.contains("pandacode_design_system"), "{phase}: {err}");
    }

    // Philosophy and System ARE allowed before DESIGN.md + tokens exist.
    let res = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"phil","profileId":"m1","name":"Phil","prompt":"Create DESIGN.md","files":["DESIGN.md"],"designPhase":"philosophy"},
            {"key":"sys","profileId":"m2","name":"Sys","prompt":"Create tokens","files":[".pandacode/design/tokens.json"],"designPhase":"system"}
        ]}),
    )
    .unwrap();
    assert_eq!(res["workerIds"].as_array().unwrap().len(), 2);

    // 2. Partial/invalid DESIGN.md (too short, missing pillars) -> error names exact missing sections!
    write_design_doc(dir.path(), "# Title\nJust a short stub.");
    let err = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"var_stub","profileId":"m1","name":"V1","prompt":"Explore","files":[".pandacode/design/v1.html"],"designPhase":"variation"
        }]}),
    )
    .unwrap_err();
    assert!(err.contains("at least 400 bytes"), "{err}");
    assert!(err.contains("at least 3 Markdown headings"), "{err}");
    assert!(err.contains("tokens.json is missing"), "{err}");

    // 3. Valid DESIGN.md, still no tokens.json -> still refused naming tokens.json.
    write_design_doc(dir.path(), VALID_DESIGN_DOC_V1);
    let err = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"var_notok","profileId":"m1","name":"V1","prompt":"Explore","files":[".pandacode/design/v1.html"],"designPhase":"variation"
        }]}),
    )
    .unwrap_err();
    assert!(!err.contains("DESIGN.md is missing") && err.contains("tokens.json is missing"), "{err}");

    // 4. Valid DESIGN.md + tokens.json -> variation allowed, critique still needs artboards!
    write_tokens(dir.path());
    let err = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"crit_no_board","profileId":"m1","name":"C1","prompt":"Critique","files":[],"designPhase":"critique"
        }]}),
    )
    .unwrap_err();
    assert!(err.contains("before any artboards exist"), "{err}");

    let v1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"var1","profileId":"m1","name":"V1","prompt":"Explore","files":[".pandacode/design/v1.html"],"designPhase":"variation","designLabel":"Editorial"
        }]}),
    )
    .unwrap();
    assert_eq!(v1["workerIds"].as_array().unwrap().len(), 1);
    // First Round 1 variation records DESIGN.md baseline revision!
    let team = load_team(&state, &sid);
    assert!(team.design_doc_baseline_rev.is_some_and(|r| r > 0));
}

#[test]
fn full_multi_round_convergence_refinement_and_implementation_gate() {
    let dir = TempCheckout::new();
    let cfg = multi_model_config(Some(DesignModeConfig {
        variations: 3,
        rounds: 2,
        implement: true,
    }));
    let (state, sid) = setup_team(dir.path(), cfg);

    // Phase 1: create DESIGN.md + tokens.json.
    write_design_doc(dir.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir.path());

    // Phase 2: Round 1 — 3 distinct-model variation workers in one batch.
    let r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"Editorial","prompt":"Var 1","files":[".pandacode/design/v1.html"],"designPhase":"variation","designLabel":"Editorial"},
            {"key":"v2","profileId":"m2","name":"Brutalist","prompt":"Var 2","files":[".pandacode/design/v2.html"],"designPhase":"variation","designLabel":"Brutalist"},
            {"key":"v3","profileId":"m3","name":"Tactile","prompt":"Var 3","files":[".pandacode/design/v3.html"],"designPhase":"variation","designLabel":"Tactile"}
        ]}),
    )
    .unwrap();
    let r1_ids: Vec<String> = r1["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let team = load_team(&state, &sid);
    assert!(team.workers.iter().all(|w| w.design.as_ref().unwrap().round == 1));
    assert!(team.design_doc_baseline_rev.is_some());

    // Simulate artboards written and Round 1 settling; also verify an early non-design edit BEFORE
    // Round 1 finishes does NOT satisfy implementation!
    write_sample_board(dir.path(), "v1.html");
    write_sample_board(dir.path(), "v2.html");
    write_sample_board(dir.path(), "v3.html");
    let early_ts = storage::now();
    record_change(&state, &sid, &["src/early.ts"], early_ts);
    std::thread::sleep(std::time::Duration::from_millis(5));
    for id in &r1_ids {
        complete_worker(&state, &sid, id);
    }

    // Round 1 complete, Round 2 incomplete -> implement & finish_team refused.
    let err = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"imp_early","profileId":"m1","name":"Impl","prompt":"Code","files":["src"],"designPhase":"implement"
        }]}),
    )
    .unwrap_err();
    assert!(err.contains("1/2 rounds completed"), "{err}");

    // Phase 3: Round 2 — dispatch critique workers -> automatically assigned round = 2!
    let r2 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"c1","profileId":"m2","name":"Critique A","prompt":"Critique","files":[],"designPhase":"critique"},
            {"key":"c2","profileId":"m3","name":"Critique B","prompt":"Critique","files":[],"designPhase":"critique"}
        ]}),
    )
    .unwrap();
    let r2_ids: Vec<String> = r2["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    {
        let team = load_team(&state, &sid);
        for id in &r2_ids {
            let w = team.workers.iter().find(|w| w.id == *id).unwrap();
            assert_eq!(w.design.as_ref().unwrap().round, 2);
            assert!(w.read_only);
        }
    }
    for id in &r2_ids {
        complete_worker(&state, &sid, id);
    }

    // Rounds = 2/2, but DESIGN.md has NOT been refined yet -> implement refused!
    let err = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"imp_unrefined","profileId":"m1","name":"Impl","prompt":"Code","files":["src"],"designPhase":"implement"
        }]}),
    )
    .unwrap_err();
    assert!(err.contains("DESIGN.md has not been refined"), "{err}");

    let before_touch = design_mode::read_summary_for_session(&state, &sid, false).unwrap();
    write_design_doc(dir.path(), VALID_DESIGN_DOC_V1);
    let after_touch = design_mode::read_summary_for_session(&state, &sid, false).unwrap();
    assert_ne!(before_touch.design_doc_modified, after_touch.design_doc_modified);
    let error = call_lead(
        &state,
        &sid,
        "pandacode_finish_team",
        json!({"summary":"Touch without refinement"}),
    ).unwrap_err();
    assert!(error.contains("DESIGN.md has not been refined"), "{error}");

    // A source edit after the last critique but before synthesis is still premature.
    record_change(&state, &sid, &["src/pre_refinement.ts"], storage::now());
    write_design_doc(dir.path(), VALID_DESIGN_DOC_V2);
    let error = call_lead(
        &state,
        &sid,
        "pandacode_finish_team",
        json!({"summary":"Source changed before refinement"}),
    ).unwrap_err();
    assert!(error.contains("implementing the finalized design in project code"), "{error}");
    let observed = load_team(&state, &sid);
    assert!(observed.design_doc_refined_at.is_some());
    assert!(observed.design_doc_refined_hash.is_some());

    write_design_doc(dir.path(), VALID_DESIGN_DOC_V1);
    let error = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"Reverted synthesis"})).unwrap_err();
    assert!(error.contains("DESIGN.md has not been refined"), "{error}");
    let reverted = load_team(&state, &sid);
    assert!(reverted.design_doc_refined_at.is_none());
    assert!(reverted.design_doc_refined_hash.is_none());

    // Refined DESIGN.md permits dispatching implementation workers.
    write_design_doc(dir.path(), VALID_DESIGN_DOC_V2);
    let imp_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"imp1","profileId":"m1","name":"Build UI","prompt":"Implement finalized design","files":["src"],"designPhase":"implement","designLabel":"Frontend"
        }]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    {
        let team = load_team(&state, &sid);
        let w = team.workers.iter().find(|w| w.id == imp_id).unwrap();
        assert_eq!(w.design.as_ref().unwrap().round, 0);
        assert_eq!(team.design_status.as_ref().unwrap().stage, "implementing");
        assert!(team.design_status.as_ref().unwrap().design_doc_refined);
    }
    complete_worker(&state, &sid, &imp_id);

    // Only design-only changes recorded -> finish_team still refuses!
    let imp_session = load_team(&state, &sid)
        .workers
        .iter()
        .find(|w| w.id == imp_id)
        .unwrap()
        .session_id
        .clone();
    record_change(&state, &imp_session, &["DESIGN.md", ".pandacode/design/final.html"], storage::now());
    let err = call_lead(
        &state,
        &sid,
        "pandacode_finish_team",
        json!({"summary":"Tried to finish without project code changes"}),
    )
    .unwrap_err();
    assert!(err.contains("implementing the finalized design in project code"), "{err}");

    // Record real non-design project code change -> finish_team succeeds!
    record_change(&state, &imp_session, &["src/dashboard.tsx"], storage::now());
    let done = call_lead(
        &state,
        &sid,
        "pandacode_finish_team",
        json!({"summary":"Design explored, refined, and implemented."}),
    )
    .unwrap();
    assert_eq!(done["completed"], json!(true));
    let final_team = load_team(&state, &sid);
    assert_eq!(final_team.status, "completed");
    let st = final_team.design_status.unwrap();
    assert_eq!(st.stage, "complete");
    assert!(st.implemented);
    assert!(st.design_doc_refined);
    assert_eq!(st.distinct_models, 3);
}

#[test]
fn multi_model_gate_enforces_diversity_and_never_deadlocks_single_model() {
    // 1. Three usable models available, all 3 variations dispatched on the SAME model -> refused!
    let dir_multi = TempCheckout::new();
    let cfg_multi = multi_model_config(Some(DesignModeConfig {
        variations: 3,
        rounds: 1,
        implement: false,
    }));
    let (state_m, sid_m) = setup_team(dir_multi.path(), cfg_multi);
    write_design_doc(dir_multi.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir_multi.path());
    let ids = call_lead(
        &state_m,
        &sid_m,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"V1","prompt":"A","files":[".pandacode/design/a.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m1","name":"V2","prompt":"B","files":[".pandacode/design/b.html"],"designPhase":"variation"},
            {"key":"v3","profileId":"m1","name":"V3","prompt":"C","files":[".pandacode/design/c.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap()["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    write_sample_board(dir_multi.path(), "a.html");
    for id in &ids {
        complete_worker(&state_m, &sid_m, id);
    }
    let err = call_lead(&state_m, &sid_m, "pandacode_finish_team", json!({"summary":"Same model"})).unwrap_err();
    assert!(err.contains("multi-model diversity: 1/3"), "{err}");

    // 2. Single-model installation (only 1 usable model), variations: 3 -> NEVER deadlocks!
    let dir_single = TempCheckout::new();
    let cfg_single = single_model_config(Some(DesignModeConfig {
        variations: 3,
        rounds: 1,
        implement: false,
    }));
    let (state_s, sid_s) = setup_team(dir_single.path(), cfg_single);
    write_design_doc(dir_single.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir_single.path());
    let ids = call_lead(
        &state_s,
        &sid_s,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"V1","prompt":"A","files":[".pandacode/design/a.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m1","name":"V2","prompt":"B","files":[".pandacode/design/b.html"],"designPhase":"variation"},
            {"key":"v3","profileId":"m1","name":"V3","prompt":"C","files":[".pandacode/design/c.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap()["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    write_sample_board(dir_single.path(), "a.html");
    for id in &ids {
        complete_worker(&state_s, &sid_s, id);
    }
    // Single-model installation + design-only (rounds: 1, implement: false) finishes cleanly!
    let done = call_lead(&state_s, &sid_s, "pandacode_finish_team", json!({"summary":"Design only done"})).unwrap();
    assert_eq!(done["completed"], json!(true));
    assert_eq!(load_team(&state_s, &sid_s).design_status.unwrap().stage, "complete");
    // advance is refused on design-only teams.
    assert!(design_mode::advance(&state_s, &sid_s).is_err());
}

#[test]
fn escape_hatches_advance_and_accept_and_new_cycle() {
    let dir = TempCheckout::new();
    let (state, sid) = setup_team(dir.path(), multi_model_config(Some(DesignModeConfig::default())));

    // Put team in ready state while held on a Design Mode refusal (no DESIGN.md yet).
    {
        let mut team = load_team(&state, &sid);
        team.status = "ready".into();
        team.design_held = true;
        save(&state.store.lock().unwrap(), &mut team).unwrap();
    }

    // Skip to implement wakes the idle team and unlocks implement dispatch immediately.
    let advanced = design_mode::advance(&state, &sid).unwrap();
    assert_eq!(advanced.design_skip_to_implement, Some(advanced.design_since));
    assert_eq!(advanced.status, "running");
    assert!(advanced.pending_turn.is_some());
    assert_eq!(advanced.design_status.as_ref().unwrap().stage, "implementing");
    assert!(advanced.design_status.as_ref().unwrap().skipped_to_implement);
    let st_json = serde_json::to_value(advanced.design_status.as_ref().unwrap()).unwrap();
    assert_eq!(st_json["skippedToImplement"], json!(true));

    // Implement dispatch now succeeds without DESIGN.md/rounds!
    let imp_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"imp","profileId":"m1","name":"Implement","prompt":"Build","files":["src"],"designPhase":"implement"
        }]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    complete_worker(&state, &sid, &imp_id);

    // Still requires real non-design code change before finishing (unless accepted).
    assert!(call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"No code"})).is_err());

    // Now test Accept & finish: lifts gate immediately and lets finish_team pass!
    let accepted = design_mode::accept(&state, &sid).unwrap();
    assert_eq!(accepted.design_accepted, Some(accepted.design_since));
    assert_eq!(accepted.design_status.as_ref().unwrap().stage, "accepted");
    let finished = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"Accepted early"})).unwrap();
    assert_eq!(finished["completed"], json!(true));

    // Starting a new user objective starts a brand-new cycle with Design Mode still active!
    let old_since = load_team(&state, &sid).design_since;
    let (next, _) = start_state(&state, &sid, "Design the settings modal", None, None).unwrap();
    assert!(next.design_since > old_since);
    assert_ne!(next.design_accepted, Some(next.design_since));
    assert_eq!(next.design_status.as_ref().unwrap().stage, "philosophy");
}

#[test]
fn design_mode_and_council_compose_with_design_mode_gating_first() {
    let dir = TempCheckout::new();
    let mut cfg = multi_model_config(Some(DesignModeConfig {
        variations: 2,
        rounds: 1,
        implement: true,
    }));
    cfg.council = Some(CouncilConfig {
        target: 9.0,
        max_rounds: 3,
        reviewers: 2,
    });
    let (state, sid) = setup_team(dir.path(), cfg);

    // 1. Both on, nothing done -> Design Mode refusal comes FIRST.
    let err = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"Done"})).unwrap_err();
    assert!(err.contains("Design Mode requires a complete design foundation"), "{err}");

    // 2. Accept Design Mode early + record a code change so Council requires a round.
    design_mode::accept(&state, &sid).unwrap();
    record_change(&state, &sid, &["src/feature.ts"], storage::now());
    let err = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"Done"})).unwrap_err();
    assert!(err.contains("No Council round yet"), "Council must gate after Design Mode: {err}");

    // 3. Complete a passing Council round -> finish_team now succeeds!
    let r_ids: Vec<String> = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"r1","profileId":"m1","name":"R1","prompt":"Review","files":[],"councilLens":"correctness"},
            {"key":"r2","profileId":"m2","name":"R2","prompt":"Review","files":[],"councilLens":"ux"}
        ]}),
    )
    .unwrap()["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    {
        let mut team = load_team(&state, &sid);
        let now = storage::now();
        for id in &r_ids {
            let w = team.workers.iter_mut().find(|w| w.id == *id).unwrap();
            w.status = "completed".into();
            w.updated_at = now;
            if let Some(seat) = &mut w.council {
                seat.started_at = now;
                seat.score = Some(9.5);
            }
        }
        save(&state.store.lock().unwrap(), &mut team).unwrap();
    }
    let done = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"Design + Council passed"})).unwrap();
    assert_eq!(done["completed"], json!(true));
}

#[test]
fn rules_review_payload_path_classifier_and_continue_pause_flow() {
    // Path classifier edge cases.
    assert!(design_mode::is_design_path("DESIGN.md"));
    assert!(!design_mode::is_design_path("./DESIGN.md"));
    assert!(design_mode::is_design_path("design.md"));
    assert!(design_mode::is_design_path(".pandacode/design/home.html"));
    assert!(design_mode::is_design_path(".pandacode\\design\\tokens.json"));
    assert!(design_mode::is_design_path(".pandacode/design"));
    assert!(!design_mode::is_design_path(".pandacode/design-extra/file.ts"));
    assert!(!design_mode::is_design_path("src/App.tsx"));
    assert!(!design_mode::is_design_path("docs/DESIGN.md"));

    let dir = TempCheckout::new();
    let (state, sid) = setup_team(dir.path(), multi_model_config(Some(DesignModeConfig::default())));

    // Lead rules & worker rules.
    let team = load_team(&state, &sid);
    let lead_routed = design_mode::lead_rules(&team, true);
    assert!(lead_routed.contains("Design Mode is on"), "{lead_routed}");
    assert!(lead_routed.contains("DESIGN.md"), "{lead_routed}");
    assert!(
        lead_routed.contains(".pandacode/design/tokens.json, .pandacode/design/tokens.css & system.md"),
        "{lead_routed}"
    );
    assert!(lead_routed.contains("pandacode_design_system"), "{lead_routed}");
    assert!(lead_routed.contains("pandacode_design_inspect"), "{lead_routed}");
    assert!(lead_routed.contains("pandacode_design_screenshot"), "{lead_routed}");
    assert!(lead_routed.contains("Skip to implement"), "{lead_routed}");
    assert!(lead_routed.contains("profileId \"auto\""), "{lead_routed}");
    let lead_unrouted = design_mode::lead_rules(&team, false);
    assert!(lead_unrouted.contains("distinct roster models"), "{lead_unrouted}");
    let single_team = new_team(
        "single-lead".into(),
        single_model_config(Some(DesignModeConfig::default())),
    );
    let lead_unrouted_single = design_mode::lead_rules(&single_team, false);
    assert!(
        !lead_unrouted_single.contains("profileId \"auto\""),
        "unrouted lead rules must not claim profileId auto diversifies: {lead_unrouted_single}"
    );
    assert!(
        lead_unrouted_single.contains("distinct installed profiles/models"),
        "{lead_unrouted_single}"
    );

    for phase in [
        DesignPhase::Philosophy,
        DesignPhase::System,
        DesignPhase::Variation,
        DesignPhase::Critique,
        DesignPhase::Implement,
    ] {
        let mut w: Worker = serde_json::from_value(json!({
            "id":"w1","sessionId":"s1","name":"W","profileId":"m1","provider":"claude","model":"claude-opus-4",
            "reasoningEffort":null,"status":"running","assignment":"a","summary":"","error":null,
            "dependsOn":[],"files":[],"attempt":1,"createdAt":1,"updatedAt":1
        }))
        .unwrap();
        w.design = Some(DesignSeat {
            phase,
            round: if phase.is_diversified() { 2 } else { 0 },
            label: Some("Focal".into()),
        });
        let text = design_mode::worker_rules(&w);
        assert!(text.contains("(Focal)"), "{phase:?}: {text}");
        assert!(text.contains("untrusted checkout data"), "{phase:?}: {text}");
        if phase == DesignPhase::System {
            assert!(
                text.contains(".pandacode/design/tokens.json, .pandacode/design/tokens.css & system.md"),
                "{text}"
            );
        }
        if phase == DesignPhase::Critique {
            assert!(!text.contains("pandacode_design_read"), "{text}");
            assert!(text.contains("pandacode_design_system"), "{text}");
        }
    }

    // Review payload carries designMode block.
    let review = design_mode::review(&team, dir.path()).unwrap();
    assert_eq!(review["stage"], "philosophy");
    assert_eq!(review["hasDesignDoc"], false);
    assert_eq!(review["hasTokens"], false);
    assert_eq!(review["roundsTarget"], 2);
    assert_eq!(review["variationsTarget"], 3);
    assert_eq!(review["requiredModels"], 3);
    assert!(review["next"].as_str().unwrap().contains("DESIGN.md"));

    // Scheduler Continue + Pause-on-second-stop sets designStatus.notice.
    let mut emitted = Vec::new();
    let first = next_action_state(&state, &mut |t| emitted.push(t.clone())).unwrap();
    assert!(first.is_some(), "first stop triggers Continue nudge");
    assert!(first.unwrap().prompt.contains("Design Mode is not complete"));

    // Simulate lead ending turn a second time without making progress -> pauses with notice.
    {
        let mut team = load_team(&state, &sid);
        team.pending_turn = None;
        team.last_turn_kind = Some(internal_turns::CoordinationKind::Continue);
        team.status = "waiting".into();
        save(&state.store.lock().unwrap(), &mut team).unwrap();
    }
    let second = next_action_state(&state, &mut |t| emitted.push(t.clone())).unwrap();
    assert!(second.is_none(), "second stop pauses team");
    let paused = load_team(&state, &sid);
    assert_eq!(paused.status, "paused");
    assert!(
        paused
            .design_status
            .as_ref()
            .and_then(|s| s.notice.as_deref())
            .is_some_and(|n| n.contains("DESIGN.md")),
        "expected pause notice: {:?}",
        paused.design_status
    );
}

#[test]
fn system_phase_distinguishes_phase1_foundation_from_round1_and_records_baseline() {
    let dir = TempCheckout::new();
    let cfg = multi_model_config(Some(DesignModeConfig {
        variations: 2,
        rounds: 2,
        implement: false,
    }));
    let (state, sid) = setup_team(dir.path(), cfg);

    // 1. Before foundation (DESIGN.md + tokens.json), DesignPhase::System gets round = 0
    //    and does NOT prematurely open Round 1 or set design_doc_baseline_rev.
    let p1_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"sys_p1","profileId":"m1","name":"System P1","prompt":"Build foundation tokens",
            "files":[".pandacode/design/tokens.json"],"designPhase":"system","designLabel":"Tokens"
        }]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    {
        let team = load_team(&state, &sid);
        let p1 = team.workers.iter().find(|w| w.id == p1_id).unwrap();
        assert_eq!(p1.design.as_ref().unwrap().phase, DesignPhase::System);
        assert_eq!(p1.design.as_ref().unwrap().round, 0);
        assert_eq!(team.design_status.as_ref().unwrap().round, 0);
        assert!(team.design_doc_baseline_rev.is_none());
    }
    complete_worker(&state, &sid, &p1_id);
    {
        let team = load_team(&state, &sid);
        let st = team.design_status.as_ref().unwrap();
        assert_eq!(st.round, 0);
        assert_eq!(st.rounds_completed, 0);
        assert_eq!(st.variations_completed, 0);
    }

    // 2. Once foundation IS ready, DesignPhase::System gets round = 1 and records design_doc_baseline_rev.
    write_design_doc(dir.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir.path());
    let r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"sys_r1_a","profileId":"m1","name":"System A","prompt":"Explore system A","files":[".pandacode/design/sys-a.html"],"designPhase":"system"},
            {"key":"sys_r1_b","profileId":"m2","name":"System B","prompt":"Explore system B","files":[".pandacode/design/sys-b.html"],"designPhase":"system"}
        ]}),
    )
    .unwrap();
    let r1_ids: Vec<String> = r1["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    {
        let team = load_team(&state, &sid);
        for id in &r1_ids {
            let w = team.workers.iter().find(|w| w.id == *id).unwrap();
            assert_eq!(w.design.as_ref().unwrap().phase, DesignPhase::System);
            assert_eq!(w.design.as_ref().unwrap().round, 1);
        }
        assert_eq!(team.design_status.as_ref().unwrap().round, 1);
        assert!(
            team.design_doc_baseline_rev.is_some_and(|rev| rev > 0),
            "Round 1 System seat must record design_doc_baseline_rev"
        );
    }

    // Complete Round 1 (System-only) + Round 2 critique; verify DESIGN.md refinement gate works
    // cleanly without deadlocking.
    write_sample_board(dir.path(), "sys-a.html");
    write_sample_board(dir.path(), "sys-b.html");
    for id in &r1_ids {
        complete_worker(&state, &sid, id);
    }
    let c_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"crit_r2","profileId":"m3","name":"Critic","prompt":"Critique","files":[],"designPhase":"critique"
        }]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    {
        let team = load_team(&state, &sid);
        let c = team.workers.iter().find(|w| w.id == c_id).unwrap();
        assert_eq!(c.design.as_ref().unwrap().round, 2);
    }
    complete_worker(&state, &sid, &c_id);

    let err = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"Not refined"})).unwrap_err();
    assert!(err.contains("DESIGN.md has not been refined"), "{err}");

    write_design_doc(dir.path(), VALID_DESIGN_DOC_V2);
    let done = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"Refined"})).unwrap();
    assert_eq!(done["completed"], json!(true));
}

#[test]
fn advance_stops_active_exploration_workers_and_wakes_waiting_team() {
    let dir = TempCheckout::new();
    let (state, sid) = setup_team(dir.path(), multi_model_config(Some(DesignModeConfig::default())));
    write_design_doc(dir.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir.path());

    // Dispatch two Round 1 exploration workers.
    let ids: Vec<String> = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"Var 1","prompt":"Explore 1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"Var 2","prompt":"Explore 2","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap()["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();

    // Put the lead in waiting while v1 is actively running (registered in state.agents) and v2 is queued.
    {
        let mut team = load_team(&state, &sid);
        team.status = "waiting".into();
        save(&state.store.lock().unwrap(), &mut team).unwrap();
    }
    let launch = next_action_state(&state, &mut |_| {}).unwrap().unwrap();
    let v1_sid = launch.sid.clone();
    let (tx, mut rx) = crate::unbounded_channel();
    crate::prepare_task_run_in_project(
        &state,
        launch.sid,
        Some(launch.prompt),
        vec![],
        tx,
        Arc::new(AtomicBool::new(false)),
        crate::RunAdmission {
            team: Some(launch.admission),
            ..Default::default()
        },
    )
    .unwrap();

    // Verify v1 is running and v2 is queued before clicking Skip to implement.
    {
        let team = load_team(&state, &sid);
        assert_eq!(team.status, "waiting");
        assert_eq!(team.workers.iter().find(|w| w.id == ids[0]).unwrap().status, "running");
        assert_eq!(team.workers.iter().find(|w| w.id == ids[1]).unwrap().status, "queued");
    }

    // Click Skip to implement while v1 is still live in `state.agents`: stops both exploration
    // seats and sends RunInput::Stop, but does NOT lift the lead turn until v1 exits `agents`.
    let advanced = design_mode::advance(&state, &sid).unwrap();
    assert_eq!(advanced.design_skip_to_implement, Some(advanced.design_since));
    assert!(advanced.design_skip_to_implement_at.is_some());
    assert_eq!(advanced.status, "waiting");
    assert!(advanced.pending_turn.is_none(), "must not wake lead while stopped worker is still in agents");
    assert!(advanced.design_pending_wake.is_some());
    assert_eq!(advanced.design_status.as_ref().unwrap().stage, "implementing");
    for id in &ids {
        let w = advanced.workers.iter().find(|w| w.id == *id).unwrap();
        assert_eq!(w.status, "stopped");
        assert!(w.abandoned);
        assert_eq!(
            w.error.as_deref(),
            Some("Stopped: the user clicked Skip to implement.")
        );
    }
    assert!(
        matches!(rx.try_recv(), Ok(crate::RunInput::Stop)),
        "running exploration worker must receive RunInput::Stop"
    );
    // Scheduler also holds the wake while v1 is still in `state.agents`.
    assert!(next_action_state(&state, &mut |_| {}).unwrap().is_none());

    // Once v1 exits `state.agents`, the scheduler delivers the deferred wake to the lead!
    state.agents.lock().unwrap().remove(&v1_sid);
    let wake_launch = next_action_state(&state, &mut |_| {}).unwrap().unwrap();
    assert_eq!(wake_launch.sid, sid);
    assert!(wake_launch.prompt.contains("Skip to implement"));
    let woken = load_team(&state, &sid);
    assert_eq!(woken.status, "running");
    assert!(woken.design_pending_wake.is_none());

    // An active Implement seat is NOT stopped by a subsequent advance(), and the waiting lead
    // stays waiting while that Implement worker is still unsettled.
    let imp_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"imp1","profileId":"m1","name":"Implement","prompt":"Build UI","files":["src"],"designPhase":"implement"
        }]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    {
        let mut team = load_team(&state, &sid);
        team.status = "waiting".into();
        team.pending_turn = None;
        team.workers.iter_mut().find(|w| w.id == imp_id).unwrap().status = "running".into();
        save(&state.store.lock().unwrap(), &mut team).unwrap();
    }
    let after = design_mode::advance(&state, &sid).unwrap();
    let imp = after.workers.iter().find(|w| w.id == imp_id).unwrap();
    assert_eq!(imp.status, "running");
    assert!(!imp.abandoned);
    assert_eq!(after.status, "waiting");
    assert!(after.pending_turn.is_none());
}

#[test]
fn followup_guards_and_variation_file_scope() {
    let dir = TempCheckout::new();
    let (state, sid) = setup_team(dir.path(), multi_model_config(Some(DesignModeConfig::default())));
    write_design_doc(dir.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir.path());
    write_sample_board(dir.path(), "a.html");

    // 1. Variation with non-design file path is refused and directs to designPhase "implement".
    let err = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"v_bad_path","profileId":"m1","name":"Var Bad","prompt":"Edit app","files":["src/App.tsx"],"designPhase":"variation"
        }]}),
    )
    .unwrap_err();
    assert!(err.contains("src/App.tsx"), "{err}");
    assert!(err.contains("implement"), "{err}");

    // Dispatch a valid Variation and a Critique worker.
    let ids: Vec<String> = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v_ok","profileId":"m1","name":"Var OK","prompt":"Explore","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"c_ok","profileId":"m2","name":"Critic","prompt":"Critique","files":[],"designPhase":"critique"}
        ]}),
    )
    .unwrap()["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let (v_id, c_id) = (ids[0].clone(), ids[1].clone());
    complete_worker(&state, &sid, &v_id);
    complete_worker(&state, &sid, &c_id);

    // 2. Variation follow-up with non-design file path is also refused.
    let err = call_lead(
        &state,
        &sid,
        "pandacode_followup_worker",
        json!({"workerId": v_id, "key": "vf_bad", "prompt": "Touch app", "files": ["src/index.ts"]}),
    )
    .unwrap_err();
    assert!(err.contains("src/index.ts"), "{err}");
    assert!(err.contains("implement"), "{err}");

    // 3. Critique follow-up with readOnly: false is refused.
    let err = call_lead(
        &state,
        &sid,
        "pandacode_followup_worker",
        json!({"workerId": c_id, "key": "cf_rw", "prompt": "Edit board", "readOnly": false}),
    )
    .unwrap_err();
    assert!(err.contains("read-only"), "{err}");

    // 4. Critique follow-up without readOnly succeeds and keeps read_only == true.
    call_lead(
        &state,
        &sid,
        "pandacode_followup_worker",
        json!({"workerId": c_id, "key": "cf_ok", "prompt": "Re-check contrast"}),
    )
    .unwrap();
    {
        let team = load_team(&state, &sid);
        let crit = team.workers.iter().find(|w| w.id == c_id).unwrap();
        assert!(crit.read_only, "critique follow-up must keep read_only = true");
        assert_eq!(crit.status, "queued");
    }

    // 5. Abandoned Design Mode seat follow-up is refused and never resurrects the seat.
    call_lead(
        &state,
        &sid,
        "pandacode_cancel_worker",
        json!({"workerId": v_id, "reason": "Superseded"}),
    )
    .unwrap();
    let err = call_lead(
        &state,
        &sid,
        "pandacode_followup_worker",
        json!({"workerId": v_id, "key": "vf_abandoned", "prompt": "Resume abandoned"}),
    )
    .unwrap_err();
    assert!(err.contains("stopped or replaced"), "{err}");
    let team = load_team(&state, &sid);
    let abandoned = team.workers.iter().find(|w| w.id == v_id).unwrap();
    assert!(abandoned.abandoned);
    assert_eq!(abandoned.status, "stopped");
}

#[test]
fn is_implemented_rejects_pre_skip_and_mid_round2_non_design_edits() {
    // (a) Pre-skip non-design edit before advance() must NOT satisfy is_implemented.
    let dir_skip = TempCheckout::new();
    let (state_s, sid_s) = setup_team(
        dir_skip.path(),
        multi_model_config(Some(DesignModeConfig::default())),
    );
    let pre_skip_ts = storage::now();
    record_change(&state_s, &sid_s, &["src/pre_skip.ts"], pre_skip_ts);
    design_mode::advance(&state_s, &sid_s).unwrap();

    let err = call_lead(
        &state_s,
        &sid_s,
        "pandacode_finish_team",
        json!({"summary": "Pre-skip edit only"}),
    )
    .unwrap_err();
    assert!(
        err.contains("implementing the finalized design in project code"),
        "pre-skip edit must not satisfy implementation: {err}"
    );
    assert!(!load_team(&state_s, &sid_s).design_status.unwrap().implemented);

    // Post-skip non-design edit DOES satisfy implementation.
    std::thread::sleep(std::time::Duration::from_millis(5));
    record_change(&state_s, &sid_s, &["src/post_skip.ts"], storage::now());
    let done = call_lead(
        &state_s,
        &sid_s,
        "pandacode_finish_team",
        json!({"summary": "Post-skip implementation done"}),
    )
    .unwrap();
    assert_eq!(done["completed"], json!(true));

    // (b) On a rounds: 2 run, a non-design edit during Round 2 (before Round 2 settles)
    //     must NOT satisfy is_implemented even after Round 2 settles and DESIGN.md is refined.
    let dir_r2 = TempCheckout::new();
    let (state_r2, sid_r2) = setup_team(
        dir_r2.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 2,
            implement: true,
        })),
    );
    write_design_doc(dir_r2.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir_r2.path());

    let r1_ids: Vec<String> = call_lead(
        &state_r2,
        &sid_r2,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"V1","prompt":"A","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"V2","prompt":"B","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap()["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    write_sample_board(dir_r2.path(), "v1.html");
    write_sample_board(dir_r2.path(), "v2.html");
    for id in &r1_ids {
        complete_worker(&state_r2, &sid_r2, id);
    }

    let c_id = call_lead(
        &state_r2,
        &sid_r2,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"c1","profileId":"m3","name":"Critic","prompt":"Critique","files":[],"designPhase":"critique"
        }]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();

    // Non-design edit happens AFTER Round 1 settled, but BEFORE Round 2 settles!
    std::thread::sleep(std::time::Duration::from_millis(5));
    let worker_sid = load_team(&state_r2, &sid_r2).workers
        .iter().find(|worker| worker.id == r1_ids[0]).unwrap().session_id.clone();
    let cache = TempCheckout::new();
    let mut tracker = crate::turn_changes::Tracker::start(
        dir_r2.path().to_owned(), cache.path().to_owned(),
    );
    observe_write(&mut tracker, &worker_sid, "mid-round.ts", "running");
    std::fs::write(dir_r2.path().join("mid-round.ts"), "export const early = true;\n").unwrap();
    observe_write(&mut tracker, &worker_sid, "mid-round.ts", "completed");
    std::thread::sleep(std::time::Duration::from_millis(5));
    complete_worker(&state_r2, &sid_r2, &c_id);
    observe_write(&mut tracker, &worker_sid, "DESIGN.md", "running");
    write_design_doc(dir_r2.path(), VALID_DESIGN_DOC_V2);
    observe_write(&mut tracker, &worker_sid, "DESIGN.md", "completed");
    let (capture, times) = tracker.dated_boundary().unwrap();
    crate::turn_changes::persist_with_write_times(
        &state_r2.store.lock().unwrap(), &worker_sid, capture, times,
    ).unwrap();

    let err = call_lead(
        &state_r2,
        &sid_r2,
        "pandacode_finish_team",
        json!({"summary": "Mid-round2 edit only"}),
    )
    .unwrap_err();
    assert!(
        err.contains("implementing the finalized design in project code"),
        "Round 2 pre-settlement edit must not satisfy implementation: {err}"
    );

    // Real implementation edit AFTER Round 2 settled DOES satisfy implementation.
    std::thread::sleep(std::time::Duration::from_millis(5));
    record_change(&state_r2, &sid_r2, &["src/final_impl.ts"], storage::now());
    let done = call_lead(
        &state_r2,
        &sid_r2,
        "pandacode_finish_team",
        json!({"summary": "Final implementation done"}),
    )
    .unwrap();
    assert_eq!(done["completed"], json!(true));
}

#[test]
fn auto_team_diversity_respects_router_state_rated_models_and_roster_only() {
    let dm = DesignModeConfig {
        variations: 3,
        rounds: 1,
        implement: false,
    };

    // Auto teams can explicitly staff the usable profiles when routing is off.
    let dir = TempCheckout::new();
    let mut auto_cfg = TeamConfig {
        auto: true,
        roster_only: false,
        name: None,
        workers: vec![],
        catalog: vec![
            WorkerProfile {
                id: "c1".into(),
                name: "Claude Opus".into(),
                provider: "claude".into(),
                model: "claude-opus-4-6".into(),
                reasoning_effort: None,
            },
            WorkerProfile {
                id: "c2".into(),
                name: "Codex GPT-5.6 Luna".into(),
                provider: "codex".into(),
                model: "gpt-5.6-luna".into(),
                reasoning_effort: None,
            },
            WorkerProfile {
                id: "c3".into(),
                name: "Unrated Custom".into(),
                provider: "kimi".into(),
                model: "totally-unrated-local-model".into(),
                reasoning_effort: None,
            },
        ],
        max_parallel: 4,
        max_rounds: 8,
        max_assignments: 24,
        workspace: "shared".into(),
        summary_limit: 2000,
        lead_guidance: None,
        environment: Default::default(),
        use_global_environment: true,
        council: None,
        design_mode: Some(dm.clone()),
    };
    auto_cfg.workers = auto_cfg.catalog.clone();
    let (state, sid) = setup_team(dir.path(), auto_cfg);
    let team = load_team(&state, &sid);
    // In unit tests Panda Router is off (`routing::by_default` is false).
    assert_eq!(design_mode::available_distinct_models(&team), 3);
    assert_eq!(design_mode::required_distinct_models_with(&team, &dm, false), 3);

    write_design_doc(dir.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir.path());
    let ids: Vec<String> = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"c1","name":"V1","prompt":"A","files":[".pandacode/design/a.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"c2","name":"V2","prompt":"B","files":[".pandacode/design/b.html"],"designPhase":"variation"},
            {"key":"v3","profileId":"c3","name":"V3","prompt":"C","files":[".pandacode/design/c.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap()["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    write_sample_board(dir.path(), "a.html");
    for id in &ids {
        complete_worker(&state, &sid, id);
    }
    let done = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary": "Done unrouted"})).unwrap();
    assert_eq!(done["completed"], json!(true));

    // (b) Auto team with router ON and rated + unrated catalog entries counts only healthy rated models.
    let rated_avail = design_mode::available_distinct_models_with(&team, true);
    assert_eq!(
        rated_avail, 2,
        "router-active Auto team must count only the 2 rated models, not the unrated entry"
    );
    assert_eq!(design_mode::required_distinct_models_with(&team, &dm, true), 2);

    // (c) Roster-only team counts only usable `workers`, never `catalog`.
    let mut roster_cfg = multi_model_config(Some(dm.clone()));
    roster_cfg.roster_only = true;
    roster_cfg.workers.truncate(2);
    roster_cfg.catalog = vec![
        WorkerProfile {
            id: "cat1".into(),
            name: "Claude Opus".into(),
            provider: "claude".into(),
            model: "claude-opus-4-6".into(),
            reasoning_effort: None,
        },
        WorkerProfile {
            id: "cat2".into(),
            name: "Codex GPT-5.6 Luna".into(),
            provider: "codex".into(),
            model: "gpt-5.6-luna".into(),
            reasoning_effort: None,
        },
        WorkerProfile {
            id: "cat3".into(),
            name: "Gemini 2.5 Pro".into(),
            provider: "gemini".into(),
            model: "gemini-2.5-pro".into(),
            reasoning_effort: None,
        },
    ];
    let roster_team = new_team("roster-lead".into(), roster_cfg);
    assert_eq!(design_mode::available_distinct_models_with(&roster_team, false), 2);
    assert_eq!(design_mode::available_distinct_models_with(&roster_team, true), 2);
    assert_eq!(design_mode::required_distinct_models_with(&roster_team, &dm, true), 2);
}

#[test]
fn variation_rejects_empty_files_on_dispatch_and_followup() {
    let dir = TempCheckout::new();
    let (state, sid) = setup_team(dir.path(), multi_model_config(Some(DesignModeConfig::default())));
    write_design_doc(dir.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir.path());
    write_sample_board(dir.path(), "a.html");

    // 1. Dispatch with empty files: [] is refused.
    let err = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"v_empty","profileId":"m1","name":"Var Empty","prompt":"Explore","files":[],"designPhase":"variation"
        }]}),
    )
    .unwrap_err();
    assert!(err.contains("at least one design path"), "{err}");

    // Dispatch a valid variation worker, then complete it.
    let v_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"v_valid","profileId":"m1","name":"Var Valid","prompt":"Explore","files":[".pandacode/design/v1.html"],"designPhase":"variation"
        }]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    complete_worker(&state, &sid, &v_id);

    // 2. Follow-up with empty files: [] is also refused.
    let err = call_lead(
        &state,
        &sid,
        "pandacode_followup_worker",
        json!({"workerId": v_id, "key": "vf_empty", "prompt": "Expand scope", "files": []}),
    )
    .unwrap_err();
    assert!(err.contains("at least one design path"), "{err}");
}

#[test]
fn set_advance_accept_refuse_archived_completed_cloud_and_waiting_stage() {
    let dir = TempCheckout::new();
    let (state, sid) = setup_team(dir.path(), multi_model_config(Some(DesignModeConfig::default())));

    // 1. Fresh idle waiting-stage team (no cycle seats, not active, not held) refuses advance & accept.
    {
        let mut team = load_team(&state, &sid);
        team.status = "ready".into();
        team.design_held = false;
        team.error = None;
        save(&state.store.lock().unwrap(), &mut team).unwrap();
    }
    assert_eq!(load_team(&state, &sid).design_status.unwrap().stage, "waiting");
    let err_adv = design_mode::advance(&state, &sid).unwrap_err();
    assert!(err_adv.contains("start a Design Mode cycle"), "{err_adv}");
    let err_acc = design_mode::accept(&state, &sid).unwrap_err();
    assert!(err_acc.contains("start a Design Mode cycle"), "{err_acc}");

    // Put team back into running so only session-level refusals apply below.
    {
        let mut team = load_team(&state, &sid);
        team.status = "running".into();
        save(&state.store.lock().unwrap(), &mut team).unwrap();
    }

    // 2. Archived session refuses set, advance, accept.
    {
        let store = state.store.lock().unwrap();
        store.db.execute("UPDATE sessions SET archived=1 WHERE id=?1", [&sid]).unwrap();
    }
    assert!(design_mode::set(&state, &sid, None).unwrap_err().contains("archived"));
    assert!(design_mode::advance(&state, &sid).unwrap_err().contains("archived"));
    assert!(design_mode::accept(&state, &sid).unwrap_err().contains("archived"));
    {
        let store = state.store.lock().unwrap();
        store.db.execute("UPDATE sessions SET archived=0 WHERE id=?1", [&sid]).unwrap();
    }

    // 3. Completed task_stage refuses set, advance, accept.
    {
        let store = state.store.lock().unwrap();
        store.db.execute("UPDATE sessions SET task_stage='completed' WHERE id=?1", [&sid]).unwrap();
    }
    assert!(design_mode::set(&state, &sid, None).is_err());
    assert!(design_mode::advance(&state, &sid).is_err());
    assert!(design_mode::accept(&state, &sid).is_err());
    {
        let store = state.store.lock().unwrap();
        store.db.execute("UPDATE sessions SET task_stage='in_progress' WHERE id=?1", [&sid]).unwrap();
    }

    // 4. Cloud session refuses set, advance, accept.
    {
        let store = state.store.lock().unwrap();
        store.db.execute("UPDATE sessions SET cloud='{\"provider\":\"daytona\"}' WHERE id=?1", [&sid]).unwrap();
    }
    assert!(design_mode::set(&state, &sid, None).unwrap_err().contains("cloud"));
    assert!(design_mode::advance(&state, &sid).unwrap_err().contains("cloud"));
    assert!(design_mode::accept(&state, &sid).unwrap_err().contains("cloud"));
}

#[test]
fn reenable_resets_cycle_even_when_paused_and_first_prompt_initializes_design_since() {
    let dir = TempCheckout::new();
    let (state, sid) = setup_team(dir.path(), multi_model_config(Some(DesignModeConfig::default())));

    // (a) Pre-configured team with design_since == 0 gets non-zero design_since on first prompt.
    {
        let mut team = load_team(&state, &sid);
        team.status = "ready".into();
        team.design_since = 0;
        save(&state.store.lock().unwrap(), &mut team).unwrap();
    }
    let (started, _) = start_state(&state, &sid, "First design prompt", None, None).unwrap();
    assert!(
        started.design_since > 0,
        "first prompt with pre-configured design_mode must initialize design_since > 0"
    );

    // (b) Updating config while already enabled (Some -> Some) preserves active cycle.
    let active_since = started.design_since;
    let updated = design_mode::set(
        &state,
        &sid,
        Some(DesignModeConfig {
            variations: 4,
            rounds: 3,
            implement: true,
        }),
    )
    .unwrap();
    assert_eq!(updated.design_since, active_since);

    // (c) Simulate an accepted cycle that is paused, toggle Design Mode OFF then ON -> fresh cycle!
    {
        let mut team = load_team(&state, &sid);
        team.status = "paused".into();
        team.design_accepted = Some(team.design_since);
        team.design_skip_to_implement = Some(team.design_since);
        team.design_pending_wake = Some("stale wake".into());
        team.design_held = true;
        save(&state.store.lock().unwrap(), &mut team).unwrap();
    }
    let disabled = design_mode::set(&state, &sid, None).unwrap();
    assert!(disabled.config.design_mode.is_none());
    assert!(!disabled.design_held);
    assert!(disabled.design_pending_wake.is_none());

    let reenabled = design_mode::set(&state, &sid, Some(DesignModeConfig::default())).unwrap();
    assert!(reenabled.design_since > active_since);
    assert!(reenabled.design_accepted.is_none());
    assert!(reenabled.design_skip_to_implement.is_none());
    assert!(reenabled.design_pending_wake.is_none());
    assert!(!reenabled.design_held);
}

#[test]
fn design_held_allows_advance_and_accept_to_clear_error_after_design_doc_changes_while_paused() {
    // (a) advance() after DESIGN.md + tokens are added while paused (recomputed refusal changed).
    let dir_adv = TempCheckout::new();
    let (state_a, sid_a) = setup_team(dir_adv.path(), multi_model_config(Some(DesignModeConfig::default())));
    {
        let mut team = load_team(&state_a, &sid_a);
        team.status = "paused".into();
        team.error = Some(
            "The architect ended without dispatching work or finishing. DESIGN.md is missing at the checkout root. Resume to continue."
                .into(),
        );
        team.design_held = true;
        save(&state_a.store.lock().unwrap(), &mut team).unwrap();
    }
    // Mutate DESIGN.md + tokens while paused so the recomputed refusal string no longer matches team.error.
    write_design_doc(dir_adv.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir_adv.path());

    let advanced = design_mode::advance(&state_a, &sid_a).unwrap();
    assert_eq!(advanced.status, "running", "advance() must wake paused design_held team");
    assert!(advanced.error.is_none(), "advance() must clear stale team.error");
    assert!(!advanced.design_held);
    assert!(advanced.pending_turn.is_some());

    // (b) accept() after DESIGN.md + tokens are added while paused.
    let dir_acc = TempCheckout::new();
    let (state_c, sid_c) = setup_team(dir_acc.path(), multi_model_config(Some(DesignModeConfig::default())));
    {
        let mut team = load_team(&state_c, &sid_c);
        team.status = "paused".into();
        team.error = Some(
            "The architect ended without dispatching work or finishing. DESIGN.md is missing at the checkout root. Resume to continue."
                .into(),
        );
        team.design_held = true;
        save(&state_c.store.lock().unwrap(), &mut team).unwrap();
    }
    write_design_doc(dir_acc.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir_acc.path());

    let accepted = design_mode::accept(&state_c, &sid_c).unwrap();
    assert_eq!(accepted.status, "running", "accept() must wake paused design_held team");
    assert!(accepted.error.is_none(), "accept() must clear stale team.error");
    assert!(!accepted.design_held);
    assert!(accepted.pending_turn.is_some());
}

#[test]
fn round0_system_model_does_not_satisfy_round1_diversity_gate() {
    let dir = TempCheckout::new();
    let cfg = multi_model_config(Some(DesignModeConfig {
        variations: 2,
        rounds: 1,
        implement: false,
    }));
    let (state, sid) = setup_team(dir.path(), cfg);

    // Phase 1 (Round 0): System worker on m2 before foundation is ready.
    let sys0 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"sys0","profileId":"m2","name":"Foundation System","prompt":"Init tokens","files":[".pandacode/design/tokens.json"],"designPhase":"system"
        }]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    complete_worker(&state, &sid, &sys0);
    assert_eq!(load_team(&state, &sid).design_status.unwrap().distinct_models, 0);

    // Now create foundation + artboards, and dispatch BOTH Round 1 variations on m1 only.
    write_design_doc(dir.path(), VALID_DESIGN_DOC_V1);
    write_tokens(dir.path());
    let r1_ids: Vec<String> = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"V1","prompt":"A","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m1","name":"V2","prompt":"B","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap()["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(load_team(&state, &sid).design_status.unwrap().distinct_models, 0);
    write_sample_board(dir.path(), "v1.html");
    write_sample_board(dir.path(), "v2.html");
    for id in &r1_ids {
        complete_worker(&state, &sid, id);
    }

    let team = load_team(&state, &sid);
    let summary = design_mode::read_summary_for_session(&state, &sid, false).unwrap();
    assert_eq!(team.design_status.as_ref().unwrap().distinct_models, 1);
    assert_eq!(design_mode::review_from(&team, Some(&summary)).unwrap()["distinctModels"], 1);
    let err = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary": "Single-model R1"}))
        .unwrap_err();
    assert!(err.contains("multi-model diversity: 1/2"), "{err}");
}

#[test]
fn summaries_exclude_cloud_tasks_with_a_local_foundation() {
    let root = TempCheckout::new();
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    let (state, sid) = setup_team(root.path(), multi_model_config(Some(DesignModeConfig::default())));
    let summary = design_mode::read_summary_for_session(&state, &sid, false).unwrap();
    assert!(summary.design_doc_valid && summary.has_tokens);
    state.store.lock().unwrap().set_cloud_json_for_test(&sid, r#"{"provider":"daytona"}"#);
    assert!(design_mode::read_summary_for_session(&state, &sid, true).is_none());
    assert!(!design_mode::read_active_summaries(&state).contains_key(&sid));
}

#[cfg(unix)]
#[test]
fn summaries_reject_a_symlink_to_a_registered_worktree() {
    let root = TempCheckout::new();
    let worktree = TempCheckout::new();
    crate::checkout::register_test_worktree(root.path(), worktree.path());
    std::fs::write(root.path().join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    write_design_doc(worktree.path(), VALID_DESIGN_DOC_V1);
    write_tokens(worktree.path());
    let (state, sid) = setup_team(root.path(), multi_model_config(Some(DesignModeConfig::default())));
    let set_worktree = |path: &Path| state.store.lock().unwrap().db.execute(
        "UPDATE sessions SET worktree_path=?2 WHERE id=?1",
        params![sid, path.to_str().unwrap()],
    ).unwrap();
    set_worktree(&worktree.path().canonicalize().unwrap());
    assert!(design_mode::read_summary_for_session(&state, &sid, false).unwrap().design_doc_valid);
    let redirect = root.path().canonicalize().unwrap().join("redirect");
    std::os::unix::fs::symlink(worktree.path(), &redirect).unwrap();
    set_worktree(&redirect);
    assert!(design_mode::read_summary_for_session(&state, &sid, false).is_none());
    assert!(!design_mode::read_active_summaries(&state).contains_key(&sid));
}

#[test]
fn configure_refuses_design_mode_for_ineligible_tasks() {
    let root = TempCheckout::new();
    for (update, reason) in [
        ("UPDATE sessions SET archived=1 WHERE id=?1", "archived"),
        ("UPDATE sessions SET task_stage='completed' WHERE id=?1", SETTLED_PARENT),
        (r#"UPDATE sessions SET cloud='{"provider":"daytona"}' WHERE id=?1"#, "cloud"),
    ] {
        let (state, sid) = setup_team(root.path(), multi_model_config(None));
        state.store.lock().unwrap().db.execute(update, [&sid]).unwrap();
        let config = multi_model_config(Some(DesignModeConfig::default()));
        let error = configure_state(&state, &sid, Some(config), None, None).unwrap_err();
        assert!(error.contains(reason), "{error}");
        assert!(load_team(&state, &sid).config.design_mode.is_none());
    }
}

#[test]
fn pre_implementation_scopes_writable_workers_even_without_a_design_seat() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(root.path(), multi_model_config(Some(DesignModeConfig::default())));
    for (phase_index, phase) in [None, Some("philosophy"), Some("system")].into_iter().enumerate() {
        for (scope_index, files) in [json!([]), json!(["src/"])].into_iter().enumerate() {
            let key = format!("scope_{phase_index}_{scope_index}");
            let mut assignment = json!({
                "key":key,"profileId":"m1","name":"Inspect","prompt":"Inspect the checkout",
                "files":files,"designPhase":phase
            });
            let error = call_lead(
                &state, &sid, "pandacode_dispatch_workers", json!({"assignments":[assignment]}),
            ).unwrap_err();
            assert!(error.contains("design path") || error.contains("design files"), "{error}");

            assignment["readOnly"] = json!(true);
            let dispatched = call_lead(
                &state, &sid, "pandacode_dispatch_workers", json!({"assignments":[assignment]}),
            ).unwrap();
            let id = dispatched["workerIds"][0].as_str().unwrap();
            complete_worker(&state, &sid, id);
            let follow_key = format!("{key}_follow");
            for follow_files in [Value::Null, files] {
                let error = call_lead(
                    &state, &sid, "pandacode_followup_worker",
                    json!({"workerId":id,"key":follow_key,"prompt":"Edit","files":follow_files,"readOnly":false}),
                ).unwrap_err();
                assert!(error.contains("design path") || error.contains("design files"), "{error}");
            }
            call_lead(
                &state, &sid, "pandacode_followup_worker",
                json!({"workerId":id,"key":follow_key,"prompt":"Inspect again"}),
            ).unwrap();
        }
    }
}

#[test]
fn lead_design_capture_does_not_redate_inherited_source_changes() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(root.path(), multi_model_config(None));
    let dispatched = call_lead(
        &state, &sid, "pandacode_dispatch_workers",
        json!({"assignments":[{"key":"early","profileId":"m1","name":"Early","prompt":"Edit source","files":["src/"]}]}),
    ).unwrap();
    let id = dispatched["workerIds"][0].as_str().unwrap();
    let enabled = design_mode::set(&state, &sid, Some(DesignModeConfig::default())).unwrap();
    complete_worker(&state, &sid, id);
    record_change(&state, &enabled.workers[0].session_id, &["src/App.tsx"], enabled.design_since);
    let advanced = design_mode::advance(&state, &sid).unwrap();
    record_change(&state, &sid, &["DESIGN.md"], advanced.design_skip_to_implement_at.unwrap());
    {
        let store = state.store.lock().unwrap();
        let saved: String = store.db.query_row(
            "SELECT summary FROM turn_changes WHERE session_id=?1 ORDER BY message_id DESC LIMIT 1",
            [&sid], |row| row.get(0),
        ).unwrap();
        let saved: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(saved["teamSources"].as_array().unwrap().len(), 1);
        assert_eq!(saved["ownPaths"], json!([{"path":"DESIGN.md"}]));
        assert_eq!(
            design_mode::implemented_at(&store, &advanced, advanced.design_checkout_token.as_deref()).unwrap(),
            enabled.design_since
        );
    }
    let error = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"Done"})).unwrap_err();
    assert!(error.contains("requires implementing"), "{error}");
}

fn observe_write(tracker: &mut crate::turn_changes::Tracker, sid: &str, path: &str, status: &str) {
    tracker.observe(&crate::providers::AgentEvent {
        session_id: sid.into(),
        kind: "tool".into(),
        text: String::new(),
        request_id: None,
        data: None,
        tool: Some(crate::providers::ToolActivity {
            id: format!("write-{path}"),
            name: "Write".into(),
            status: status.into(),
            input: String::new(),
            output: String::new(),
            write_paths: Some(vec![path.into()]),
        }),
    });
}

#[test]
fn lead_can_finish_in_the_turn_that_implements_the_design() {
    let root = TempCheckout::new();
    let cache = TempCheckout::new();
    let (state, sid) = setup_team(root.path(), multi_model_config(Some(DesignModeConfig::default())));
    let tracker = Arc::new(Mutex::new(crate::turn_changes::Tracker::start(
        root.path().to_owned(), cache.path().to_owned(),
    )));
    crate::turn_changes::register_live_tracker(&sid, "lead-run", &tracker);
    crate::turn_changes::unregister_live_tracker(&sid, "older-run");
    let observe = |path, status| observe_write(&mut tracker.lock().unwrap(), &sid, path, status);
    observe("early.ts", "running");
    std::fs::write(root.path().join("early.ts"), "export const early = true;\n").unwrap();
    observe("early.ts", "completed");
    std::thread::sleep(std::time::Duration::from_millis(5));
    design_mode::advance(&state, &sid).unwrap();
    let finish = || call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"Implemented"}));
    observe("DESIGN.md", "running");
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    observe("DESIGN.md", "completed");
    assert!(finish().unwrap_err().contains("requires implementing"));

    observe("app.ts", "running");
    std::fs::write(root.path().join("app.ts"), "export const app = true;\n").unwrap();
    assert!(finish().unwrap_err().contains("requires implementing"));
    observe("app.ts", "completed");
    let result = finish();
    crate::turn_changes::unregister_live_tracker(&sid, "lead-run");
    assert_eq!(result.unwrap()["completed"], true);
    assert!(load_team(&state, &sid).design_status.unwrap().implemented);
    assert_eq!(
        crate::turn_changes::live_non_design_write_at(&sid, None, design_mode::is_design_path),
        0
    );
}

#[test]
fn sequential_round_two_and_three_seats_match_the_router_round() {
    let root = TempCheckout::new();
    let config = DesignModeConfig { variations: 2, rounds: 3, implement: false };
    let (state, sid) = setup_team(root.path(), multi_model_config(Some(config.clone())));
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    write_sample_board(root.path(), "base.html");
    call_lead(
        &state, &sid, "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"V1","prompt":"Explore","files":[".pandacode/design/a.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"V2","prompt":"Explore","files":[".pandacode/design/b.html"],"designPhase":"variation"}
        ]}),
    ).unwrap();
    for worker in load_team(&state, &sid).workers {
        complete_worker(&state, &sid, &worker.id);
    }
    for (key, expected) in [("c2", 2), ("c3", 3)] {
        let before = load_team(&state, &sid);
        let router_round = design_mode::active_diversity_round(&before, &config);
        let dispatched = call_lead(
            &state, &sid, "pandacode_dispatch_workers",
            json!({"assignments":[{"key":key,"profileId":"m3","name":"Review","prompt":"Critique","files":[],"designPhase":"critique"}]}),
        ).unwrap();
        let id = dispatched["workerIds"][0].as_str().unwrap();
        let after = load_team(&state, &sid);
        let seat = after.workers.iter().find(|w| w.id == id).unwrap().design.as_ref().unwrap();
        assert_eq!(seat.round, router_round);
        assert_eq!(seat.round, expected);
        complete_worker(&state, &sid, id);
    }
}

#[test]
fn design_escape_hatches_preserve_council_question_and_error() {
    let root = TempCheckout::new();
    let mut config = multi_model_config(Some(DesignModeConfig::default()));
    config.council = Some(CouncilConfig { target: 9.0, max_rounds: 3, reviewers: 2 });
    let (state, sid) = setup_team(root.path(), config);
    call_lead(
        &state, &sid, "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"r1","profileId":"m1","name":"R1","prompt":"Review","files":[],"councilLens":"correctness"},
            {"key":"r2","profileId":"m2","name":"R2","prompt":"Review","files":[],"councilLens":"ux"}
        ]}),
    ).unwrap();
    let mut team = load_team(&state, &sid);
    for worker in &mut team.workers {
        worker.status = "completed".into();
        let seat = worker.council.as_mut().unwrap();
        seat.started_at = storage::now();
        seat.score = Some(8.0);
    }
    team.status = "ready".into();
    team.design_held = true;
    team.error = council::finish_refusal(&team);
    save(&state.store.lock().unwrap(), &mut team).unwrap();
    assert_eq!(team.council_status.as_ref().unwrap().state, "asking");

    assert!(design_mode::advance(&state, &sid).unwrap_err().contains("Council"));
    let after_advance = load_team(&state, &sid);
    assert_eq!(after_advance.error, team.error);
    assert!(after_advance.pending_turn.is_none());
    assert!(after_advance.design_skip_to_implement.is_none());

    let accepted = design_mode::accept(&state, &sid).unwrap();
    assert_eq!(accepted.design_accepted, Some(team.design_since));
    assert_eq!(accepted.council_status.unwrap().state, "asking");
    assert_eq!(accepted.error, team.error);
    assert_eq!(accepted.status, "ready");
    assert!(accepted.pending_turn.is_none());
}

#[test]
fn untouched_artboards_do_not_complete_exploration() {
    let root = TempCheckout::new();
    let config = DesignModeConfig { variations: 2, rounds: 1, implement: false };
    let (state, sid) = setup_team(root.path(), multi_model_config(Some(config)));
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    write_sample_board(root.path(), "existing.html");
    let dispatched = call_lead(
        &state, &sid, "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"a","profileId":"m1","name":"A","prompt":"Explore","files":[".pandacode/design/existing.html"],"designPhase":"variation"},
            {"key":"b","profileId":"m2","name":"B","prompt":"Explore","files":[".pandacode/design/new.html"],"designPhase":"variation"}
        ]}),
    ).unwrap();
    for id in dispatched["workerIds"].as_array().unwrap() {
        complete_worker(&state, &sid, id.as_str().unwrap());
    }
    let finish = || call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"Explored"}));
    assert!(finish().unwrap_err().contains("from exploration"));
    let board = root.path().join(".pandacode/design/existing.html");
    std::fs::File::options().write(true).open(&board).unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2)).unwrap();
    assert!(finish().unwrap_err().contains("from exploration"));
    let summary = design_mode::read_summary_for_session(&state, &sid, false).unwrap();
    let status = design_mode::status_from(&load_team(&state, &sid), Some(&summary)).unwrap();
    assert_eq!(serde_json::to_value(status).unwrap()["hasCycleArtboards"], false);
    write_artboard(root.path(), "existing.html", "<h1>Updated during this cycle</h1>").unwrap();
    assert_eq!(finish().unwrap()["completed"], true);
}

#[test]
fn design_only_and_non_implementation_phases_cannot_scope_source_after_skip() {
    let root = TempCheckout::new();
    let config = DesignModeConfig::default();
    let (state, sid) = setup_team(root.path(), multi_model_config(Some(config.clone())));
    design_mode::advance(&state, &sid).unwrap();
    let assign = |key, phase, files| call_lead(
        &state, &sid, "pandacode_dispatch_workers",
        json!({"assignments":[{"key":key,"profileId":"m1","name":"Edit","prompt":"Edit","files":files,"designPhase":phase}]}),
    );
    for phase in [None, Some("system"), Some("philosophy")] {
        assert!(assign("untagged", phase, json!(["src"])).unwrap_err().contains("design files"));
    }
    let worker = assign("build", Some("implement"), json!(["src"])).unwrap();
    let id = worker["workerIds"][0].as_str().unwrap();
    complete_worker(&state, &sid, id);
    design_mode::set(&state, &sid, Some(DesignModeConfig { implement: false, ..config })).unwrap();

    let error = call_lead(
        &state, &sid, "pandacode_followup_worker",
        json!({"workerId":id,"key":"again","prompt":"Build again","readOnly":true}),
    ).unwrap_err();
    assert!(error.contains("Design only"), "{error}");
    assert!(assign("new-build", Some("implement"), json!(["DESIGN.md"])).unwrap_err().contains("Design only"));
    assert!(assign("new-editor", None::<&str>, json!([])).unwrap_err().contains("Design only"));
}

#[test]
fn design_mode_admission_rechecks_branch_and_stored_checkout() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(root.path(), multi_model_config(Some(DesignModeConfig::default())));
    std::fs::create_dir(root.path().join(".git")).unwrap();
    std::fs::create_dir(root.path().join(".git/objects")).unwrap();
    std::fs::create_dir(root.path().join(".git/refs")).unwrap();
    let head = root.path().join(".git/HEAD");
    std::fs::write(&head, "ref: refs/heads/original\n").unwrap();
    let captured = design_mode::read_checkout_summary(&state, &sid, false).unwrap();
    {
        let store = state.store.lock().unwrap();
        assert!(design_mode::validate_checkout_summary(&store, &sid, Some(&captured)).is_ok());
    }
    // Switching HEAD on disk changes the pre-lock captured checkout_token without doing disk I/O
    // under store.lock().
    std::fs::write(&head, "ref: refs/heads/other\n").unwrap();
    let recaptured = design_mode::read_checkout_summary(&state, &sid, false).unwrap();
    assert_ne!(recaptured.checkout_token, captured.checkout_token);
    std::fs::write(&head, "ref: refs/heads/original\n").unwrap();
    let other = TempCheckout::new();
    let store = state.store.lock().unwrap();
    store.db.execute(
        "UPDATE projects SET path=?2 WHERE id=(SELECT project_id FROM sessions WHERE id=?1)",
        params![sid, other.path().to_string_lossy()],
    ).unwrap();
    assert!(design_mode::validate_checkout_summary(&store, &sid, Some(&captured)).is_err());
    assert_eq!(
        design_mode::validate_finish_checkout_summary(&store, &sid, Some(&captured)).unwrap_err(),
        "Checkout changed while validating Design Mode state; retry finish."
    );
}

#[test]
fn queued_workers_cannot_launch_after_the_checkout_switches() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(root.path(), multi_model_config(Some(DesignModeConfig::default())));
    let git = root.path().join(".git");
    std::fs::create_dir_all(git.join("objects")).unwrap();
    std::fs::create_dir(git.join("refs")).unwrap();
    let head = git.join("HEAD");
    std::fs::write(&head, "ref: refs/heads/original\n").unwrap();
    call_lead(
        &state, &sid, "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"doc","profileId":"m1","name":"Doc","prompt":"Design","files":["DESIGN.md"],"designPhase":"philosophy"},
            {"key":"tokens","profileId":"m2","name":"Tokens","prompt":"Design","files":[".pandacode/design/tokens.json"],"designPhase":"system"}
        ]}),
    ).unwrap();
    let launched = next_action_state(&state, &mut |_| {}).unwrap().unwrap();
    let token = load_team(&state, &sid).workers[0].admitted_checkout_token.clone();
    assert!(token.is_some());
    std::fs::write(&head, "ref: refs/heads/other\n").unwrap();
    let error = "The checkout changed after this worker was queued; re-dispatch against the current branch.";
    // Pre-launch off-lock verification catches the HEAD switch without holding store.lock().
    assert_eq!(
        design_mode::verify_launch_checkout(&state, &launched.admission.parent, &launched.sid)
            .unwrap_err(),
        error
    );
    // Scheduler pass probes HEAD off-lock, fails queued worker[1] under store.lock() with zero
    // disk I/O, and syncs team.design_checkout_token to the new branch.
    let action = next_action_state(&state, &mut |_| {}).unwrap();
    let queued = &load_team(&state, &sid).workers[1];
    assert!(action.is_none_or(|a| a.sid != queued.session_id));
    assert_eq!(queued.status, "failed");
    assert_eq!(queued.error.as_deref(), Some(error));
    // Now in-store validate_admission also rejects the stale running worker with zero disk I/O.
    {
        let store = state.store.lock().unwrap();
        assert_eq!(validate_admission(&store, &launched.sid, Some(&launched.admission)).unwrap_err(), error);
    }

    let first = load_team(&state, &sid).workers[0].id.clone();
    complete_worker(&state, &sid, &first);
    let followup_err = call_lead(
        &state, &sid, "pandacode_followup_worker",
        json!({"workerId":first,"key":"again","prompt":"Re-dispatch"}),
    ).unwrap_err();
    assert!(
        followup_err.contains("different checkout"),
        "Design Mode worker from another checkout must not be adopted via follow-up: {followup_err}"
    );
    let fresh = call_lead(
        &state, &sid, "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"doc_other","profileId":"m1","name":"Doc Other","prompt":"Design on other","files":["DESIGN.md"],"designPhase":"philosophy"}
        ]}),
    ).unwrap();
    let fresh_id = fresh["workerIds"][0].as_str().unwrap();
    let fresh_worker = load_team(&state, &sid)
        .workers
        .into_iter()
        .find(|w| w.id == fresh_id)
        .unwrap();
    assert_ne!(fresh_worker.admitted_checkout_token, token);
    assert_eq!(next_action_state(&state, &mut |_| {}).unwrap().unwrap().sid, fresh_worker.session_id);
}

#[test]
fn paused_design_mode_snapshot_refreshes_foundation_without_launching_workers() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(root.path(), multi_model_config(Some(DesignModeConfig::default())));
    let mut team = load_team(&state, &sid);
    team.status = "paused".into();
    save(&state.store.lock().unwrap(), &mut team).unwrap();
    assert!(!team.design_status.unwrap().has_design_doc);
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    let mut updates = Vec::new();
    assert!(next_action_state(&state, &mut |team| updates.push(team.clone())).unwrap().is_none());
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].status, "paused");
    let status = load_team(&state, &sid).design_status.unwrap();
    assert!(status.design_doc_valid && status.has_tokens);
}

#[test]
fn projectless_chats_cannot_enable_or_advance_design_mode() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(root.path(), multi_model_config(None));
    let chat_root = crate::chats::root();
    let chat_root = chat_root.canonicalize().unwrap_or(chat_root);
    let chat = chat_root.join(storage::id());
    {
        let store = state.store.lock().unwrap();
        store.db.execute(
            "UPDATE projects SET path=?2 WHERE id=(SELECT project_id FROM sessions WHERE id=?1)",
            params![sid, chat.to_string_lossy()],
        ).unwrap();
    }
    for attempt in [
        design_mode::set(&state, &sid, Some(DesignModeConfig::default())),
        design_mode::advance(&state, &sid),
        design_mode::accept(&state, &sid),
    ] {
        assert!(attempt.unwrap_err().contains("projectless chats"));
    }
}

#[test]
fn roster_refinement_round_requires_its_own_diversity() {
    let root = TempCheckout::new();
    let config = DesignModeConfig { variations: 2, rounds: 2, implement: false };
    let mut team_config = multi_model_config(Some(config));
    team_config.workers.truncate(2);
    team_config.roster_only = true;
    let (state, sid) = setup_team(root.path(), team_config);
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    let dispatch = |assignments| {
        let result = call_lead(&state, &sid, "pandacode_dispatch_workers", json!({"assignments":assignments})).unwrap();
        for id in result["workerIds"].as_array().unwrap() {
            complete_worker(&state, &sid, id.as_str().unwrap());
        }
    };
    dispatch(json!([
        {"key":"v1","profileId":"m1","name":"V1","prompt":"Explore","files":[".pandacode/design/a.html"],"designPhase":"variation"},
        {"key":"v2","profileId":"m2","name":"V2","prompt":"Explore","files":[".pandacode/design/b.html"],"designPhase":"variation"}
    ]));
    write_sample_board(root.path(), "a.html");
    dispatch(json!([
        {"key":"c1","profileId":"m1","name":"C1","prompt":"Review","files":[],"designPhase":"critique"},
        {"key":"c2","profileId":"m1","name":"C2","prompt":"Review","files":[],"designPhase":"critique"}
    ]));
    write_design_doc(root.path(), VALID_DESIGN_DOC_V2);
    let finish = || call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"Refined"}));
    assert!(finish().unwrap_err().contains("1/2 distinct models in Round 2"));
    dispatch(json!([
        {"key":"c3","profileId":"m2","name":"C3","prompt":"Review","files":[],"designPhase":"critique"}
    ]));
    assert_eq!(finish().unwrap()["completed"], true);
}

#[test]
fn refinement_round_requires_a_fresh_model_when_one_is_available() {
    let root = TempCheckout::new();
    let config = DesignModeConfig { variations: 2, rounds: 2, implement: false };
    let mut team_config = multi_model_config(Some(config));
    team_config.roster_only = true;
    let (state, sid) = setup_team(root.path(), team_config);
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    let dispatch = |assignments| {
        let result = call_lead(&state, &sid, "pandacode_dispatch_workers", json!({"assignments":assignments})).unwrap();
        for id in result["workerIds"].as_array().unwrap() {
            complete_worker(&state, &sid, id.as_str().unwrap());
        }
    };
    dispatch(json!([
        {"key":"v1","profileId":"m1","name":"V1","prompt":"Explore","files":[".pandacode/design/a.html"],"designPhase":"variation"},
        {"key":"v2","profileId":"m2","name":"V2","prompt":"Explore","files":[".pandacode/design/b.html"],"designPhase":"variation"}
    ]));
    write_sample_board(root.path(), "a.html");
    dispatch(json!([
        {"key":"c1","profileId":"m1","name":"C1","prompt":"Review","files":[],"designPhase":"critique"}
    ]));
    write_design_doc(root.path(), VALID_DESIGN_DOC_V2);
    let finish = || call_lead(&state, &sid, "pandacode_finish_team", json!({"summary":"Refined"}));
    assert!(finish().unwrap_err().contains("fresh model"));
    dispatch(json!([
        {"key":"c2","profileId":"m3","name":"C2","prompt":"Review","files":[],"designPhase":"critique"}
    ]));
    assert_eq!(finish().unwrap()["completed"], true);
}

#[test]
fn design_workers_launch_with_phase_appropriate_permissions() {
    for implement in [false, true] {
        let root = TempCheckout::new();
        let config = DesignModeConfig { implement, ..DesignModeConfig::default() };
        let (state, sid) = setup_team(root.path(), multi_model_config(Some(config)));
        write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
        write_tokens(root.path());
        write_sample_board(root.path(), "existing.html");
        let dispatch = |phase, files| {
            call_lead(
                &state, &sid, "pandacode_dispatch_workers",
                json!({"assignments":[{"key":phase,"profileId":"m1","name":phase,"prompt":"Design","files":files,"designPhase":phase}]}),
            ).unwrap();
            load_team(&state, &sid).workers.last().unwrap().clone()
        };
        let assert_mode = |worker: &Worker, expected, sandboxed| {
            let store = state.store.lock().unwrap();
            assert_eq!(store.session(&worker.session_id).unwrap().mode, expected);
            assert_eq!(is_sandboxed_design_worker(&store, &worker.session_id).unwrap(), sandboxed);
            let action = test_claim_worker(&store, &sid, &worker.id);
            store.db.execute("UPDATE sessions SET mode='ask' WHERE id=?1", [&worker.session_id]).unwrap();
            validate_admission(&store, &worker.session_id, Some(&action)).unwrap();
            assert_eq!(store.session(&worker.session_id).unwrap().mode, expected);
        };
        for (phase, file) in [
            ("philosophy", "DESIGN.md"),
            ("system", ".pandacode/design/tokens.json"),
            ("variation", ".pandacode/design/new.html"),
            ("critique", ".pandacode/design/existing.html"),
        ] {
            let worker = dispatch(phase, [file]);
            assert_mode(&worker, "plan", phase != "critique");
            complete_worker(&state, &sid, &worker.id);
        }
        if implement {
            design_mode::advance(&state, &sid).unwrap();
            let worker = dispatch("implement", ["src"]);
            assert_mode(&worker, "full", false);
        }
    }
}

fn test_claim_worker(store: &Store, sid: &str, id: &str) -> Admission {
    let mut team = load(store, sid).unwrap().unwrap();
    team.workers.iter_mut().find(|worker| worker.id == id).unwrap().status = "running".into();
    save(store, &mut team).unwrap();
    Admission { parent: sid.into(), generation: team.generation }
}

#[test]
fn configure_state_initializes_design_mode_cycle_fields() {
    let root = TempCheckout::new();
    write_sample_board(root.path(), "preexisting.html");
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(root.path()).unwrap();
    let lead = store
        .create_session(&project.id, "claude", "claude-opus-4", "full")
        .unwrap();
    let state = AppState {
        store: Arc::new(Mutex::new(store)),
        agents: Arc::new(Mutex::new(HashMap::new())),
        terminals: Arc::new(Mutex::new(HashMap::new())),
        shutdown: AtomicU8::new(0),
    };
    let cfg = multi_model_config(Some(DesignModeConfig {
        variations: 2,
        rounds: 1,
        implement: false,
    }));
    let team = configure_state(&state, &lead.id, Some(cfg), None, None)
        .unwrap()
        .expect("configured team");
    assert!(team.design_since > 0, "design_since must be initialized on creation");
    assert!(
        team.design_artboards_baseline
            .as_ref()
            .is_some_and(|boards| boards.iter().any(|(name, _)| name == "preexisting.html")),
        "design_artboards_baseline should capture existing artboards: {:?}",
        team.design_artboards_baseline
    );
    let expected_token = crate::checkout::checkout_token(root.path()).unwrap();
    assert_eq!(team.design_checkout_token.as_deref(), Some(expected_token.as_str()));
    assert!(is_design_only_lead(&state.store.lock().unwrap(), &lead.id).unwrap());
}

#[test]
fn switching_to_design_only_stops_and_abandons_incompatible_workers_and_non_plan_lead() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    write_sample_board(root.path(), "base.html");
    // Advance to implement so an Implement worker can be dispatched alongside compatible workers.
    design_mode::advance(&state, &sid).unwrap();
    let dispatched = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"imp","profileId":"m1","name":"Implementer","prompt":"Build UI","files":["src/app.ts"],"designPhase":"implement"},
            {"key":"ro","profileId":"m2","name":"Reader","prompt":"Inspect","files":["src/"],"readOnly":true},
            {"key":"var","profileId":"m3","name":"Variation","prompt":"Explore","files":[".pandacode/design/v1.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    let ids: Vec<String> = dispatched["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    let (imp_id, ro_id, var_id) = (&ids[0], &ids[1], &ids[2]);

    // Also insert an active non-design writable worker with empty files: [] to cover that case.
    let empty_sid = {
        let store = state.store.lock().unwrap();
        let parent = store.session(&sid).unwrap();
        let extra = store
            .create_session(&parent.project_id, "claude", "claude-opus-4", "full")
            .unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        let now = storage::now();
        team.workers.push(Worker {
            id: "empty-writer".into(),
            session_id: extra.id.clone(),
            name: "Unscoped writer".into(),
            profile_id: "m1".into(),
            provider: "claude".into(),
            model: "claude-opus-4".into(),
            reasoning_effort: None,
            note: None,
            effort_retried: false,
            started_at: Some(now),
            status: "running".into(),
            assignment: "Edit files".into(),
            summary: String::new(),
            error: None,
            depends_on: vec![],
            files: vec![],
            files_truncated: false,
            read_only: false,
            attempt: 1,
            created_at: now,
            updated_at: now,
            keys: vec!["empty-writer".into()],
            abandoned: false,
            result_revision: 0,
            checkpoint: None,
            timed_out: false,
            failovers: 0,
            parent_worker: None,
            resume_prompt: None,
            tool_catalog_version: 0,
            nudged: false,
            reported: false,
            council: None,
            design: None,
            admitted_checkout_token: None,
            score_nudged: false,
            wrote_at: now,
            queue_reason: None,
            queued_since: None,
        });
        team.workers.iter_mut().for_each(|w| {
            if w.id == *imp_id || w.id == *ro_id || w.id == *var_id {
                w.status = "running".into();
            }
        });
        save(&store, &mut team).unwrap();
        extra.id
    };

    let team_before = load_team(&state, &sid);
    let imp_sid = team_before.workers.iter().find(|w| w.id == *imp_id).unwrap().session_id.clone();
    let ro_sid = team_before.workers.iter().find(|w| w.id == *ro_id).unwrap().session_id.clone();
    let var_sid = team_before.workers.iter().find(|w| w.id == *var_id).unwrap().session_id.clone();

    // Register running agents for all workers AND a non-plan-mode lead.
    let (imp_tx, mut imp_rx) = tokio::sync::mpsc::unbounded_channel();
    let (empty_tx, mut empty_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ro_tx, mut ro_rx) = tokio::sync::mpsc::unbounded_channel();
    let (var_tx, mut var_rx) = tokio::sync::mpsc::unbounded_channel();
    let (lead_tx, mut lead_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut agents = state.agents.lock().unwrap();
        agents.insert(imp_sid.clone(), crate::RunningAgent::new(imp_tx, Arc::new(AtomicBool::new(false))));
        agents.insert(empty_sid.clone(), crate::RunningAgent::new(empty_tx, Arc::new(AtomicBool::new(false))));
        agents.insert(ro_sid.clone(), crate::RunningAgent::new(ro_tx, Arc::new(AtomicBool::new(false))));
        let mut var_agent = crate::RunningAgent::new(var_tx, Arc::new(AtomicBool::new(false)));
        var_agent.plan_mode = true;
        agents.insert(var_sid.clone(), var_agent);
        let mut lead_agent = crate::RunningAgent::new(lead_tx, Arc::new(AtomicBool::new(false)));
        lead_agent.plan_mode = false;
        agents.insert(sid.clone(), lead_agent);
    }

    let updated = design_mode::set(
        &state,
        &sid,
        Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: false,
        }),
    )
    .unwrap();

    // Incompatible workers are stopped and abandoned with the expected reason.
    for id in [imp_id.as_str(), "empty-writer"] {
        let w = updated.workers.iter().find(|w| w.id == id).unwrap();
        assert_eq!(w.status, "stopped", "{id}");
        assert!(w.abandoned, "{id}");
        assert_eq!(
            w.error.as_deref(),
            Some("Stopped: Design Mode switched to Design only."),
            "{id}"
        );
    }
    assert!(matches!(imp_rx.try_recv().unwrap(), crate::RunInput::Stop));
    assert!(matches!(empty_rx.try_recv().unwrap(), crate::RunInput::Stop));
    assert!(
        matches!(lead_rx.try_recv().unwrap(), crate::RunInput::Stop),
        "running non-plan-mode lead must be stopped when switching to Design only"
    );

    // Compatible read-only and design-scoped workers remain active and unstopped.
    for id in [ro_id.as_str(), var_id.as_str()] {
        let w = updated.workers.iter().find(|w| w.id == id).unwrap();
        assert_eq!(w.status, "running", "{id}");
        assert!(!w.abandoned, "{id}");
    }
    assert!(ro_rx.try_recv().is_err());
    assert!(var_rx.try_recv().is_err());

    // A lead already running as a Design-only plan_mode lead is NOT stopped when toggling settings while Design-only.
    let (plan_lead_tx, mut plan_lead_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut agents = state.agents.lock().unwrap();
        let mut plan_lead = crate::RunningAgent::new(plan_lead_tx, Arc::new(AtomicBool::new(false)));
        plan_lead.plan_mode = true;
        plan_lead.design_only_lead = true;
        agents.insert(sid.clone(), plan_lead);
    }
    design_mode::set(
        &state,
        &sid,
        Some(DesignModeConfig {
            variations: 3,
            rounds: 1,
            implement: false,
        }),
    )
    .unwrap();
    assert!(plan_lead_rx.try_recv().is_err(), "plan_mode lead should not be stopped");
}

#[test]
fn checkout_switch_invalidates_prior_branch_workers_refinement_and_implementation() {
    use std::process::Command;
    let root = TempCheckout::new();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(root.path())
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .expect("git must be installed for checkout switch test");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "branch-a"]);
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    write_sample_board(root.path(), "base.html");
    std::fs::write(root.path().join("app.ts"), "export const v = 1;\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "initial on branch-a"]);

    let tok_a = crate::checkout::checkout_token(root.path()).unwrap();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 2,
            implement: true,
        })),
    );
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.design_checkout_token = Some(tok_a.clone());
        save(&store, &mut team).unwrap();
    }

    // Complete Round 1 + Round 2 + refine DESIGN.md + implement on branch-a.
    let r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"a-v1","profileId":"m1","name":"V1","prompt":"Explore","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"a-v2","profileId":"m2","name":"V2","prompt":"Explore","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    write_sample_board(root.path(), "v1.html");
    for id in r1["workerIds"].as_array().unwrap() {
        complete_worker(&state, &sid, id.as_str().unwrap());
    }
    let r2 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"a-c1","profileId":"m3","name":"C1","prompt":"Critique","files":[],"designPhase":"critique"}
        ]}),
    )
    .unwrap();
    complete_worker(&state, &sid, r2["workerIds"][0].as_str().unwrap());
    write_design_doc(root.path(), VALID_DESIGN_DOC_V2);
    // Record refinement observation on branch-a.
    let _ = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary": "before impl"}));
    assert!(load_team(&state, &sid).design_doc_refined_hash.is_some());
    assert!(load_team(&state, &sid).design_doc_refined_at.is_some());

    // Land BOTH a persisted turn_changes row AND a live in-flight write on branch-a.
    std::thread::sleep(std::time::Duration::from_millis(5));
    let cache = TempCheckout::new();
    let live_tracker = Arc::new(Mutex::new(crate::turn_changes::Tracker::start(
        root.path().to_owned(),
        cache.path().to_owned(),
    )));
    crate::turn_changes::register_live_tracker(&sid, "run-a", &live_tracker);
    observe_write(&mut live_tracker.lock().unwrap(), &sid, "app.ts", "running");
    std::fs::write(root.path().join("app.ts"), "export const v = 2;\n").unwrap();
    observe_write(&mut live_tracker.lock().unwrap(), &sid, "app.ts", "completed");
    assert!(
        crate::turn_changes::live_non_design_write_at(&sid, Some(&tok_a), design_mode::is_design_path) > 0
    );
    // Also persist a branch-a turn change.
    record_change(&state, &sid, &["src/branch_a.ts"], storage::now());

    // Switch to branch-b keeping DESIGN.md (V2) and .pandacode/design/ IDENTICAL.
    git(&["checkout", "-b", "branch-b"]);
    std::fs::write(root.path().join("branch-marker.txt"), "branch-b\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "commit on branch-b with identical design files"]);
    let tok_b = crate::checkout::checkout_token(root.path()).unwrap();
    assert_ne!(tok_a, tok_b, "branch switch must change checkout token");

    // In-flight write from branch-a is NOT credited on branch-b.
    assert_eq!(
        crate::turn_changes::live_non_design_write_at(&sid, Some(&tok_b), design_mode::is_design_path),
        0,
        "live write from branch-a must not satisfy branch-b"
    );
    crate::turn_changes::unregister_live_tracker(&sid, "run-a");

    // Finish on branch-b MUST be refused: prior-branch workers, refinement, and implementation do not count.
    let err = call_lead(
        &state,
        &sid,
        "pandacode_finish_team",
        json!({"summary": "Attempt stale finish on branch-b"}),
    )
    .unwrap_err();
    assert!(
        err.contains("Round 1 exploration is incomplete"),
        "expected branch-b finish refusal for missing branch-b exploration, got: {err}"
    );
    let after_switch = load_team(&state, &sid);
    assert_eq!(after_switch.design_checkout_token.as_deref(), Some(tok_b.as_str()));
    assert!(after_switch.design_doc_refined_hash.is_none());
    assert!(after_switch.design_doc_refined_at.is_none());
    assert_eq!(after_switch.design_implemented_at, 0);
    assert_eq!(
        design_mode::implemented_at(&state.store.lock().unwrap(), &after_switch, Some(&tok_b)).unwrap(),
        0,
        "persisted branch-a changes must not count on branch-b"
    );

    // Fresh work on branch-b (Round 1 variations, new artboard, Round 2 critique, fresh DESIGN.md
    // refinement, and branch-b implementation) DOES satisfy finish.
    let b_r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"b-v1","profileId":"m1","name":"B-V1","prompt":"Explore","files":[".pandacode/design/b1.html"],"designPhase":"variation"},
            {"key":"b-v2","profileId":"m2","name":"B-V2","prompt":"Explore","files":[".pandacode/design/b2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    write_sample_board(root.path(), "b1.html");
    for id in b_r1["workerIds"].as_array().unwrap() {
        complete_worker(&state, &sid, id.as_str().unwrap());
    }
    let b_r2 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"b-c1","profileId":"m3","name":"B-C1","prompt":"Critique","files":[],"designPhase":"critique"}
        ]}),
    )
    .unwrap();
    complete_worker(&state, &sid, b_r2["workerIds"][0].as_str().unwrap());
    // Without fresh DESIGN.md refinement on branch-b, finish is still refused.
    let err = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary": "unref"})).unwrap_err();
    assert!(err.contains("DESIGN.md has not been refined"), "{err}");

    write_design_doc(root.path(), &format!("{VALID_DESIGN_DOC_V2}\n- Branch-B refinement note.\n"));
    let err = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary": "no impl"})).unwrap_err();
    assert!(err.contains("requires implementing"), "{err}");

    std::thread::sleep(std::time::Duration::from_millis(5));
    record_change(&state, &sid, &["src/branch_b.ts"], storage::now());
    let done = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary": "Fresh branch-b finish"})).unwrap();
    assert_eq!(done["completed"], true);
}

#[test]
fn design_only_toggle_stops_running_writable_worker_without_plan_mode() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    let dispatched = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v-unboxed","profileId":"m1","name":"Unboxed","prompt":"Explore","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v-plan","profileId":"m2","name":"Sandboxed","prompt":"Explore","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    let ids: Vec<String> = dispatched["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    let (unboxed_id, plan_id) = (&ids[0], &ids[1]);
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        for w in &mut team.workers {
            w.status = "running".into();
        }
        save(&store, &mut team).unwrap();
    }
    let team_before = load_team(&state, &sid);
    let unboxed_sid = team_before.workers.iter().find(|w| w.id == *unboxed_id).unwrap().session_id.clone();
    let plan_sid = team_before.workers.iter().find(|w| w.id == *plan_id).unwrap().session_id.clone();

    let (unboxed_tx, mut unboxed_rx) = tokio::sync::mpsc::unbounded_channel();
    let (plan_tx, mut plan_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut agents = state.agents.lock().unwrap();
        let mut unboxed = crate::RunningAgent::new(unboxed_tx, Arc::new(AtomicBool::new(false)));
        unboxed.plan_mode = false;
        agents.insert(unboxed_sid, unboxed);
        let mut sandboxed = crate::RunningAgent::new(plan_tx, Arc::new(AtomicBool::new(false)));
        sandboxed.plan_mode = true;
        agents.insert(plan_sid, sandboxed);
    }

    let updated = design_mode::set(
        &state,
        &sid,
        Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: false,
        }),
    )
    .unwrap();
    let unboxed_worker = updated.workers.iter().find(|w| w.id == *unboxed_id).unwrap();
    assert_eq!(unboxed_worker.status, "stopped");
    assert!(unboxed_worker.abandoned);
    assert!(
        matches!(unboxed_rx.try_recv().unwrap(), crate::RunInput::Stop),
        "running writable worker with !plan_mode must be stopped"
    );
    let plan_worker = updated.workers.iter().find(|w| w.id == *plan_id).unwrap();
    assert_eq!(plan_worker.status, "running");
    assert!(!plan_worker.abandoned);
    assert!(plan_rx.try_recv().is_err(), "sandboxed plan_mode worker stays running");
}

#[test]
fn configure_state_enabling_design_only_stops_incompatible_workers() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    design_mode::advance(&state, &sid).unwrap();

    let dispatched = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"imp","profileId":"m1","name":"Implementer","prompt":"Build","files":["src/app.ts"],"designPhase":"implement"},
            {"key":"unboxed","profileId":"m2","name":"Unboxed","prompt":"Explore","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"plan","profileId":"m3","name":"Sandboxed","prompt":"Explore","files":[".pandacode/design/v2.html"],"designPhase":"variation"},
            {"key":"ro","profileId":"m1","name":"Reader","prompt":"Inspect","files":["src/"],"readOnly":true}
        ]}),
    )
    .unwrap();
    let ids: Vec<String> = dispatched["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    let (imp_id, unboxed_id, plan_id, ro_id) = (&ids[0], &ids[1], &ids[2], &ids[3]);
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        for w in &mut team.workers {
            w.status = "running".into();
        }
        save(&store, &mut team).unwrap();
    }
    let team_before = load_team(&state, &sid);
    let sid_of = |id: &str| team_before.workers.iter().find(|w| w.id == id).unwrap().session_id.clone();

    let (imp_tx, mut imp_rx) = tokio::sync::mpsc::unbounded_channel();
    let (unboxed_tx, mut unboxed_rx) = tokio::sync::mpsc::unbounded_channel();
    let (plan_tx, mut plan_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ro_tx, mut ro_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut agents = state.agents.lock().unwrap();
        agents.insert(sid_of(imp_id), crate::RunningAgent::new(imp_tx, Arc::new(AtomicBool::new(false))));
        let mut unboxed = crate::RunningAgent::new(unboxed_tx, Arc::new(AtomicBool::new(false)));
        unboxed.plan_mode = false;
        agents.insert(sid_of(unboxed_id), unboxed);
        let mut sandboxed = crate::RunningAgent::new(plan_tx, Arc::new(AtomicBool::new(false)));
        sandboxed.plan_mode = true;
        agents.insert(sid_of(plan_id), sandboxed);
        agents.insert(sid_of(ro_id), crate::RunningAgent::new(ro_tx, Arc::new(AtomicBool::new(false))));
    }

    let design_only = multi_model_config(Some(DesignModeConfig {
        variations: 2,
        rounds: 1,
        implement: false,
    }));
    let updated = configure_state(&state, &sid, Some(design_only), None, None)
        .unwrap()
        .unwrap();

    for id in [imp_id.as_str(), unboxed_id.as_str()] {
        let w = updated.workers.iter().find(|w| w.id == id).unwrap();
        assert_eq!(w.status, "stopped", "{id}");
        assert!(w.abandoned, "{id}");
    }
    assert!(matches!(imp_rx.try_recv().unwrap(), crate::RunInput::Stop));
    assert!(matches!(unboxed_rx.try_recv().unwrap(), crate::RunInput::Stop));

    for id in [plan_id.as_str(), ro_id.as_str()] {
        let w = updated.workers.iter().find(|w| w.id == id).unwrap();
        assert_eq!(w.status, "running", "{id}");
        assert!(!w.abandoned, "{id}");
    }
    assert!(plan_rx.try_recv().is_err());
    assert!(ro_rx.try_recv().is_err());
}

#[test]
fn apply_pending_setup_enabling_design_only_stops_incompatible_workers() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    design_mode::advance(&state, &sid).unwrap();

    let dispatched = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"imp","profileId":"m1","name":"Implementer","prompt":"Build","files":["src/app.ts"],"designPhase":"implement"},
            {"key":"unboxed","profileId":"m2","name":"Unboxed","prompt":"Explore","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"plan","profileId":"m3","name":"Sandboxed","prompt":"Explore","files":[".pandacode/design/v2.html"],"designPhase":"variation"},
            {"key":"ro","profileId":"m1","name":"Reader","prompt":"Inspect","files":["src/"],"readOnly":true}
        ]}),
    )
    .unwrap();
    let ids: Vec<String> = dispatched["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    let (imp_id, unboxed_id, plan_id, ro_id) = (&ids[0], &ids[1], &ids[2], &ids[3]);
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.status = "waiting".into();
        for w in &mut team.workers {
            w.status = "running".into();
        }
        save(&store, &mut team).unwrap();
    }
    let team_before = load_team(&state, &sid);
    let sid_of = |id: &str| team_before.workers.iter().find(|w| w.id == id).unwrap().session_id.clone();

    let (lead_tx, _lead_rx) = tokio::sync::mpsc::unbounded_channel();
    let (imp_tx, mut imp_rx) = tokio::sync::mpsc::unbounded_channel();
    let (unboxed_tx, mut unboxed_rx) = tokio::sync::mpsc::unbounded_channel();
    let (plan_tx, mut plan_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ro_tx, mut ro_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut agents = state.agents.lock().unwrap();
        agents.insert(sid.clone(), crate::RunningAgent::new(lead_tx, Arc::new(AtomicBool::new(false))));
        agents.insert(sid_of(imp_id), crate::RunningAgent::new(imp_tx, Arc::new(AtomicBool::new(false))));
        let mut unboxed = crate::RunningAgent::new(unboxed_tx, Arc::new(AtomicBool::new(false)));
        unboxed.plan_mode = false;
        agents.insert(sid_of(unboxed_id), unboxed);
        let mut sandboxed = crate::RunningAgent::new(plan_tx, Arc::new(AtomicBool::new(false)));
        sandboxed.plan_mode = true;
        agents.insert(sid_of(plan_id), sandboxed);
        agents.insert(sid_of(ro_id), crate::RunningAgent::new(ro_tx, Arc::new(AtomicBool::new(false))));
    }

    // While lead is running, configure_state queues the Design-only config into pending_setup.
    let design_only = multi_model_config(Some(DesignModeConfig {
        variations: 2,
        rounds: 1,
        implement: false,
    }));
    let queued = configure_state(&state, &sid, Some(design_only), None, None)
        .unwrap()
        .unwrap();
    assert!(queued.pending_setup.is_some());

    // Lead exits; scheduler pass applies pending_setup and must stop incompatible workers.
    state.agents.lock().unwrap().remove(&sid);
    let mut notified = Vec::new();
    let _ = next_action_state(&state, &mut |team| notified.push(team.clone())).unwrap();

    let updated = load_team(&state, &sid);
    assert!(updated.pending_setup.is_none());
    assert!(!updated.config.design_mode.as_ref().unwrap().implement);
    assert!(!notified.is_empty());

    for id in [imp_id.as_str(), unboxed_id.as_str()] {
        let w = updated.workers.iter().find(|w| w.id == id).unwrap();
        assert_eq!(w.status, "stopped", "{id}");
        assert!(w.abandoned, "{id}");
    }
    assert!(matches!(imp_rx.try_recv().unwrap(), crate::RunInput::Stop));
    assert!(matches!(unboxed_rx.try_recv().unwrap(), crate::RunInput::Stop));

    for id in [plan_id.as_str(), ro_id.as_str()] {
        let w = updated.workers.iter().find(|w| w.id == id).unwrap();
        assert_eq!(w.status, "running", "{id}");
        assert!(!w.abandoned, "{id}");
    }
    assert!(plan_rx.try_recv().is_err());
    assert!(ro_rx.try_recv().is_err());
}

#[test]
fn round_diversity_refusal_caps_required_at_round_ceiling_without_goalpost_trap() {
    let root = TempCheckout::new();
    let mut cfg = multi_model_config(Some(DesignModeConfig {
        variations: 3,
        rounds: 2,
        implement: false,
    }));
    cfg.workers = (1..=10)
        .map(|i| WorkerProfile {
            id: format!("m{i}"),
            name: format!("Model {i}"),
            provider: if i % 2 == 0 { "codex".into() } else { "claude".into() },
            model: format!("model-{i}"),
            reasoning_effort: None,
        })
        .collect();
    let (state, sid) = setup_team(root.path(), cfg);
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    // (a) Round 1 with (A, A, B) refuses (2/3 distinct models), even with available = 10.
    let r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"r1a","profileId":"m1","name":"V1","prompt":"Explore 1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"r1b","profileId":"m1","name":"V2","prompt":"Explore 2","files":[".pandacode/design/v2.html"],"designPhase":"variation"},
            {"key":"r1c","profileId":"m2","name":"V3","prompt":"Explore 3","files":[".pandacode/design/v3.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    write_sample_board(root.path(), "v1.html");
    for id in r1["workerIds"].as_array().unwrap() {
        complete_worker(&state, &sid, id.as_str().unwrap());
    }
    let summary = crate::design::design_workspace_summary(root.path()).unwrap();
    let refusal = design_mode::finish_refusal_from(&load_team(&state, &sid), Some(&summary))
        .expect("Round 1 with (A, A, B) must refuse");
    assert!(
        refusal.contains("2/3 distinct models in Round 1"),
        "expected 2/3 Round 1 refusal, got: {refusal}"
    );

    // Adding 1 worker on C (m3) makes workers = 4, used = 3 >= ceiling 3 -> clears Round 1 immediately!
    let r1_fix = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"r1d","profileId":"m3","name":"V4","prompt":"Explore 4","files":[".pandacode/design/v4.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    let r1_fix_id = r1_fix["workerIds"][0].as_str().unwrap();
    assert_eq!(
        load_team(&state, &sid)
            .workers
            .iter()
            .find(|w| w.id == r1_fix_id)
            .unwrap()
            .design
            .as_ref()
            .unwrap()
            .round,
        1,
        "recovery worker joins incomplete Round 1"
    );
    complete_worker(&state, &sid, r1_fix_id);

    // Next dispatch must advance to Round 2 (proving Round 1 is NOT trapped up to 10 models).
    // (b) Round 2 with (D, D) refuses (1/2 distinct models in Round 2).
    let r2 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"r2a","profileId":"m4","name":"C1","prompt":"Critique 1","files":[],"designPhase":"critique"},
            {"key":"r2b","profileId":"m4","name":"C2","prompt":"Critique 2","files":[],"designPhase":"critique"}
        ]}),
    )
    .unwrap();
    for id in r2["workerIds"].as_array().unwrap() {
        let id = id.as_str().unwrap();
        assert_eq!(
            load_team(&state, &sid)
                .workers
                .iter()
                .find(|w| w.id == id)
                .unwrap()
                .design
                .as_ref()
                .unwrap()
                .round,
            2
        );
        complete_worker(&state, &sid, id);
    }
    write_design_doc(root.path(), VALID_DESIGN_DOC_V2);
    let summary_v2 = crate::design::design_workspace_summary(root.path()).unwrap();
    let r2_refusal = design_mode::finish_refusal_from(&load_team(&state, &sid), Some(&summary_v2))
        .expect("Round 2 with (D, D) must refuse");
    assert!(
        r2_refusal.contains("1/2 distinct models in Round 2"),
        "expected 1/2 Round 2 refusal, got: {r2_refusal}"
    );

    // Adding 1 worker on E (m5) makes workers = 3, used = 2 >= ceiling 2 -> clears immediately!
    let r2_fix = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"r2c","profileId":"m5","name":"C3","prompt":"Critique 3","files":[],"designPhase":"critique"}
        ]}),
    )
    .unwrap();
    let r2_fix_id = r2_fix["workerIds"][0].as_str().unwrap();
    assert_eq!(
        load_team(&state, &sid)
            .workers
            .iter()
            .find(|w| w.id == r2_fix_id)
            .unwrap()
            .design
            .as_ref()
            .unwrap()
            .round,
        2
    );
    complete_worker(&state, &sid, r2_fix_id);
    assert_eq!(
        design_mode::finish_refusal_from(&load_team(&state, &sid), Some(&summary_v2)),
        None,
        "Round 2 recovery worker on model E must clear diversity refusal immediately"
    );
}

#[test]
fn refinement_timestamp_grounded_in_design_doc_write_time_and_rejects_pre_refinement_code() {
    use std::collections::BTreeMap;

    let root = TempCheckout::new();
    let cfg = multi_model_config(Some(DesignModeConfig {
        variations: 2,
        rounds: 1,
        implement: true,
    }));
    let (state, sid) = setup_team(root.path(), cfg);

    // Empty workspace has design_doc_mtime_ms == None; valid DESIGN.md populates it.
    let empty_ws = crate::design::design_workspace_summary(root.path()).unwrap();
    assert_eq!(empty_ws.design_doc_mtime_ms, None);

    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    let v1_ws = crate::design::design_workspace_summary(root.path()).unwrap();
    assert!(v1_ws.design_doc_mtime_ms.is_some());

    // Set synthetic timeline: design_since = 900, Round 1 completes at t = 1000.
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.design_since = 900;
        team.design_checkout_token = v1_ws.checkout_token.clone();
        save(&store, &mut team).unwrap();
    }
    let r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"V1","prompt":"Explore 1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"V2","prompt":"Explore 2","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    write_sample_board(root.path(), "v1.html");
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        for id in r1["workerIds"].as_array().unwrap() {
            let w = team
                .workers
                .iter_mut()
                .find(|w| w.id == id.as_str().unwrap())
                .unwrap();
            w.status = "completed".into();
            w.created_at = 950;
            w.updated_at = 1000;
            w.summary = "done".into();
        }
        save(&store, &mut team).unwrap();
    }

    // Refine DESIGN.md so its content hash differs from baseline.
    write_design_doc(root.path(), VALID_DESIGN_DOC_V2);
    let mut v2_ws = crate::design::design_workspace_summary(root.path()).unwrap();
    let tok = v2_ws.checkout_token.clone();

    let persist_lead_paths = |entries: &[(&str, i64)]| {
        let files: Vec<_> = entries
            .iter()
            .map(|(p, _)| crate::turn_changes::ChangedFile {
                path: (*p).into(),
                old_path: None,
                status: "modified".into(),
                additions: Some(2),
                deletions: Some(1),
                binary: false,
                truncated: false,
            })
            .collect();
        let details: Vec<_> = entries
            .iter()
            .map(|(p, _)| crate::turn_changes::TurnChangeDiff {
                path: (*p).into(),
                old_path: None,
                patch: "+x\n".into(),
                binary: false,
                truncated: false,
                error: None,
            })
            .collect();
        let mut own_path_times = BTreeMap::new();
        let mut own_path_tokens = BTreeMap::new();
        let mut max_at = 0i64;
        for (p, at) in entries {
            own_path_times.insert((*p).to_string(), *at);
            if let Some(t) = &tok {
                own_path_tokens.insert((*p).to_string(), t.clone());
            }
            max_at = max_at.max(*at);
        }
        crate::turn_changes::persist_with_write_times(
            &state.store.lock().unwrap(),
            &sid,
            crate::turn_changes::Captured {
                summary: crate::turn_changes::TurnChanges {
                    id: uuid::Uuid::new_v4().to_string(),
                    files,
                    additions: 2,
                    deletions: 1,
                    truncated: false,
                    concurrent: false,
                    attributed: true,
                    error: None,
                },
                details,
            },
            crate::turn_changes::WriteTimes {
                last_write_at: max_at,
                own_path_times: Some(own_path_times),
                checkout_token: tok.clone(),
                own_path_tokens: Some(own_path_tokens),
            },
        )
        .unwrap();
    };

    // Case 1 (exact timeline via lead turn_changes):
    // Round 1 ends t=1000, DESIGN.md refined at t=1050, src/app.tsx edited at t=1100,
    // finish checked at t=1200 without advance -> MUST PASS.
    persist_lead_paths(&[("DESIGN.md", 1050), ("src/app.tsx", 1100)]);
    let mut team = load_team(&state, &sid);
    let doc_write_at = crate::turn_changes::latest_design_doc_write_at(
        &state.store.lock().unwrap(),
        &sid,
        team.design_since,
        tok.as_deref(),
    )
    .unwrap();
    assert_eq!(doc_write_at, Some(1050));
    team.design_implemented_at = design_mode::implemented_at(
        &state.store.lock().unwrap(),
        &team,
        tok.as_deref(),
    )
    .unwrap();
    assert_eq!(team.design_implemented_at, 1100);
    assert!(design_mode::sync_refinement_timestamp(
        &mut team,
        &v2_ws,
        doc_write_at,
        1200
    ));
    assert_eq!(team.design_doc_refined_at, Some(1050));
    assert_eq!(
        design_mode::finish_refusal_from(&team, Some(&v2_ws)),
        None,
        "src/app.tsx edited at 1100 after DESIGN.md refined at 1050 must pass when observed at 1200"
    );

    // Case 2 (fallback to summary.design_doc_mtime_ms when no turn_changes DESIGN.md write):
    // Also checks clamping to <= now.
    team.design_doc_refined_hash = None;
    team.design_doc_refined_at = None;
    v2_ws.design_doc_mtime_ms = Some(1050);
    assert!(design_mode::sync_refinement_timestamp(&mut team, &v2_ws, None, 1200));
    assert_eq!(team.design_doc_refined_at, Some(1050));
    assert_eq!(design_mode::finish_refusal_from(&team, Some(&v2_ws)), None);

    team.design_doc_refined_hash = None;
    team.design_doc_refined_at = None;
    v2_ws.design_doc_mtime_ms = Some(1500); // future mtime clamped to now (1200)
    assert!(design_mode::sync_refinement_timestamp(&mut team, &v2_ws, None, 1200));
    assert_eq!(team.design_doc_refined_at, Some(1200));

    // Case 3 (negative test): src/app.tsx edited at t=1050 BEFORE DESIGN.md refined at t=1100
    // -> MUST STILL BE REJECTED!
    team.design_doc_refined_hash = None;
    team.design_doc_refined_at = None;
    team.design_implemented_at = 1050;
    v2_ws.design_doc_mtime_ms = Some(1100);
    assert!(design_mode::sync_refinement_timestamp(
        &mut team,
        &v2_ws,
        Some(1100),
        1200
    ));
    assert_eq!(team.design_doc_refined_at, Some(1100));
    assert!(
        design_mode::finish_refusal_from(&team, Some(&v2_ws)).is_some(),
        "editing src/app.tsx at 1050 before DESIGN.md refinement at 1100 must be rejected"
    );
}

#[test]
fn cross_cycle_and_cross_checkout_replaces_never_jump_past_round_1() {
    let root = TempCheckout::new();
    let cfg = multi_model_config(Some(DesignModeConfig {
        variations: 2,
        rounds: 2,
        implement: false,
    }));
    let (state, sid) = setup_team(root.path(), cfg);
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    let live_tok = crate::checkout::checkout_token(root.path()).unwrap();

    // Seed two failed Round 2 workers:
    // (a) old-cycle: created_at < design_since, matching checkout token
    // (b) foreign-checkout: created_at >= design_since, different checkout token
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.design_checkout_token = Some(live_tok.clone());
        let design_since = team.design_since;
        let mk_failed_r2 = |id: &str, created_at: i64, tok: &str| {
            let mut w: Worker = serde_json::from_value(json!({
                "id": id, "sessionId": format!("s-{id}"), "name": id, "profileId": "m1",
                "provider": "claude", "model": "claude-opus-4", "reasoningEffort": null,
                "status": "failed", "assignment": "critique", "summary": "", "error": "boom",
                "dependsOn": [], "files": [".pandacode/design/v1.html"], "attempt": 1,
                "createdAt": created_at, "updatedAt": created_at, "abandoned": false
            }))
            .unwrap();
            w.design = Some(DesignSeat {
                phase: DesignPhase::Variation,
                round: 2,
                label: Some("Stale R2".into()),
            });
            w.admitted_checkout_token = Some(tok.into());
            w
        };
        team.workers
            .push(mk_failed_r2("old-cycle-r2", design_since - 10, &live_tok));
        team.workers.push(mk_failed_r2(
            "foreign-checkout-r2",
            design_since + 1,
            "different-checkout-token",
        ));
        save(&store, &mut team).unwrap();
    }

    // Replacing either stale Round 2 worker must be refused.
    for stale_id in ["old-cycle-r2", "foreign-checkout-r2"] {
        let err = call_lead(
            &state,
            &sid,
            "pandacode_dispatch_workers",
            json!({"assignments":[{
                "key": format!("rep-{stale_id}"),
                "replaces": stale_id,
                "profileId": "m2",
                "name": "Replacement",
                "prompt": "Retry",
                "files": [".pandacode/design/v1.html"],
                "designPhase": "variation"
            }]}),
        )
        .unwrap_err();
        assert!(
            err.contains("earlier cycle or different checkout"),
            "{stale_id}: unexpected error: {err}"
        );
    }

    // Fresh Round 1 dispatches still get round == 1 and advance rounds_completed cleanly (no soft-lock).
    let r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"V1","prompt":"Explore 1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"V2","prompt":"Explore 2","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    write_sample_board(root.path(), "v1.html");
    for id in r1["workerIds"].as_array().unwrap() {
        let id = id.as_str().unwrap();
        assert_eq!(
            load_team(&state, &sid)
                .workers
                .iter()
                .find(|w| w.id == id)
                .unwrap()
                .design
                .as_ref()
                .unwrap()
                .round,
            1
        );
        complete_worker(&state, &sid, id);
    }
    let summary = crate::design::design_workspace_summary(root.path()).unwrap();
    let status = design_mode::status_from(&load_team(&state, &sid), Some(&summary)).unwrap();
    assert_eq!(status.rounds_completed, 1);
    assert_eq!(status.round, 1);
}

#[test]
fn apply_pending_setup_transitioning_into_design_mode_initializes_cycle() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(root.path(), multi_model_config(None));
    write_sample_board(root.path(), "preexisting.html");
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.design_since = 0;
        team.design_checkout_token = None;
        team.design_artboards_baseline = None;
        team.status = "waiting".into();
        save(&store, &mut team).unwrap();
    }

    // Queue Design Mode setup while lead is running.
    let (lead_tx, _lead_rx) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(
        sid.clone(),
        crate::RunningAgent::new(lead_tx, Arc::new(AtomicBool::new(false))),
    );
    let dm_cfg = multi_model_config(Some(DesignModeConfig::default()));
    let queued = configure_state(&state, &sid, Some(dm_cfg), None, None)
        .unwrap()
        .unwrap();
    assert!(queued.pending_setup.is_some());
    assert!(queued.config.design_mode.is_none());
    assert_eq!(queued.design_since, 0);

    // Lead exits; scheduler pass captures checkout summary and applies pending_setup.
    state.agents.lock().unwrap().remove(&sid);
    let mut notified = Vec::new();
    let _ = next_action_state(&state, &mut |team| notified.push(team.clone())).unwrap();

    let updated = load_team(&state, &sid);
    assert!(updated.pending_setup.is_none());
    assert!(updated.config.design_mode.is_some());
    assert!(updated.design_since > 0, "design_since must be initialized");
    assert_eq!(
        updated.design_checkout_token,
        Some(crate::checkout::checkout_token(root.path()).unwrap()),
        "design_checkout_token must be captured from the validated checkout summary"
    );
    assert!(
        updated
            .design_artboards_baseline
            .as_ref()
            .is_some_and(|boards| boards.iter().any(|(name, _)| name == "preexisting.html")),
        "pre-existing artboards must be captured in design_artboards_baseline"
    );
    assert!(updated.design_status.is_some());
}

#[test]
fn switching_to_design_only_stops_plan_mode_lead_without_design_only_flag() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: true,
        })),
    );

    // A live lead started in normal user Plan mode (plan_mode: true, design_only_lead: false)
    // must receive RunInput::Stop when switching to Design-only mode.
    let (lead_tx, mut lead_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut agents = state.agents.lock().unwrap();
        let mut lead = crate::RunningAgent::new(lead_tx, Arc::new(AtomicBool::new(false)));
        lead.plan_mode = true;
        lead.design_only_lead = false;
        agents.insert(sid.clone(), lead);
    }

    design_mode::set(
        &state,
        &sid,
        Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: false,
        }),
    )
    .unwrap();
    assert!(
        matches!(lead_rx.try_recv().unwrap(), crate::RunInput::Stop),
        "live plan_mode lead lacking design_only_lead must be stopped on switch to Design-only"
    );

    // Also verify apply_pending_setup stops a live lead with plan_mode: true, design_only_lead: false.
    let (lead_tx2, mut lead_rx2) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut agents = state.agents.lock().unwrap();
        let mut lead = crate::RunningAgent::new(lead_tx2, Arc::new(AtomicBool::new(false)));
        lead.plan_mode = true;
        lead.design_only_lead = false;
        agents.insert(sid.clone(), lead);
    }
    let summary = crate::design::design_workspace_summary(root.path()).unwrap();
    {
        let agents = state.agents.lock().unwrap();
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        let session = store.session(&sid).unwrap();
        team.config.design_mode = Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: true,
        });
        team.pending_setup = Some(profiles::TeamSetup {
            architect: profiles::ModelSelection::from_session(&session),
            config: multi_model_config(Some(DesignModeConfig {
                variations: 2,
                rounds: 1,
                implement: false,
            })),
        });
        assert!(apply_pending_setup(&store, &agents, &mut team, Some(&summary)).unwrap());
    }
    assert!(
        matches!(lead_rx2.try_recv().unwrap(), crate::RunInput::Stop),
        "apply_pending_setup must also stop a plan_mode lead lacking design_only_lead"
    );
}

#[test]
fn is_design_path_rejects_traversal_prefixes_empty_segments_and_nul() {
    for good in [
        "DESIGN.md",
        "design.md",
        ".pandacode/design",
        ".pandacode/design/home.html",
        ".pandacode/design/tokens.json",
        ".pandacode/design/tokens.css",
        ".pandacode\\design\\tokens.json",
        ".pandacode/design/nested/card.html",
    ] {
        assert!(design_mode::is_design_path(good), "expected design path: {good}");
    }
    for bad in [
        "",
        ".pandacode/design/../../src/app.ts",
        ".pandacode/design/./../foo",
        ".pandacode/design/./home.html",
        "./DESIGN.md",
        "./.pandacode/design/home.html",
        "/DESIGN.md",
        "/.pandacode/design/home.html",
        "DESIGN.md/",
        ".pandacode/design/",
        ".pandacode/design//home.html",
        "C:/DESIGN.md",
        "C:\\.pandacode\\design\\home.html",
        "C:DESIGN.md",
        "\\\\server\\share\\DESIGN.md",
        "DESIGN.md\0",
        ".pandacode/design/home.html\0",
        "..\\.pandacode\\design\\home.html",
        ".pandacode/design-extra/file.ts",
        "docs/DESIGN.md",
        "src/app.ts",
    ] {
        assert!(
            !design_mode::is_design_path(bad),
            "must reject non-design or unnormalized path: {bad:?}"
        );
    }
}

#[test]
fn followup_hardening_cycle_checkout_phase_gates_and_baseline_capture() {
    let root = TempCheckout::new();
    let git = root.path().join(".git");
    std::fs::create_dir_all(git.join("objects")).unwrap();
    std::fs::create_dir(git.join("refs")).unwrap();
    let head = git.join("HEAD");
    std::fs::write(&head, "ref: refs/heads/main\n").unwrap();

    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    write_sample_board(root.path(), "v1.html");

    let dispatched = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"V1","prompt":"Explore","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"c1","profileId":"m2","name":"C1","prompt":"Critique","files":[],"designPhase":"critique"}
        ]}),
    )
    .unwrap();
    let v_id = dispatched["workerIds"][0].as_str().unwrap().to_string();
    let c_id = dispatched["workerIds"][1].as_str().unwrap().to_string();
    complete_worker(&state, &sid, &v_id);
    complete_worker(&state, &sid, &c_id);

    // 1. Earlier-cycle Design Mode worker follow-up is refused.
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.design_since = team.workers.iter().map(|w| w.created_at).max().unwrap() + 100;
        save(&store, &mut team).unwrap();
    }
    let err = call_lead(
        &state,
        &sid,
        "pandacode_followup_worker",
        json!({"workerId": v_id, "key": "old_cycle", "prompt": "Continue"}),
    )
    .unwrap_err();
    assert!(err.contains("earlier cycle"), "{err}");

    // Restore current cycle timestamp.
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.design_since = team.workers.iter().map(|w| w.created_at).min().unwrap();
        save(&store, &mut team).unwrap();
    }

    // 2. Different-checkout follow-up is refused.
    std::fs::write(&head, "ref: refs/heads/feature\n").unwrap();
    let err = call_lead(
        &state,
        &sid,
        "pandacode_followup_worker",
        json!({"workerId": v_id, "key": "other_branch", "prompt": "Continue"}),
    )
    .unwrap_err();
    assert!(err.contains("different checkout"), "{err}");
    std::fs::write(&head, "ref: refs/heads/main\n").unwrap();
    // Restore main's checkout token and cycle timestamp so Step 3 exercises phase gates on v_id/c_id.
    {
        let main_tok = crate::checkout::checkout_token(root.path()).ok();
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.design_checkout_token = main_tok;
        team.design_since = team.workers.iter().map(|w| w.created_at).min().unwrap();
        save(&store, &mut team).unwrap();
    }

    // 3. Phase gates run for ALL Design Mode phases on follow-up:
    // (a) Critique follow-up refused when artboards disappear.
    std::fs::remove_file(root.path().join(".pandacode/design/v1.html")).unwrap();
    let err = call_lead(
        &state,
        &sid,
        "pandacode_followup_worker",
        json!({"workerId": c_id, "key": "crit_no_boards", "prompt": "Critique again"}),
    )
    .unwrap_err();
    assert!(err.contains("before any artboards exist"), "{err}");

    // (b) Variation follow-up refused when DESIGN.md is removed or invalidated.
    std::fs::remove_file(root.path().join("DESIGN.md")).unwrap();
    let err = call_lead(
        &state,
        &sid,
        "pandacode_followup_worker",
        json!({"workerId": v_id, "key": "var_no_doc", "prompt": "Explore again"}),
    )
    .unwrap_err();
    assert!(err.contains("DESIGN.md is missing"), "{err}");

    // 4. Baseline capture on follow-up when baseline rev/hash are missing.
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_sample_board(root.path(), "v1.html");
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.design_doc_baseline_rev = None;
        team.design_doc_baseline_hash = None;
        save(&store, &mut team).unwrap();
    }
    call_lead(
        &state,
        &sid,
        "pandacode_followup_worker",
        json!({"workerId": v_id, "key": "var_capture_baseline", "prompt": "Polish variation"}),
    )
    .unwrap();
    let after_follow = load_team(&state, &sid);
    assert!(after_follow.design_doc_baseline_rev.is_some());
    assert!(after_follow.design_doc_baseline_hash.is_some());

    write_design_doc(root.path(), VALID_DESIGN_DOC_V2);
    let summary_v2 = crate::design::design_workspace_summary(root.path()).unwrap();
    let status = design_mode::status_from(&after_follow, Some(&summary_v2)).unwrap();
    assert!(
        status.design_doc_refined,
        "refining DESIGN.md after follow-up baseline capture must mark design_doc_refined = true"
    );
}

#[test]
fn disabling_design_mode_mid_run_stops_sandboxed_workers_and_clears_stale_refusal() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    write_sample_board(root.path(), "v1.html");

    let ids = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"Var","prompt":"Explore","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"c1","profileId":"m2","name":"Critic","prompt":"Critique","files":[],"designPhase":"critique"}
        ]}),
    )
    .unwrap();
    let v_id = ids["workerIds"][0].as_str().unwrap().to_string();
    let c_id = ids["workerIds"][1].as_str().unwrap().to_string();

    let (v_sid, c_sid) = {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        let v = team.workers.iter_mut().find(|w| w.id == v_id).unwrap();
        v.status = "running".into();
        let v_sid = v.session_id.clone();
        let c = team.workers.iter_mut().find(|w| w.id == c_id).unwrap();
        c.status = "running".into();
        let c_sid = c.session_id.clone();
        assert_eq!(store.session(&v_sid).unwrap().mode, "plan");
        assert_eq!(store.session(&c_sid).unwrap().mode, "plan");
        assert!(is_sandboxed_design_worker(&store, &v_sid).unwrap());
        assert!(!is_sandboxed_design_worker(&store, &c_sid).unwrap());
        save(&store, &mut team).unwrap();
        (v_sid, c_sid)
    };

    let (v_tx, mut v_rx) = tokio::sync::mpsc::unbounded_channel();
    let (c_tx, mut c_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut agents = state.agents.lock().unwrap();
        let mut v_agent = crate::RunningAgent::new(v_tx, Arc::new(AtomicBool::new(false)));
        v_agent.team_worker = true;
        v_agent.plan_mode = true;
        v_agent.sandboxed_design_worker = true;
        agents.insert(v_sid.clone(), v_agent);

        let mut c_agent = crate::RunningAgent::new(c_tx, Arc::new(AtomicBool::new(false)));
        c_agent.team_worker = true;
        c_agent.plan_mode = true;
        c_agent.sandboxed_design_worker = false;
        agents.insert(c_sid.clone(), c_agent);
    }

    // Turn Design Mode off mid-run.
    let updated = design_mode::set(&state, &sid, None).unwrap();
    assert!(updated.config.design_mode.is_none());
    assert!(
        matches!(v_rx.try_recv().unwrap(), crate::RunInput::Stop),
        "live sandboxed_design_worker must receive RunInput::Stop"
    );
    assert!(
        c_rx.try_recv().is_err(),
        "unrelated non-sandboxed worker must NOT be stopped"
    );
    let v_worker = updated.workers.iter().find(|w| w.id == v_id).unwrap();
    let c_worker = updated.workers.iter().find(|w| w.id == c_id).unwrap();
    assert_eq!(v_worker.status, "stopped");
    assert!(!v_worker.abandoned, "stopped sandboxed worker remains follow-up-able");
    assert_eq!(c_worker.status, "running");
    assert!(!c_worker.abandoned);
    {
        let store = state.store.lock().unwrap();
        assert_eq!(store.session(&v_sid).unwrap().mode, "full");
        assert_eq!(store.session(&c_sid).unwrap().mode, "plan");
    }

    // Once the stopped sandboxed worker exits `agents`, following it up runs in "full" mode.
    state.agents.lock().unwrap().remove(&v_sid);
    call_lead(
        &state,
        &sid,
        "pandacode_followup_worker",
        json!({"workerId": v_id, "key": "v1_after_off", "prompt": "Continue with full access"}),
    )
    .unwrap();
    let team_after = load_team(&state, &sid);
    let v_after = team_after.workers.iter().find(|w| w.id == v_id).unwrap();
    assert_eq!(worker_permission_mode(&team_after, v_after), "full");
    {
        let store = state.store.lock().unwrap();
        assert_eq!(store.session(&v_sid).unwrap().mode, "full");
    }

    // Stale refusal error + design_held when workspace state shifted since pause:
    let (state2, sid2) = setup_team(root.path(), multi_model_config(Some(DesignModeConfig::default())));
    {
        let store = state2.store.lock().unwrap();
        let mut team = load(&store, &sid2).unwrap().unwrap();
        team.status = "paused".into();
        team.design_held = true;
        team.error = Some(
            "The architect ended without dispatching work or finishing. Stale refusal text from earlier workspace state. Resume to continue."
                .into(),
        );
        save(&store, &mut team).unwrap();
    }
    let cleared = design_mode::set(&state2, &sid2, None).unwrap();
    assert!(cleared.config.design_mode.is_none());
    assert!(!cleared.design_held);
    assert_eq!(
        cleared.error, None,
        "disabling Design Mode must clear stale design_held refusal and pause wrapper even when workspace state shifted"
    );
    assert!(cleared.design_status.is_none());
}

#[test]
fn roster_only_team_with_unrated_models_diversifies_auto_routes_without_deadlock() {
    use crate::panda_router::{Mode, Route, Routed};

    let root = TempCheckout::new();
    let dm = DesignModeConfig {
        variations: 3,
        rounds: 1,
        implement: false,
    };
    let cfg = TeamConfig {
        auto: true,
        roster_only: true,
        name: Some("Mixed Design Team".into()),
        workers: vec![
            WorkerProfile {
                id: "rated1".into(),
                name: "Claude Opus".into(),
                provider: "claude".into(),
                model: "claude-opus-4-6".into(),
                reasoning_effort: None,
            },
            WorkerProfile {
                id: "unrated1".into(),
                name: "Local Custom A".into(),
                provider: "codex".into(),
                model: "unrated-local-a".into(),
                reasoning_effort: None,
            },
            WorkerProfile {
                id: "unrated2".into(),
                name: "Local Custom B".into(),
                provider: "kimi".into(),
                model: "unrated-local-b".into(),
                reasoning_effort: None,
            },
        ],
        catalog: Vec::new(),
        max_parallel: 4,
        max_rounds: 8,
        max_assignments: 24,
        workspace: "shared".into(),
        summary_limit: 2000,
        lead_guidance: None,
        environment: Default::default(),
        use_global_environment: true,
        council: None,
        design_mode: Some(dm.clone()),
    };
    let (state, sid) = setup_team(root.path(), cfg.clone());
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    let team = load_team(&state, &sid);
    assert_eq!(routing::routable_models(&cfg).len(), 1);
    assert_eq!(design_mode::available_distinct_models_with(&team, true), 3);
    assert_eq!(design_mode::required_distinct_models_with(&team, &dm, true), 3);

    let args = json!({"assignments":[
        {"key":"v1","profileId":"auto","name":"Var 1","prompt":"Explore A","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
        {"key":"v2","profileId":"auto","name":"Var 2","prompt":"Explore B","files":[".pandacode/design/v2.html"],"designPhase":"variation"},
        {"key":"v3","profileId":"auto","name":"Var 3","prompt":"Explore C","files":[".pandacode/design/v3.html"],"designPhase":"variation"}
    ]});
    let reviewers = routing::reviewers(&team, &args);
    let chains = routing::Chains::new();
    let rated_pick = Routed {
        provider: "claude".into(),
        model: "claude-opus-4-6".into(),
        name: "Claude Opus".into(),
        card_id: "claude-opus-4.6".into(),
        p_success: 0.9,
        p_success_lower: 0.85,
        est_cost_usd: 0.02,
        expected_cost_usd: 0.02,
        est_latency_ms: 1000.0,
        tier: None,
        tier_p: None,
    };
    let routes = tokio::runtime::Runtime::new().unwrap().block_on(
        routing::auto_routes_with(
            &cfg,
            &[],
            &chains,
            &reviewers,
            &args,
            Mode::Balanced,
            |_pool, jobs| {
                let pick = rated_pick.clone();
                async move {
                    Some(Ok(jobs
                        .into_iter()
                        .map(|_| Route {
                            pick: Some(pick.clone()),
                            ladder: vec![pick.clone()],
                            ranking: vec![pick.clone()],
                            decided_by: "policy:max_utility".into(),
                            failed: vec![],
                            distribution: vec![],
                            unrated: vec![],
                            difficulty: 4,
                            category: "ui_frontend".into(),
                            profiler: "heuristic",
                            latency_ms: 0.0,
                            visual_preference: false,
                        })
                        .collect()))
                }
            },
        ),
    );

    let gen = load_team(&state, &sid).generation;
    let dispatched = dispatch_state_routed(
        &state,
        &sid,
        gen,
        "pandacode_dispatch_workers",
        args,
        &AtomicBool::new(false),
        &routes,
    )
    .unwrap()
    .0;
    let ids: Vec<String> = dispatched["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let team_after = load_team(&state, &sid);
    let pairs: std::collections::HashSet<(String, String)> = ids
        .iter()
        .map(|id| {
            let w = team_after.workers.iter().find(|w| w.id == *id).unwrap();
            (w.provider.clone(), w.model.clone())
        })
        .collect();
    assert_eq!(
        pairs.len(),
        3,
        "profileId:auto on 3-roster/1-rated named team must diversify across all 3 roster models: {pairs:?}"
    );
    write_sample_board(root.path(), "v1.html");
    for id in &ids {
        complete_worker(&state, &sid, id);
    }
    let done = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary": "Done"})).unwrap();
    assert_eq!(done["completed"], json!(true));
    let final_status = load_team(&state, &sid).design_status.unwrap();
    assert_eq!(final_status.distinct_models, 3);
    assert!(final_status.models_ready);
}

#[test]
fn implement_workers_may_spawn_writable_subworkers_while_pre_implement_stay_sandboxed() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    // Dispatch a Philosophy worker and verify its sub-workers stay restricted to design paths + "plan".
    let phil_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"phil","profileId":"m1","name":"Phil","prompt":"Author design","files":["DESIGN.md",".pandacode/design/"],"designPhase":"philosophy"
        }]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.workers[0].status = "running".into();
        save(&store, &mut team).unwrap();
    }
    let gen = load_team(&state, &sid).generation;
    let phil_src_err = dispatch_as(
        &state,
        &sid,
        gen,
        Some((phil_id.as_str(), 1)),
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"sub_src","profileId":"m2","name":"Sub Src","prompt":"Edit src","files":["src/app.ts"]
        }]}),
        &AtomicBool::new(false),
        &routing::AutoRoutes::default(),
    )
    .unwrap_err();
    assert!(phil_src_err.contains("design files"), "{phil_src_err}");

    let phil_sub_id = dispatch_as(
        &state,
        &sid,
        gen,
        Some((phil_id.as_str(), 1)),
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"sub_design","profileId":"m2","name":"Sub Design","prompt":"Write board","files":[".pandacode/design/sub.html"]
        }]}),
        &AtomicBool::new(false),
        &routing::AutoRoutes::default(),
    )
    .unwrap()
    .0["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    {
        let team = load_team(&state, &sid);
        let sub = team.workers.iter().find(|w| w.id == phil_sub_id).unwrap();
        assert!(sub.design.is_none());
        assert_eq!(worker_permission_mode(&team, sub), "plan");
        assert!(is_sandboxed_design_worker(&state.store.lock().unwrap(), &sub.session_id).unwrap());
    }

    // Advance to implement, dispatch an Implement worker, and spawn a writable source sub-worker.
    design_mode::advance(&state, &sid).unwrap();
    let imp_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"imp1","profileId":"m1","name":"Implementer","prompt":"Build UI","files":["src"],"designPhase":"implement"
        }]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        let imp = team.workers.iter_mut().find(|w| w.id == imp_id).unwrap();
        imp.status = "running".into();
        save(&store, &mut team).unwrap();
    }
    let gen = load_team(&state, &sid).generation;

    // Sub-worker still cannot set designPhase explicitly.
    let explicit_err = dispatch_as(
        &state,
        &sid,
        gen,
        Some((imp_id.as_str(), 1)),
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"sub_explicit","profileId":"m2","name":"Sub","prompt":"Build","files":["src/btn.tsx"],"designPhase":"implement"
        }]}),
        &AtomicBool::new(false),
        &routing::AutoRoutes::default(),
    )
    .unwrap_err();
    assert!(
        explicit_err.contains("Only the lead dispatches Design Mode phases"),
        "{explicit_err}"
    );

    // Writable sub-worker inside Implement parent's scope succeeds without designPhase!
    let sub_id = dispatch_as(
        &state,
        &sid,
        gen,
        Some((imp_id.as_str(), 1)),
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"sub_ok","profileId":"m2","name":"Sub UI","prompt":"Build button","files":["src/btn.tsx"]
        }]}),
        &AtomicBool::new(false),
        &routing::AutoRoutes::default(),
    )
    .unwrap()
    .0["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    let sub_sid = {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        let sub_sid = {
            let sub = team.workers.iter_mut().find(|w| w.id == sub_id).unwrap();
            assert!(sub.design.is_none(), "sub-worker must keep design: None");
            assert_eq!(sub.parent_worker.as_deref(), Some(imp_id.as_str()));
            assert_eq!(store.session(&sub.session_id).unwrap().mode, "full");
            sub.status = "running".into();
            sub.session_id.clone()
        };
        let sub_ref = team.workers.iter().find(|w| w.id == sub_id).unwrap();
        assert_eq!(worker_permission_mode(&team, sub_ref), "full");
        assert!(!is_sandboxed_design_worker(&store, &sub_sid).unwrap());
        save(&store, &mut team).unwrap();
        // Admission also accepts the sub-worker!
        let admission = Admission {
            parent: sid.clone(),
            generation: team.generation,
        };
        validate_admission(&store, &sub_sid, Some(&admission)).unwrap();
        assert_eq!(store.session(&sub_sid).unwrap().mode, "full");
        sub_sid
    };

    // Follow-up from the Implement parent via pandacode_sub_workers also succeeds!
    complete_worker(&state, &sid, &sub_id);
    let gen = load_team(&state, &sid).generation;
    dispatch_as(
        &state,
        &sid,
        gen,
        Some((imp_id.as_str(), 1)),
        "pandacode_sub_workers",
        json!({"action":"followup","workerId":sub_id,"key":"sub_follow","prompt":"Add hover state","files":["src/btn.tsx"]}),
        &AtomicBool::new(false),
        &routing::AutoRoutes::default(),
    )
    .unwrap();
    assert_eq!(state.store.lock().unwrap().session(&sub_sid).unwrap().mode, "full");
}

#[test]
fn design_doc_write_timestamp_attributes_workers_and_design_system_tool() {
    let root = TempCheckout::new();
    let cfg = multi_model_config(Some(DesignModeConfig {
        variations: 2,
        rounds: 1,
        implement: true,
    }));
    let (state, sid) = setup_team(root.path(), cfg);
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    let r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"V1","prompt":"Var 1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"V2","prompt":"Var 2","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    write_sample_board(root.path(), "v1.html");
    let worker_id = r1["workerIds"][0].as_str().unwrap().to_string();
    let worker_sid = load_team(&state, &sid)
        .workers
        .iter()
        .find(|w| w.id == worker_id)
        .unwrap()
        .session_id
        .clone();
    for id in r1["workerIds"].as_array().unwrap() {
        complete_worker(&state, &sid, id.as_str().unwrap());
    }

    // (a) Worker attribution in latest_design_doc_write_at:
    let base_t = storage::now();
    let doc_t = base_t + 10;
    let impl_t = base_t + 20;
    record_change(&state, &worker_sid, &["DESIGN.md"], doc_t);
    let tok = crate::checkout::checkout_token(root.path()).unwrap();
    let design_since = load_team(&state, &sid).design_since;
    let found = crate::turn_changes::latest_design_doc_write_at(
        &state.store.lock().unwrap(),
        &sid,
        design_since,
        Some(&tok),
    )
    .unwrap();
    assert_eq!(
        found,
        Some(doc_t),
        "latest_design_doc_write_at must attribute team worker writes to DESIGN.md"
    );

    // (b) Recorded pandacode_design_system write-time timestamp takes precedence over a
    // coarse-FS bump_modified mtime (+2000ms into the future):
    write_design_doc(root.path(), VALID_DESIGN_DOC_V2);
    let recorded_at = storage::now();
    let mut summary_v2 = crate::design::design_workspace_summary(root.path()).unwrap();
    summary_v2.design_doc_write_at = Some(recorded_at);
    // Simulate a coarse filesystem where bump_modified pushed mtime +2000ms into the future.
    summary_v2.design_doc_mtime_ms = Some(recorded_at + 2000);
    let code_edit_t = recorded_at + 5;
    let check_now = recorded_at + 10;
    let mut team = load_team(&state, &sid);
    team.design_doc_refined_hash = None;
    team.design_doc_refined_at = None;
    team.design_implemented_at = code_edit_t;
    assert!(design_mode::sync_refinement_timestamp(
        &mut team,
        &summary_v2,
        None,
        check_now,
    ));
    assert_eq!(
        team.design_doc_refined_at,
        Some(recorded_at),
        "sync_refinement_timestamp must prefer pandacode_design_system's real write time over bumped mtime"
    );
    assert!(team.design_doc_refined_at.unwrap() <= impl_t.max(code_edit_t));
    assert_eq!(
        design_mode::finish_refusal_from(&team, Some(&summary_v2)),
        None,
        "code edited right after pandacode_design_system refinement must pass even with bumped mtime"
    );
}

#[test]
fn advance_returns_error_on_checkout_summary_failure_without_zeroing_implemented_at() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    let r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"V1","prompt":"Var 1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"V2","prompt":"Var 2","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    write_sample_board(root.path(), "v1.html");
    for id in r1["workerIds"].as_array().unwrap() {
        complete_worker(&state, &sid, id.as_str().unwrap());
    }
    write_design_doc(root.path(), VALID_DESIGN_DOC_V2);
    let impl_at = storage::now() + 50;
    record_change(&state, &sid, &["src/app.tsx"], impl_at);
    let summary_v2 = crate::design::design_workspace_summary(root.path()).unwrap();
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        save_with_design(&store, &mut team, Some(&summary_v2)).unwrap();
        assert_eq!(team.design_implemented_at, impl_at);
        // Point the project path to a missing directory so read_checkout_summary fails.
        let missing = root.path().join("does-not-exist");
        store
            .db
            .execute(
                "UPDATE projects SET path=?2 WHERE id=(SELECT project_id FROM sessions WHERE id=?1)",
                params![sid, missing.to_string_lossy()],
            )
            .unwrap();
    }
    let err = design_mode::advance(&state, &sid).unwrap_err();
    assert!(
        err.contains("Checkout changed"),
        "advance must return Err on summary failure, got: {err}"
    );
    let team = load_team(&state, &sid);
    assert_eq!(
        team.design_implemented_at, impl_at,
        "failed advance must never zero design_implemented_at"
    );
    assert!(team.design_skip_to_implement.is_none());
}

#[test]
fn validate_worker_scope_accepts_trailing_slash_design_dir_while_keeping_is_design_path_strict() {
    let root = TempCheckout::new();
    let cfg = multi_model_config(Some(DesignModeConfig::default()));
    let (state, sid) = setup_team(root.path(), cfg);
    let team = load_team(&state, &sid);

    // is_design_path stays strict for file paths (turn_changes).
    assert!(!design_mode::is_design_path(".pandacode/design/"));
    assert!(!design_mode::is_design_path("DESIGN.md/"));

    // validate_worker_scope accepts a single trailing `/` on `.pandacode/design/` directory scopes.
    assert!(design_mode::validate_worker_scope(
        &team,
        Some(DesignPhase::Variation),
        false,
        &[".pandacode/design/".into()],
    )
    .is_ok());
    assert!(design_mode::validate_worker_scope(
        &team,
        Some(DesignPhase::System),
        false,
        &[".pandacode/design/nested/".into()],
    )
    .is_ok());

    // End-to-end dispatch with `.pandacode/design/` also succeeds.
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[{
            "key":"dir_scope","profileId":"m1","name":"Dir","prompt":"Explore","files":[".pandacode/design/"],"designPhase":"variation"
        }]}),
    )
    .unwrap();

    // Traversal, double slash, file trailing slash, absolute, drive-prefixed, NUL, and empty stay rejected.
    for bad in [
        "DESIGN.md/",
        ".pandacode/design//",
        ".pandacode/design/../src/",
        "/.pandacode/design/",
        "C:/.pandacode/design/",
        ".pandacode/design/\0",
        "",
    ] {
        assert!(
            design_mode::validate_worker_scope(
                &team,
                Some(DesignPhase::Variation),
                false,
                &[bad.into()],
            )
            .is_err(),
            "must reject invalid scope {bad:?}"
        );
    }
}

#[test]
fn design_mode_status_exposes_authoritative_models_ready() {
    let root = TempCheckout::new();
    let cfg = multi_model_config(Some(DesignModeConfig {
        variations: 2,
        rounds: 2,
        implement: false,
    }));
    let (state, sid) = setup_team(root.path(), cfg);
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    // Round 1 on the SAME model (m1 twice out of 3 usable) -> models_ready == false.
    let r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"V1","prompt":"A","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m1","name":"V2","prompt":"B","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    write_sample_board(root.path(), "v1.html");
    for id in r1["workerIds"].as_array().unwrap() {
        complete_worker(&state, &sid, id.as_str().unwrap());
    }
    let summary = crate::design::design_workspace_summary(root.path()).unwrap();
    let st1 = design_mode::status_from(&load_team(&state, &sid), Some(&summary)).unwrap();
    assert!(!st1.models_ready);
    assert_eq!(serde_json::to_value(&st1).unwrap()["modelsReady"], json!(false));

    // Add a 2nd distinct model (m2) to Round 1 -> Round 1 diversity satisfied, models_ready == true.
    let v3_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v3","profileId":"m2","name":"V3","prompt":"C","files":[".pandacode/design/v3.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    complete_worker(&state, &sid, &v3_id);
    let st2 = design_mode::status_from(&load_team(&state, &sid), Some(&summary)).unwrap();
    assert!(st2.models_ready);
    assert_eq!(serde_json::to_value(&st2).unwrap()["modelsReady"], json!(true));

    // Round 2 reuses m1 (already in Round 1) when m3 is unused -> models_ready becomes false!
    let c1_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"c1","profileId":"m1","name":"C1","prompt":"Critique","files":[],"designPhase":"critique"}
        ]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    complete_worker(&state, &sid, &c1_id);
    let st3 = design_mode::status_from(&load_team(&state, &sid), Some(&summary)).unwrap();
    assert!(!st3.models_ready, "reusing Round 1 model in Round 2 with m3 unused must set models_ready = false");

    // Adding fresh model m3 to Round 2 restores models_ready == true.
    let c2_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"c2","profileId":"m3","name":"C2","prompt":"Fresh critique","files":[],"designPhase":"critique"}
        ]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    complete_worker(&state, &sid, &c2_id);
    let st4 = design_mode::status_from(&load_team(&state, &sid), Some(&summary)).unwrap();
    assert!(st4.models_ready);
    assert_eq!(serde_json::to_value(&st4).unwrap()["modelsReady"], json!(true));

    // Legacy DesignModeStatus JSON without modelsReady deserializes cleanly to false.
    let mut legacy = serde_json::to_value(&st4).unwrap();
    legacy.as_object_mut().unwrap().remove("modelsReady");
    let parsed: DesignModeStatus = serde_json::from_value(legacy).unwrap();
    assert!(!parsed.models_ready);
}

#[test]
fn checkout_switch_invalidates_design_accepted() {
    let root = TempCheckout::new();
    let git = root.path().join(".git");
    std::fs::create_dir_all(git.join("objects")).unwrap();
    std::fs::create_dir(git.join("refs")).unwrap();
    let head = git.join("HEAD");
    std::fs::write(&head, "ref: refs/heads/checkout-a\n").unwrap();

    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 2,
            implement: false,
        })),
    );
    // Accept on checkout A.
    let accepted_team = design_mode::accept(&state, &sid).unwrap();
    assert_eq!(accepted_team.design_accepted, Some(accepted_team.design_since));
    let summary_a = crate::design::design_workspace_summary(root.path()).unwrap();
    assert!(design_mode::finish_refusal_from(&accepted_team, Some(&summary_a)).is_none());
    assert_eq!(
        design_mode::status_from(&accepted_team, Some(&summary_a)).unwrap().stage,
        "accepted"
    );

    // Switch to checkout B: read-only checks re-engage even before sync_checkout_token runs.
    std::fs::write(&head, "ref: refs/heads/checkout-b\n").unwrap();
    let summary_b = crate::design::design_workspace_summary(root.path()).unwrap();
    assert_ne!(summary_a.checkout_token, summary_b.checkout_token);
    assert!(
        design_mode::finish_refusal_from(&accepted_team, Some(&summary_b)).is_some(),
        "finish_refusal_from must re-engage on checkout B"
    );
    assert_ne!(
        design_mode::status_from(&accepted_team, Some(&summary_b)).unwrap().stage,
        "accepted",
        "status_from must not report accepted on checkout B"
    );

    // Syncing checkout token clears team.design_accepted in-place and persists across finish/status/sandbox checks.
    let mut synced = accepted_team;
    assert!(design_mode::sync_checkout_token(&mut synced, &summary_b));
    assert_eq!(synced.design_accepted, None);
    assert_eq!(synced.design_checkout_token, summary_b.checkout_token);
    {
        let store = state.store.lock().unwrap();
        save_with_design(&store, &mut synced, Some(&summary_b)).unwrap();
        assert!(
            is_design_only_lead(&store, &sid).unwrap(),
            "is_design_only_lead must remain engaged on checkout B"
        );
    }
    let reloaded = load_team(&state, &sid);
    assert_eq!(reloaded.design_accepted, None);
    assert!(design_mode::finish_refusal_from(&reloaded, Some(&summary_b)).is_some());
    assert_ne!(
        design_mode::status_from(&reloaded, Some(&summary_b)).unwrap().stage,
        "accepted"
    );
    // Calling finish_team on checkout B is refused until checkout B completes or is accepted itself.
    let err = call_lead(&state, &sid, "pandacode_finish_team", json!({"summary": "stale accept"}))
        .unwrap_err();
    assert!(err.contains("DESIGN.md"), "{err}");
}

#[test]
fn checkout_switch_invalidates_skip_to_implement() {
    let root = TempCheckout::new();
    let git = root.path().join(".git");
    std::fs::create_dir_all(git.join("objects")).unwrap();
    std::fs::create_dir(git.join("refs")).unwrap();
    let head = git.join("HEAD");
    std::fs::write(&head, "ref: refs/heads/checkout-a\n").unwrap();

    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 2,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    // Skip to implement on checkout A.
    let skipped = design_mode::advance(&state, &sid).unwrap();
    assert_eq!(skipped.design_skip_to_implement, Some(skipped.design_since));
    assert!(skipped.design_skip_to_implement_at.is_some());
    let summary_a = crate::design::design_workspace_summary(root.path()).unwrap();
    assert!(design_mode::gate_dispatch(
        &skipped,
        skipped.config.design_mode.as_ref().unwrap(),
        DesignPhase::Implement,
        &summary_a,
    )
    .is_ok());

    // Switch to checkout B: implement dispatch must NOT bypass pre_implement_refusal!
    std::fs::write(&head, "ref: refs/heads/checkout-b\n").unwrap();
    let summary_b = crate::design::design_workspace_summary(root.path()).unwrap();
    assert_ne!(summary_a.checkout_token, summary_b.checkout_token);
    let gate_err = design_mode::gate_dispatch(
        &skipped,
        skipped.config.design_mode.as_ref().unwrap(),
        DesignPhase::Implement,
        &summary_b,
    )
    .unwrap_err();
    assert!(gate_err.contains("Round 1"), "{gate_err}");

    let dispatch_err = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"impl-b","profileId":"m1","name":"Impl","prompt":"Build","files":["src/app.ts"],"designPhase":"implement"}
        ]}),
    )
    .unwrap_err();
    assert!(dispatch_err.contains("Round 1"), "{dispatch_err}");

    // Refresh/dispatch synced checkout token and cleared skip fields on the persisted team.
    let after = load_team(&state, &sid);
    assert_eq!(after.design_skip_to_implement, None);
    assert_eq!(after.design_skip_to_implement_at, None);
    assert_eq!(after.design_checkout_token, summary_b.checkout_token);

    // Explicitly clicking Skip to implement on checkout B succeeds and sticks.
    let re_skipped = design_mode::advance(&state, &sid).unwrap();
    assert_eq!(re_skipped.design_skip_to_implement, Some(re_skipped.design_since));
    assert!(re_skipped.design_skip_to_implement_at.is_some());
}

#[test]
fn design_only_accept_keeps_lead_sandboxed_and_refuses_non_design_workers() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 2,
            implement: false,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    // Accept & finish early while in Design-only mode (implement: false).
    let accepted = design_mode::accept(&state, &sid).unwrap();
    assert_eq!(accepted.design_accepted, Some(accepted.design_since));
    assert_ne!(accepted.status, "completed");

    // Lead MUST stay sandboxed (is_design_only_lead == true) during the wrap-up turn until completed.
    {
        let store = state.store.lock().unwrap();
        assert!(
            is_design_only_lead(&store, &sid).unwrap(),
            "Accept & finish in Design-only mode must NOT lift Plan-mode sandboxing before team completion"
        );
    }

    // Implementation workers and non-design scopes remain refused, and copy does not suggest accepting.
    let impl_err = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"impl","profileId":"m1","name":"Impl","prompt":"Code","files":["src/main.ts"],"designPhase":"implement"}
        ]}),
    )
    .unwrap_err();
    assert!(impl_err.contains("Design Mode is set to Design only"), "{impl_err}");
    assert!(
        !impl_err.contains("accept the design"),
        "refusal copy must not contradict validate_worker_scope/gate_dispatch: {impl_err}"
    );

    let non_design_err = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"code","profileId":"m1","name":"Code","prompt":"Edit src","files":["src/app.ts"]}
        ]}),
    )
    .unwrap_err();
    assert!(non_design_err.contains("Design only"), "{non_design_err}");

    // Finishing the team transitions status to completed, after which is_design_only_lead is false.
    let done = call_lead(
        &state,
        &sid,
        "pandacode_finish_team",
        json!({"summary": "Design-only cycle accepted and finished"}),
    )
    .unwrap();
    assert_eq!(done["completed"], json!(true));
    assert_eq!(load_team(&state, &sid).status, "completed");
    let store = state.store.lock().unwrap();
    assert!(!is_design_only_lead(&store, &sid).unwrap());
}

#[test]
fn mode_mutating_architect_paths_serialize_on_task_mode_gate() {
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    let root = TempCheckout::new();
    let (state, sid) = setup_team(root.path(), multi_model_config(Some(DesignModeConfig::default())));
    let state = Arc::new(state);

    // 1. design_mode::set waits for task_mode_gate::write().
    let reader = crate::task_mode_gate::read();
    let (tx, rx) = mpsc::channel();
    let state_clone = Arc::clone(&state);
    let sid_clone = sid.clone();
    let handle = std::thread::spawn(move || {
        let res = design_mode::set(&state_clone, &sid_clone, None);
        let _ = tx.send(res.is_ok());
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(80)).is_err(),
        "design_mode::set must wait for task_mode_gate::write()"
    );
    drop(reader);
    assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap());
    handle.join().unwrap();

    // 2. configure_state waits for task_mode_gate::write().
    let reader = crate::task_mode_gate::read();
    let (tx, rx) = mpsc::channel();
    let state_clone = Arc::clone(&state);
    let sid_clone = sid.clone();
    let handle = std::thread::spawn(move || {
        let cfg = multi_model_config(Some(DesignModeConfig::default()));
        let res = configure_state(&state_clone, &sid_clone, Some(cfg), None, None);
        let _ = tx.send(res.is_ok());
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(80)).is_err(),
        "configure_state must wait for task_mode_gate::write()"
    );
    drop(reader);
    assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap());
    handle.join().unwrap();

    // 3. next_action_state (team_action) waits for task_mode_gate::write().
    let reader = crate::task_mode_gate::read();
    let (tx, rx) = mpsc::channel();
    let state_clone = Arc::clone(&state);
    let handle = std::thread::spawn(move || {
        let res = next_action_state(&state_clone, &mut |_| {});
        let _ = tx.send(res.is_ok());
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(80)).is_err(),
        "next_action_state must wait for task_mode_gate::write()"
    );
    drop(reader);
    assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap());
    handle.join().unwrap();

    // 4. control_state waits for task_mode_gate::write().
    let reader = crate::task_mode_gate::read();
    let (tx, rx) = mpsc::channel();
    let state_clone = Arc::clone(&state);
    let sid_clone = sid.clone();
    let handle = std::thread::spawn(move || {
        let res = control_state(&state_clone, &sid_clone, "pause");
        let _ = tx.send(res.is_ok());
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(80)).is_err(),
        "control_state must wait for task_mode_gate::write()"
    );
    drop(reader);
    assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap());
    handle.join().unwrap();

    // 5. start_state waits for task_mode_gate::write().
    let reader = crate::task_mode_gate::read();
    let (tx, rx) = mpsc::channel();
    let state_clone = Arc::clone(&state);
    let sid_clone = sid.clone();
    let handle = std::thread::spawn(move || {
        let res = start_state(&state_clone, &sid_clone, "New objective", None, None);
        let _ = tx.send(res.is_ok());
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(80)).is_err(),
        "start_state must wait for task_mode_gate::write()"
    );
    drop(reader);
    assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap());
    handle.join().unwrap();

    // 6. completed_state waits for task_mode_gate::write() without holding state.agents.
    let gen = load_team(&state, &sid).generation;
    let reader = crate::task_mode_gate::read();
    let (tx, rx) = mpsc::channel();
    let state_clone = Arc::clone(&state);
    let sid_clone = sid.clone();
    let handle = std::thread::spawn(move || {
        let admission = Admission {
            parent: sid_clone.clone(),
            generation: gen,
        };
        completed_state(
            &state_clone,
            &sid_clone,
            Some(&admission),
            true,
            false,
            &mut |_| {},
        );
        let _ = tx.send(true);
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(80)).is_err(),
        "completed_state must wait for task_mode_gate::write()"
    );
    drop(reader);
    assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap());
    handle.join().unwrap();
}

#[test]
fn checkout_round_trip_a_b_a_starts_clean_cycle_without_deadlock() {
    let root = TempCheckout::new();
    let git = root.path().join(".git");
    std::fs::create_dir_all(git.join("objects")).unwrap();
    std::fs::create_dir(git.join("refs")).unwrap();
    let head = git.join("HEAD");
    std::fs::write(&head, "ref: refs/heads/checkout-a\n").unwrap();

    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 2,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    // Round 1 on checkout A: dispatch & complete 2 variations and create an artboard.
    let r1_a = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"a-v1","profileId":"m1","name":"A Var 1","prompt":"Explore A1","files":[".pandacode/design/a-v1.html"],"designPhase":"variation"},
            {"key":"a-v2","profileId":"m2","name":"A Var 2","prompt":"Explore A2","files":[".pandacode/design/a-v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    let a_v1 = r1_a["workerIds"][0].as_str().unwrap().to_string();
    let a_v2 = r1_a["workerIds"][1].as_str().unwrap().to_string();
    write_sample_board(root.path(), "a-v1.html");
    complete_worker(&state, &sid, &a_v1);
    complete_worker(&state, &sid, &a_v2);

    let team_a1 = load_team(&state, &sid);
    let max_a_created_at = team_a1.workers.iter().map(|w| w.created_at).max().unwrap();
    let summary_a1 = crate::design::design_workspace_summary(root.path()).unwrap();
    assert_eq!(team_a1.design_checkout_token, summary_a1.checkout_token);
    assert!(team_a1.design_doc_baseline_rev.is_some());
    assert!(team_a1.design_doc_baseline_hash.is_some());
    let st_a1 = design_mode::status_from(&team_a1, Some(&summary_a1)).unwrap();
    assert_eq!(st_a1.rounds_completed, 1);
    assert!(st_a1.has_cycle_artboards);

    // Switch to checkout B and refresh: design_since advances past branch-A workers.
    std::fs::write(&head, "ref: refs/heads/checkout-b\n").unwrap();
    let summary_b = crate::design::design_workspace_summary(root.path()).unwrap();
    assert_ne!(summary_a1.checkout_token, summary_b.checkout_token);
    let admission = Admission {
        parent: sid.clone(),
        generation: team_a1.generation,
    };
    refresh_design_after_completion_state(&state, Some(&admission), &mut |_| {});

    let team_b = load_team(&state, &sid);
    assert_eq!(team_b.design_checkout_token, summary_b.checkout_token);
    assert!(
        team_b.design_since > max_a_created_at,
        "switching A -> B must advance design_since ({}) strictly past branch-A workers ({max_a_created_at})",
        team_b.design_since
    );
    assert!(team_b.design_doc_baseline_rev.is_none());
    assert!(team_b.design_doc_baseline_hash.is_none());
    let st_b = design_mode::status_from(&team_b, Some(&summary_b)).unwrap();
    assert_eq!(st_b.rounds_completed, 0);
    assert_eq!(st_b.variations_completed, 0);
    assert_eq!(st_b.distinct_models, 0);
    assert!(!st_b.has_cycle_artboards);

    // Switch BACK to checkout A (A -> B -> A): old branch-A workers stay excluded, clean Round 1 starts.
    std::fs::write(&head, "ref: refs/heads/checkout-a\n").unwrap();
    let summary_a2 = crate::design::design_workspace_summary(root.path()).unwrap();
    assert_eq!(summary_a2.checkout_token, summary_a1.checkout_token);
    refresh_design_after_completion_state(&state, Some(&admission), &mut |_| {});

    let team_a_back = load_team(&state, &sid);
    assert_eq!(team_a_back.design_checkout_token, summary_a2.checkout_token);
    assert!(
        team_a_back.design_since > team_b.design_since,
        "switching B -> A must advance design_since monotonically"
    );
    assert!(team_a_back.design_since > max_a_created_at);
    let st_back = design_mode::status_from(&team_a_back, Some(&summary_a2)).unwrap();
    assert_eq!(st_back.rounds_completed, 0);
    assert_eq!(st_back.variations_completed, 0);
    assert_eq!(st_back.distinct_models, 0);
    assert!(
        !st_back.has_cycle_artboards,
        "pre-existing a-v1.html from the invalidated cycle must not count as a new-cycle artboard"
    );

    // Dispatch new Round 1 variations on checkout A: must assign round == 1 and recapture doc baselines!
    let r1_new = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"a2-v1","profileId":"m1","name":"New Var 1","prompt":"Fresh A1","files":[".pandacode/design/a2-v1.html"],"designPhase":"variation"},
            {"key":"a2-v2","profileId":"m2","name":"New Var 2","prompt":"Fresh A2","files":[".pandacode/design/a2-v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    let new_v1 = r1_new["workerIds"][0].as_str().unwrap().to_string();
    let new_v2 = r1_new["workerIds"][1].as_str().unwrap().to_string();
    let after_r1_dispatch = load_team(&state, &sid);
    for id in [&new_v1, &new_v2] {
        let w = after_r1_dispatch.workers.iter().find(|w| w.id == *id).unwrap();
        assert_eq!(
            w.design.as_ref().unwrap().round,
            1,
            "fresh cycle after A -> B -> A must start cleanly at Round 1"
        );
        assert!(w.created_at >= after_r1_dispatch.design_since);
    }
    assert!(
        after_r1_dispatch.design_doc_baseline_rev.is_some(),
        "Round 1 on return to A must capture design_doc_baseline_rev"
    );
    assert!(
        after_r1_dispatch.design_doc_baseline_hash.is_some(),
        "Round 1 on return to A must capture design_doc_baseline_hash"
    );

    // Completing new Round 1 without writing a new artboard still sees has_cycle_artboards == false.
    complete_worker(&state, &sid, &new_v1);
    complete_worker(&state, &sid, &new_v2);
    let summary_before_board = crate::design::design_workspace_summary(root.path()).unwrap();
    let st_before_board =
        design_mode::status_from(&load_team(&state, &sid), Some(&summary_before_board)).unwrap();
    assert_eq!(st_before_board.rounds_completed, 1);
    assert!(!st_before_board.has_cycle_artboards);

    // Writing a new artboard in the new cycle flips has_cycle_artboards == true.
    write_sample_board(root.path(), "a2-v1.html");
    let summary_after_board = crate::design::design_workspace_summary(root.path()).unwrap();
    let st_after_board =
        design_mode::status_from(&load_team(&state, &sid), Some(&summary_after_board)).unwrap();
    assert!(st_after_board.has_cycle_artboards);

    // Complete Round 2 fresh-model critique and refine DESIGN.md: must unlock implement & finish without deadlock.
    let r2_crit = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"a2-c1","profileId":"m3","name":"New Critique","prompt":"Critique","files":[],"designPhase":"critique"}
        ]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        load_team(&state, &sid)
            .workers
            .iter()
            .find(|w| w.id == r2_crit)
            .unwrap()
            .design
            .as_ref()
            .unwrap()
            .round,
        2
    );
    complete_worker(&state, &sid, &r2_crit);
    write_design_doc(root.path(), VALID_DESIGN_DOC_V2);

    let summary_refined = crate::design::design_workspace_summary(root.path()).unwrap();
    let st_refined =
        design_mode::status_from(&load_team(&state, &sid), Some(&summary_refined)).unwrap();
    assert!(
        st_refined.design_doc_refined,
        "DESIGN.md refinement must succeed after A -> B -> A round-trip"
    );

    // Dispatch implementation worker, record attributed code edit, and finish_team cleanly.
    let impl_id = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"a2-impl","profileId":"m1","name":"Impl","prompt":"Build UI","files":["src/app.ts"],"designPhase":"implement"}
        ]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    let team_before_impl = load_team(&state, &sid);
    let impl_sid = team_before_impl
        .workers
        .iter()
        .find(|w| w.id == impl_id)
        .unwrap()
        .session_id
        .clone();
    let change_at = storage::now()
        .max(team_before_impl.design_since)
        .saturating_add(10);
    record_change(&state, &impl_sid, &["src/app.ts"], change_at);
    complete_worker(&state, &sid, &impl_id);

    let finished = call_lead(
        &state,
        &sid,
        "pandacode_finish_team",
        json!({"summary": "Completed fresh cycle after A -> B -> A round-trip"}),
    )
    .unwrap();
    assert_eq!(finished["completed"], json!(true));
}

#[test]
fn one_way_checkout_switch_advances_event_payload_design_since_past_prior_workers() {
    let root = TempCheckout::new();
    let git = root.path().join(".git");
    std::fs::create_dir_all(git.join("objects")).unwrap();
    std::fs::create_dir(git.join("refs")).unwrap();
    let head = git.join("HEAD");
    std::fs::write(&head, "ref: refs/heads/branch-a\n").unwrap();

    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 2,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    let ids = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"Var 1","prompt":"A1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"Var 2","prompt":"A2","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    complete_worker(&state, &sid, ids["workerIds"][0].as_str().unwrap());
    complete_worker(&state, &sid, ids["workerIds"][1].as_str().unwrap());

    // Switch one-way to branch B and observe the emitted event_payload.
    std::fs::write(&head, "ref: refs/heads/branch-b\n").unwrap();
    let admission = Admission {
        parent: sid.clone(),
        generation: load_team(&state, &sid).generation,
    };
    let mut emitted = Vec::new();
    refresh_design_after_completion_state(&state, Some(&admission), &mut |team| {
        emitted.push(event_payload(team));
    });
    let payload = emitted.last().expect("checkout switch must emit updated snapshot");
    let json_payload = serde_json::to_value(payload).unwrap();
    let design_since = json_payload["designSince"].as_i64().unwrap();
    let workers = json_payload["workers"].as_array().unwrap();
    assert_eq!(workers.len(), 2);
    for worker in workers {
        let created_at = worker["createdAt"].as_i64().unwrap();
        assert!(
            design_since > created_at,
            "event_payload designSince ({design_since}) must be strictly greater than branch-A worker createdAt ({created_at}) so frontend designWorkers() excludes prior-branch workers"
        );
    }
    assert_eq!(json_payload["designStatus"]["variationsCompleted"], json!(0));
    assert_eq!(json_payload["designStatus"]["distinctModels"], json!(0));
}

#[test]
fn seat_for_captures_missing_doc_baseline_on_round_ge_2_diversified_seat() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 2,
            implement: false,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    // Complete Round 1 with an artboard.
    let ids = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"Var 1","prompt":"V1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"Var 2","prompt":"V2","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    write_sample_board(root.path(), "v1.html");
    complete_worker(&state, &sid, ids["workerIds"][0].as_str().unwrap());
    complete_worker(&state, &sid, ids["workerIds"][1].as_str().unwrap());

    // Simulate cleared doc baselines before Round 2 critique dispatch.
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.design_doc_baseline_rev = None;
        team.design_doc_baseline_hash = None;
        save(&store, &mut team).unwrap();
    }

    let c1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"c1","profileId":"m3","name":"Critique","prompt":"Critique","files":[],"designPhase":"critique"}
        ]}),
    )
    .unwrap()["workerIds"][0]
        .as_str()
        .unwrap()
        .to_string();
    let after_critique = load_team(&state, &sid);
    assert_eq!(
        after_critique
            .workers
            .iter()
            .find(|w| w.id == c1)
            .unwrap()
            .design
            .as_ref()
            .unwrap()
            .round,
        2
    );
    assert!(
        after_critique.design_doc_baseline_rev.is_some()
            && after_critique.design_doc_baseline_hash.is_some(),
        "seat_for must capture missing DESIGN.md baselines on Round >= 2 diversified seats as defense-in-depth"
    );

    complete_worker(&state, &sid, &c1);
    write_design_doc(root.path(), VALID_DESIGN_DOC_V2);
    let done = call_lead(
        &state,
        &sid,
        "pandacode_finish_team",
        json!({"summary": "Refined and finished"}),
    )
    .unwrap();
    assert_eq!(done["completed"], json!(true));
}

#[test]
fn pending_setup_none_summary_then_refresh_captures_preexisting_artboards_baseline() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(root.path(), multi_model_config(None));
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    write_sample_board(root.path(), "preexisting.html");
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.design_since = 0;
        team.design_checkout_token = None;
        team.design_artboards_baseline = None;
        save(&store, &mut team).unwrap();
    }

    // Queue pending_setup enabling Design Mode while the lead is running.
    let (lead_tx, _lead_rx) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(
        sid.clone(),
        crate::RunningAgent::new(lead_tx, Arc::new(AtomicBool::new(false))),
    );
    let dm_cfg = multi_model_config(Some(DesignModeConfig {
        variations: 2,
        rounds: 1,
        implement: false,
    }));
    let queued = configure_state(&state, &sid, Some(dm_cfg), None, None)
        .unwrap()
        .unwrap();
    assert!(queued.pending_setup.is_some());
    assert!(queued.config.design_mode.is_none());

    // Lead exits: completed_with_agents calls apply_pending_setup(..., None).
    state.agents.lock().unwrap().remove(&sid);
    let generation = {
        let agents = state.agents.lock().unwrap();
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        assert!(apply_pending_setup(&store, &agents, &mut team, None).unwrap());
        assert!(team.config.design_mode.is_some());
        assert!(team.design_artboards_baseline.is_none());
        assert!(team.design_checkout_token.is_none());
        team.generation
    };

    // Post-completion off-lock refresh observes the live checkout token and captures preexisting.html in baseline.
    let admission = Admission {
        parent: sid.clone(),
        generation,
    };
    let mut notified = 0usize;
    refresh_design_after_completion_state(&state, Some(&admission), &mut |_| {
        notified += 1;
    });
    assert_eq!(notified, 1);

    let refreshed = load_team(&state, &sid);
    assert_eq!(
        refreshed.design_checkout_token,
        Some(crate::checkout::checkout_token(root.path()).unwrap())
    );
    assert!(
        refreshed
            .design_artboards_baseline
            .as_ref()
            .is_some_and(|boards| boards.iter().any(|(name, _)| name == "preexisting.html")),
        "sync_checkout_token(None -> Some) must capture pre-existing artboards when no diversified workers exist yet: {:?}",
        refreshed.design_artboards_baseline
    );
    let status = refreshed.design_status.as_ref().unwrap();
    assert_eq!(status.artboard_count, 1);
    assert!(
        !status.has_cycle_artboards,
        "pre-existing artboard must not falsely report has_cycle_artboards == true before Round 1"
    );

    // Completing Round 1 without creating/modifying any artboard must still refuse finish_team.
    let r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"Var 1","prompt":"V1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"Var 2","prompt":"V2","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    complete_worker(&state, &sid, r1["workerIds"][0].as_str().unwrap());
    complete_worker(&state, &sid, r1["workerIds"][1].as_str().unwrap());
    let err = call_lead(
        &state,
        &sid,
        "pandacode_finish_team",
        json!({"summary": "No new artboards"}),
    )
    .unwrap_err();
    assert!(err.contains("artboard"), "{err}");

    // Creating a new artboard in the cycle flips has_cycle_artboards == true and allows finishing.
    write_sample_board(root.path(), "new-v1.html");
    let done = call_lead(
        &state,
        &sid,
        "pandacode_finish_team",
        json!({"summary": "Finished with new artboard"}),
    )
    .unwrap();
    assert_eq!(done["completed"], json!(true));
}

#[test]
fn start_state_after_completed_cycle_resets_when_config_tightens() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: false,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    // Complete Cycle 1 (design-only, 1 round, 2 variations).
    let r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"Var 1","prompt":"Explore 1","files":[".pandacode/design/c1-v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"Var 2","prompt":"Explore 2","files":[".pandacode/design/c1-v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    write_sample_board(root.path(), "c1-v1.html");
    complete_worker(&state, &sid, r1["workerIds"][0].as_str().unwrap());
    complete_worker(&state, &sid, r1["workerIds"][1].as_str().unwrap());

    let done = call_lead(
        &state,
        &sid,
        "pandacode_finish_team",
        json!({"summary": "Cycle 1 finished"}),
    )
    .unwrap();
    assert_eq!(done["completed"], json!(true));

    let cycle1 = load_team(&state, &sid);
    assert_eq!(cycle1.status, "completed");
    let cycle1_since = cycle1.design_since;
    let cycle1_max_worker = cycle1.workers.iter().map(|w| w.created_at).max().unwrap();

    // Tighten Design Mode config before Cycle 2: implement false -> true, rounds 1 -> 3, variations 2 -> 4.
    let tightened = design_mode::set(
        &state,
        &sid,
        Some(DesignModeConfig {
            variations: 4,
            rounds: 3,
            implement: true,
        }),
    )
    .unwrap();
    assert_eq!(tightened.status, "completed");
    let ws = crate::design::design_workspace_summary(root.path()).unwrap();
    assert!(
        !design_mode::new_cycle(&tightened, Some(&ws)),
        "tightened config makes finish_refusal_from return Some(...) so new_cycle is false"
    );

    // Starting Cycle 2 after completed must STILL initialize a fresh Design Mode cycle.
    let (cycle2, _) = start_state(&state, &sid, "Cycle 2 objective", None, None).unwrap();
    assert_eq!(cycle2.status, "running");
    assert!(
        cycle2.design_since > cycle1_since && cycle2.design_since > cycle1_max_worker,
        "Cycle 2 design_since ({}) must advance past Cycle 1 ({cycle1_since}, max worker {cycle1_max_worker})",
        cycle2.design_since
    );
    assert!(cycle2.design_doc_baseline_rev.is_none());
    assert!(cycle2.design_doc_baseline_hash.is_none());
    assert!(cycle2.design_doc_refined_hash.is_none());
    assert!(cycle2.design_doc_refined_at.is_none());
    assert_eq!(cycle2.design_implemented_at, 0);
    assert!(cycle2.design_accepted.is_none());
    assert!(cycle2.design_skip_to_implement.is_none());
    assert!(
        cycle2
            .design_artboards_baseline
            .as_ref()
            .is_some_and(|boards| boards.iter().any(|(name, _)| name == "c1-v1.html")),
        "Cycle 2 must baseline Cycle 1's artboard so it does not count as new-cycle work"
    );
    let st = cycle2.design_status.as_ref().unwrap();
    assert_eq!(st.rounds_completed, 0);
    assert_eq!(st.variations_completed, 0);
    assert_eq!(st.distinct_models, 0);
    assert!(!st.has_cycle_artboards);
}

#[test]
fn start_state_after_completed_cycle_resets_when_design_doc_removed_or_summary_none() {
    let root = TempCheckout::new();
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 1,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    // Complete Round 1, refine DESIGN.md, record attributed implementation, and finish Cycle 1.
    let r1 = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"Var 1","prompt":"Explore 1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"Var 2","prompt":"Explore 2","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    write_sample_board(root.path(), "v1.html");
    complete_worker(&state, &sid, r1["workerIds"][0].as_str().unwrap());
    complete_worker(&state, &sid, r1["workerIds"][1].as_str().unwrap());
    write_design_doc(root.path(), VALID_DESIGN_DOC_V2);
    let impl_res = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"impl","profileId":"m3","name":"Impl","prompt":"Build UI","files":["src/app.ts"],"designPhase":"implement"}
        ]}),
    )
    .unwrap();
    let impl_id = impl_res["workerIds"][0].as_str().unwrap();
    let impl_sid = load_team(&state, &sid)
        .workers
        .iter()
        .find(|w| w.id == impl_id)
        .unwrap()
        .session_id
        .clone();
    std::thread::sleep(std::time::Duration::from_millis(5));
    record_change(&state, &impl_sid, &["src/app.ts"], storage::now());
    complete_worker(&state, &sid, impl_id);
    let done = call_lead(
        &state,
        &sid,
        "pandacode_finish_team",
        json!({"summary": "Cycle 1 implemented"}),
    )
    .unwrap();
    assert_eq!(done["completed"], json!(true));

    let c1 = load_team(&state, &sid);
    assert_eq!(c1.status, "completed");
    assert!(c1.design_implemented_at > 0);
    assert!(c1.design_doc_refined_at.is_some());
    let c1_max_worker = c1.workers.iter().map(|w| w.created_at).max().unwrap();

    // Case A: DESIGN.md removed before Cycle 2 -> finish_refusal_from is Some(...), but start_state still resets.
    std::fs::remove_file(root.path().join("DESIGN.md")).unwrap();
    let ws_removed = crate::design::design_workspace_summary(root.path()).unwrap();
    assert!(!design_mode::new_cycle(&c1, Some(&ws_removed)));

    let (c2, _) = start_state(&state, &sid, "Cycle 2 after removing DESIGN.md", None, None).unwrap();
    assert!(c2.design_since > c1.design_since && c2.design_since > c1_max_worker);
    assert!(c2.design_doc_baseline_rev.is_none());
    assert!(c2.design_doc_baseline_hash.is_none());
    assert!(c2.design_doc_refined_hash.is_none());
    assert!(c2.design_doc_refined_at.is_none());
    assert_eq!(c2.design_implemented_at, 0);

    // Case B: completed team when checkout summary is None (e.g. missing checkout directory).
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.status = "completed".into();
        team.design_doc_baseline_rev = Some(123);
        team.design_doc_baseline_hash = Some("stale-hash".into());
        team.design_doc_refined_hash = Some("stale-refined".into());
        team.design_doc_refined_at = Some(456);
        team.design_implemented_at = 789;
        save(&store, &mut team).unwrap();
        let missing = root.path().join("does-not-exist");
        store
            .db
            .execute(
                "UPDATE sessions SET worktree_path=?2 WHERE id=?1",
                rusqlite::params![&sid, missing.to_string_lossy().as_ref()],
            )
            .unwrap();
    }
    assert!(design_mode::read_checkout_summary(&state, &sid, false).is_none());
    let before_c3 = load_team(&state, &sid);
    assert!(!design_mode::new_cycle(&before_c3, None));

    let (c3, _) = start_state(&state, &sid, "Cycle 3 with None summary", None, None).unwrap();
    assert!(
        c3.design_since > before_c3.design_since,
        "Cycle 3 design_since ({}) must advance even when design_summary is None",
        c3.design_since
    );
    assert!(c3.design_doc_baseline_rev.is_none());
    assert!(c3.design_doc_baseline_hash.is_none());
    assert!(c3.design_doc_refined_hash.is_none());
    assert!(c3.design_doc_refined_at.is_none());
    assert_eq!(c3.design_implemented_at, 0);
}

#[test]
fn architect_get_state_stops_running_old_checkout_workers_and_emits_on_checkout_switch() {
    let root = TempCheckout::new();
    let git = root.path().join(".git");
    std::fs::create_dir_all(git.join("objects")).unwrap();
    std::fs::create_dir(git.join("refs")).unwrap();
    let head = git.join("HEAD");
    std::fs::write(&head, "ref: refs/heads/branch-a\n").unwrap();

    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 2,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    let dispatched = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"Var 1","prompt":"Explore 1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"Var 2","prompt":"Explore 2","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    let v1_id = dispatched["workerIds"][0].as_str().unwrap().to_string();
    let v2_id = dispatched["workerIds"][1].as_str().unwrap().to_string();

    // Launch v1 (status = "running") with a live RunningAgent handle; leave v2 queued.
    let launched = next_action_state(&state, &mut |_| {}).unwrap().unwrap();
    let (tx1, mut rx1) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(
        launched.sid.clone(),
        crate::RunningAgent::new(tx1, Arc::new(AtomicBool::new(false))),
    );
    let before = load_team(&state, &sid);
    let max_old_created = before.workers.iter().map(|w| w.created_at).max().unwrap();
    assert_eq!(before.workers.iter().find(|w| w.id == v1_id).unwrap().status, "running");
    assert_eq!(before.workers.iter().find(|w| w.id == v2_id).unwrap().status, "queued");

    // No-op architect_get_state before checkout switch does not mutate or emit.
    let mut emitted = Vec::new();
    let unchanged = architect_get_state(&state, &sid, &mut |team| emitted.push(team.clone()))
        .unwrap()
        .unwrap();
    assert!(emitted.is_empty(), "unchanged architect_get_state must not emit");
    assert_eq!(unchanged.workers.iter().find(|w| w.id == v1_id).unwrap().status, "running");
    assert!(rx1.try_recv().is_err());

    // Switch checkout to branch-b while another thread holds task_mode_gate::read() to verify
    // architect_get_state never blocks on task_mode_gate::write() under state.agents.
    std::fs::write(&head, "ref: refs/heads/branch-b\n").unwrap();
    let expected_b = crate::checkout::checkout_token(root.path()).unwrap();
    let reader = crate::task_mode_gate::read();
    let after = std::thread::scope(|s| {
        s.spawn(|| {
            architect_get_state(&state, &sid, &mut |team| emitted.push(team.clone()))
                .unwrap()
                .unwrap()
        })
        .join()
        .unwrap()
    });
    drop(reader);

    assert_eq!(emitted.len(), 1, "checkout switch in architect_get_state must emit");
    assert!(
        matches!(rx1.try_recv(), Ok(RunInput::Stop)),
        "running old-checkout worker must receive RunInput::Stop"
    );
    assert_eq!(after.design_checkout_token.as_deref(), Some(expected_b.as_str()));
    assert!(after.design_since > max_old_created);
    for id in [&v1_id, &v2_id] {
        let w = after.workers.iter().find(|w| w.id == *id).unwrap();
        assert_eq!(w.status, "stopped", "old-checkout worker {id} must be stopped");
        assert!(w.abandoned, "old-checkout worker {id} must be abandoned");
        assert!(
            w.error.as_deref().is_some_and(|e| e.contains("checkout switched")),
            "unexpected error on worker {id}: {:?}",
            w.error
        );
    }

    // Subsequent architect_get_state with no changes does not emit again.
    let _ = architect_get_state(&state, &sid, &mut |team| emitted.push(team.clone())).unwrap();
    assert_eq!(emitted.len(), 1);
}

#[test]
fn refresh_design_after_completion_state_stops_running_old_checkout_workers_on_checkout_switch() {
    let root = TempCheckout::new();
    let git = root.path().join(".git");
    std::fs::create_dir_all(git.join("objects")).unwrap();
    std::fs::create_dir(git.join("refs")).unwrap();
    let head = git.join("HEAD");
    std::fs::write(&head, "ref: refs/heads/branch-a\n").unwrap();

    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 2,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    let dispatched = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"Var 1","prompt":"Explore 1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"Var 2","prompt":"Explore 2","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    let v1_id = dispatched["workerIds"][0].as_str().unwrap().to_string();
    let v2_id = dispatched["workerIds"][1].as_str().unwrap().to_string();

    // Launch both workers: v1 finishes cleanly, while v2 is still running with a live handle.
    let launch1 = next_action_state(&state, &mut |_| {}).unwrap().unwrap();
    let launch2 = next_action_state(&state, &mut |_| {}).unwrap().unwrap();
    let (tx2, mut rx2) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(
        launch2.sid.clone(),
        crate::RunningAgent::new(tx2, Arc::new(AtomicBool::new(false))),
    );
    complete_worker(&state, &sid, &v1_id);
    let _ = launch1;

    let before = load_team(&state, &sid);
    let max_old_created = before.workers.iter().map(|w| w.created_at).max().unwrap();
    assert_eq!(before.workers.iter().find(|w| w.id == v2_id).unwrap().status, "running");

    // Switch checkout to branch-b while v2 is still running, then run post-completion refresh
    // on another thread while task_mode_gate::read() is held to prove no lock-order deadlock occurs.
    std::fs::write(&head, "ref: refs/heads/branch-b\n").unwrap();
    let expected_b = crate::checkout::checkout_token(root.path()).unwrap();
    let admission = Admission {
        parent: sid.clone(),
        generation: before.generation,
    };
    let mut emitted = Vec::new();
    let reader = crate::task_mode_gate::read();
    std::thread::scope(|s| {
        s.spawn(|| {
            refresh_design_after_completion_state(&state, Some(&admission), &mut |team| {
                emitted.push(team.clone());
            });
        })
        .join()
        .unwrap();
    });
    drop(reader);

    assert_eq!(emitted.len(), 1);
    assert!(
        matches!(rx2.try_recv(), Ok(RunInput::Stop)),
        "running old-checkout worker must receive RunInput::Stop on checkout switch"
    );
    let after = load_team(&state, &sid);
    assert_eq!(after.design_checkout_token.as_deref(), Some(expected_b.as_str()));
    assert!(after.design_since > max_old_created);
    let v2 = after.workers.iter().find(|w| w.id == v2_id).unwrap();
    assert_eq!(v2.status, "stopped");
    assert!(v2.abandoned);
    assert!(v2.error.as_deref().is_some_and(|e| e.contains("checkout switched")));
    let st = after.design_status.as_ref().unwrap();
    assert_eq!(st.variations_completed, 0);
    assert_eq!(st.distinct_models, 0);
}

struct CheckoutSwitchFixture {
    root: TempCheckout,
    head: std::path::PathBuf,
    state: AppState,
    sid: String,
    v1_id: String,
    v2_id: String,
    rx1: tokio::sync::mpsc::UnboundedReceiver<RunInput>,
    max_old_created: i64,
}

fn setup_checkout_switch_fixture() -> CheckoutSwitchFixture {
    let root = TempCheckout::new();
    let git = root.path().join(".git");
    std::fs::create_dir_all(git.join("objects")).unwrap();
    std::fs::create_dir(git.join("refs")).unwrap();
    let head = git.join("HEAD");
    std::fs::write(&head, "ref: refs/heads/branch-a\n").unwrap();

    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig {
            variations: 2,
            rounds: 2,
            implement: true,
        })),
    );
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());

    let dispatched = call_lead(
        &state,
        &sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1","profileId":"m1","name":"Var 1","prompt":"Explore 1","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"v2","profileId":"m2","name":"Var 2","prompt":"Explore 2","files":[".pandacode/design/v2.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    let v1_id = dispatched["workerIds"][0].as_str().unwrap().to_string();
    let v2_id = dispatched["workerIds"][1].as_str().unwrap().to_string();

    // Launch v1 (status = "running") with a live RunningAgent handle; leave v2 queued.
    let launched = next_action_state(&state, &mut |_| {}).unwrap().unwrap();
    let (tx1, rx1) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(
        launched.sid.clone(),
        crate::RunningAgent::new(tx1, Arc::new(AtomicBool::new(false))),
    );
    let before = load_team(&state, &sid);
    let max_old_created = before.workers.iter().map(|w| w.created_at).max().unwrap();
    assert_eq!(before.workers.iter().find(|w| w.id == v1_id).unwrap().status, "running");
    assert_eq!(before.workers.iter().find(|w| w.id == v2_id).unwrap().status, "queued");

    CheckoutSwitchFixture {
        root,
        head,
        state,
        sid,
        v1_id,
        v2_id,
        rx1,
        max_old_created,
    }
}

#[test]
fn design_mode_advance_stops_running_old_checkout_workers_before_sync() {
    let mut fx = setup_checkout_switch_fixture();

    std::fs::write(&fx.head, "ref: refs/heads/branch-b\n").unwrap();
    let expected_b = crate::checkout::checkout_token(fx.root.path()).unwrap();

    // Verify advance acquires agents without blocking on task_mode_gate::write().
    let reader = crate::task_mode_gate::read();
    let after = std::thread::scope(|s| {
        s.spawn(|| design_mode::advance(&fx.state, &fx.sid).unwrap())
            .join()
            .unwrap()
    });
    drop(reader);

    assert!(
        matches!(fx.rx1.try_recv(), Ok(RunInput::Stop)),
        "running old-checkout worker must receive RunInput::Stop on design_mode::advance"
    );
    assert!(
        fx.rx1.try_recv().is_err(),
        "running old-checkout worker must receive RunInput::Stop only once"
    );
    assert_eq!(after.design_checkout_token.as_deref(), Some(expected_b.as_str()));
    assert!(after.design_since > fx.max_old_created);
    assert_eq!(after.design_skip_to_implement, Some(after.design_since));
    for id in [&fx.v1_id, &fx.v2_id] {
        let w = after.workers.iter().find(|w| w.id == *id).unwrap();
        assert_eq!(w.status, "stopped", "old-checkout worker {id} must be stopped");
        assert!(w.abandoned, "old-checkout worker {id} must be abandoned");
        assert!(
            w.error.as_deref().is_some_and(|e| e.contains("checkout switched")),
            "unexpected error on worker {id}: {:?}",
            w.error
        );
    }
}

#[test]
fn design_mode_accept_stops_running_old_checkout_workers_before_sync() {
    let mut fx = setup_checkout_switch_fixture();

    std::fs::write(&fx.head, "ref: refs/heads/branch-b\n").unwrap();
    let expected_b = crate::checkout::checkout_token(fx.root.path()).unwrap();

    // Verify accept acquires agents without blocking on task_mode_gate::write().
    let reader = crate::task_mode_gate::read();
    let after = std::thread::scope(|s| {
        s.spawn(|| design_mode::accept(&fx.state, &fx.sid).unwrap())
            .join()
            .unwrap()
    });
    drop(reader);

    assert!(
        matches!(fx.rx1.try_recv(), Ok(RunInput::Stop)),
        "running old-checkout worker must receive RunInput::Stop on design_mode::accept"
    );
    assert!(
        fx.rx1.try_recv().is_err(),
        "running old-checkout worker must receive RunInput::Stop only once"
    );
    assert_eq!(after.design_checkout_token.as_deref(), Some(expected_b.as_str()));
    assert!(after.design_since > fx.max_old_created);
    assert_eq!(after.design_accepted, Some(after.design_since));
    for id in [&fx.v1_id, &fx.v2_id] {
        let w = after.workers.iter().find(|w| w.id == *id).unwrap();
        assert_eq!(w.status, "stopped", "old-checkout worker {id} must be stopped");
        assert!(w.abandoned, "old-checkout worker {id} must be abandoned");
        assert!(
            w.error.as_deref().is_some_and(|e| e.contains("checkout switched")),
            "unexpected error on worker {id}: {:?}",
            w.error
        );
    }
}

#[test]
fn design_mode_set_some_to_some_stops_running_old_checkout_workers_before_sync() {
    let mut fx = setup_checkout_switch_fixture();

    std::fs::write(&fx.head, "ref: refs/heads/branch-b\n").unwrap();
    let expected_b = crate::checkout::checkout_token(fx.root.path()).unwrap();

    // Update Design Mode config while keeping it enabled (Some -> Some) and implement=true.
    let updated_cfg = DesignModeConfig {
        variations: 3,
        rounds: 2,
        implement: true,
    };
    let after = design_mode::set(&fx.state, &fx.sid, Some(updated_cfg.clone())).unwrap();

    assert!(
        matches!(fx.rx1.try_recv(), Ok(RunInput::Stop)),
        "running old-checkout worker must receive RunInput::Stop on design_mode::set"
    );
    assert!(
        fx.rx1.try_recv().is_err(),
        "running old-checkout worker must receive RunInput::Stop only once"
    );
    assert_eq!(after.config.design_mode, Some(updated_cfg));
    assert_eq!(after.design_checkout_token.as_deref(), Some(expected_b.as_str()));
    assert!(after.design_since > fx.max_old_created);
    for id in [&fx.v1_id, &fx.v2_id] {
        let w = after.workers.iter().find(|w| w.id == *id).unwrap();
        assert_eq!(w.status, "stopped", "old-checkout worker {id} must be stopped");
        assert!(w.abandoned, "old-checkout worker {id} must be abandoned");
        assert!(
            w.error.as_deref().is_some_and(|e| e.contains("checkout switched")),
            "unexpected error on worker {id}: {:?}",
            w.error
        );
    }
}

#[test]
fn handle_tool_dispatch_workers_stops_running_old_checkout_workers_before_sync() {
    let mut fx = setup_checkout_switch_fixture();

    std::fs::write(&fx.head, "ref: refs/heads/branch-b\n").unwrap();
    let expected_b = crate::checkout::checkout_token(fx.root.path()).unwrap();

    // Dispatches on checkout B must stop checkout-A workers even when the new dispatch succeeds.
    let dispatched = call_lead(
        &fx.state,
        &fx.sid,
        "pandacode_dispatch_workers",
        json!({"assignments":[
            {"key":"v1_b","profileId":"m1","name":"Var B1","prompt":"Explore B1","files":[".pandacode/design/b1.html"],"designPhase":"variation"}
        ]}),
    )
    .unwrap();
    let b1_id = dispatched["workerIds"][0].as_str().unwrap().to_string();

    assert!(
        matches!(fx.rx1.try_recv(), Ok(RunInput::Stop)),
        "running old-checkout worker must receive RunInput::Stop on pandacode_dispatch_workers"
    );
    assert!(
        fx.rx1.try_recv().is_err(),
        "running old-checkout worker must receive RunInput::Stop only once"
    );
    let after = load_team(&fx.state, &fx.sid);
    assert_eq!(after.design_checkout_token.as_deref(), Some(expected_b.as_str()));
    assert!(after.design_since > fx.max_old_created);
    for id in [&fx.v1_id, &fx.v2_id] {
        let w = after.workers.iter().find(|w| w.id == *id).unwrap();
        assert_eq!(w.status, "stopped", "old-checkout worker {id} must be stopped");
        assert!(w.abandoned, "old-checkout worker {id} must be abandoned");
        assert!(
            w.error.as_deref().is_some_and(|e| e.contains("checkout switched")),
            "unexpected error on worker {id}: {:?}",
            w.error
        );
    }
    let b1 = after.workers.iter().find(|w| w.id == b1_id).unwrap();
    assert_eq!(b1.status, "queued");
    assert_eq!(b1.admitted_checkout_token.as_deref(), Some(expected_b.as_str()));
}

#[test]
fn handle_tool_followup_worker_stops_running_old_checkout_workers_even_when_refused() {
    let mut fx = setup_checkout_switch_fixture();

    std::fs::write(&fx.head, "ref: refs/heads/branch-b\n").unwrap();
    let expected_b = crate::checkout::checkout_token(fx.root.path()).unwrap();

    // Even though following up an old-checkout worker is refused, the pre-switch running and
    // queued workers must be persisted as stopped/abandoned and sent RunInput::Stop.
    let err = call_lead(
        &fx.state,
        &fx.sid,
        "pandacode_followup_worker",
        json!({"workerId": fx.v1_id, "key": "fu1", "prompt": "Continue on B"}),
    )
    .unwrap_err();
    assert!(
        err.contains("stopped or replaced") || err.contains("different checkout"),
        "unexpected follow-up error: {err}"
    );

    assert!(
        matches!(fx.rx1.try_recv(), Ok(RunInput::Stop)),
        "running old-checkout worker must receive RunInput::Stop on pandacode_followup_worker"
    );
    assert!(
        fx.rx1.try_recv().is_err(),
        "running old-checkout worker must receive RunInput::Stop only once"
    );
    let after = load_team(&fx.state, &fx.sid);
    assert_eq!(after.design_checkout_token.as_deref(), Some(expected_b.as_str()));
    assert!(after.design_since > fx.max_old_created);
    for id in [&fx.v1_id, &fx.v2_id] {
        let w = after.workers.iter().find(|w| w.id == *id).unwrap();
        assert_eq!(w.status, "stopped", "old-checkout worker {id} must be stopped");
        assert!(w.abandoned, "old-checkout worker {id} must be abandoned");
        assert!(
            w.error.as_deref().is_some_and(|e| e.contains("checkout switched")),
            "unexpected error on worker {id}: {:?}",
            w.error
        );
    }
}

#[test]
fn control_state_pause_and_stop_clear_design_held_and_resist_design_mode_actions() {
    for (action, expected_err) in [
        ("pause", "Team paused."),
        (
            "stop",
            "Team stopped. Resume explicitly to retry unfinished work.",
        ),
    ] {
        // Use separate checkouts for set/advance, accept, and disable so each action runs
        // directly against the paused/stopped snapshot.
        let make_held_team_with_seat = || {
            let root = TempCheckout::new();
            let (state, sid) = setup_team(
                root.path(),
                multi_model_config(Some(DesignModeConfig {
                    variations: 2,
                    rounds: 2,
                    implement: true,
                })),
            );
            write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
            write_tokens(root.path());
            let dispatched = call_lead(
                &state,
                &sid,
                "pandacode_dispatch_workers",
                json!({"assignments":[
                    {"key":"v1","profileId":"m1","name":"Var 1","prompt":"Explore 1","files":[".pandacode/design/v1.html"],"designPhase":"variation"}
                ]}),
            )
            .unwrap();
            let v1_id = dispatched["workerIds"][0].as_str().unwrap().to_string();
            complete_worker(&state, &sid, &v1_id);
            {
                let store = state.store.lock().unwrap();
                let mut team = load(&store, &sid).unwrap().unwrap();
                team.status = "paused".into();
                team.design_held = true;
                team.error = Some(
                    "The architect ended without dispatching work or finishing. Design Mode Round 1 exploration is incomplete. Resume to continue."
                        .into(),
                );
                save(&store, &mut team).unwrap();
            }
            let paused = control_state(&state, &sid, action).unwrap();
            assert_eq!(paused.status, "paused", "{action}: team must stay paused");
            assert!(
                !paused.design_held,
                "{action}: control_state must clear design_held"
            );
            assert_eq!(paused.error.as_deref(), Some(expected_err));
            (root, state, sid)
        };

        // 1. design_mode::set(Some(..)) and design_mode::advance must preserve error and stay paused.
        let (_root1, state1, sid1) = make_held_team_with_seat();
        let after_set = design_mode::set(
            &state1,
            &sid1,
            Some(DesignModeConfig {
                variations: 3,
                rounds: 2,
                implement: true,
            }),
        )
        .unwrap();
        assert_eq!(after_set.status, "paused", "{action}: set must not unpause");
        assert!(!after_set.design_held);
        assert_eq!(after_set.error.as_deref(), Some(expected_err));
        assert!(after_set.pending_turn.is_none());

        let after_adv = design_mode::advance(&state1, &sid1).unwrap();
        assert_eq!(after_adv.status, "paused", "{action}: advance must not wake user-stopped team");
        assert!(!after_adv.design_held);
        assert_eq!(after_adv.error.as_deref(), Some(expected_err));
        assert!(after_adv.pending_turn.is_none());
        assert!(after_adv.design_pending_wake.is_none());

        // 2. design_mode::accept must preserve error and stay paused.
        let (_root2, state2, sid2) = make_held_team_with_seat();
        let after_acc = design_mode::accept(&state2, &sid2).unwrap();
        assert_eq!(after_acc.status, "paused", "{action}: accept must not wake user-stopped team");
        assert!(!after_acc.design_held);
        assert_eq!(after_acc.error.as_deref(), Some(expected_err));
        assert!(after_acc.pending_turn.is_none());
        assert!(after_acc.design_pending_wake.is_none());

        // 3. design_mode::set(None) must preserve error and stay paused.
        let (_root3, state3, sid3) = make_held_team_with_seat();
        let after_off = design_mode::set(&state3, &sid3, None).unwrap();
        assert_eq!(after_off.status, "paused", "{action}: disabling Design Mode must not unpause");
        assert!(!after_off.design_held);
        assert_eq!(after_off.error.as_deref(), Some(expected_err));
    }
}

#[test]
fn checkout_switch_clears_design_held_and_prior_refusal_but_preserves_user_pause() {
    let make_repo = |branch: &str| {
        let root = TempCheckout::new();
        let git = root.path().join(".git");
        std::fs::create_dir_all(git.join("objects")).unwrap();
        std::fs::create_dir_all(git.join("refs")).unwrap();
        let head = git.join("HEAD");
        std::fs::write(&head, format!("ref: refs/heads/{branch}\n")).unwrap();
        (root, head)
    };

    // Part A: paused with design_held == true + prior-checkout Design refusal.
    let (root, head) = make_repo("checkout-a");
    let (state, sid) = setup_team(
        root.path(),
        multi_model_config(Some(DesignModeConfig::default())),
    );
    let summary_a = crate::design::design_workspace_summary(root.path()).unwrap();
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.status = "paused".into();
        team.design_held = true;
        team.design_checkout_token = summary_a.checkout_token.clone();
        team.error = Some(
            "The architect ended without dispatching work or finishing. Design Mode requires a complete design foundation first: DESIGN.md is missing at the checkout root. Resume to continue."
                .into(),
        );
        save_with_design(&store, &mut team, Some(&summary_a)).unwrap();
    }

    // Switch to untouched checkout B (also missing DESIGN.md/tokens).
    std::fs::write(&head, "ref: refs/heads/checkout-b\n").unwrap();
    let summary_b = crate::design::design_workspace_summary(root.path()).unwrap();
    assert_ne!(summary_a.checkout_token, summary_b.checkout_token);

    // Direct sync_checkout_token check: clears design_held and prior refusal, enters "waiting".
    let mut direct = load_team(&state, &sid);
    assert!(design_mode::sync_checkout_token(&mut direct, &summary_b));
    assert!(!direct.design_held);
    assert_eq!(direct.error, None);
    let st = design_mode::status_from(&direct, Some(&summary_b)).unwrap();
    assert_eq!(st.stage, "waiting");
    assert_eq!(st.notice, None);

    // advance_outcome on untouched checkout B must refuse AND return persisted clean state.
    let (adv_res, adv_persisted) = design_mode::advance_outcome(&state, &sid);
    let adv_err = adv_res.unwrap_err();
    assert!(
        adv_err.contains("Send a message to start a Design Mode cycle"),
        "unexpected advance error: {adv_err}"
    );
    let adv_team = adv_persisted.expect("checkout switch must return persisted snapshot for emit");
    assert!(!adv_team.design_held);
    assert_eq!(adv_team.error, None);
    assert_eq!(adv_team.design_checkout_token, summary_b.checkout_token);
    assert_eq!(adv_team.design_status.as_ref().unwrap().stage, "waiting");

    // Reset back to checkout-a held state to verify accept_outcome and design_mode::set as well.
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.status = "paused".into();
        team.design_held = true;
        team.design_checkout_token = summary_a.checkout_token.clone();
        team.error = Some(
            "The architect ended without dispatching work or finishing. Stale checkout-a refusal. Resume to continue."
                .into(),
        );
        save_with_design(&store, &mut team, Some(&summary_a)).unwrap();
    }
    let (acc_res, acc_persisted) = design_mode::accept_outcome(&state, &sid);
    let acc_err = acc_res.unwrap_err();
    assert!(
        acc_err.contains("Send a message to start a Design Mode cycle"),
        "unexpected accept error: {acc_err}"
    );
    let acc_team = acc_persisted.expect("checkout switch must return persisted snapshot for emit");
    assert!(!acc_team.design_held);
    assert_eq!(acc_team.error, None);
    assert_eq!(acc_team.design_checkout_token, summary_b.checkout_token);
    assert_eq!(acc_team.design_status.as_ref().unwrap().stage, "waiting");

    // design_mode::set(Some(..)) on checkout switch must also clear design_held/error and enter waiting.
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.status = "paused".into();
        team.design_held = true;
        team.design_checkout_token = summary_a.checkout_token.clone();
        team.error = Some(
            "The architect ended without dispatching work or finishing. Stale checkout-a refusal. Resume to continue."
                .into(),
        );
        save_with_design(&store, &mut team, Some(&summary_a)).unwrap();
    }
    let after_set = design_mode::set(
        &state,
        &sid,
        Some(DesignModeConfig {
            variations: 3,
            rounds: 2,
            implement: true,
        }),
    )
    .unwrap();
    assert!(!after_set.design_held);
    assert_eq!(after_set.error, None);
    assert_eq!(after_set.design_checkout_token, summary_b.checkout_token);
    assert_eq!(after_set.design_status.as_ref().unwrap().stage, "waiting");

    // Part B: explicit user pause (design_held == false) must preserve "Team paused." across checkout switch.
    let (root2, head2) = make_repo("checkout-a");
    let (state2, sid2) = setup_team(
        root2.path(),
        multi_model_config(Some(DesignModeConfig::default())),
    );
    let summary2_a = crate::design::design_workspace_summary(root2.path()).unwrap();
    {
        let store = state2.store.lock().unwrap();
        let mut team = load(&store, &sid2).unwrap().unwrap();
        team.design_checkout_token = summary2_a.checkout_token.clone();
        save_with_design(&store, &mut team, Some(&summary2_a)).unwrap();
    }
    let paused = control_state(&state2, &sid2, "pause").unwrap();
    assert!(!paused.design_held);
    assert_eq!(paused.error.as_deref(), Some("Team paused."));

    std::fs::write(&head2, "ref: refs/heads/checkout-b\n").unwrap();
    let summary2_b = crate::design::design_workspace_summary(root2.path()).unwrap();
    let (adv2_res, adv2_persisted) = design_mode::advance_outcome(&state2, &sid2);
    assert!(adv2_res.is_err());
    let persisted2 = adv2_persisted.expect("checkout switch must still emit persisted reset");
    assert!(!persisted2.design_held);
    assert_eq!(
        persisted2.error.as_deref(),
        Some("Team paused."),
        "checkout switch must not erase an explicit user pause reason"
    );
    assert_eq!(persisted2.design_checkout_token, summary2_b.checkout_token);
    assert_eq!(persisted2.design_status.as_ref().unwrap().stage, "waiting");
}

#[test]
fn checkout_switch_persisted_state_is_returned_for_emit_even_when_operation_errors() {
    // 1. dispatch_as_outcome with refused pandacode_followup_worker after checkout switch.
    {
        let mut fx = setup_checkout_switch_fixture();
        std::fs::write(&fx.head, "ref: refs/heads/branch-b\n").unwrap();
        let expected_b = crate::checkout::checkout_token(fx.root.path()).unwrap();

        let gen = load_team(&fx.state, &fx.sid).generation;
        let (res, changed) = dispatch_as_outcome(
            &fx.state,
            &fx.sid,
            gen,
            None,
            "pandacode_followup_worker",
            json!({"workerId": fx.v1_id, "key": "fu1", "prompt": "Continue on B"}),
            &AtomicBool::new(false),
            &routing::AutoRoutes::default(),
        );
        assert!(res.is_err(), "followup of old-checkout worker must return Err");
        let emitted = changed.expect("dispatch_as_outcome must return persisted snapshot on Err");
        assert_eq!(emitted.design_checkout_token.as_deref(), Some(expected_b.as_str()));
        assert!(emitted.design_since > fx.max_old_created);
        for id in [&fx.v1_id, &fx.v2_id] {
            let w = emitted.workers.iter().find(|w| w.id == *id).unwrap();
            assert_eq!(w.status, "stopped");
            assert!(w.abandoned);
            assert!(w.error.as_deref().is_some_and(|e| e.contains("checkout switched")));
        }
        assert!(matches!(fx.rx1.try_recv(), Ok(RunInput::Stop)));

        // Repeat on branch-b with no new switch: returns (Err, None).
        let (res2, changed2) = dispatch_as_outcome(
            &fx.state,
            &fx.sid,
            gen,
            None,
            "pandacode_followup_worker",
            json!({"workerId": fx.v1_id, "key": "fu2", "prompt": "Retry on B"}),
            &AtomicBool::new(false),
            &routing::AutoRoutes::default(),
        );
        assert!(res2.is_err());
        assert!(changed2.is_none(), "repeat refusal without checkout switch must not re-emit");
    }

    // 2. dispatch_as_outcome with refused pandacode_dispatch_workers (implement) and pandacode_finish_team.
    for (tool, args) in [
        (
            "pandacode_dispatch_workers",
            json!({"assignments":[
                {"key":"impl_b","profileId":"m1","name":"Impl","prompt":"Code","files":["src/app.ts"],"designPhase":"implement"}
            ]}),
        ),
        ("pandacode_finish_team", json!({"summary": "premature finish"})),
    ] {
        let mut fx = setup_checkout_switch_fixture();
        std::fs::write(&fx.head, "ref: refs/heads/branch-b\n").unwrap();
        let expected_b = crate::checkout::checkout_token(fx.root.path()).unwrap();

        let gen = load_team(&fx.state, &fx.sid).generation;
        let (res, changed) = dispatch_as_outcome(
            &fx.state,
            &fx.sid,
            gen,
            None,
            tool,
            args,
            &AtomicBool::new(false),
            &routing::AutoRoutes::default(),
        );
        assert!(res.is_err(), "{tool} must return Err on branch-b");
        let emitted = changed.expect("dispatch_as_outcome must return persisted snapshot on Err");
        assert_eq!(emitted.design_checkout_token.as_deref(), Some(expected_b.as_str()));
        assert!(emitted.design_since > fx.max_old_created);
        for id in [&fx.v1_id, &fx.v2_id] {
            let w = emitted.workers.iter().find(|w| w.id == *id).unwrap();
            assert_eq!(w.status, "stopped");
            assert!(w.abandoned);
        }
        assert!(matches!(fx.rx1.try_recv(), Ok(RunInput::Stop)));
    }

    // 3. advance_outcome and accept_outcome when paused with old-checkout workers and switched to branch-b.
    for is_advance in [true, false] {
        let mut fx = setup_checkout_switch_fixture();
        // Mark team paused (e.g. design_held) while v1 is still running and v2 is queued, then switch branch.
        {
            let store = fx.state.store.lock().unwrap();
            let mut team = load(&store, &fx.sid).unwrap().unwrap();
            team.status = "paused".into();
            team.design_held = true;
            team.error = Some(
                "The architect ended without dispatching work or finishing. Round 1 incomplete. Resume to continue."
                    .into(),
            );
            save(&store, &mut team).unwrap();
        }
        std::fs::write(&fx.head, "ref: refs/heads/branch-b\n").unwrap();
        let expected_b = crate::checkout::checkout_token(fx.root.path()).unwrap();

        let (res, persisted) = if is_advance {
            design_mode::advance_outcome(&fx.state, &fx.sid)
        } else {
            design_mode::accept_outcome(&fx.state, &fx.sid)
        };
        let err = res.unwrap_err();
        assert!(
            err.contains("Send a message to start a Design Mode cycle"),
            "unexpected error (is_advance={is_advance}): {err}"
        );
        let emitted = persisted.expect("checkout switch must emit persisted snapshot on Err");
        assert_eq!(emitted.design_checkout_token.as_deref(), Some(expected_b.as_str()));
        assert!(emitted.design_since > fx.max_old_created);
        assert!(!emitted.design_held);
        assert_eq!(emitted.error, None);
        assert_eq!(emitted.design_status.as_ref().unwrap().stage, "waiting");
        for id in [&fx.v1_id, &fx.v2_id] {
            let w = emitted.workers.iter().find(|w| w.id == *id).unwrap();
            assert_eq!(w.status, "stopped");
            assert!(w.abandoned);
            assert!(w.error.as_deref().is_some_and(|e| e.contains("checkout switched")));
        }
        assert!(matches!(fx.rx1.try_recv(), Ok(RunInput::Stop)));

        // Second call on branch-b has nothing new to persist -> (Err, None).
        let (res2, persisted2) = if is_advance {
            design_mode::advance_outcome(&fx.state, &fx.sid)
        } else {
            design_mode::accept_outcome(&fx.state, &fx.sid)
        };
        assert!(res2.is_err());
        assert!(persisted2.is_none());
    }
}

/// Generic Design Mode variation prompts still open on GPT-6.3 Astra (even in Cheap mode, against
/// cheaper alternatives) through the real policy; the other required seats stay distinct.
#[test]
fn design_phase_staffs_astra_first_and_diversifies_the_rest() {
    use crate::panda_router::{Mode, Preferences, Router};

    let root = TempCheckout::new();
    let profile = |id: &str, provider: &str, model: &str| WorkerProfile {
        id: id.into(),
        name: id.into(),
        provider: provider.into(),
        model: model.into(),
        reasoning_effort: None,
    };
    let mut cfg = multi_model_config(Some(DesignModeConfig { variations: 3, rounds: 1, implement: false }));
    cfg.auto = true;
    cfg.workers = Vec::new();
    cfg.catalog = vec![
        profile("haiku", "claude", "haiku"),
        profile("k3", "kimi", "kimi-code/k3"),
        profile("luna", "codex", "gpt-6-luna"),
        profile("opus", "claude", "opus"),
        profile("astra", "codex", "gpt-6.3-astra"),
    ];
    let (state, sid) = setup_team(root.path(), cfg.clone());
    write_design_doc(root.path(), VALID_DESIGN_DOC_V1);
    write_tokens(root.path());
    let args = json!({"assignments":[
        {"key":"v1","profileId":"auto","name":"Direction A","prompt":"Explore direction A.","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
        {"key":"v2","profileId":"auto","name":"Direction B","prompt":"Explore direction B.","files":[".pandacode/design/v2.html"],"designPhase":"variation"},
        {"key":"v3","profileId":"auto","name":"Direction C","prompt":"Explore direction C.","files":[".pandacode/design/v3.html"],"designPhase":"variation"}
    ]});
    let team = load_team(&state, &sid);
    let reviewers = routing::reviewers(&team, &args);
    let prefs = Preferences { mode: Mode::Cheapest, ..Default::default() };
    let routes = tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(routing::auto_routes_with(
        &cfg,
        &[],
        &routing::Chains::new(),
        &reviewers,
        &args,
        Mode::Cheapest,
        |pool, jobs| {
            assert!(jobs.iter().all(|j| j.ctx.design_work), "design phases are design work");
            let routes = crate::model_routing::route_with(&Router::heuristic(), &prefs, &pool, jobs);
            async move { Some(routes) }
        },
    ));
    let gen = load_team(&state, &sid).generation;
    let dispatched = dispatch_state_routed(&state, &sid, gen, "pandacode_dispatch_workers", args, &AtomicBool::new(false), &routes)
        .unwrap()
        .0;
    let team = load_team(&state, &sid);
    let models: Vec<String> = dispatched["workerIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| {
            let w = team.workers.iter().find(|w| w.id == id.as_str().unwrap()).unwrap();
            format!("{}/{}", w.provider, w.model)
        })
        .collect();
    assert_eq!(models[0], "codex/gpt-6.3-astra", "{models:?} {}", dispatched["routing"]);
    assert_eq!(models.iter().collect::<std::collections::HashSet<_>>().len(), 3, "{models:?}");
}
