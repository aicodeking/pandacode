use super::*;
use serde_json::json;

fn remote() -> Ledger {
    Ledger::new(InstallTarget { host: "10.0.0.5".into(), operation: "install-remote".into() })
}

fn usb() -> Ledger {
    Ledger::new(InstallTarget { host: "Office USB".into(), operation: "install-usb".into() })
}

fn bash(command: &str) -> Value {
    json!({"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":command}}})
}

#[test]
fn a_matching_one_shot_approval_is_consumed_exactly_once() {
    let mut ledger = remote();
    let request = bash("ssh -t -p 22 root@10.0.0.5 panda-install --disk /dev/nvme0n1");
    let binding = ledger.bind("a", &request, "", false).unwrap();
    assert_eq!(binding.host, "10.0.0.5");
    assert_eq!(binding.operation, "install-remote");
    assert_eq!(binding.disk.as_deref(), Some("/dev/nvme0n1"));
    assert!(binding.destructive && binding.one_shot);
    assert_eq!(ledger.consume("a", Some(&request)).unwrap(), binding);
    assert_eq!(ledger.consume("a", Some(&request)), Err(Refusal::Stale), "a replay is refused");
    assert_eq!(ledger.bind("a", &request, "", false), Err(Refusal::Stale), "a reused request id never binds again");
}

#[test]
fn locked_chats_without_a_verified_target_fail_closed() {
    for target in [
        InstallTarget::default(),
        InstallTarget { host: " ".into(), operation: "install-remote".into() },
        InstallTarget { host: "10.0.0.5".into(), operation: "connect".into() },
    ] {
        let mut ledger = Ledger::new(target);
        assert_eq!(ledger.bind("a", &bash("uname -m"), "", false), Err(Refusal::MissingTarget));
    }
}

#[test]
fn disk_writes_must_name_exactly_one_whole_disk() {
    let mut ledger = remote();
    let none = bash("ssh root@10.0.0.5 panda-install");
    assert_eq!(ledger.bind("a", &none, "", false), Err(Refusal::MissingDisk));
    let two = bash("ssh root@10.0.0.5 'wipefs -a /dev/sda && wipefs -a /dev/sdb'");
    assert_eq!(ledger.bind("b", &two, "", false), Err(Refusal::AmbiguousDisk));
    // Partitions and raw macOS nodes name the same whole disk.
    let mut usb = usb();
    let flash = bash("diskutil unmountDisk /dev/disk4 && sudo dd if=panda.iso of=/dev/rdisk4 bs=4m");
    assert_eq!(usb.bind("c", &flash, "", false).unwrap().disk.as_deref(), Some("/dev/disk4"));
    let parts = bash("ssh root@10.0.0.5 'sgdisk --zap-all /dev/sda; mkfs.ext4 /dev/sda1' 2>/dev/null");
    assert_eq!(ledger.bind("d", &parts, "", false).unwrap().disk.as_deref(), Some("/dev/sda"));
    let stable = bash("ssh root@10.0.0.5 'wipefs -a /dev/disk/by-id/nvme-Samsung_X-part2'");
    assert_eq!(ledger.bind("e", &stable, "", false).unwrap().disk.as_deref(), Some("/dev/disk/by-id/nvme-Samsung_X"));
}

#[test]
fn destructive_remote_commands_must_target_the_locked_host() {
    let mut ledger = remote();
    let other = bash("ssh root@10.0.0.9 panda-install --disk /dev/sda");
    assert_eq!(ledger.bind("a", &other, "", false), Err(Refusal::HostMismatch));
    let kexec = bash("ssh root@10.0.0.9 kexec -e");
    assert_eq!(ledger.bind("b", &kexec, "", false), Err(Refusal::HostMismatch));
    let ok = ledger.bind("c", &bash("ssh -p 22 root@10.0.0.5 systemctl kexec"), "", false).unwrap();
    assert!(ok.destructive && ok.disk.is_none());
    // Read-only inspection is bound but needs no host or disk.
    let inspect = ledger.bind("d", &bash("lsblk -o PATH,SIZE,SERIAL"), "", false).unwrap();
    assert!(!inspect.destructive);
    // A USB flash runs on this machine: no host in the command.
    assert!(usb().bind("e", &bash("sudo dd if=x.iso of=/dev/sdc"), "", false).is_ok());
}

#[test]
fn lasting_only_offers_are_refused() {
    let request = json!({"jsonrpc":"2.0","id":"p","method":"session/request_permission","params":{"toolCall":{"title":"lsblk","kind":"execute"},"options":[{"optionId":"always","kind":"allow_always"}]}});
    assert_eq!(remote().bind("a", &request, "lsblk", true), Err(Refusal::LastingOnly));
}

#[test]
fn stale_missing_and_changed_requests_are_refused() {
    let mut ledger = remote();
    let request = bash("lsblk");
    assert_eq!(ledger.consume("never-shown", Some(&request)), Err(Refusal::MissingTarget));
    ledger.bind("a", &request, "", false).unwrap();
    assert_eq!(ledger.consume("a", None), Err(Refusal::Stale), "no longer pending");
    ledger.bind("b", &request, "", false).unwrap();
    assert_eq!(ledger.consume("b", Some(&bash("ssh root@10.0.0.5 dd of=/dev/sda"))), Err(Refusal::Mismatch));
    ledger.bind("c", &request, "", false).unwrap();
    ledger.forget("c");
    assert_eq!(ledger.consume("c", Some(&request)), Err(Refusal::Stale), "a declined request is never approved later");
}

#[test]
fn acp_and_pi_commands_are_scanned_for_targets() {
    let mut ledger = remote();
    let acp = json!({"method":"session/request_permission","params":{"toolCall":{"title":"Run command","kind":"execute","rawInput":{"command":["ssh","root@10.0.0.5","wipefs","-a"]}},"options":[]}});
    assert_eq!(ledger.bind("a", &acp, "Run command", false), Err(Refusal::MissingDisk));
    let pi = json!({"type":"extension_ui_request","id":"x","method":"confirm","title":"bash","message":"ssh root@10.0.0.5 dd of=/dev/vda"});
    assert_eq!(ledger.bind("b", &pi, "bash\nssh root@10.0.0.5 dd of=/dev/vda", false).unwrap().disk.as_deref(), Some("/dev/vda"));
}

#[test]
fn hosts_match_in_every_ssh_spelling() {
    for command in ["root@10.0.0.5", "10.0.0.5", "scp x root@10.0.0.5:/tmp", "ssh://root@10.0.0.5:22"] {
        assert!(references_host(command, "10.0.0.5"), "{command}");
    }
    assert!(references_host("ssh root@[fe80::1] true", "[fe80::1]"));
    assert!(!references_host("ssh root@10.0.0.50", "10.0.0.5"));
    assert!(references_host("ssh -p 2222 -o StrictHostKeyChecking=yes -i ~/.ssh/id ROOT@10.0.0.5 dd of=/dev/sda", "10.0.0.5"));
    assert!(references_host("ssh -tp22 root@10.0.0.5 wipefs -a /dev/sda", "10.0.0.5"));
    assert!(references_host("ssh -M -- root@10.0.0.5 wipefs -a /dev/sda", "10.0.0.5"), "-M takes no value");
}

#[test]
fn the_locked_host_must_be_the_ssh_destination_not_a_comment_or_a_word() {
    for command in [
        "ssh other dd of=/dev/sda # 10.0.0.5",
        "ssh other dd of=/dev/sda #10.0.0.5",
        "ssh 10.0.0.9 'dd of=/dev/sda' 10.0.0.5",
        "ssh -l 10.0.0.5 other dd of=/dev/sda",
        "ssh -o Hostname=10.0.0.5 other dd of=/dev/sda",
        "ssh root@10.0.0.5 true; ssh other dd of=/dev/sda",
        "scp disk.img other:/tmp && ssh root@10.0.0.5 true",
        "dd of=/dev/sda # root@10.0.0.5",
        "dd of=/dev/sda\n# root@10.0.0.5",
    ] {
        assert!(!references_host(command, "10.0.0.5"), "{command}");
    }
    let mut ledger = remote();
    let commented = bash("ssh other dd of=/dev/sda # 10.0.0.5");
    assert_eq!(ledger.bind("a", &commented, "", false), Err(Refusal::HostMismatch));
    // A tool's raw input arrives JSON-encoded: its line breaks are `\n` there, and still end a comment.
    let escaped = bash("dd of=/dev/sda\n# root@10.0.0.5");
    assert_eq!(ledger.bind("c", &escaped, "", false), Err(Refusal::HostMismatch));
    let ok = ledger.bind("b", &bash("ssh root@10.0.0.5 'dd of=/dev/sda' # wipe it"), "", false).unwrap();
    assert_eq!(ok.disk.as_deref(), Some("/dev/sda"));
    assert!(references_host("scp panda.iso root@10.0.0.5:/tmp && ssh root@10.0.0.5 dd of=/dev/sda", "10.0.0.5"));
}

#[test]
fn install_launches_need_ask_first_on_an_allowlisted_harness() {
    assert!(ensure_prompting_launch("claude", "ask").is_ok());
    assert!(ensure_prompting_launch("claude", "full").is_err());
    assert!(ensure_prompting_launch("codex", "ask").is_err());
    let settings = Value::Object(claude_install_settings());
    assert_eq!(settings["permissions"]["ask"][0], "Bash");
    assert_eq!(settings["disableAllHooks"], true);
}
