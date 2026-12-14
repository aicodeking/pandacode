use super::*;

#[cfg(target_os = "linux")]
pub(super) fn sandbox_command(
    root: &Path,
    app_data: &Path,
    cwd: &Path,
    script: &str,
) -> Result<(tokio::process::Command, BubblewrapProtectedGuard)> {
    let path = ["/usr/bin/bwrap", "/bin/bwrap", "/usr/local/bin/bwrap"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .ok_or("Workspace commands need Bubblewrap on Linux.")?;
    bubblewrap_command(Path::new(path), root, app_data, cwd, script)
}

#[cfg(any(target_os = "linux", all(unix, test)))]
pub(super) fn bubblewrap_command(
    path: &Path,
    root: &Path,
    app_data: &Path,
    cwd: &Path,
    script: &str,
) -> Result<(tokio::process::Command, BubblewrapProtectedGuard)> {
    let mut protected = BubblewrapProtectedGuard::new(root)?;
    let git = GitMetadata::scan(root, app_data)?;
    let preflight = workspace_sandbox_preflight(root, app_data, &git, true)?;
    let inside = Path::new("/workspace").join(
        cwd.strip_prefix(root)
            .map_err(|_| "Invalid command directory.")?,
    );
    let mut command = tokio::process::Command::new(path);
    command.env_clear().args([
        "--unshare-all",
        "--die-with-parent",
        "--cap-drop",
        "ALL",
        "--ro-bind",
        "/usr",
        "/usr",
    ]);
    for path in ["/bin", "/lib", "/lib64", "/etc/ld.so.cache"] {
        if Path::new(path).exists() {
            command.args(["--ro-bind", path, path]);
        }
    }
    command
        .args([
            "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--bind",
        ])
        .arg(root)
        .arg("/workspace");
    protected.add_mounts(&mut command, root, app_data, preflight.git_paths)?;
    for socket in preflight.sockets {
        command
            .args(["--ro-bind", "/dev/null"])
            .arg(Path::new("/workspace").join(socket));
    }
    if let Ok(relative) = app_data.strip_prefix(root) {
        command
            .arg("--tmpfs")
            .arg(Path::new("/workspace").join(relative));
    }
    #[cfg(target_os = "linux")]
    install_unix_socket_filter(&mut command)?;
    command.arg("--chdir").arg(inside).args([
        "--setenv",
        "PATH",
        "/usr/bin:/bin",
        "--setenv",
        "HOME",
        "/workspace",
        "--setenv",
        "TMPDIR",
        "/tmp",
        "--",
        "/bin/sh",
        "-c",
        script,
    ]);
    Ok((command, protected))
}

#[cfg(any(target_os = "linux", test))]
pub(super) const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;

#[cfg(any(target_os = "linux", test))]
pub(super) const AUDIT_ARCH_AARCH64: u32 = 0xc000_00b7;

#[cfg(any(target_os = "linux", test))]
pub(super) fn build_unix_socket_deny_seccomp_bpf(arch: u32) -> Result<Vec<u8>> {
    const LOAD: u16 = 0x20;
    const EQ: u16 = 0x15;
    const BITS: u16 = 0x45;
    const AND: u16 = 0x54;
    const RET: u16 = 0x06;
    const KILL: u32 = 0x8000_0000;
    const ALLOW: u32 = 0x7fff_0000;
    const EPERM: u32 = 0x0005_0001;
    let (socket, connect, socketpair, mknod, mknodat) = match arch {
        AUDIT_ARCH_X86_64 => (41, 42, 53, Some(133), 259),
        AUDIT_ARCH_AARCH64 => (198, 203, 199, None, 33),
        _ => return Err("Unix socket isolation is unavailable on this architecture.".into()),
    };
    // cBPF cannot read connect's sockaddr pointer. Deny connect in this
    // network-unshared sandbox, and deny AF_UNIX socket creation for sendto.
    let mut instructions = vec![
        (LOAD, 0, 0, 4), // seccomp_data.arch
        (EQ, 1, 0, arch),
        (RET, 0, 0, KILL),
        (LOAD, 0, 0, 0),           // seccomp_data.nr
        (BITS, 0, 1, 0x4000_0000), // reject the x32 syscall ABI
        (RET, 0, 0, KILL),
        (EQ, 0, 1, 425), // io_uring_setup can submit socket operations in-kernel
        (RET, 0, 0, EPERM),
        (EQ, 0, 1, connect),
        (RET, 0, 0, EPERM),
        (EQ, 0, 1, mknodat),
        (RET, 0, 0, EPERM),
    ];
    if let Some(mknod) = mknod {
        instructions.extend([(EQ, 0, 1, mknod), (RET, 0, 0, EPERM)]);
    }
    instructions.extend([
        (EQ, 0, 4, socketpair),
        (LOAD, 0, 0, 24), // args[1]: socket type, plus optional flags
        (AND, 0, 0, 15),
        (EQ, 0, 5, 2), // SOCK_DGRAM pairs can redirect sendto to a pathname
        (RET, 0, 0, EPERM),
        (EQ, 0, 3, socket),
        (LOAD, 0, 0, 16), // low word of seccomp_data.args[0] on both architectures
        (EQ, 0, 1, 1),    // Linux AF_UNIX
        (RET, 0, 0, EPERM),
        (RET, 0, 0, ALLOW),
    ]);
    let mut bytes = Vec::with_capacity(instructions.len() * 8);
    for (code, yes, no, operand) in instructions {
        bytes.extend_from_slice(&code.to_ne_bytes());
        bytes.extend_from_slice(&[yes, no]);
        bytes.extend_from_slice(&operand.to_ne_bytes());
    }
    Ok(bytes)
}

#[cfg(target_os = "linux")]
pub(super) fn install_unix_socket_filter(command: &mut tokio::process::Command) -> Result<()> {
    use std::{
        io::{Seek, SeekFrom},
        os::fd::{AsRawFd, FromRawFd},
    };
    let arch = if cfg!(target_arch = "x86_64") {
        AUDIT_ARCH_X86_64
    } else if cfg!(all(target_arch = "aarch64", target_endian = "little")) {
        AUDIT_ARCH_AARCH64
    } else {
        return Err("Unix socket isolation is unavailable on this architecture.".into());
    };
    let bytes = build_unix_socket_deny_seccomp_bpf(arch)?;
    let fd = unsafe { libc::memfd_create(c"pandacode-seccomp".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(message(std::io::Error::last_os_error()));
    }
    let mut filter = unsafe { fs::File::from_raw_fd(fd) };
    filter
        .write_all(&bytes)
        .and_then(|_| filter.seek(SeekFrom::Start(0)))
        .map_err(message)?;
    command.arg("--seccomp").arg(fd.to_string());
    // The command owns the file. Clear CLOEXEC in the Bubblewrap child only.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(filter.as_raw_fd(), libc::F_SETFD, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(())
}
