//! Claude Code's control requests during a launch: tool permission asks (`can_use_tool`) and
//! the refusal hook's callbacks, answered from the run's role, mode and registered host tools.

use super::*;

impl Protocol {
    pub(super) fn claude_control_request(&mut self, value: Value, step: &mut Step) {
        if value["request"]["subtype"] == "can_use_tool" {
            let name = string(&value["request"], "tool_name");
            let command = string(&value["request"]["input"], "command");
            // Questions need structured answers: they go through the input form, never a bare allow.
            if name == "AskUserQuestion" {
                self.claude_question(&value, step);
            } else if claude_refuses_native(self.config.worker, &name) {
                // Its deferred definition stays listed; the current role still forbids calls.
                step.write.push(json!({"type":"control_response","response":{"subtype":"success","request_id":value["request_id"],"response":{"behavior":"deny","message":format!("{name} is not available to this worker.")}}}));
            } else if name.strip_prefix("mcp__pandacode_architect__").is_some_and(|tool| self_scoped_host_tool(tool) || tool == EXPLORE_TOOL || crate::custom_tools::auto_allowed(tool) || self.refused_tools.contains(tool))
                && self.mcp_tool_names.contains(&name)
            {
                // Registered metadata callbacks only stage this run's
                // title or snapshot named paths. They cannot edit the checkout.
                // Explore only reads the checkout. Tool list/save only read and
                // write tool files in app data; running one asks unless the task
                // has Full access (`mcp_host` authorizes it).
                // Bot tools are registered only in a bot's own tasks and only
                // touch that bot's memory, schedules and messages to its owner.
                // Schedule tools here only wake or list this thread's own schedules.
                // Team tools only exist in team turns and only change team state.
                // A refused tool (`refused_tools`, the host's own set) is listed only
                // so a resumed conversation keeps its definition; its handler refuses
                // the call, so the user is never asked to approve it. Codex and ACP
                // permission layers do not read this set and may still prompt for one.
                step.write.push(json!({"type":"control_response","response":{"subtype":"success","request_id":value["request_id"],"response":{"behavior":"allow","updatedInput":value["request"]["input"]}}}));
            } else if self.config.mode == "plan" && plan_reads::plan_read_only(&name, &value["request"]["input"], &self.config.cwd) {
                // Plan mode investigates: reads and web lookups anywhere run;
                // Claude's own deny rules were applied before it asked.
                step.write.push(json!({"type":"control_response","response":{"subtype":"success","request_id":value["request_id"],"response":{"behavior":"allow","updatedInput":value["request"]["input"]}}}));
            } else if self.config.mode == "full" && full_access_allows(&name, &value["request"]["input"]) {
                // Full access skips approvals, but an always-ask tool still asks
                // even here: full access never creates a paid Colab runtime or
                // touches connected cloud accounts unasked.
                step.write.push(json!({"type":"control_response","response":{"subtype":"success","request_id":value["request_id"],"response":{"behavior":"allow","updatedInput":value["request"]["input"]}}}));
            } else {
                self.approval(
                    value,
                    if command.is_empty() { name } else { command },
                    step,
                );
            }
        } else if value["request"]["subtype"] == "hook_callback" && value["request"]["callback_id"] == CLAUDE_REFUSAL_HOOK {
            let name = string(&value["request"]["input"], "tool_name");
            let output = if claude_refuses_native(self.config.worker, &name) {
                json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":format!("{name} is not available to this worker.")}})
            } else {
                json!({})
            };
            step.write.push(json!({"type":"control_response","response":{"subtype":"success","request_id":value["request_id"],"response":output}}));
        } else {
            step.write.push(json!({"type":"control_response","response":{"subtype":"error","request_id":value["request_id"],"error":"Control request unsupported"}}));
        }
    }
}
