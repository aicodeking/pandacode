use super::*;

pub(super) struct Managed {
    pub(super) process: OwnedChild,
    pub(super) port: u16,
    pub(super) _stderr: tokio::task::JoinHandle<Option<String>>,
    pub(super) loaded: LocalLoadedModel,
    pub(super) identity: installer::MlxIdentity,
}

pub(super) struct StartingChild {
    pub(super) pid: u32,
    pub(super) process: OwnedChild,
}

pub(super) struct Startup<'a> {
    pub(super) runtime: &'a Runtime,
    pub(super) pid: u32,
}

impl Startup<'_> {
    pub(super) fn poll_child(&self) -> Result<Option<std::process::ExitStatus>> {
        let mut startup = lock(&self.runtime.startup);
        startup.as_mut().filter(|child| child.pid == self.pid)
            .ok_or("The managed MLX startup was cancelled.")?
            .process.child.try_wait()
            .map_err(|_| "Could not check the MLX server process.".into())
    }

    pub(super) fn take(&self) -> Option<StartingChild> {
        let mut startup = lock(&self.runtime.startup);
        if startup.as_ref().is_some_and(|child| child.pid == self.pid) {
            startup.take()
        } else {
            None
        }
    }
}

impl Drop for Startup<'_> {
    fn drop(&mut self) {
        // Child ownership and reaping leave the runtime lock together.
        if let Some(starting) = self.take() {
            self.runtime.stop_in_background(starting.process);
        }
    }
}

pub(super) struct OwnedChild {
    pub(super) group: Option<ProcessGroup>,
    pub(super) child: Child,
}

impl OwnedChild {
    pub(super) async fn stop_async(mut self) -> Result<()> {
        tokio::task::spawn_blocking(move || self.stop()).await
            .map_err(|_| "Could not join the managed MLX process cleanup.".to_owned())?
    }

    pub(super) fn stop(&mut self) -> Result<()> {
        drop(self.group.take());
        let killed = self.child.start_kill();
        let deadline = Instant::now() + Duration::from_secs(2);
        // `try_wait` reaps on exit and lets synchronous shutdown callers use the same bound.
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return Ok(()),
                Ok(None) => (),
                Err(error) => {
                    return Err(format!("Could not reap the managed MLX process: {error}"))
                }
            }
            if Instant::now() >= deadline {
                let detail = killed
                    .err()
                    .map_or_else(|| "timed out".into(), |error| error.to_string());
                return Err(format!("Could not stop the managed MLX process: {detail}"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        // A cancelled startup may drop its child before it becomes the managed server.
        if self.group.is_some() {
            if let Err(error) = self.stop() {
                eprintln!("{error}");
            }
        }
    }
}

pub(super) fn executable() -> Option<(PathBuf, &'static [&'static str])> {
    let venv = dirs::home_dir().map(|home| home.join(".pandacode/mlx-venv/bin/mlx_lm.server"));
    installer::find_executable("mlx_lm.server")
        .or_else(|| venv.filter(|p| p.is_file()))
        .map(|path| (path, &[][..]))
        .or_else(|| {
            installer::find_executable("python3").map(|path| (path, &["-m", "mlx_lm.server"][..]))
        })
}

pub(in crate::local_models) fn available() -> bool {
    executable().is_some_and(|(_, args)| args.is_empty())
}

pub(in crate::local_models) async fn installed() -> bool {
    let Some((program, args)) = executable() else {
        return false;
    };
    if args.is_empty() {
        return true;
    }
    tokio::time::timeout(
        Duration::from_secs(2),
        Command::new(program)
            .args([
                "-c",
                "import importlib.util, sys; sys.exit(importlib.util.find_spec('mlx_lm') is None)",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status(),
    )
    .await
    .is_ok_and(|result| result.is_ok_and(|status| status.success()))
}

#[cfg(target_os = "macos")]
pub(super) async fn owns_listener(pid: u32, port: u16) -> bool {
    let expected = format!("n127.0.0.1:{port}");
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        Command::new("/usr/sbin/lsof")
            .args([
                "-nP",
                "-a",
                "-p",
                &pid.to_string(),
                &format!("-iTCP:{port}"),
                "-sTCP:LISTEN",
                "-Fn",
            ])
            .env_clear()
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await;
    matches!(result, Ok(Ok(output)) if output.status.success()
        && String::from_utf8_lossy(&output.stdout).lines().any(|line| line == expected))
}

#[cfg(target_os = "linux")]
pub(super) async fn owns_listener(pid: u32, port: u16) -> bool {
    crate::blocking(move || {
        let root = PathBuf::from(format!("/proc/{pid}"));
        let table = std::fs::read_to_string(root.join("net/tcp")).map_err(|err| err.to_string())?;
        let address = format!("{:08X}:{port:04X}", u32::from_ne_bytes([127, 0, 0, 1]));
        let sockets: Vec<_> = table
            .lines()
            .skip(1)
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                (fields.nth(1)? == address && fields.nth(1)? == "0A")
                    .then(|| format!("socket:[{}]", fields.nth(5).unwrap_or("")))
            })
            .collect();
        Ok(std::fs::read_dir(root.join("fd"))
            .map_err(|err| err.to_string())?
            .flatten()
            .any(|fd| {
                std::fs::read_link(fd.path()).is_ok_and(|target| {
                    sockets
                        .iter()
                        .any(|socket| target.as_os_str() == socket.as_str())
                })
            }))
    })
    .await
    .unwrap_or(false)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) async fn owns_listener(_: u32, _: u16) -> bool {
    false
}

pub(super) async fn read_stderr(mut stderr: tokio::process::ChildStderr) -> Option<String> {
    const LIMIT: usize = 16 * 1024;
    let mut bytes = Vec::new();
    (&mut stderr)
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    if bytes.len() > LIMIT {
        // Drain the pipe without publishing a potentially partial credential.
        let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        return None;
    }
    let message = hosts::redact_error(&String::from_utf8_lossy(&bytes), None);
    let message = message.trim();
    (!message.is_empty())
        .then(|| message[..message.floor_char_boundary(message.len().min(500))].to_owned())
}

pub(super) fn stop(mut process: Managed) -> Result<()> {
    process.process.stop()
}

#[cfg(target_os = "macos")]
pub(super) fn memory_bytes(pid: u32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
    // SAFETY: proc_pidinfo receives a writable output buffer of the requested flavor and size.
    unsafe {
        if libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        ) != size
        {
            return None;
        }
        Some(info.assume_init().pti_resident_size)
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn memory_bytes(_: u32) -> Option<u64> {
    None
}
