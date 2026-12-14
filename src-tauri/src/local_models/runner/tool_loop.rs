use super::*;

impl Turn<'_> {
    pub(super) fn requires_tool_approval(&self, name: &str, args: &Value) -> bool {
        if let Some(host) = self.host.filter(|host| host_specs(host).any(|spec| spec["name"] == name)) {
            return host_tool_protected(name, args, host, &self.config.mode);
        }
        matches!(Tool::parse(name), Some(Tool::Command | Tool::Write | Tool::Edit))
    }

    pub(super) async fn tool(
        &self,
        revision: &HostRevision,
        root: &Path,
        call: &Call,
        approvals: &mut mpsc::Receiver<(String, bool)>,
        connection: &hosts::Connection,
        max_output: usize,
    ) -> Result<String> {
        if let Some(error) = &call.rejection {
            return Ok(error.clone());
        }
        let mut args = match serde_json::from_str::<Value>(&call.arguments) {
            Ok(value) if value.is_object() => value,
            _ => return Ok("Tool arguments must be a JSON object.".into()),
        };
        if self.requires_tool_approval(&call.name, &args) {
            if let Err(error) = check_approval_arguments(&call.name, &args, connection) {
                return Ok(error);
            }
        }
        let mode = self.config.mode.as_str();
        let id = uuid::Uuid::new_v4().to_string();
        let preview = limit(&connection.redact(&args.to_string()), 4096);
        if let Some(host) = self
            .host
            .filter(|host| host_specs(host).any(|spec| spec["name"] == call.name))
        {
            let mut activity = Activity {
                turn: self,
                tool: ToolActivity {
                    id,
                    name: call.name.clone(),
                    status: "running".into(),
                    input: preview.clone(),
                    output: String::new(),
                    write_paths: None,
                },
            };
            activity.emit();
            let result = if let Some(reason) =
                providers::worker_tool_refusal(&self.config.session_id, &call.name)
            {
                Err(reason)
            } else {
                let protected = host_tool_protected(&call.name, &args, host, mode);
                if protected && matches!(mode, "plan" | "review") {
                    Err("This host action is unavailable in a read-only turn.".into())
                } else if protected && !self.can_ask() {
                    Err(format!("{} requires explicit user approval.", call.name))
                } else {
                    let mut approved_script = None;
                    let approved = if protected {
                        if let Err(error) =
                            bind_execution_target(self.state, &call.name, &mut args).await
                        {
                            return Ok(activity.complete(Err(error), connection, max_output));
                        }
                        let script = if call.name == "pandacode_run_project" {
                            match reviewed_run_script(root, self.state.app_data_dir()) {
                                Ok(script) => Some(script),
                                Err(error) => {
                                    return Ok(activity.complete(
                                        Err(error),
                                        connection,
                                        max_output,
                                    ))
                                }
                            }
                        } else {
                            None
                        };
                        let browser_app = self.state.monitor.app();
                        let document = if browser_needs_document(&call.name) {
                            let document = match browser_app {
                                Some(app) => crate::browser::approved_document(app, &self.config.session_id).await,
                                None => Err("Open a browser page in this task before approving this action.".into()),
                            };
                            match document {
                                Ok(document) => Some(document),
                                Err(error) => return Ok(activity.complete(Err(error), connection, max_output)),
                            }
                        } else {
                            None
                        };
                        let browser = document.as_ref().map(|document| document.url.clone())
                            .or_else(|| browser_target(self.state, &call.name));
                        let (prompt, payload) = match host_tool_approval(
                            &call.name,
                            &args,
                            root,
                            browser.as_deref(),
                            script.as_ref(),
                            connection,
                        ) {
                            Ok(approval) => approval,
                            Err(error) => {
                                return Ok(activity.complete(Err(error), connection, max_output))
                            }
                        };
                        let approved = self
                            .request_approval(
                                &prompt,
                                payload,
                                approvals,
                                crate::remote::orchestrate::approval_wait(&call.name)
                                    .unwrap_or(Duration::from_secs(300)),
                            )
                            .await;
                        revision.verify(self.state)?;
                        if approved {
                            let verified = if let Some(document) = &document {
                                crate::browser::check_approved_document(browser_app.expect("approved browser"), document)
                                    .map(|()| bind_browser_approval(&mut args, document))
                            } else if browser != browser_target(self.state, &call.name) {
                                Err("The browser page changed during approval.".into())
                            } else {
                                Ok(())
                            };
                            if let Err(error) = verified {
                                return Ok(activity.complete(Err(error), connection, max_output));
                            }
                        }
                        approved_script = script.filter(|_| approved);
                        approved
                    } else {
                        true
                    };
                    if approved {
                        revision.verify(self.state)?;
                        let pending_script = if let Some(reviewed) = approved_script {
                            let pending = self
                                .state
                                .approved_scripts
                                .begin(&self.config.session_id, reviewed.script);
                            match pending {
                                Ok(pending) => Some(pending),
                                Err(error) => {
                                    return Ok(activity.complete(
                                        Err(error),
                                        connection,
                                        max_output,
                                    ))
                                }
                            }
                        } else {
                            None
                        };
                        let bounded_note =
                            call.name == "pandacode_team_notes" && args["action"] == "get";
                        let paged = bounded_note
                            || matches!(
                                call.name.as_str(),
                                "pandacode_read_team_mailbox" | "pandacode_read_worker"
                            )
                            || (call.name == "pandacode_sub_workers" && args["action"] == "read");
                        let handle =
                            self.admitted(async { (host.handler)(call.name.clone(), args).await });
                        if paged {
                            let key = connection.key.clone();
                            let fits = Box::new(move |value: &Value| {
                                paged_result_fits(value, key.as_deref(), max_output)
                            });
                            let result = crate::architect::coordination::MAILBOX_FITS
                                .scope(fits, handle)
                                .await
                                .and_then(|value| {
                                    let key = connection.key.as_deref();
                                    let value = if bounded_note {
                                        fit_team_note(value, |value| {
                                            paged_result_fits(value, key, max_output)
                                        })?
                                    } else {
                                        value
                                    };
                                    if !paged_result_fits(&value, key, max_output) {
                                        return Err(
                                            "The context budget is too small to return this page."
                                                .into(),
                                        );
                                    }
                                    Ok(mailbox_content(value, key))
                                });
                            return Ok(activity.complete_redacted(
                                result.map_err(|error| connection.redact(&error)),
                                max_output,
                            ));
                        }
                        handle.await.map(|mut value| {
                            if let Some(pending) = &pending_script {
                                if let Some(id) = pending.finish_launch() {
                                    let preview_pending = value["previewPending"].as_bool().unwrap_or(false);
                                    value = json!({"started":true,"previewPending":preview_pending,"terminalId":id});
                                } else {
                                    value = json!({"started":false,"previewPending":false,"reused":true});
                                }
                            }
                            value.to_string()
                        })
                    } else {
                        Err("The host tool request was declined or timed out.".into())
                    }
                }
            };
            return Ok(activity.complete(result, connection, max_output));
        }
        let Some(tool) = Tool::parse(&call.name) else {
            return Ok("Unknown workspace tool.".into());
        };
        let app_data = match self.state.app_data_dir().canonicalize() {
            Ok(path) => path,
            Err(_) => return Ok("Could not verify the private app data directory.".into()),
        };
        let path = args["path"].as_str().unwrap_or_default();
        let target = match tool {
            Tool::Command => args["cwd"].as_str().unwrap_or("."),
            Tool::Grep if path.is_empty() => ".",
            _ => path,
        };
        if let Err(error) = tools::require_public_path(root, &app_data, target, tool == Tool::Write)
        {
            return Ok(error);
        }
        let command = if tool == Tool::Command {
            match tools::prepare_command(root, &args) {
                Ok((cwd, script))
                    if connection.redact(script) == script
                        && connection.redact(&cwd.to_string_lossy()) == cwd.to_string_lossy() =>
                {
                    Some((cwd, script))
                }
                Ok(_) => {
                    return Ok(
                        "Shell commands and working directories cannot contain credentials.".into(),
                    )
                }
                Err(error) => return Ok(error),
            }
        } else {
            None
        };
        let write_paths = match tool {
            Tool::Write | Tool::Edit => {
                let path = match tools::arg(&args, "path")
                    .and_then(|path| tools::workspace_path(root, path, tool == Tool::Write))
                {
                    Ok(path) => path,
                    Err(error) => return Ok(error),
                };
                let target = path.to_string_lossy();
                if connection.redact(&target) != target {
                    return Ok("File change rejected because its target contains credential-like text.".into());
                }
                Some(vec![target.into_owned()])
            }
            Tool::Command => Some(Vec::new()),
            _ => None,
        };
        let mut activity = Activity {
            turn: self,
            tool: ToolActivity {
                id,
                name: tool.report_name().into(),
                status: "running".into(),
                input: preview,
                output: String::new(),
                write_paths,
            },
        };
        activity.emit();
        let resolved_hint = activity
            .tool
            .write_paths
            .as_ref()
            .and_then(|paths| paths.first())
            .and_then(|absolute| Path::new(absolute).strip_prefix(root).ok())
            .map(|relative| relative.to_string_lossy().replace('\\', "/"));
        let approval_path = resolved_hint.as_deref().unwrap_or(path);
        let needs_approval = if mode == "auto" && matches!(tool, Tool::Write | Tool::Edit) {
            let root = root.to_owned();
            let private = app_data.clone();
            let path = approval_path.to_owned();
            crate::blocking(move || {
                Ok(tools::requires_approval(
                    &root, &private, "auto", tool, &path,
                ))
            })
            .await
            .unwrap_or(true)
        } else {
            tools::requires_approval(root, &app_data, mode, tool, approval_path)
        };
        let mut reviewed_file = None;
        let approved = if needs_approval {
            if !self.can_ask() {
                return Ok(activity.complete(
                    Err("This workspace tool requires explicit user approval.".into()),
                    connection,
                    max_output,
                ));
            }
            let (prompt, payload) = if let Some((cwd, script)) = command.as_ref() {
                command_approval(cwd, script)
            } else {
                let workspace = root.to_owned();
                let private = app_data.clone();
                let args = args.clone();
                let change = match crate::blocking(move || tools::review_file_change(&workspace, &private, tool, &args)).await {
                    Ok(change) => change,
                    Err(error) => return Ok(activity.complete(Err(error), connection, max_output)),
                };
                let approval = change.approval();
                let preview = approval.1["action"].as_str().unwrap_or_default();
                if connection.redact(&approval.0) != approval.0 || connection.redact(preview) != preview {
                    return Ok(activity.complete(
                        Err("File change rejected because credential redaction would alter the approval preview.".into()),
                        connection, max_output,
                    ));
                }
                reviewed_file = Some(change);
                approval
            };
            let approved = self.request_approval(&prompt, payload, approvals, Duration::from_secs(300)).await;
            revision.verify(self.state)?;
            approved
        } else {
            true
        };
        let result = if tool.mutates() && matches!(mode, "plan" | "review") {
            Err("This permission mode allows read-only tools.".into())
        } else if !approved {
            Err("The tool request was declined or timed out.".into())
        } else if let Some(change) = reviewed_file {
            self.admitted(async { change.apply(root, &app_data) }).await
        } else if let Some((cwd, script)) = command {
            if tools::prepare_command(root, &args).is_ok_and(|(current, _)| current == cwd) {
                revision.verify(self.state)?;
                self.admitted(tools::run_command(
                    root,
                    &app_data,
                    &cwd,
                    script,
                    connection.key.as_slice(),
                ))
                .await
            } else {
                Err("The command directory changed during approval.".into())
            }
        } else {
            revision.verify(self.state)?;
            self.admitted(tools::execute(
                root,
                &app_data,
                tool,
                &args,
                connection.key.as_slice(),
            ))
            .await
        };
        Ok(activity.complete(result, connection, max_output))
    }
}

pub(super) fn team_tool(name: &str) -> bool {
    crate::architect::team_tool(name)
        || matches!(name, "pandacode_worker_checkpoint" | "pandacode_checkpoint")
}

pub(super) fn host_tool_protected(name: &str, args: &Value, host: &ToolHost, mode: &str) -> bool {
    if host.approval_tools.contains(name)
        || matches!(
            name,
            "pandacode_run_project"
                | "pandacode_open_terminal"
                | "pandacode_open_browser"
                | "pandacode_preview_file"
                | "pandacode_jev_test"
                | "pandacode_read_browser"
                | "pandacode_capture_browser"
        )
        || [
            "pandacode_browser_",
            "pandacode_vm_",
            "pandacode_colab_",
            "pandacode_simulator_",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
    {
        return true;
    }
    if mode == "full" {
        return !team_tool(name)
            && !matches!(
                name,
                "pandacode_list_tasks"
                    | "pandacode_list_projects"
                    | "pandacode_code_search"
                    | "pandacode_list_schedules"
                    | "pandacode_list_moodboards"
                    | "pandacode_list_local_servers"
                    | "pandacode_list_subagents"
                    | "pandacode_list_queue"
                    | "pandacode_design_list"
                    | "pandacode_design_comments"
            );
    }
    name == "pandacode_team_notes" && !matches!(args["action"].as_str(), Some("get" | "list"))
}

pub(super) async fn bind_execution_target(
    state: &LocalModelsState,
    name: &str,
    args: &mut Value,
) -> Result<()> {
    use tauri::Manager;

    let action = args["action"].as_str().map(str::trim).unwrap_or_default();
    let explicit = |field| {
        args[field]
            .as_str()
            .is_some_and(|value| !value.trim().is_empty())
    };
    if name.starts_with("pandacode_vm_")
        && name != "pandacode_vm_list"
        && !(name == "pandacode_vm_manage" && action == "create")
        && !explicit("name")
    {
        let app = state
            .monitor
            .app()
            .ok_or("Name the VM to approve this action.")?;
        args["name"] = json!(app.state::<crate::vm::Vms>().resolve(None)?);
    } else if name.starts_with("pandacode_simulator_")
        && name != "pandacode_simulator_devices"
        && !explicit("udid")
    {
        let app = state
            .monitor
            .app()
            .ok_or("Supply the simulator UDID to approve this action.")?
            .clone();
        let booted = !matches!(action, "boot" | "shutdown" | "show");
        let udid = crate::blocking(move || {
            Ok(app
                .state::<crate::simulator::Simulators>()
                .resolve(None, booted)?
                .udid)
        })
        .await?;
        args["udid"] = json!(udid);
    }
    Ok(())
}

pub(super) fn browser_needs_document(name: &str) -> bool {
    matches!(name, "pandacode_read_browser" | "pandacode_browser_click" | "pandacode_browser_type")
}

pub(super) fn bind_browser_approval(args: &mut Value, approved: &crate::browser::ApprovedDocument) {
    args["expectedUrl"] = json!(approved.url);
    args["expectedDocumentGeneration"] = json!(approved.generation);
    args["expectedTaskId"] = json!(approved.task_id);
}

pub(super) fn browser_target(state: &LocalModelsState, name: &str) -> Option<String> {
    use tauri::Manager;
    if !matches!(name, "pandacode_read_browser" | "pandacode_capture_browser")
        && !name.starts_with("pandacode_browser_")
    {
        return None;
    }
    state
        .monitor
        .app()?
        .get_webview("browser-guest")?
        .url()
        .ok()
        .map(|url| url.to_string())
}

pub(super) struct ReviewedRunScript {
    pub(super) path: std::path::PathBuf,
    pub(super) content: String,
    pub(super) digest: String,
    pub(super) script: crate::run_script::ApprovedScript,
}

pub(super) fn reviewed_run_script(root: &Path, app_data: &Path) -> Result<ReviewedRunScript> {
    use crate::run_script::{script_text, FILE_NAME, MAX_SCRIPT};
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let root = root
        .canonicalize()
        .map_err(|_| "Workspace is unavailable.")?;
    let app_data = app_data
        .canonicalize()
        .map_err(|_| "Could not verify the private app data directory.")?;
    tools::require_public_path(&root, &app_data, FILE_NAME, false)?;
    let mut bytes = Vec::new();
    tools::open_text(&root, FILE_NAME)?
        .take(MAX_SCRIPT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read pandacode-run.sh.")?;
    let content = script_text(&bytes)?.to_owned();
    Ok(ReviewedRunScript {
        path: root.join(FILE_NAME),
        content,
        digest: format!("{:x}", Sha256::digest(&bytes)),
        script: crate::run_script::ApprovedScript::new(root, bytes)?,
    })
}

pub(super) fn host_tool_approval(
    name: &str,
    args: &Value,
    root: &Path,
    browser: Option<&str>,
    script: Option<&ReviewedRunScript>,
    connection: &hosts::Connection,
) -> Result<(String, Value)> {
    if let Some(script) = script {
        connection.check_executable_preview(&script.content)?;
        connection.check_executable_preview(&script.path.to_string_lossy())?;
    }
    check_approval_arguments(name, args, connection)?;
    let field = |key: &str| {
        args[key]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let target = match name {
        "pandacode_open_browser" => format!("Browser {}", field("url").unwrap_or("(missing URL)")),
        "pandacode_browser_action" => crate::browser::approval_target(field("action"), browser),
        name if matches!(name, "pandacode_read_browser" | "pandacode_capture_browser")
            || name.starts_with("pandacode_browser_") =>
        {
            format!("Browser {}", browser.unwrap_or("(visible page)"))
        }
        name if name.starts_with("pandacode_vm_") => {
            format!(
                "VM {}",
                field("name")
                    .or_else(|| field("provider"))
                    .or_else(|| field("image"))
                    .unwrap_or("(new VM)")
            )
        }
        name if name.starts_with("pandacode_simulator_") => {
            format!(
                "Simulator {}",
                field("udid").unwrap_or("(device inventory)")
            )
        }
        name if name.starts_with("pandacode_colab_") => "Colab session".into(),
        "pandacode_run_project" | "pandacode_open_terminal" | "pandacode_preview_file" => {
            format!("Host workspace {}", root.display())
        }
        _ => "PandaCode host".into(),
    };
    connection.check_executable_preview(&target)?;
    let warning = match name {
        "pandacode_run_project" => {
            "\nRuns pandacode-run.sh in an unrestricted terminal outside the shell sandbox."
        }
        "pandacode_open_terminal" => "\nOpens an unrestricted terminal outside the shell sandbox.",
        "pandacode_open_browser" | "pandacode_preview_file" => {
            "\nMay load active content or make network requests."
        }
        _ => "",
    };
    let mut shown = args.clone();
    let command = args["command"].as_str();
    if command.is_some() {
        if let Some(object) = shown.as_object_mut() {
            object.remove("command");
        }
    }
    let arguments = shown.to_string();
    let mut action = if let Some(command) = command {
        format!("Target: {target}{warning}\nCommand: {command}\nArguments: {arguments}")
    } else {
        format!("Target: {target}{warning}\nArguments: {arguments}")
    };
    let mut payload = json!({"toolName":name,"target":crate::local_models::unicode::escape_hidden_unicode(&target)});
    if let Some(script) = script {
        let path = script.path.to_string_lossy();
        let content = &script.content;
        action.push_str(&format!(
            "\nScript: {path}\nSHA-256: {}\n\n{content}",
            script.digest
        ));
        payload["path"] = json!(crate::local_models::unicode::escape_hidden_unicode(&path));
        payload["sha256"] = json!(script.digest);
    }
    let action = crate::local_models::unicode::escape_hidden_unicode(&action);
    let prompt = format!("Allow {name}?\n{action}");
    payload["action"] = json!(action);
    Ok((prompt, payload))
}

pub(super) fn host_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub(in crate::local_models) fn command_approval(cwd: &Path, script: &str) -> (String, Value) {
    let cwd = crate::local_models::unicode::escape_hidden_unicode(&cwd.to_string_lossy());
    let script = crate::local_models::unicode::escape_hidden_unicode(script);
    (
        format!("Allow local agent to run: {script}\ncwd: {cwd}"),
        json!({"toolName":Tool::Command.report_name(),"action":script,"cwd":cwd}),
    )
}

pub(super) struct Activity<'a> {
    pub(super) turn: &'a Turn<'a>,
    pub(super) tool: ToolActivity,
}

impl Activity<'_> {
    pub(super) fn complete(
        &mut self,
        result: Result<String>,
        connection: &hosts::Connection,
        budget: usize,
    ) -> String {
        self.complete_redacted(
            result
                .map(|output| connection.redact(&output))
                .map_err(|error| connection.redact(&error)),
            budget,
        )
    }

    pub(super) fn complete_redacted(&mut self, result: Result<String>, budget: usize) -> String {
        let (status, output) = match result {
            Ok(output) => ("completed", output),
            Err(error) => ("failed", error),
        };
        let output = limit(&output, budget);
        self.tool.status = status.into();
        self.tool.output.clone_from(&output);
        self.emit();
        output
    }

    pub(super) fn emit(&self) {
        let mut event = self.turn.event("tool", &self.tool.name, None);
        event.tool = Some(self.tool.clone());
        (self.turn.sink)(event);
    }
}

impl Drop for Activity<'_> {
    fn drop(&mut self) {
        if self.tool.status == "running" {
            self.tool.status = "failed".into();
            self.tool.output = "Stopped".into();
            self.emit();
        }
    }
}

pub(super) fn check_approval_arguments(name: &str, args: &Value, connection: &hosts::Connection) -> Result<()> {
    let validate = |text: &str| {
        if matches!(name, "write_file" | "edit_file") {
            connection.check_preview_redaction(text)
        } else {
            connection.check_executable_preview(text)
        }
    };
    fn check(value: &Value, validate: &impl Fn(&str) -> Result<()>) -> Result<()> {
        match value {
            Value::String(text) => validate(text),
            Value::Array(values) => values.iter().try_for_each(|value| check(value, validate)),
            Value::Object(fields) => fields.iter().try_for_each(|(field, value)| {
                validate(field)?;
                check(value, validate)
            }),
            _ => Ok(()),
        }
    }

    check(args, &validate).and_then(|()| validate(&args.to_string()))
        .map_err(|error| {
            if matches!(name, "write_file" | "edit_file") {
                "File change rejected because credential redaction would alter the target or text.".into()
            } else {
                error
            }
        })
}
