//! The web dispatch gate: which commands a browser tab may run, which are forced unattended
//! (`attended: false`, see `web_server::web_args`), and which are refused while computer use is on.

/// Nobody at this Mac typed a tab's text, so every command that starts or feeds a turn runs
/// unattended (no computer tools): `attended: false` is forced, which native code treats as
/// unattended whatever the queue entry or follow-up records say (`turn_origin::send_origin`,
/// `message_queue::steer_unattended`, `queue_update`, `turn_origin::goal_origin`). A new turn command goes in this list.
/// `retry_last_turn` reads it in `turn_origin::retry_origin`, `architect_control`'s Resume in `turn_origin::resume_team`.
/// `respond_approval` and `respond_user_input` read it in `lib.rs`'s `refuse_unattended_reply`, under the agents lock.
/// `queue_restore` puts the entry back unattended (`message_queue::with_native_origin`); `clear_usage_limit`
/// and `set_resume_at_reset` wake a held team unattended, as Connect's do (`turn_origin::resume_team`), and so do
/// the team settings whose wake may start a lead turn (Council's Accept and setting, Design Mode's Skip and Accept).
pub(super) const WEB_TURN_COMMANDS: &[&str] = &[
    "send_message", "architect_start", "queue_add", "queue_update", "steer_task", "task_goal", "retry_last_turn", "architect_control",
    "respond_approval", "respond_user_input", "queue_restore", "clear_usage_limit", "set_resume_at_reset", "architect_configure",
    "architect_set_council", "architect_council_accept", "architect_set_design_mode", "architect_design_mode_advance", "architect_design_mode_accept",
];

/// Terminals a tab opens or types into are unattended too (`attended: false`, as Connect's): while
/// computer use is on such a shell or harness console starts isolated, and a tab can't type into a
/// terminal that holds PandaCode's grants (`terminal::start_as`, `write_from`, `task_controls::start_harness_terminal_as`).
pub(super) const WEB_TERMINAL_COMMANDS: &[&str] = &["start_terminal", "start_harness_terminal", "write_terminal"];

/// Commands that run programs the checkout names (its check, the run script, Git hooks and
/// filters, Jujutsu's signing and fsmonitor) are unattended from a tab too (`attended: false`):
/// while computer use is on they run isolated or not at all (`lib.rs`'s `blocking_as`). Reads
/// count: a status or diff runs the checkout's `filter.*.clean`, textconv and fsmonitor.
pub(super) const WEB_CHECKOUT_COMMANDS: &[&str] = &[
    "git_status", "git_diff", "git_compare", "git_compare_diff", "jj_status", "jj_diff", "remote_repo_check",
    "run_turn_checks", "start_run_script_terminal", "git_stage", "git_commit", "git_push", "git_switch_branch",
    "jj_describe", "jj_new", "jj_commit", "create_worktree", "attach_worktree", "recreate_worktree", "merge_worktree",
    "github_create_pull_request", "commit_message_generate", "remove_worktree", "github_merge_pull_request",
];

/// Reads that run Git, Jujutsu or `gh` in a checkout (its fsmonitor, clean filters, signing,
/// `core.sshCommand`) are unattended from a tab too: `attended: false` is forced and the handler
/// runs its body in `lib.rs`'s `tab_scoped`, so everything it reaches runs isolated while computer
/// use is on. `jev_start`'s browser-test runner likewise, and the commands that start a harness
/// CLI (Codex's app-server, a slash command or model catalog probe, Antigravity's connection
/// check), whose `providers::launch` command is built inside the scope. Stop, delete and
/// `update_session` too (a Codex rename's app-server; a cloud task's sandbox CLI, which can't
/// start isolated, is refused instead: `cloud_agents::tasks::sandbox_cli_refused`), and
/// `architect_get`, whose refresh wake is unattended for a tab (`architect::wake_from_refresh`). A web-allowed handler
/// that reaches Git, Jujutsu, `gh` or another program it must not start with PandaCode's grants
/// goes in a list here.
pub(super) const WEB_READ_COMMANDS: &[&str] = &[
    "jj_log", "worktree_status", "git_branches", "github_status", "github_repos", "github_repo_pulls",
    "github_repo_issues", "github_repo_runs", "github_run_details", "github_project_repos", "github_clone_repo",
    "github_search", "github_issues", "github_resolve", "github_refresh_links", "github_pull_request",
    "github_pull_request_diff", "github_detect_pull_request", "github_link_pull_request", "jev_start",
    "codex_command", "fork_codex_task", "archive_codex_task", "list_slash_commands", "resolve_slash_command",
    "list_provider_models", "provider_check_connection", "stop_session", "delete_session", "update_session", "architect_get",
];

pub(super) fn forced_unattended(command: &str) -> bool {
    [WEB_TURN_COMMANDS, WEB_TERMINAL_COMMANDS, WEB_CHECKOUT_COMMANDS, WEB_READ_COMMANDS].iter().any(|list| list.contains(&command))
}

/// The web-allowed commands that are plain `fn`s: Tauri runs them on the main thread, inside the
/// dispatch's `launching_as(true, ..)` (see `invoke` in [`super::TauriBackend`]), so everything they
/// start is unattended. `web_gate_sets_cover_every_async_web_command` keeps this list exactly
/// the sync ones.
pub(super) const WEB_SYNC_COMMANDS: &[&str] = &[
    "support_details", "local_models_cancel_install", "local_monitor_preferences", "model_health_list",
    "model_health_clear", "app_update_install_supported", "tray_seen", "set_queue_hold", "list_app_tools",
    "agent_ui_request_active", "resolve_agent_ui_action", "user_stylesheet_read", "web_server_status",
    "web_server_rotate_token", "app_version",
];

/// Async web-allowed commands reviewed to start no process (no Git, `gh`, provider CLI,
/// terminal, script or helper): Tauri runs an async command on a task no dispatch scope
/// reaches, so these are the only async commands besides the forced lists (whose handlers
/// read `attended` and isolate) that a tab may run while computer use is on. An agent run one
/// of these admits (a bot, schedule or orchestration run) launches through `disclaim::launching`
/// with the origin recorded for it, not on this task. Review a command's whole call path before
/// adding it.
pub(super) const WEB_ASYNC_NO_SPAWN: &[&str] = &[
    "get_tool_output", "loom_compile_segment", "loom_compile_highlights",
    // Threads, projects, files and the composer (DB rows, the app's own files, in-process reads
    // of the checkout; no Git, no `rg`).
    "add_project", "remove_project", "rename_project", "list_projects", "reorder_sessions", "list_sessions",
    "pin_session", "dismiss_error_messages", "get_task", "create_session", "create_board_task",
    "update_task_details", "configure_session", "set_reasoning_effort", "get_messages", "get_subagent",
    "list_subagents", "discard_draft", "sessions_missing", "prompt_activity", "set_task_link",
    "import_prompt_image", "prompt_image", "read_document_file", "describe_folder", "list_files",
    "manage_workspace_entry", "write_workspace_file", "workspace_file_stamp", "workspace_checkout_id",
    "workspace_image", "tool_image", "resolve_workspace_files", "prepare_file_preview", "search_files",
    "search_text", "read_file", "project_icon", "project_icon_choice", "set_project_icon", "recipes_list", "recipes_save", "recipes_delete",
    "recipes_dry_run", "get_run_script", "get_run_script_preview", "remote_workspace_image", "remote_resubscribe",
    "pandaos_create_install_chat", "close_terminal", "resize_terminal", "read_terminal_output",
    "get_terminal_preferences", "chat_create", "chat_cleanup", "bootstrap_state", "open_thread",
    "turn_change_diff", "turn_change_summary", "task_token_usage", "usage_ledger",
    // Task controls, teams and the queue (a running Codex is only asked, never started).
    "codex_jobs", "fork_session_at_message", "get_message_content", "export_task", "save_task_export",
    "export_debug_bundle", "architect_worker_messages", "architect_team_messages", "architect_profiles",
    "architect_save_profile", "architect_delete_profile", "architect_set_lead_guidance", "queue_list",
    "queue_holds", "queue_remove", "queue_reorder", "queue_take", "queue_take_steered",
    // Bots and schedules: records only. Commands that deliver, fire or start a listener are left out.
    "bots_list", "bot_activity", "bot_assign_task", "bot_create", "bot_delete", "bot_desktop_thread",
    "bot_detail", "bot_forget", "bot_project_ids", "bot_remember", "bot_reset", "bot_set_capabilities",
    "bot_task_brief", "bot_task_links", "bot_update", "bot_channel_configure", "bot_channel_remove",
    "bot_channel_test", "bot_pairing_decide", "bot_failover_pending", "bot_model_switches", "bot_rule_add",
    "bot_rule_delete", "bot_schedule_delete", "bot_message_markers", "bot_shared_channel_archive",
    "bot_shared_channel_create", "bot_shared_channel_detail", "bot_shared_channel_stop",
    "bot_shared_channel_update", "bot_shared_channels", "schedule_delete", "schedule_runs", "schedule_snooze",
    "scheduler_settings", "schedules_list",
    // Design Mode, progress, Jev records and Assist (HTTP only), moodboards.
    "design_audit", "design_canvas_read", "design_canvas_repack", "design_canvas_save", "design_comments",
    "design_delete", "design_doc_read", "design_doc_save", "design_list", "design_read", "design_rename",
    "design_save_comments", "design_system_extract", "design_system_read", "design_system_save", "design_write",
    "progress_clear", "progress_list", "progress_media", "progress_thumb", "jev_cancel", "jev_configuration",
    "jev_decision_models", "jev_list_runs", "jev_read_run", "jev_watch_run", "jev_assist_list",
    "jev_assist_prepare", "jev_assist_run", "jev_assist_save_rules", "add_moodboard_image", "create_moodboard",
    "delete_moodboard", "import_moodboard_images", "list_moodboards", "moodboard_image", "read_moodboard",
    "remove_moodboard_image", "rename_moodboard", "update_moodboard_image",
    // Settings: files, the secret store file and HTTP (voice downloads, themes, sign-in codes).
    "voice_configuration", "voice_delete_profile", "voice_save_profile", "voice_select_profile",
    "voice_local_cancel_download", "voice_local_catalog", "voice_local_delete", "voice_local_download",
    "voice_local_select", "voice_preferences", "voice_update_preferences", "agents_dock_preferences",
    "agents_dock_save_preferences", "agents_dock_snapshot", "model_routing_exclusions",
    "model_routing_set_exclusions", "model_routing_set_tiers", "model_routing_tier_models", "model_routing_tiers",
    "crash_recovery_take", "crash_restart_enabled", "remote_set_host_enabled", "remote_set_notify_enabled",
    "remote_sign_in_cancel", "remote_sign_in_start", "remote_status", "remote_targets", "remote_device_grants",
    "remote_pair_code", "remote_pair_code_cancel", "remote_pair_redeem", "remote_set_device_grant",
    "orchestration_children", "orchestration_threads", "orchestration_pending", "orchestration_set_link",
    "orchestration_status", "remote_team", "remote_worker_messages", "remote_diagnostics",
    "remote_diagnostics_export", "cloud_agent_targets", "cloud_agent_set_claude_token", "provider_configuration",
    "connections_list", "connection_assign", "connection_delete", "connection_new_account",
    "connection_pool_member_set", "connection_pool_set", "account_pool_clear", "account_pool_status",
    "bambooed_status", "harness_privacy", "harness_privacy_set", "provider_set_claude_connection_mode",
    "provider_set_claude_cli_refresh", "provider_set_claude_code_mode", "provider_save_glm_key", "provider_remove_glm_key", "provider_save_mimo_key",
    "provider_remove_mimo_key", "provider_save_alibaba_key", "provider_remove_alibaba_key",
    "provider_save_deepseek_key", "provider_remove_deepseek_key", "provider_save_commandcode_key",
    "provider_remove_commandcode_key", "provider_set_mimo_endpoint", "save_opencode_models", "themes_list",
    "provider_save_proxy", "provider_remove_proxy", "provider_set_active_proxy", "provider_set_use_global_proxy",
    "provider_set_provider_proxy", "provider_set_global_no_proxy", "provider_test_proxy",
    "theme_install", "theme_remove", "theme_import", "skills_curate", "skills_import_folder", "skills_list", "skills_found",
    "skills_matrix", "skills_remove", "skills_scan", "skills_set_pinned", "skill_manager_list",
    "skill_manager_reset", "skill_manager_set", "cloud_set_inherit_environment", "local_models_save_host",
];

/// Refusal for an async command [`refused_while_computer_use`] keeps from a tab.
pub(super) const COMPUTER_USE_WEB_ERROR: &str = "Computer use is on, so a browser tab can't run this: it could start a program \
     with PandaCode's Accessibility and Screen Recording access. Use the desktop app, or turn computer use off.";

/// Async commands whose only programs are an agent run they launch, or a bot, schedule or
/// orchestration wake that launches one, always with `Origin::Unattended` whatever the caller
/// sent (none takes `attended`): the board's Start (`launch_task_in_project`, or `architect_start`
/// with `from_task`), bot deliveries (`launch_unattended`, `architect_start_in_project`), schedule
/// firings (`send_prompt(.., Origin::Unattended)`, or `message_queue::add`, unattended) and
/// machine-thread wakes (`launch_app_turn`). Such a run's harness starts isolated while computer use
/// is on (`disclaim::launching`), like a tab's `send_message`. Anything else on the path that may
/// start a program keeps a command out of this list.
/// `web_gate_admits_agent_runs_only_with_an_unattended_origin` checks it.
pub(super) const WEB_ISOLATED_BY_ORIGIN: &[&str] = &[
    "start_task", "set_task_stage", "bot_message", "bot_run_schedule_now", "bot_schedule_create",
    "bot_schedule_set_enabled", "bot_set_paused", "bot_failover_decide", "bot_shared_channel_post",
    "bot_shared_channel_continue", "bot_shared_channel_reassign", "schedule_create", "schedule_update",
    "schedule_set_enabled", "schedule_run_now", "scheduler_set_settings", "orchestration_link_respond",
    "remote_cancel_start",
];

/// Web-allowed async commands in no gate list above, so refused from a tab while computer use
/// is on. Test-only: the gate refuses whatever is in no list; this inventory makes
/// `web_gate_sets_cover_every_async_web_command` fail on a new async command until someone puts
/// it in exactly one list (here, or a reviewed one).
#[cfg(test)]
pub(super) const WEB_REFUSED_WHILE_COMPUTER_USE: &[&str] = &[
    "remote_relay_connect_start", "remote_relay_connect_finish", "remote_relay_connect_cancel",
    "remote_relay_reset", "remote_relay_host_key_scan", "remote_relay_host_key_trust",
    "remote_relay_host_key_replace", "remote_relay_setup_key", "remote_relay_setup_install",
    "remote_relay_setup_relay", "remote_relay_setup_grant", "pandaos_load", "pandaos_save_target",
    "pandaos_delete_target", "pandaos_probe_ssh", "pandaos_probe_boat", "voice_local_test_model",
    "local_models_overview", "local_models_refresh_catalog", "local_models_install",
    "local_models_remove", "local_models_load", "local_models_unload", "local_models_set_default",
    "local_models_delete_host", "local_models_test_host", "local_monitor_snapshot",
    "local_monitor_refresh", "local_monitor_save_preferences", "model_routing_status",
    "model_routing_configure", "model_routing_prepare", "model_routing_route", "crash_recovery_shown",
    "set_crash_restart_enabled", "check_agent_updates", "update_agent", "remote_sign_in_finish",
    "remote_sign_out", "remote_devices", "remote_revoke_device", "remote_start_task",
    "orchestration_set_enabled", "remote_reconnect", "remote_agent_sign_in", "cloud_agent_start",
    "cloud_agent_action", "account_sign_in_start", "account_sign_in_code", "account_sign_in_cancel",
    "agent_usage", "agent_usage_asking_claude", "capabilities_inventory", "cache_alignment",
    "bot_channel_add", "bot_channel_set_enabled", "bot_web_link", "bot_web_new_link", "bot_tunnel_candidates",
    "list_importable_conversations", "import_conversations", "provider_claude_status",
    "list_opencode_models", "set_task_preference", "relink_project", "prewarm_claude", "cancel_prewarm",
    "set_visible_session", "list_agent_integrations", "list_providers", "simulator_status",
    "simulator_select", "simulator_create_duo", "simulator_pose", "simulator_power", "simulator_frame",
    "simulator_input", "simulator_appearance", "simulator_capture", "android_setup", "vm_status",
    "vm_show", "vm_create", "vm_power", "vm_frame", "vm_input", "vm_desktop", "vm_setup",
    "cloud_connections", "cloud_connect", "cloud_colab_config", "cloud_colab_runtime_action",
    "cloud_colab_set_config", "cloud_colab_sign_in_cancel", "cloud_colab_sign_in_start",
    "cloud_colab_sign_in_status", "cloud_colab_thread_runtimes", "cloud_colab_usage",
    "cloud_digitalocean_catalog", "cloud_digitalocean_set_options", "cloud_disconnect",
    "cloud_setup_sandboxes", "cloud_instabox_images", "cloud_instabox_set_image", "cloud_machines",
    "cloud_create", "cloud_power", "cloud_frame", "cloud_input", "token_saver_tools",
    "token_saver_install", "skill_manager_restore", "skill_manager_uninstall",
    "skill_manager_undo_uninstall", "skill_manager_preview", "skill_manager_add",
    "skill_manager_add_library", "skills_import_github", "skills_activate", "skills_deactivate",
    "skills_deactivate_all", "read_document", "get_terminal_activity", "get_metrics",
    "list_local_servers", "jev_doctor", "jev_install_runtime", "web_server_configure",
];

/// The dispatch gate: while computer use is on, a tab may run only a sync command, a forced
/// command (its handler isolates whatever it starts), an agent run isolated by its origin, or a
/// reviewed no-spawn async command.
/// Everything else is refused before it runs, so an async handler that starts a program
/// without isolation can't be reached from a tab, and a new async command is refused until
/// reviewed. With computer use off nothing is refused here.
pub(super) fn refused_while_computer_use(command: &str) -> bool {
    crate::disclaim::forced(true)
        && !(WEB_SYNC_COMMANDS.contains(&command)
            || forced_unattended(command)
            || WEB_ISOLATED_BY_ORIGIN.contains(&command)
            || WEB_ASYNC_NO_SPAWN.contains(&command))
}
