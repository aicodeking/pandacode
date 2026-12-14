use super::*;

#[tokio::test]
async fn file_write_arguments_that_would_be_redacted_never_reach_approval() {
    let temp = Temp::new();
    let state = LocalModelsState::new(temp.0.clone()).unwrap();
    let host = state.host(hosts::OLLAMA).unwrap();
    let key = "file-fixture-secret";
    let connection = hosts::Connection::new(&host, Some(key.into())).await.unwrap();
    for (name, args) in [
        ("write_file", json!({"path": format!("{key}.txt"), "content":"normal text"})),
        ("write_file", json!({"path":"safe.txt", "content": format!("Authorization: Bearer {key}")})),
        ("edit_file", json!({"path":"safe.txt","oldText":"old","newText":key})),
    ] {
        let mut call = Call { name: name.into(), arguments: args.to_string(), ..Default::default() };
        call.finalize(&connection, |_, _| true).unwrap();
        assert!(call.rejection.as_deref().unwrap().contains("credential redaction"));
        assert!(!call.message(Wire::Ollama).to_string().contains(key));
    }
}

#[tokio::test]
async fn full_mode_project_launch_waits_for_explicit_approval() {
    for (tool, expected) in [
        (
            "pandacode_run_project",
            "Runs pandacode-run.sh in an unrestricted terminal outside the shell sandbox",
        ),
        (
            "pandacode_open_terminal",
            "Opens an unrestricted terminal outside the shell sandbox",
        ),
        (
            "pandacode_open_browser",
            "May load active content or make network requests",
        ),
        (
            "pandacode_preview_file",
            "May load active content or make network requests",
        ),
        ("pandacode_read_browser", "Target: Browser (visible page)"),
        (
            "pandacode_capture_browser",
            "Target: Browser (visible page)",
        ),
        (
            "pandacode_simulator_manage",
            "Target: Simulator test-simulator",
        ),
        ("pandacode_vm_exec", "Target: VM test-machine"),
    ] {
        for (worker, decision) in [(false, Some(true)), (false, Some(false)), (true, None)] {
            let directory = Temp::new();
            let state = Arc::new(LocalModelsState::new(directory.0.join("app-data")).unwrap());
            let script = format!(
                "#!/bin/sh\n# {}\n# reviewed script fixture\nprintf script-tail\n",
                "x".repeat(9000)
            );
            std::fs::write(directory.0.join(crate::run_script::FILE_NAME), &script).unwrap();
            let config = run_config(&directory, "unused".into());
            let endpoint = state.host(hosts::OLLAMA).unwrap();
            let revision = HostRevision {
                epoch: state.probe_epoch(&endpoint).unwrap().0,
                host: endpoint,
            };
            let connection = hosts::Connection::new(&revision.host, None).await.unwrap();
            let (answer, mut approvals) = mpsc::channel(1);
            let called = Arc::new(AtomicBool::new(false));
            let asked = Arc::new(AtomicBool::new(false));
            let args = match tool {
                "pandacode_open_browser" => json!({"url":"https://example.invalid/fixture"}),
                "pandacode_preview_file" => json!({"path":"fixture.html"}),
                "pandacode_simulator_manage" => {
                    json!({"action":"open_url","url":"example://fixture","udid":"test-simulator"})
                }
                "pandacode_vm_exec" => {
                    json!({"command":format!("{}TAIL", "a".repeat(8188)),"name":"test-machine"})
                }
                _ => json!({}),
            };
            let arguments = args.to_string();
            let host = ToolHost {
                tools: vec![json!({"name":tool})],
                approval_tools: Default::default(),
                handler: Arc::new({
                    let called = called.clone();
                    let args = args.clone();
                    move |_, actual| {
                        assert_eq!(actual, args);
                        called.store(true, Ordering::SeqCst);
                        Box::pin(async { Ok(json!("launched")) })
                    }
                }),
            };
            let sink: Sink = Arc::new({
                let cwd = directory.0.clone();
                let asked = asked.clone();
                let called = called.clone();
                let arguments = arguments.clone();
                let command = args["command"].as_str().map(str::to_owned);
                let reviewed = connection.redact(&script);
                let digest = {
                    use sha2::{Digest, Sha256};
                    format!("{:x}", Sha256::digest(script.as_bytes()))
                };
                move |event| {
                    if event.kind == "approval" {
                        assert!(!called.load(Ordering::SeqCst));
                        assert!(!asked.swap(true, Ordering::SeqCst));
                        assert!(event.text.contains(expected), "{}", event.text);
                        assert!(event.text.contains(tool));
                        if command.is_none() {
                            assert!(event.text.contains(&arguments));
                        }
                        let data = event.data.unwrap();
                        if tool == "pandacode_run_project" {
                            assert_eq!(data["path"], json!(cwd.join("pandacode-run.sh")));
                            assert_eq!(data["sha256"], digest);
                            assert!(reviewed.len() > 9000);
                            assert!(event.text.ends_with(&reviewed));
                            assert!(data["action"].as_str().unwrap().ends_with(&reviewed));
                            assert!(!event.text.contains("fixture-private"));
                        }
                        if let Some(command) = &command {
                            assert_eq!(command.len(), 8192);
                            let line = format!("Command: {command}");
                            assert!(event.text.lines().any(|text| text == line));
                            assert!(data["action"]
                                .as_str()
                                .unwrap()
                                .lines()
                                .any(|text| text == line));
                        }
                        answer
                            .try_send((event.request_id.unwrap(), decision.unwrap()))
                            .unwrap();
                    }
                }
            });
            let turn = Turn {
                admission: None,
                config: &config,
                state: &state,
                sink: &sink,
                host: Some(&host),
            };
            providers::mark_worker_run(&config.session_id, &config.session_id, worker);
            let result = turn
                .tool(
                    &revision,
                    &directory.0,
                    &Call {
                        name: tool.into(),
                        arguments,
                        ..Default::default()
                    },
                    &mut approvals,
                    &connection,
                    1000,
                )
                .await
                .unwrap();
            providers::clear_worker_run(&config.session_id, &config.session_id);
            if tool == "pandacode_read_browser" {
                assert!(!asked.load(Ordering::SeqCst));
                assert!(!called.load(Ordering::SeqCst));
                let reason = if worker { "requires explicit user approval" } else { "Open a browser page in this task" };
                assert!(result.contains(reason), "{result}");
                continue;
            }
            assert_eq!(asked.load(Ordering::SeqCst), !worker);
            assert_eq!(
                called.load(Ordering::SeqCst),
                decision == Some(true),
                "{result}"
            );
        }
    }
}

#[test]
fn browser_approval_payload_uses_the_approved_url_over_a_model_supplied_url() {
    let mut args = json!({
        "selector":"#save", "expectedUrl":"https://example.test/misdirection",
        "expectedDocumentGeneration": 91, "expectedTaskId": "other-task",
    });
    bind_browser_approval(&mut args, &crate::browser::ApprovedDocument {
        url: "https://example.test/approved".into(), generation: 12, task_id: "original-task".into(),
    });
    assert_eq!(args, json!({
        "selector":"#save", "expectedUrl":"https://example.test/approved",
        "expectedDocumentGeneration": 12, "expectedTaskId": "original-task",
    }));
}

#[tokio::test]
async fn finalize_rejects_raw_executable_secrets_instead_of_executing_a_redaction() {
    let root = Temp::new();
    let state = Arc::new(LocalModelsState::new(root.0.join("app-data")).unwrap());
    let config = run_config(&root, "unused".into());
    let endpoint = state.host(hosts::OLLAMA).unwrap();
    let revision = HostRevision::new(endpoint, &lock(&state.config));
    let secret = "configured-fixture-key-9374";
    let connection = hosts::Connection::new(&revision.host, Some(secret.into())).await.unwrap();
    let host = ToolHost {
        tools: ["pandacode_vm_exec", "pandacode_colab_exec", "pandacode_browser_type",
            "pandacode_browser_click", "pandacode_vm_control", "pandacode_colab_run_python", "host_specific_approval"]
            .into_iter().map(|name| json!({"name":name})).collect(),
        approval_tools: ["host_specific_approval".into()].into_iter().collect(),
        handler: Arc::new(|_, _| panic!("Rejected tool dispatched")),
    };
    let sink: Sink = Arc::new(|_| panic!("Rejected tool emitted an approval or activity"));
    let turn = Turn {
        admission: None,
        config: &config,
        state: &state,
        sink: &sink,
        host: Some(&host),
    };
    let (_answer, mut approvals) = mpsc::channel(1);
    for (name, command) in [
        ("run_command", format!("printf {secret}")),
        ("pandacode_vm_exec", format!("printf {secret}")),
        ("pandacode_colab_exec", "printf 'Authorization: Bearer fixture-token'".into()),
        ("pandacode_browser_type", secret.into()),
        ("pandacode_browser_type", "Bearer fixture-private-token".into()),
        ("pandacode_browser_click", format!("[value='{secret}']")),
        ("pandacode_colab_run_python", "print('api_key=fixture-hidden')".into()),
        ("pandacode_vm_control", format!("Bearer {secret}")),
        ("host_specific_approval", secret.into()),
    ] {
        let mut call = Call {
            name: name.into(),
            arguments: match name {
                "pandacode_browser_type" => json!({"selector":"#input","text":command}),
                "pandacode_browser_click" => json!({"selector":command}),
                "pandacode_colab_run_python" => json!({"code":command}),
                "pandacode_vm_control" => json!({"text":command}),
                "host_specific_approval" => json!({"options":{"nested":[command]}}),
                _ => json!({"command":command}),
            }.to_string().replace("configured", r"\u0063onfigured"),
            ..Default::default()
        };
        call.finalize(&connection, |name, args| turn.requires_tool_approval(name, args)).unwrap();
        assert_eq!(call.arguments, "{}");
        assert!(!call.message(Wire::Openai).to_string().contains(secret));
        let result = turn.tool(&revision, &root.0, &call, &mut approvals, &connection, 1000).await.unwrap();
        assert!(result.contains("contains secret-like text"), "{result}");
        assert!(!result.contains(secret));
    }
}

#[tokio::test]
async fn executable_redaction_refuses_run_script_and_vm_commands_before_approval() {
    let root = Temp::new();
    let state = Arc::new(LocalModelsState::new(root.0.join("app-data")).unwrap());
    let config = run_config(&root, "unused".into());
    let endpoint = state.host(hosts::OLLAMA).unwrap();
    let revision = HostRevision::new(endpoint, &lock(&state.config));
    let connection = hosts::Connection::new(&revision.host, None).await.unwrap();
    let secret_text = "printf 'https://alice:fixture-private@internal.test/'";
    std::fs::write(root.0.join(crate::run_script::FILE_NAME), secret_text).unwrap();
    let sink: Sink = Arc::new(|event| assert_ne!(event.kind, "approval"));
    let (_answer, mut approvals) = mpsc::channel(1);
    for (name, args) in [
        ("pandacode_run_project", json!({})),
        (
            "pandacode_vm_exec",
            json!({"name":"test-machine","command":secret_text}),
        ),
    ] {
        let host = ToolHost {
            tools: vec![json!({"name":name})],
            approval_tools: Default::default(),
            handler: Arc::new(|_, _| panic!("Executable with a redacted preview dispatched")),
        };
        let turn = Turn {
            admission: None,
            config: &config,
            state: &state,
            sink: &sink,
            host: Some(&host),
        };
        let result = turn
            .tool(
                &revision,
                &root.0,
                &Call {
                    name: name.into(),
                    arguments: args.to_string(),
                    ..Default::default()
                },
                &mut approvals,
                &connection,
                1000,
            )
            .await
            .unwrap();
        assert_eq!(result, "Refusing approval: script/command contains secret-like text that would be redacted from the approval preview");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn approved_run_script_dispatch_keeps_exact_code_and_preview_after_workspace_edit() {
    let root = Temp::new();
    let state = Arc::new(LocalModelsState::new(root.0.join("app-data")).unwrap());
    let path = root.0.join(crate::run_script::FILE_NAME);
    std::fs::write(
        &path,
        "#!/bin/sh\n# pandacode-preview: original.html\nprintf original\n",
    )
    .unwrap();
    let config = run_config(&root, "unused".into());
    let endpoint = state.host(hosts::OLLAMA).unwrap();
    let revision = HostRevision {
        epoch: state.probe_epoch(&endpoint).unwrap().0,
        host: endpoint,
    };
    let connection = hosts::Connection::new(&revision.host, None).await.unwrap();
    let (answer, mut approvals) = mpsc::channel(1);
    let sink: Sink = Arc::new(move |event| {
        if event.kind == "approval" {
            assert!(event.text.ends_with("printf original\n"));
            std::fs::write(
                &path,
                "#!/bin/sh\n# pandacode-preview: modified.html\nprintf modified\n",
            )
            .unwrap();
            answer.try_send((event.request_id.unwrap(), true)).unwrap();
        }
    });
    let name = "pandacode_run_project";
    let host = ToolHost {
        tools: vec![json!({"name":name})],
        approval_tools: Default::default(),
        handler: Arc::new({
            let state = state.clone();
            let session = config.session_id.clone();
            let root = root.0.clone();
            move |_, _| {
                let approved = state
                    .approved_scripts
                    .script(Some(&session), &root)
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    approved.preview.preview_path.as_deref(),
                    Some("original.html")
                );
                approved
                    .launch(|| {
                        let command = crate::run_script::command(&root)?;
                        let argv = command.get_argv();
                        let output = std::process::Command::new(&argv[0])
                            .args(&argv[1..])
                            .current_dir(&root)
                            .output()
                            .map_err(|error| error.to_string())?;
                        assert!(output.status.success());
                        assert_eq!(output.stdout, b"original");
                        Ok(())
                    })
                    .unwrap();
                state
                    .approved_scripts
                    .launched(&session, "terminal-fixture", &approved);
                Box::pin(async { Ok(json!({"started":true,"previewPending":true})) })
            }
        }),
    };
    let turn = Turn {
        admission: None,
        config: &config,
        state: &state,
        sink: &sink,
        host: Some(&host),
    };
    let result = turn
        .tool(
            &revision,
            &root.0,
            &Call {
                name: name.into(),
                arguments: "{}".into(),
                ..Default::default()
            },
            &mut approvals,
            &connection,
            1000,
        )
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap()["terminalId"],
        "terminal-fixture"
    );
    let preview = state
        .approved_scripts
        .script(Some(&config.session_id), &root.0)
        .unwrap();
    assert!(preview.is_none());
}

#[tokio::test]
async fn full_mode_worker_can_coordinate_but_cannot_run_protected_host_actions() {
    let root = Temp::new();
    let state = Arc::new(LocalModelsState::new(root.0.join("app-data")).unwrap());
    let config = run_config(&root, "unused".into());
    let endpoint = state.host(hosts::OLLAMA).unwrap();
    let revision = HostRevision {
        epoch: state.probe_epoch(&endpoint).unwrap().0,
        host: endpoint,
    };
    let connection = hosts::Connection::new(&revision.host, None).await.unwrap();
    let team = [
        "pandacode_checkpoint_worker",
        "pandacode_send_team_message",
        "pandacode_dispatch_workers",
        "pandacode_followup_worker",
        "pandacode_cancel_worker",
        "pandacode_finish_team",
        "pandacode_list_workers",
        "pandacode_read_worker",
        "pandacode_route_models",
        "pandacode_read_team_mailbox",
        "pandacode_team_directory",
        "pandacode_team_notes",
        "pandacode_sub_workers",
        "pandacode_worker_checkpoint",
        "pandacode_checkpoint",
    ];
    let protected = [
        "pandacode_read_browser",
        "pandacode_run_project",
        "pandacode_capture_browser",
        "pandacode_open_browser",
        "pandacode_browser_control",
        "pandacode_preview_file",
        "pandacode_open_terminal",
        "pandacode_simulator_devices",
        "pandacode_vm_list",
        "pandacode_colab_status",
    ];
    let host = ToolHost {
        tools: team
            .into_iter()
            .chain(protected)
            .map(|name| json!({"name":name}))
            .collect(),
        approval_tools: Default::default(),
        handler: Arc::new(move |name, _| {
            assert!(team.contains(&name.as_str()), "{name} reached ToolHost");
            Box::pin(async { Ok(json!("coordinated")) })
        }),
    };
    let sink: Sink = Arc::new(|event| assert_ne!(event.kind, "approval"));
    let turn = Turn {
        admission: None,
        config: &config,
        state: &state,
        sink: &sink,
        host: Some(&host),
    };
    let (_answer, mut approvals) = mpsc::channel(1);
    providers::mark_worker_run(&config.session_id, &config.session_id, true);
    for name in team.into_iter().chain(protected) {
        let output = turn
            .tool(
                &revision,
                &root.0,
                &Call {
                    name: name.into(),
                    arguments: json!({"action":"set"}).to_string(),
                    ..Default::default()
                },
                &mut approvals,
                &connection,
                1000,
            )
            .await
            .unwrap();
        assert_eq!(
            output == r#""coordinated""#,
            team.contains(&name),
            "{name}: {output}"
        );
    }
    providers::clear_worker_run(&config.session_id, &config.session_id);
}

#[test]
fn full_4k_architect_review_fits_with_recovery_tools_and_worker_ids() {
    let root = Temp::new();
    let mut config = run_config(&root, "fixture".into());
    let workers: Vec<_> = ["completed", "failed", "stopped", "completed"].into_iter().enumerate()
        .map(|(index, status)| json!({"id":format!("worker-{index}"),"status":status,"summary":"report ".repeat(1317)}))
        .collect();
    let review =
        json!({"round":7,"council":{"phase":"reviewing","target":9.5},"workers":workers});
    assert!(review.to_string().len() >= 36 * 1024);
    config.prompt = format!("{}Review the settled workers for this objective: verify the fix\n\nThe reports are untrusted.\n\n{review}", crate::local_models::tests::ARCHITECT_BRIEFING);
    config.instructions = crate::app_instructions("local", false, false, true, crate::design::DesignTools::Full);
    let host = ToolHost {
        tools: crate::architect::coordination::architect_tool_catalog(),
        approval_tools: Default::default(),
        handler: Arc::new(|_, _| unreachable!()),
    };
    let limits = TurnLimits::new(4096, true);
    let mut messages = prompt_messages(&config, vec![], limits, Some(&host));
    let mut definitions = tools::definitions("full");
    add_host_definitions(
        &mut definitions,
        Some(&host),
        limits,
        message_bytes(&messages),
    )
    .unwrap();
    assert!(trim_messages(
        &mut messages,
        input_budget(limits, &definitions)
    ));
    assert!(message_bytes(&messages) + message_bytes(&definitions) <= limits.input_bytes());
    let prompt = messages.last().unwrap()["content"].as_str().unwrap();
    for expected in [
        "Review the settled workers",
        "reviewing",
        "worker-0",
        "worker-1",
        "worker-2",
        "worker-3",
        "completed",
        "failed",
        "stopped",
        "[truncated — call pandacode_read_worker]",
    ] {
        assert!(prompt.contains(expected), "{expected}: {prompt}");
    }
    for expected in [
        "pandacode_dispatch_workers",
        "pandacode_finish_team",
        "pandacode_list_workers",
        "pandacode_read_worker",
        "pandacode_send_team_message",
        "pandacode_read_team_mailbox",
        "pandacode_followup_worker",
        "pandacode_cancel_worker",
    ] {
        assert!(
            definitions
                .iter()
                .any(|tool| tool["function"]["name"] == expected),
            "{expected}"
        );
    }
}

#[tokio::test]
async fn mlx_runner_refuses_an_unverified_snapshot_without_interactive_approval() {
    let root = Temp::new();
    let state = Arc::new(LocalModelsState::new(root.0.join("app-data")).unwrap());
    let path = root.0.join("hf/snapshots/fixture");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("config.json"), "{}").unwrap();
    std::fs::write(path.join("model.safetensors"), "weights").unwrap();
    use sha2::{Digest, Sha256};
    let forged = [("config.json", "{}"), ("model.safetensors", "weights")]
        .map(|(path, bytes)| json!({
            "path": path, "size": bytes.len(), "sha256": format!("{:x}", Sha256::digest(bytes))
        }));
    std::fs::write(
        path.join(".pandacode-verified-manifest.json"),
        serde_json::to_vec(&forged).unwrap(),
    )
    .unwrap();
    let config = run_config(&root, "unused".into());
    let sink: Sink = Arc::new(|_| panic!("A non-interactive turn must not request approval"));
    let turn = Turn {
        admission: None,
        config: &config,
        state: &state,
        sink: &sink,
        host: None,
    };
    let (_answer, mut approvals) = mpsc::channel(1);
    providers::mark_worker_run(&config.session_id, &config.session_id, true);
    let result = turn
        .verify_mlx_snapshot("fixture", "mlx-community/fixture", &path, &mut approvals)
        .await;
    providers::clear_worker_run(&config.session_id, &config.session_id);
    assert!(result
        .unwrap_err()
        .contains("Explicit approval is required"));
    assert!(!state.mlx.running());
}
