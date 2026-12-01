//! Codebuff over a bridge to the published `@codebuff/sdk`. The Codebuff CLI has
//! no headless mode and no ACP, so a small Node script (`codebuff-bridge.mjs`)
//! drives `CodebuffClient.run` and relays its print-mode events as JSON lines.
//! Authentication stays with the SDK: `CODEBUFF_API_KEY` (or a saved provider
//! variable) reaches the child through its environment.
use super::*;

/// Static agent presets, not a discovered catalog. Plan approval always runs
/// the planning preset; every other mode runs the selected (or default) preset.
pub(super) const DEFAULT_AGENT: &str = "base3";
pub(super) const PLAN_AGENT: &str = "base2-plan";

/// The bridge runs on Node; the SDK it resolves is the user's own install.
pub(crate) fn runtime() -> Option<PathBuf> {
    super::launch::find("node")
}

/// The agent preset a run uses: plan approval always takes the planning agent;
/// a selected catalog preset wins otherwise; the default agent closes the rest.
pub(super) fn agent(config: &RunConfig) -> &str {
    if config.mode == "plan" {
        PLAN_AGENT
    } else if !config.model.is_empty() && config.model != "default" {
        &config.model
    } else {
        DEFAULT_AGENT
    }
}

/// One turn on the bridge's stdin. Follow-up turns (held steers) write the same
/// line again in the same process, where the bridge keeps `previousRun`.
pub(super) fn run_frame(prompt: &str, config: &RunConfig) -> Value {
    json!({"type":"run","prompt":prompt,"agent":agent(config)})
}

/// No CLI flags: the bridge attached at spawn time takes the agent preset per
/// turn, and the SDK reads its credentials from the inherited environment.
pub(super) fn configure(_command: &mut Command, _config: &RunConfig) {}

/// The bridge script, written to a private folder like Pi's extension and
/// removed when the run ends.
pub(super) struct Bridge(PathBuf);
impl Bridge {
    pub(super) fn configure(command: &mut Command) -> Result<Self, String> {
        let directory =
            std::env::temp_dir().join(format!("pandacode-codebuff-{}", uuid::Uuid::new_v4()));
        let builder = &mut std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(builder, 0o700);
        builder.create(&directory).map_err(|e| e.to_string())?;
        let bridge = Self(directory);
        let path = bridge.0.join("codebuff-bridge.mjs");
        std::fs::write(&path, include_str!("codebuff-bridge.mjs")).map_err(|e| e.to_string())?;
        command.arg(path);
        Ok(bridge)
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn models() -> Vec<ModelInfo> {
    [
        ("base3", "Default", "Codebuff's default agent."),
        ("base3-lite", "Lite", "Fast, low-cost tier."),
        ("base2-max", "Max", "The most capable tier."),
        ("base2-plan", "Plan", "Planning agent used by plan approval mode."),
    ]
    .into_iter()
    .map(|(id, name, description)| ModelInfo {
        speed_tiers: Vec::new(),
        id: id.into(),
        name: name.into(),
        description: format!("{description} Runs through the @codebuff/sdk bridge."),
        reasoning_efforts: Vec::new(),
        default_reasoning_effort: None,
        context_window: None,
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_and_plan_mode_choose_the_run_agent() {
        let mut config = super::super::tests::config("codebuff");
        assert_eq!(agent(&config), "base3");
        config.model = "base3-lite".into();
        assert_eq!(agent(&config), "base3-lite");
        config.model = "default".into();
        config.mode = "plan".into();
        assert_eq!(agent(&config), "base2-plan", "plan approval overrides the preset");
        config.model = "base2-max".into();
        assert_eq!(agent(&config), "base2-plan");
        assert_eq!(
            run_frame("Hello", &config),
            json!({"type":"run","prompt":"Hello","agent":"base2-plan"})
        );
    }

    #[test]
    fn the_static_catalog_lists_only_the_documented_presets() {
        let models = models();
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["base3", "base3-lite", "base2-max", "base2-plan"]
        );
        assert_eq!(models[0].id, DEFAULT_AGENT);
        assert_eq!(models[3].id, PLAN_AGENT);
    }

    #[tokio::test]
    #[ignore = "requires node, the @codebuff/sdk and CODEBUFF_API_KEY"]
    async fn installed_codebuff_runs_a_turn_through_the_bridge() {
        let Some(node) = super::super::executable("codebuff") else {
            panic!("node is not on PATH");
        };
        let mut command = super::super::provider_command("codebuff", &node).unwrap();
        let _bridge = Bridge::configure(&mut command).unwrap();
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        super::super::write_json(
            &mut stdin,
            &json!({"type":"run","prompt":"Reply with exactly the word PANDA and nothing else.","agent":"base3"}),
        )
        .await
        .unwrap();
        let mut stdout = tokio::io::BufReader::new(child.stdout.take().unwrap());
        let (text, finished) = read_turn(&mut stdout).await;
        assert!(text.contains("PANDA"), "turn text was: {text}");
        assert!(finished, "the turn ends with a finish event");
        drop(stdin);
        let status = child.wait().await.unwrap();
        assert!(status.success(), "the bridge exits cleanly on EOF: {status}");
    }

    #[tokio::test]
    #[ignore = "requires node, the @codebuff/sdk and CODEBUFF_API_KEY"]
    async fn installed_codebuff_continues_a_conversation_in_one_process() {
        let Some(node) = super::super::executable("codebuff") else {
            panic!("node is not on PATH");
        };
        let mut command = super::super::provider_command("codebuff", &node).unwrap();
        let _bridge = Bridge::configure(&mut command).unwrap();
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        super::super::write_json(
            &mut stdin,
            &json!({"type":"run","prompt":"Remember the word BANANA. Reply with exactly OK.","agent":"base3"}),
        )
        .await
        .unwrap();
        let mut stdout = tokio::io::BufReader::new(child.stdout.take().unwrap());
        read_turn(&mut stdout).await;
        super::super::write_json(
            &mut stdin,
            &json!({"type":"run","prompt":"Which fruit did I ask you to remember? Reply with only its name.","agent":"base3"}),
        )
        .await
        .unwrap();
        let (text, finished) = read_turn(&mut stdout).await;
        assert!(text.contains("BANANA"), "second turn forgot the context: {text}");
        assert!(finished);
        drop(stdin);
        assert!(child.wait().await.unwrap().success());
    }

    /// Collects one turn's text and finish from the bridge's event lines.
    async fn read_turn(stdout: &mut tokio::io::BufReader<tokio::process::ChildStdout>) -> (String, bool) {
        use tokio::io::AsyncBufReadExt;
        let mut text = String::new();
        loop {
            let mut line = String::new();
            let count = stdout.read_line(&mut line).await.unwrap();
            if count == 0 {
                panic!("the bridge exited before finishing the turn");
            }
            let event: Value = serde_json::from_str(&line).unwrap();
            match event["type"].as_str().unwrap_or_default() {
                "text" => text.push_str(event["text"].as_str().unwrap_or_default()),
                "finish" => return (text, true),
                "error" => panic!("bridge error: {}", event["message"]),
                _ => {}
            }
        }
    }
}
