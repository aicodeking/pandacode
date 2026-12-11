use super::*;

#[cfg(target_os = "macos")]
#[tokio::test]
async fn seatbelt_rejects_existing_and_runtime_named_pipes() {
    let temp = Temp::new();
    let root = temp.0.canonicalize().unwrap().join("workspace");
    let private = temp.0.join("private");
    fs::create_dir(&root).unwrap();
    let output = sandbox_command(&root, &private, &root, "/usr/bin/mkfifo runtime-fifo").unwrap()
        .output().await.unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Operation not permitted"));
    assert!(!root.join("runtime-fifo").exists());
    assert!(std::process::Command::new("/usr/bin/mkfifo").arg(root.join("existing-fifo"))
        .status().unwrap().success());
    let error = sandbox_command(&root, &private, &root, "true").unwrap_err();
    assert!(error.contains("named pipe"));
}

#[cfg(unix)]
#[test]
fn bubblewrap_preflight_rejects_existing_named_pipes() {
    use std::os::unix::ffi::OsStrExt;
    let temp = Temp::new();
    let root = temp.0.join("workspace");
    fs::create_dir_all(root.join("nested")).unwrap();
    let fifo = std::ffi::CString::new(root.join("nested/side-channel").as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let private = temp.0.join("private");
    let git = GitMetadata::scan(&root, &private).unwrap();
    let error = workspace_sandbox_preflight(&root, &private, &git, true).unwrap_err();
    assert!(error.contains("named pipe (FIFO)"));
}

#[test]
fn seccomp_blocks_unix_connections_on_both_audit_architectures() {
    fn run(bytes: &[u8], arch: u32, syscall: u32, arg0: u32, arg1: u32) -> u32 {
        let mut accumulator = 0;
        let instructions = bytes.as_chunks::<8>().0;
        let mut pc = 0;
        loop {
            let instruction = instructions[pc];
            let operand = u32::from_ne_bytes(instruction[4..8].try_into().unwrap());
            pc += 1;
            match u16::from_ne_bytes(instruction[0..2].try_into().unwrap()) {
                0x20 => {
                    accumulator = match operand {
                        0 => syscall,
                        4 => arch,
                        16 => arg0,
                        24 => arg1,
                        _ => panic!("unexpected seccomp_data offset"),
                    }
                }
                0x15 => pc += instruction[if accumulator == operand { 2 } else { 3 }] as usize,
                0x45 => {
                    pc += instruction[if accumulator & operand != 0 { 2 } else { 3 }] as usize
                }
                0x54 => accumulator &= operand,
                0x06 => return operand,
                code => panic!("unexpected cBPF instruction {code}"),
            }
        }
    }
    for (arch, socket, connect, socketpair, read) in [
        (AUDIT_ARCH_X86_64, 41, 42, 53, 0),
        (AUDIT_ARCH_AARCH64, 198, 203, 199, 63),
    ] {
        let filter = build_unix_socket_deny_seccomp_bpf(arch).unwrap();
        assert_eq!(run(&filter, arch, connect, 4, 0), 0x0005_0001);
        assert_eq!(run(&filter, arch, socket, 1, 0), 0x0005_0001);
        assert_eq!(run(&filter, arch, socket, 2, 0), 0x7fff_0000);
        assert_eq!(run(&filter, arch, socketpair, 1, 0x80002), 0x0005_0001);
        assert_eq!(run(&filter, arch, socketpair, 1, 1), 0x7fff_0000);
        assert_eq!(run(&filter, arch, read, 0, 0), 0x7fff_0000);
        assert_eq!(run(&filter, arch, 425, 0, 0), 0x0005_0001);
        let mknodat = if arch == AUDIT_ARCH_X86_64 { 259 } else { 33 };
        assert_eq!(run(&filter, arch, mknodat, 0, 0), 0x0005_0001);
        if arch == AUDIT_ARCH_X86_64 {
            assert_eq!(run(&filter, arch, 133, 0, 0), 0x0005_0001);
        } else {
            // AArch64 has no mknod syscall. Its number 133 is rt_sigsuspend.
            assert_eq!(run(&filter, arch, 133, 0, 0), 0x7fff_0000);
        }
        assert_eq!(run(&filter, 0, read, 0, 0), 0x8000_0000);
    }
}

#[test]
fn bubblewrap_never_mounts_an_unverified_external_git_pointer_target() {
    let workspace = Temp::new();
    let external = Temp::new();
    let root = &workspace.0;
    let outside = &external.0;
    fs::write(
        root.join(".git"),
        format!("gitdir: {}\n", outside.display()),
    )
    .unwrap();
    fs::write(outside.join("gitdir"), "/different/checkout/.git\n").unwrap();
    let metadata = GitMetadata::scan(root, &root.join("unused-private-dir")).unwrap();
    assert!(metadata.repositories.is_empty());
    assert!(!metadata.paths.contains(outside));
    let error = bubblewrap_command(Path::new("/usr/bin/bwrap"), root, &root.join("private"), root, ":")
        .unwrap_err();
    assert!(error.contains("could not verify Git paths"));
}

#[cfg(unix)]
#[test]
fn bubblewrap_refuses_external_hardlinks_and_accepts_workspace_only_aliases() {
    let temp = Temp::new();
    let root = temp.0.join("workspace");
    let app_data = temp.0.join("data");
    fs::create_dir(&root).unwrap();
    let original = root.join("original.txt");
    fs::write(&original, "fixture").unwrap();
    fs::hard_link(&original, root.join("local-alias.txt")).unwrap();
    let git = GitMetadata::scan(&root, &app_data).unwrap();
    assert!(workspace_sandbox_preflight(&root, &app_data, &git, true).unwrap().sockets.is_empty());
    let external = temp.0.join("outside.txt");
    fs::hard_link(&original, &external).unwrap();
    let error = bubblewrap_command(Path::new("/usr/bin/bwrap"), &root, &app_data, &root, ":")
        .unwrap_err();
    assert!(error.contains("hard link outside the workspace"), "{error}");
    #[cfg(target_os = "macos")]
    {
        let error = sandbox_command(&root, &app_data, &root, ":").unwrap_err();
        assert!(error.contains("hard link outside the workspace"), "{error}");
    }
    assert_eq!(fs::read_to_string(external).unwrap(), "fixture");
}

#[cfg(unix)]
#[test]
fn shell_sandboxes_reject_workspace_aliases_for_git_config_includes_and_hooks() {
    let temp = Temp::new();
    let root = &temp.0;
    let app_data = root.join("private");
    let git = |args: &[&str]| {
        assert!(std::process::Command::new("git").current_dir(root)
            .args(args).status().unwrap().success());
    };
    git(&["init", "-q"]);
    fs::create_dir(root.join("custom-hooks")).unwrap();
    fs::write(root.join("custom-hooks/pre-commit"), "#!/bin/sh\n:\n").unwrap();
    fs::write(root.join("included.cfg"), "[user]\nname = Fixture\n").unwrap();
    git(&["config", "--local", "core.hooksPath", "custom-hooks"]);
    git(&["config", "--local", "include.path", "../included.cfg"]);

    for protected in [".git/config", "included.cfg", "custom-hooks/pre-commit"] {
        let alias = root.join("workspace-alias");
        fs::hard_link(root.join(protected), &alias).unwrap();
        let error = bubblewrap_command(Path::new("/usr/bin/bwrap"), root, &app_data, root, ":")
            .unwrap_err();
        assert!(error.contains("hard link to protected Git"), "{protected}: {error}");
        #[cfg(target_os = "macos")]
        {
            let error = sandbox_command(root, &app_data, root, ":").unwrap_err();
            assert!(error.contains("hard link to protected Git"), "{protected}: {error}");
        }
        fs::remove_file(alias).unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn shell_sandboxes_protect_custom_hooks_and_included_git_configs() {
    let temp = Temp::new();
    let root = temp.0.canonicalize().unwrap();
    let private = root.join("private");
    let git = |args: &[&str]| {
        assert!(std::process::Command::new("git").current_dir(&root)
            .args(args).status().unwrap().success());
    };
    git(&["init", "-q"]);
    fs::create_dir(root.join("custom-hooks")).unwrap();
    fs::write(root.join("custom-hooks/pre-commit"), "fixture hook").unwrap();
    fs::write(root.join("included.cfg"), "[user]\nname = Fixture\n").unwrap();
    git(&["config", "--local", "core.hooksPath", "custom-hooks"]);
    git(&["config", "--local", "--add", "include.path", "../included.cfg"]);
    git(&["config", "--local", "--add", "include.path", "../missing.cfg"]);

    let (command, guard) = bubblewrap_command(Path::new("/usr/bin/bwrap"), &root, &private, &root, ":").unwrap();
    let args: Vec<_> = command.as_std().get_args().collect();
    for (source, destination) in [
        (root.join("custom-hooks"), "/workspace/custom-hooks"),
        (root.join("included.cfg"), "/workspace/included.cfg"),
    ] {
        assert!(args.windows(3).any(|args| args == ["--ro-bind", source.to_str().unwrap(), destination]));
    }
    assert!(args.windows(3).any(|args| args == ["--ro-bind", "/dev/null", "/workspace/missing.cfg"]));
    assert_eq!(fs::metadata(root.join("missing.cfg")).unwrap().len(), 0);
    guard.finish().unwrap();
    #[cfg(target_os = "macos")]
    for path in ["custom-hooks/pre-commit", "included.cfg", "missing.cfg"] {
        let output = sandbox_command(&root, &private, &root, &format!("printf changed > {path}")).unwrap()
            .output().await.unwrap();
        assert!(!output.status.success(), "{path}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Operation not permitted"), "{output:?}");
    }
    assert_eq!(fs::read_to_string(root.join("custom-hooks/pre-commit")).unwrap(), "fixture hook");
    assert_eq!(fs::read_to_string(root.join("included.cfg")).unwrap(), "[user]\nname = Fixture\n");
    assert!(!root.join("missing.cfg").exists());

    fs::create_dir_all(root.join(".husky/_")).unwrap();
    fs::write(root.join(".husky/pre-commit"), "fixture hook").unwrap();
    git(&["config", "--local", "core.hooksPath", ".husky/_"]);
    let (command, guard) = bubblewrap_command(Path::new("/usr/bin/bwrap"), &root, &private, &root, ":").unwrap();
    let args: Vec<_> = command.as_std().get_args().collect();
    assert!(args.windows(3).any(|args| args == ["--ro-bind", root.join(".husky").to_str().unwrap(), "/workspace/.husky"]));
    guard.finish().unwrap();
    #[cfg(target_os = "macos")]
    {
        let output = sandbox_command(&root, &private, &root, "printf changed > .husky/pre-commit")
            .unwrap().output().await.unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(fs::read_to_string(root.join(".husky/pre-commit")).unwrap(), "fixture hook");
    }
}

#[cfg(unix)]
#[test]
fn bubblewrap_masks_new_git_metadata_and_missing_hooks_before_launch() {
    use std::os::unix::fs::PermissionsExt;
    let temp = Temp::new();
    let root = temp.0.canonicalize().unwrap();
    let private = root.join("private");
    let (command, guard) = bubblewrap_command(Path::new("/usr/bin/bwrap"), &root, &private, &root, ":").unwrap();
    let args: Vec<_> = command.as_std().get_args().collect();
    let git = root.join(".git");
    assert!(args.windows(3).any(|args| args == ["--ro-bind", git.to_str().unwrap(), "/workspace/.git"]));
    assert!(!is_git_directory(&git));
    assert_eq!(git.read_dir().unwrap().count(), 0);
    assert_eq!(git.metadata().unwrap().permissions().mode() & 0o222, 0);
    drop(guard);
    assert!(!git.exists());

    let init = std::process::Command::new("git").args(["init", "-q"]).current_dir(&root).status().unwrap();
    assert!(init.success());
    let set = std::process::Command::new("git")
        .args(["config", "--local", "core.hooksPath", ".githooks/_"])
        .current_dir(&root).status().unwrap();
    assert!(set.success());
    let (command, guard) = bubblewrap_command(Path::new("/usr/bin/bwrap"), &root, &private, &root, ":").unwrap();
    let args: Vec<_> = command.as_std().get_args().collect();
    let hooks = root.join(".githooks/_");
    assert!(args.windows(3).any(|args| args == ["--ro-bind", hooks.to_str().unwrap(), "/workspace/.githooks/_"]));
    assert_eq!(hooks.read_dir().unwrap().count(), 0);
    guard.finish().unwrap();
    assert!(!root.join(".githooks").exists());
    assert!(is_git_directory(&git));
}

#[cfg(unix)]
#[test]
fn bubblewrap_rejects_bytes_planted_in_an_owned_git_stub() {
    use std::os::unix::fs::PermissionsExt;
    let temp = Temp::new();
    let root = temp.0.canonicalize().unwrap();
    let private = root.join("private");
    let mut command = tokio::process::Command::new("bwrap");
    let mut guard = BubblewrapProtectedGuard::new(&root).unwrap();
    let config = root.join("missing.cfg");
    guard.add_mounts(&mut command, &root, &private, [(config.clone(), GitMountKind::File)].into_iter().collect()).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&config, "fixture replacement").unwrap();
    assert!(guard.finish().unwrap_err().contains("protected Git path"));
    assert!(!config.exists());
    assert!(!root.join(".git").exists());
}

#[cfg(unix)]
#[test]
fn bubblewrap_pins_pure_and_mixed_parents_and_cleans_swapped_targets() {
    let temp = Temp::new();
    let root = temp.0.canonicalize().unwrap();
    fs::create_dir_all(root.join(".husky/_")).unwrap();
    fs::write(root.join(".husky/_/pre-commit"), "fixture").unwrap();
    fs::create_dir(root.join(".husky/_/nested")).unwrap();
    fs::write(root.join(".husky/_/nested/gated.cfg"), "fixture").unwrap();
    fs::write(root.join(".husky/_/nested/other"), "fixture").unwrap();
    fs::create_dir(root.join("work")).unwrap();
    fs::write(root.join("work/source.txt"), "source").unwrap();
    fs::write(root.join("work/included.cfg"), "original").unwrap();
    let private = root.join("private");
    let mut command = tokio::process::Command::new("bwrap");
    let mut guard = BubblewrapProtectedGuard::new(&root).unwrap();
    let paths = [
        (root.join(".husky/_"), GitMountKind::Directory),
        (root.join(".husky/_/nested/gated.cfg"), GitMountKind::File),
        (root.join("work/included.cfg"), GitMountKind::File),
        (root.join("work/missing.cfg"), GitMountKind::File),
    ].into_iter().collect();
    guard.add_mounts(&mut command, &root, &private, paths).unwrap();
    let args: Vec<_> = command.as_std().get_args().collect();
    assert!(args.windows(3).any(|args| args == ["--ro-bind", root.join(".husky").to_str().unwrap(), "/workspace/.husky"]));
    assert!(args.windows(3).any(|args| args == ["--ro-bind", root.join(".husky/_/nested").to_str().unwrap(), "/workspace/.husky/_/nested"]));
    assert!(args.windows(3).any(|args| args == ["--bind", root.join("work").to_str().unwrap(), "/workspace/work"]));
    fs::rename(root.join("work"), root.join("moved")).unwrap();
    fs::create_dir(root.join("work")).unwrap();
    fs::write(root.join("work/source.txt"), "keep this").unwrap();
    fs::write(root.join("work/included.cfg"), "planted").unwrap();
    fs::write(root.join("work/missing.cfg"), "also planted").unwrap();
    assert!(guard.finish().unwrap_err().contains("protected Git path or its parent was replaced"));
    assert!(!root.join("work/included.cfg").exists());
    assert!(!root.join("work/missing.cfg").exists());
    assert!(!root.join("moved/missing.cfg").exists());
    assert!(!root.join(".git").exists());
    assert_eq!(fs::read_to_string(root.join("moved/included.cfg")).unwrap(), "original");
    assert_eq!(fs::read_to_string(root.join("work/source.txt")).unwrap(), "keep this");
}

#[cfg(unix)]
#[test]
fn bubblewrap_rejects_a_hooks_path_that_can_be_redirected_by_symlink() {
    use std::os::unix::fs::symlink;
    let temp = Temp::new();
    let root = temp.0.canonicalize().unwrap();
    fs::create_dir(root.join("real-hooks")).unwrap();
    symlink("real-hooks", root.join("linked-hooks")).unwrap();
    for args in [
        &["init", "-q"][..],
        &["config", "--local", "core.hooksPath", "linked-hooks"][..],
    ] {
        assert!(std::process::Command::new("git").current_dir(&root).args(args)
            .status().unwrap().success());
    }
    let error = bubblewrap_command(Path::new("/usr/bin/bwrap"), &root, &root.join("private"), &root, ":")
        .unwrap_err();
    assert!(error.contains("protected Git path is a link"));
}

#[cfg(unix)]
#[test]
fn bubblewrap_masks_workspace_socket_after_the_workspace_mount() {
    use std::os::unix::{fs::symlink, net::UnixListener};

    let workspace = Temp(
        std::path::Path::new("/tmp")
            .canonicalize()
            .unwrap()
            .join(format!("panda-socket-{}", uuid::Uuid::new_v4())),
    );
    fs::create_dir(&workspace.0).unwrap();
    let root = &workspace.0;
    let _socket = UnixListener::bind(root.join("host.sock")).unwrap();
    symlink("host.sock", root.join("alias")).unwrap();
    let (command, _guard) = bubblewrap_command(
        Path::new("/usr/bin/bwrap"),
        root,
        &root.join("private"),
        root,
        ":",
    )
    .unwrap();
    let args: Vec<_> = command.as_std().get_args().collect();
    let mount = args
        .windows(3)
        .position(|args| {
            args == [
                std::ffi::OsStr::new("--bind"),
                root.as_os_str(),
                std::ffi::OsStr::new("/workspace"),
            ]
        })
        .unwrap();
    assert!(args[mount + 3..]
        .windows(3)
        .any(|args| { args == ["--ro-bind", "/dev/null", "/workspace/host.sock"] }));
    assert!(!args.contains(&std::ffi::OsStr::new("/workspace/alias")));
}
