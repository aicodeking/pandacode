//! Locked PandaOS install runs, driven through inert harness fixtures: every Approve is one-shot,
//! bound to the chat's host, operation and disk, and consumed once; anything else is declined.
use super::tests::config;
use super::*;
use crate::pandaos::{InstallTarget, Refusal, INSTALL_DATA};

const HOST: &str = "10.0.0.5";

fn locked(provider: &str, target: InstallTarget) -> Protocol {
    let mut cfg = config(provider);
    cfg.session_id = format!("install-{}", uuid::Uuid::new_v4());
    cfg.install_lock = Some(target);
    let mut protocol = Protocol::new(cfg);
    protocol.remote_id = "s".into();
    protocol
}

fn remote(provider: &str) -> Protocol {
    locked(provider, InstallTarget { host: HOST.into(), operation: "install-remote".into() })
}

fn claude_bash(command: &str) -> Value {
    json!({"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":command}}})
}

fn acp_permission(kind: &str, command: &str, options: Value) -> Value {
    json!({"jsonrpc":"2.0","id":"p","method":"session/request_permission","params":{"sessionId":"s",
        "toolCall":{"toolCallId":"c","title":command,"kind":kind,"rawInput":{"command":command}},"options":options}})
}

fn shown(step: &Step) -> Option<&AgentEvent> {
    step.events.iter().find(|event| event.kind == "approval")
}

/// A Claude refusal is written back as a deny carrying the reason.
fn claude_denied(step: &Step, reason: &str) {
    assert!(shown(step).is_none(), "a refused request is never shown: {:?}", step.events);
    let response = &step.write.last().expect("a decision is written")["response"]["response"];
    assert_eq!(response["behavior"], "deny");
    assert_eq!(response["message"], reason);
    assert!(step.events.iter().any(|event| event.kind == "status" && event.text == reason));
}

#[test]
fn a_matching_claude_approval_is_bound_shown_and_consumed_once() {
    let mut p = remote("claude");
    let step = p.receive(claude_bash("ssh -p 22 root@10.0.0.5 panda-install --disk /dev/nvme0n1")).unwrap();
    let event = shown(&step).expect("the bound request is shown");
    let bound = &event.data.as_ref().unwrap()[INSTALL_DATA];
    assert_eq!(bound["host"], HOST);
    assert_eq!(bound["operation"], "install-remote");
    assert_eq!(bound["disk"], "/dev/nvme0n1");
    assert_eq!(bound["destructive"], true);
    assert_eq!(bound["oneShot"], true);
    let id = event.request_id.clone().unwrap();
    let approved = p.approval_step(&id, true);
    let response = &approved.write[0]["response"]["response"];
    assert_eq!(response["behavior"], "allow");
    assert!(response.get("updatedPermissions").is_none(), "no standing rule is granted");
    let replay = p.approval_step(&id, true);
    assert!(replay.write.is_empty(), "a consumed approval is never applied again: {:?}", replay.write);
}

#[test]
fn claude_requests_without_a_verified_target_disk_or_host_are_declined_unseen() {
    let cases = [
        (locked("claude", InstallTarget::default()), "lsblk", Refusal::MissingTarget),
        (locked("claude", InstallTarget { host: HOST.into(), operation: "connect".into() }), "lsblk", Refusal::MissingTarget),
        (remote("claude"), "ssh root@10.0.0.5 panda-install", Refusal::MissingDisk),
        (remote("claude"), "ssh root@10.0.0.5 'wipefs -a /dev/sda; wipefs -a /dev/sdb'", Refusal::AmbiguousDisk),
        (remote("claude"), "ssh root@10.0.0.9 panda-install --disk /dev/sda", Refusal::HostMismatch),
    ];
    for (mut p, command, refusal) in cases {
        let step = p.receive(claude_bash(command)).unwrap();
        claude_denied(&step, refusal.message());
        assert!(p.pending.is_empty(), "{command}: nothing is left to approve");
    }
}

#[test]
fn stale_and_changed_claude_requests_are_declined_not_approved() {
    let mut p = remote("claude");
    let step = p.receive(claude_bash("lsblk -o PATH,SIZE")).unwrap();
    let id = shown(&step).unwrap().request_id.clone().unwrap();
    p.receive(json!({"type":"control_cancel_request","request_id":"r"})).unwrap();
    assert!(p.approval_step(&id, true).write.is_empty(), "a withdrawn request is stale");

    let step = p.receive(claude_bash("lsblk -o PATH,SIZE")).unwrap();
    let id = shown(&step).unwrap().request_id.clone().unwrap();
    // The pending request changed after it was shown (e.g. a different command under the same id).
    p.pending.get_mut(&id).unwrap()["request"]["input"]["command"] = json!("ssh root@10.0.0.5 dd if=x of=/dev/sda");
    let step = p.approval_step(&id, true);
    assert_eq!(step.write[0]["response"]["response"]["behavior"], "deny");
    assert_eq!(step.write[0]["response"]["response"]["message"], Refusal::Mismatch.message());

    let step = p.receive(claude_bash("lsblk")).unwrap();
    let id = shown(&step).unwrap().request_id.clone().unwrap();
    assert_eq!(p.approval_step(&id, false).write[0]["response"]["response"]["behavior"], "deny");
    assert!(p.approval_step(&id, true).write.is_empty(), "a declined request is never approved later");
}

#[test]
fn acp_install_runs_take_only_a_one_time_choice_and_refuse_lasting_only_offers() {
    let both = json!([{"optionId":"always","kind":"allow_always"},{"optionId":"once","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]);
    let mut p = remote("grok");
    let step = p.receive(acp_permission("execute", "ssh root@10.0.0.5 panda-install --disk /dev/sda", both)).unwrap();
    let id = shown(&step).expect("shown").request_id.clone().unwrap();
    assert_eq!(p.approval_step(&id, true).write[0]["result"]["outcome"]["optionId"], "once");
    assert!(p.approval_step(&id, true).write.is_empty());

    let lasting = json!([{"optionId":"always","kind":"allow_always"},{"optionId":"no","kind":"reject_once"}]);
    let mut p = remote("grok");
    let step = p.receive(acp_permission("execute", "lsblk", lasting)).unwrap();
    assert!(shown(&step).is_none(), "a lasting-only offer is declined unseen");
    assert_eq!(step.write[0]["result"]["outcome"]["optionId"], "no");
    assert!(step.events.iter().any(|event| event.text == Refusal::LastingOnly.message()));

    let only_always = json!([{"optionId":"always","kind":"allow_always"}]);
    let mut p = remote("cline");
    let step = p.receive(acp_permission("execute", "lsblk", only_always)).unwrap();
    assert!(shown(&step).is_none());
    assert_eq!(step.write[0]["result"]["outcome"]["outcome"], "cancelled", "nothing lasting is ever selected");
}

#[test]
fn harness_labelled_reads_still_reach_the_one_time_prompt_in_install_runs() {
    let options = json!([{"optionId":"once","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]);
    for provider in ["kilo", "cline"] {
        let mut p = remote(provider);
        let step = p.receive(acp_permission("read", "cat /etc/os-release", options.clone())).unwrap();
        assert!(shown(&step).is_some(), "{provider}: an install run never auto-allows: {:?}", step.write);
        // An ordinary run keeps its read policy.
        let mut plain = Protocol::new(config(provider));
        plain.remote_id = "s".into();
        let step = plain.receive(acp_permission("read", "cat /etc/os-release", options.clone())).unwrap();
        assert_eq!(step.write[0]["result"]["outcome"]["optionId"], "once", "{provider}");
    }
}

#[test]
fn pi_confirmations_are_bound_to_the_named_disk() {
    let mut p = remote("pi");
    let request = json!({"type":"extension_ui_request","id":"x","method":"confirm","title":"bash","message":"ssh root@10.0.0.5 dd if=panda.iso of=/dev/vda"});
    let step = p.receive(request.clone()).unwrap();
    let event = shown(&step).expect("shown");
    assert_eq!(event.data.as_ref().unwrap()[INSTALL_DATA]["disk"], "/dev/vda");
    let id = event.request_id.clone().unwrap();
    assert_eq!(p.approval_step(&id, true).write[0]["confirmed"], true);
    assert!(p.approval_step(&id, true).write.is_empty());
    let unnamed = json!({"type":"extension_ui_request","id":"y","method":"confirm","title":"bash","message":"ssh root@10.0.0.5 panda-install"});
    let step = p.receive(unnamed).unwrap();
    assert!(shown(&step).is_none());
    assert_eq!(step.write[0]["confirmed"], false);
}

#[test]
fn ordinary_runs_are_unchanged() {
    let mut p = Protocol::new(config("claude"));
    let step = p.receive(claude_bash("ssh root@10.0.0.9 panda-install")).unwrap();
    let event = shown(&step).expect("shown");
    assert!(event.data.as_ref().is_none_or(|data| data.get(INSTALL_DATA).is_none()));
    let id = event.request_id.clone().unwrap();
    assert_eq!(p.approval_step(&id, true).write[0]["response"]["response"]["behavior"], "allow");
    // ACP keeps choosing a one-time option when offered, and a lasting one otherwise.
    let lasting = json!([{"optionId":"always","kind":"allow_always"}]);
    let mut p = Protocol::new(config("grok"));
    p.remote_id = "s".into();
    let step = p.receive(acp_permission("execute", "ls", lasting)).unwrap();
    let id = shown(&step).expect("shown").request_id.clone().unwrap();
    assert_eq!(p.approval_step(&id, true).write[0]["result"]["outcome"]["optionId"], "always");
}

#[test]
fn claude_install_launches_force_per_command_prompts_over_allow_rules() {
    let mut cfg = config("claude");
    assert!(claude_flag_settings(&cfg).is_none(), "an ordinary launch adds no settings");
    cfg.install_lock = Some(InstallTarget { host: HOST.into(), operation: "install-remote".into() });
    let settings: Value = serde_json::from_str(&claude_flag_settings(&cfg).unwrap()).unwrap();
    for tool in ["Bash", "Edit", "Write"] {
        assert!(settings["permissions"]["ask"].as_array().unwrap().iter().any(|rule| rule == tool), "{tool}");
    }
    assert_eq!(settings["permissions"]["defaultMode"], "default");
    assert_eq!(settings["disableAllHooks"], true);
}

#[tokio::test]
async fn install_runs_refuse_harnesses_that_cannot_guarantee_prompts() {
    for (provider, mode) in [("codex", "ask"), ("opencode", "ask"), ("claude", "full"), ("claude", "auto")] {
        let mut cfg = config(provider);
        cfg.mode = mode.into();
        cfg.install_lock = Some(InstallTarget { host: HOST.into(), operation: "install-remote".into() });
        let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let sink: Sink = Arc::new(|_| {});
        let reached: Arc<std::sync::atomic::AtomicBool> = Default::default();
        assert!(run_with_tools(cfg, sink, rx, None, reached.clone()).await.is_err(), "{provider}/{mode}");
        assert!(!reached.load(std::sync::atomic::Ordering::SeqCst), "{provider}/{mode}: refused before the harness");
    }
}
