//! A stdio harness launch: its tools and bridge, the wait for the session's previous process,
//! the spawn, the protocol loop over the harness's stdout, and how the process is finished.

use super::*;

/// Whether a clean run's process may exit in the background. A managed team worker finishes
/// synchronously, like a cloud run: its process group (a background build, say) must be gone
/// before `architect::completed` hands the checkout to the lead's review. `run_inner` also
/// honors the `background-reap-off` marker (`exit::background_reap_enabled_off_runtime`).
pub(super) fn reaps_in_background(worker: Option<WorkerTrim>) -> bool {
    worker.is_none()
}

/// What a launch knows beyond its command: whether a clean run's process may exit in the
/// background (`exit::reap`).
pub(super) struct Launch {
    pub(super) reap_in_background: bool,
}

/// A cloud run's launch: its process is finished before the run returns.
pub(super) fn cloud_launch() -> Launch {
    Launch { reap_in_background: false }
}

/// Errors carry no relay key redaction here: `run_inner` redacts every error of the run once.
pub(super) async fn run_process_launch(
    config: RunConfig,
    sink: Sink,
    mut input: UnboundedReceiver<RunInput>,
    mut command: Command,
    image_blocks: Vec<Value>,
    host: Option<ToolHost>,
    Launch { reap_in_background }: Launch,
) -> Result<(), String> {
    let mcp_tool_names: HashSet<String> = {
        host.as_ref()
            .into_iter()
            .flat_map(|host| host.tools.iter())
            .filter_map(|spec| spec["name"].as_str())
            .filter(|name| config.provider != "codex" || per_run_mcp_tool(name))
            .flat_map(|name| [name.into(), format!("mcp__pandacode_architect__{name}")])
            .collect()
    };
    // A warm agent started after the task's last turn: same launch, tools already listed.
    let mut spare = warm::adopt_for_launch(&config, host.as_ref()).await;
    let (host, mcp) = launch_tools::start_run_tools(&config, &sink, host, &mut spare).await?;
    // Known only now: a cloud run does not list explore, and a bind can fail. Either way the
    // allow rule must not cover a same-named tool on a user's own server.
    // Scan OpenCode agents off the runtime before `command.current_dir(&config.cwd)` is set.
    let opencode_agents = if !opencode_allowed(&config.provider, mcp.is_some(), &mcp_tool_names).is_empty() {
        let cwd = config.cwd.clone();
        let env = opencode_environment(&command);
        Some(crate::blocking(move || {
            let cwd = (!cwd.as_os_str().is_empty()).then_some(cwd.as_path());
            Ok(crate::skill_manager::opencode_all_agents_with_env(cwd, &env))
        }).await?)
    } else {
        None
    };
    allow_opencode_tools(
        &mut command,
        &config,
        mcp.is_some(),
        &mcp_tool_names,
        opencode_agents.as_ref(),
    );
    // Colab's MCP for local runs when the user turned it on; empty otherwise.
    let stdio = {
        let session_id = config.session_id.clone();
        crate::blocking(move || Ok(mcp_host::stdio_servers(&session_id))).await?
    };
    let _pi_bridge = if matches!(config.provider.as_str(), "pi" | "omp") {
        Some(pi::Bridge::configure(&mut command, &config.mode, mcp.as_ref())?)
    } else { None };
    let mut early = VecDeque::new();
    let cline_settings = if config.provider == "cline"
        && (mcp.is_some() || !stdio.is_empty())
        && !crate::cloud_agents::transport::is_cloud(&config.session_id)
    {
        match cline::mcp_settings(&mut command, mcp.as_ref().map(mcp_host::Server::kimi_config).as_ref(), &stdio) {
            Ok(folder) => Some(folder),
            Err(error) if mcp.as_ref().is_some_and(mcp_host::Server::required) => return Err(error),
            Err(_) => None,
        }
    } else {
        None
    };
    let local = !crate::cloud_agents::transport::is_cloud(&config.session_id);
    let lingers = config.provider == "antigravity" && local;
    if local {
        // Signalled before the wait, so a Stop drops only the wait: the old agent still closes
        // and its own task reaps it.
        let end = lingering_ended(signal_lingering(&config.session_id, None));
        if !wait_before_spawn(end, &mut input, &mut early, mcp.as_ref(), &sink, &config.session_id).await {
            return Ok(());
        }
    }
    let mut agent_temp = None;
    let (mut child, mut group) = if let Some(spare) = spare {
        reached_harness();
        spare.into_parts_for_launch().await
    } else {
        if lingers {
            agent_temp = AgentTemp::redirect(&mut command);
            let gate = antigravity_spawn_gate();
            if !wait_before_spawn(gate, &mut input, &mut early, mcp.as_ref(), &sink, &config.session_id).await {
                return Ok(());
            }
        }
        if claude_family(&config.provider) {
            if let Some(servers) = mcp_host::claude_mcp_config(mcp.as_ref().map(mcp_host::Server::claude_config), &stdio) {
                command.args(["--mcp-config", &servers.to_string()]);
            }
        }
        command
            .current_dir(&config.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        // Stop is serviced while the previous process of the session is still exiting.
        // `biased`: a finished exit wins over input that is also ready, and a closed input
        // never ends the launch (only an explicit Stop does).
        let exited = tokio::select! {
            biased;
            exited = await_exit(&config.session_id) => exited,
            () = stop_requested(&mut input, &mut early) => {
                stop_taken();
                if let Some(server) = &mcp { server.stop(); }
                // The protocol does not exist yet, so the same status event is built directly.
                sink(status_event(&config.session_id, STOPPING_STATUS));
                return Ok(());
            }
        };
        // A failed exit wait is PandaCode's own shutdown cap, not the harness's failure.
        exited?;
        reached_harness();
        let child = command
            .spawn()
            .map_err(|e| format!("Could not start {}: {e}", config.provider))?;
        let group = ProcessGroup::register(child.id());
        (child, group)
    };
    // The process exists but cannot be driven: register its exit so the next same-session
    // launch waits for it instead of resuming beside it.
    let (mut stdin, mut stdout, stderr) = match (child.stdin.take(), child.stdout.take(), child.stderr.take()) {
        (Some(stdin), Some(stdout), Some(stderr)) => (stdin, stdout, stderr),
        _ => {
            exit::retire_parts_in_cwd(&config.session_id, child, group, mcp, Some(external_path(&config.cwd)));
            return Err("Provider stdio unavailable".into());
        }
    };
    let mut stderr_task = StderrReader(tokio::spawn(read_stderr(stderr)));
    let mut protocol = Protocol::new(config);
    if crate::cloud_agents::transport::is_cloud(&protocol.config.session_id) {
        protocol.claude_over_cloud();
    }
    protocol.image_blocks = image_blocks;
    protocol.host = host;
    // Cline already has the server from its settings file, not from `session/new`.
    // ZCode's entry rides `session/create` instead, and names session isolation
    // plus always-load so the tools reach the model.
    protocol.mcp_server = mcp.as_ref().filter(|_| cline_settings.is_none()).map(|server| {
        if protocol.config.provider == "zcode" {
            server.zcode_config()
        } else {
            server.kimi_config()
        }
    });
    protocol.extra_mcp_servers = launch_tools::extra_mcp_servers(&protocol.config.provider, cline_settings.is_some(), &stdio);
    protocol.mcp_required = mcp.as_ref().is_some_and(mcp_host::Server::required);
    protocol.codex_mcp_servers = if protocol.config.provider == "codex" {
        mcp_host::codex_mcp_servers(mcp.as_ref().map(mcp_host::Server::codex_config), &stdio)
    } else {
        None
    };
    // An optional bridge can fail to bind. In that case no local MCP tool is
    // registered, so a same-named user server must retain normal approvals.
    protocol.mcp_tool_names = if mcp.is_some() { mcp_tool_names } else { HashSet::new() };
    protocol.refused_tools = run_refused();
    let mut jobs = tokio::task::JoinSet::new();
    let mut queued = VecDeque::new();
    let mut bytes = Vec::new();
    let mut buf = [0u8; 8192];
    let mut stopped = false;
    let mut input_open = true;
    let started = tokio::time::Instant::now();
    let step_limit = startup_step();
    let mut deadline = startup_deadline(started, started, step_limit);
    let mut answered = false;
    let mut stray_stdout: usize = 0;
    let mut stray_notes: Vec<String> = Vec::new();
    let mut terminal_limit_error = None;
    let result=async {
        write_json(&mut stdin,&protocol.initial()).await?;
        if protocol.config.provider == "antigravity" {
            sink(protocol.event("status", "Waiting for Antigravity startup", None));
        }
        loop {
            tokio::select! {
                action=next_input(&mut early,&mut input),if input_open && !stopped=>{
                    match action {
                        Some(RunInput::Goal{request,reply})=>{let step=protocol.goal_control(request,reply);if apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued).await? {return Ok(());}},
                        Some(RunInput::CodexRequest{method,params,reply})=>{let step=protocol.codex_control(method,params,reply);apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued).await?;},
                        Some(RunInput::Steer{id,text,reply})=>{let step=protocol.steer(id,text,reply);apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued).await?;},
                        Some(RunInput::Approval{request_id,approved})=>{let mcp_approved=approved&&protocol.install.is_none(); if !mcp.as_ref().is_some_and(|server|server.approve(&request_id,mcp_approved)) {let step=protocol.approval_step(&request_id,approved); apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued).await?;}},
                        Some(RunInput::UserInput{request_id,response,reply})=>{
                            match if protocol.config.provider=="muse" {protocol.muse_user_input(&request_id,response)} else {protocol.user_input(&request_id,response)} {
                                Ok(step)=>{let result=apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued).await.map(|_|());if let Some(reply)=reply {let _=reply.send(result.clone());}result?;},
                                Err(error)=>{if let Some(reply)=reply {let _=reply.send(Err(error));}},
                            }
                        },
                        Some(RunInput::Stop)|None=>{
                            if let Some(server) = &mcp { server.stop(); }
                            if let Some(step)=protocol.stop_goal() {
                                input_open=false;
                                stop_taken();sink(protocol.event("status",PAUSING_GOAL_STATUS,None));
                                jobs.abort_all(); queued.clear();
                                let cancel=protocol.cancel_requests();
                                apply_step(&mut protocol,cancel,&sink,&mut stdin,&mut jobs,&mut queued).await?;
                                if apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued).await? {return Ok(());}
                                continue;
                            }
                            input_open=false;stopped=true;stop_taken();sink(protocol.event("status",STOPPING_STATUS,None));
                            jobs.abort_all(); queued.clear();
                            let step=protocol.cancel_requests();
                            let _=tokio::time::timeout(Duration::from_millis(500),apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued)).await;
                            let _=tokio::time::timeout(Duration::from_millis(500),write_json(&mut stdin,&protocol.cancel())).await;
                            // No session/prompt is in flight, so an id==3 reply will never arrive.
                            if acp::stop_before_prompt_returns(&protocol.config.provider, protocol.phase) {
                                return Ok(());
                            }
                            deadline=tokio::time::Instant::now()+Duration::from_secs(3);
                        },
                    }
                },
                completed=jobs.join_next(),if !jobs.is_empty() && !stopped=>{
                    let (id,response)=completed.ok_or("Host tool task disappeared")?.map_err(|_|"Host tool task failed")?;
                    if protocol.host.as_mut().is_some_and(|host|host.finish(&id)) {
                        host_tools::write_response(&mut stdin,&response).await?;
                    }
                    apply_step(&mut protocol,Step::default(),&sink,&mut stdin,&mut jobs,&mut queued).await?;
                },
                _=tokio::time::sleep_until(deadline),if stopped || protocol.phase==0=>{
                    if stopped{break Ok(());}break Err(startup_timeout_error(started.elapsed(),answered));
                },
                _=tokio::time::sleep_until(protocol.approval_deadline().unwrap_or_else(||tokio::time::Instant::now()+Duration::from_secs(86400))),if !stopped && protocol.approval_deadline().is_some()=>{
                    let step=protocol.expire_approvals(tokio::time::Instant::now());
                    apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued).await?;
                },
                _=tokio::time::sleep_until(protocol.claude_grace().unwrap_or_else(||tokio::time::Instant::now()+Duration::from_secs(86400))),if !stopped && protocol.claude_grace().is_some()=>{
                    let step=protocol.claude_wait_over();
                    if apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued).await? {return Ok(());}
                },
                _=tokio::time::sleep_until(protocol.subagent_flush_at().unwrap_or_else(||tokio::time::Instant::now()+Duration::from_secs(86400))),if !stopped && protocol.subagent_flush_at().is_some()=>{
                    let step=protocol.flush_subagents(false);
                    apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued).await?;
                },
                _=tokio::time::sleep_until(protocol.goals.deadline().unwrap_or_else(||tokio::time::Instant::now()+Duration::from_secs(86400))),if protocol.goals.deadline().is_some()=>{
                    let step=protocol.goal_tick();
                    if apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued).await? {return Ok(());}
                },
                read=stdout.read(&mut buf)=>{
                    let count=read.map_err(|e|format!("Provider stream failed: {e}"))?;
                    if count==0 {
                        if stopped{break Ok(());}
                        // Exited after a finished turn, while the run was only waiting for another.
                        if protocol.claude_idle() {
                            let step=protocol.claude_end_idle();
                            apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued).await?;
                            break Ok(());
                        }
                        if stray_stdout > 0 {
                            break Err(format!(
                                "Invalid provider JSON: {}",
                                stray_notes.first().map_or("unexpected non-JSON stdout", String::as_str)
                            ));
                        }
                        break Err("Agent exited before completing its response".into());
                    }
                    // Retained bytes contain no newline: only scan this read.
                    // Rescanning the entire partial frame makes large tool
                    // results quadratic and can starve other concurrent runs.
                    let previous_len=bytes.len();
                    bytes.extend_from_slice(&buf[..count]);
                    let mut consumed=0;
                    let mut scan=previous_len;
                    while let Some(offset)=bytes[scan..].iter().position(|b|*b==b'\n') {
                        let end=scan+offset;scan=end+1;
                        let line=&bytes[consumed..end];consumed=end+1;
                        if line.len()>MAX_FRAME{return Err("Provider sent an oversized JSON message".into());}
                        if line.iter().all(u8::is_ascii_whitespace){continue;}
                        let trimmed = line.iter().position(|b| !b.is_ascii_whitespace()).map_or(&[][..], |i| &line[i..]);
                        if !trimmed.starts_with(b"{") {
                            if stopped {
                                continue;
                            }
                            stray_stdout += 1;
                            let note = limited(String::from_utf8_lossy(trimmed).trim(), 256);
                            if stray_stdout <= 64 {
                                eprintln!("PandaCode: ignored non-JSON stdout line {stray_stdout} from {}", protocol.config.provider);
                                if stray_notes.len() < 8 {
                                    stray_notes.push(note);
                                }
                                continue;
                            }
                            return Err("Invalid provider JSON: provider emitted too many non-JSON stdout lines".into());
                        }
                        let value = match serde_json::from_slice::<Value>(line) {
                            Ok(value) => value,
                            Err(error) => {
                                if stopped {
                                    continue;
                                }
                                return Err(format!("Invalid provider JSON: {error}"));
                            }
                        };
                        if stopped {
                            if pi::stop_settled(&protocol.config.provider, &value)
                                || protocol.acp_stop_settled(&value)
                            {
                                return Ok(());
                            }
                            continue;
                        }
                        answered=true;
                        stray_stdout=0;
                        stray_notes.clear();
                        if protocol.phase==0 {deadline=startup_deadline(started,tokio::time::Instant::now(),step_limit);}
                        let mut step=protocol.receive(value)?;
                        if let Some((error, bucket)) = step.codex_limit_error.take() {
                            if terminal_limit_error.is_none() {
                                terminal_limit_error = Some(error);
                                let read = read_codex_limit_reset(&mut stdin, &mut stdout, &mut bytes, consumed, bucket.as_deref());
                                fill_codex_limit_reset(&mut step, read, &mut input, input_open, &mut early, &protocol, &sink).await;
                            }
                        }
                        if apply_step(&mut protocol,step,&sink,&mut stdin,&mut jobs,&mut queued).await? {return Ok(());}
                    }
                    bytes.drain(..consumed);
                    if should_shrink(bytes.len(),bytes.capacity()){bytes.shrink_to(FRAME_KEEP);}
                    if bytes.len()>MAX_FRAME{return Err("Provider output exceeded the message size limit".into());}
                },
            }
        }
    }.await;
    if let Some(server) = &mcp {
        server.stop();
    }
    jobs.abort_all();
    queued.clear();
    protocol.goals.cancel_pending();
    // Before the run settles its children, so the last text a throttle held back is the one saved.
    for event in protocol.flush_subagents(true).events {
        sink(event);
    }
    if result.is_ok() && !stopped {
        for event in protocol.lost_reports_note() {
            sink(event);
        }
    }
    for event in protocol.steers_ended(result.is_ok() && !stopped) {
        sink(event);
    }
    for event in protocol.cancel_requests().events {
        sink(event);
    }
    if reap_in_background && result.is_ok() && !stopped && claude_family(&protocol.config.provider) {
        reap(Reaped {
            session_id: protocol.config.session_id.clone(),
            cwd: Some(external_path(&protocol.config.cwd)),
            child,
            stdin,
            stdout,
            group,
            stderr: stderr_task,
        });
        return Ok(());
    }
    if lingers && result.is_ok() && !stopped {
        let close = Some((protocol.acp_can_close, protocol.remote_id.clone()));
        linger_agent(protocol.config.session_id.clone(), &protocol.config.cwd, child, stdin, stdout, stderr_task, group, agent_temp, close);
        return Ok(());
    }
    drop(stdin);
    if tokio::time::timeout(FINISH_GRACE, child.wait()).await.is_err() {
        finish_child(&mut child, &mut group, Some(Duration::from_millis(500))).await;
    } else {
        let cleanup = ProcessGroup(group.0.take());
        drop(cleanup);
    }
    let mut diagnostic = tokio::time::timeout(Duration::from_millis(500), &mut stderr_task.0)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    if !stray_notes.is_empty() && diagnostic.is_empty() {
        diagnostic = stray_notes.join("\n");
    }
    let diagnostic = mcp
        .as_ref()
        .map(|server| server.redact(&diagnostic))
        .unwrap_or(diagnostic);
    result.map_err(|error: String| {
        let error = terminal_limit_error.unwrap_or(error);
        let error = mcp
            .as_ref()
            .map(|server| server.redact(&error))
            .unwrap_or(error);
        diagnostics::failure(&error, &diagnostic)
    })
}


/// A status event built before the protocol exists (the protocol's own is `Protocol::event`).
fn status_event(session_id: &str, text: &str) -> AgentEvent {
    AgentEvent {
        session_id: session_id.into(),
        kind: "status".into(),
        text: text.into(),
        request_id: None,
        data: None,
        tool: None,
    }
}

/// Waits for `until` before the spawn while servicing the run's input: other input is held in
/// `early` for the protocol. A Stop (or closed input) stops the bridge, is marked and reported,
/// and returns false: the run then ends without starting its process.
async fn wait_before_spawn(
    until: impl std::future::Future<Output = ()>,
    input: &mut UnboundedReceiver<RunInput>,
    early: &mut VecDeque<RunInput>,
    mcp: Option<&mcp_host::Server>,
    sink: &Sink,
    session_id: &str,
) -> bool {
    tokio::pin!(until);
    loop {
        tokio::select! {
            biased;
            action = input.recv() => match action {
                Some(RunInput::Stop) | None => {
                    if let Some(server) = mcp {
                        server.stop();
                    }
                    stop_taken();
                    sink(status_event(session_id, STOPPING_STATUS));
                    return false;
                }
                Some(other) => early.push_back(other),
            },
            () = &mut until => return true,
        }
    }
}

/// Fills a Codex limit event's missing `resetsAt` from `read` (the account's rate limits),
/// still taking input while it reads. A Stop ends the read with no reset; if a goal still
/// needs to settle, it is handed back to the main loop to pause it.
async fn fill_codex_limit_reset(
    step: &mut Step,
    read: impl std::future::Future<Output = Option<i64>>,
    input: &mut UnboundedReceiver<RunInput>,
    input_open: bool,
    early: &mut VecDeque<RunInput>,
    protocol: &Protocol,
    sink: &Sink,
) {
    let Some(event) = step.events.iter_mut().find(|event| event.kind == "limited") else { return };
    let Some(data) = event.data.as_mut().filter(|data| data["resetsAt"].is_null()) else { return };
    tokio::pin!(read);
    let reset = loop {
        tokio::select! {
            action = input.recv(), if input_open => match action {
                Some(RunInput::Stop) | None => {
                    stop_taken();
                    sink(protocol.event("status", STOPPING_STATUS, None));
                    // If a goal still needs to settle, let the main loop pause it.
                    if step.failure.is_none() {
                        early.push_front(RunInput::Stop);
                    }
                    break None;
                }
                Some(other) => early.push_back(other),
            },
            reset = &mut read => break reset,
        }
    };
    data["resetsAt"] = json!(reset);
}
