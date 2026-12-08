use super::{hosts, installer, lock, published_snapshot::Published, types::*, LocalModelsState};

use crate::{providers::ProcessGroup, Result};

use std::{
    path::PathBuf,
    process::Stdio,
    sync::Mutex,
    time::{Duration, Instant},
};

use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
};

pub(super) const MLX_SETUP: &str =
    "Install mlx-lm first (e.g. pip install mlx-lm or uv tool install mlx-lm) before downloading local MLX models";

#[derive(Default)]
pub(super) struct Runtime {
    pub exclusive: tokio::sync::Mutex<()>,
    managed: Mutex<Option<Managed>>,
    startup: Mutex<Option<StartingChild>>,
    pending_stops: Mutex<Vec<tokio::sync::watch::Receiver<Option<Result<()>>>>>,
    status: Published<Option<LocalLoadedModel>>,
}

pub(super) fn managed_endpoint_url(endpoint: &str) -> Result<reqwest::Url> {
    let mut url = hosts::validate_endpoint_url(endpoint)?.url;
    if url.scheme() != "http"
        || !matches!(url.host_str(), Some("localhost" | "127.0.0.1"))
        || !matches!(url.path(), "/" | "/v1" | "/v1/")
    {
        return Err("Managed MLX needs a built-in HTTP endpoint on 127.0.0.1.".into());
    }
    url.set_host(Some("127.0.0.1"))
        .map_err(|_| "Invalid managed MLX address.")?;
    Ok(url)
}

pub(super) fn managed_host(host: &hosts::Host) -> Result<hosts::Host> {
    if !host.enabled {
        return Err("Enable the built-in MLX host before starting it.".into());
    }
    let mut host = host.clone();
    host.url = managed_endpoint_url(&host.url)?.to_string();
    Ok(host)
}

async fn health_status(conn: &hosts::Connection) -> Result<reqwest::StatusCode> {
    let health = conn
        .root_request(reqwest::Method::GET, "/health")
        .timeout(Duration::from_millis(600));
    hosts::receive(health)
        .await
        .map(|response| response.status())
}

async fn probe_managed_health(conn: &hosts::Connection) -> bool {
    use reqwest::{Method, StatusCode};
    match health_status(conn).await {
        Ok(StatusCode::OK) => true,
        Ok(StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED) => {
            let models = conn
                .request(Method::GET, "/v1/models")
                .timeout(Duration::from_millis(600));
            hosts::receive(models)
                .await
                .is_ok_and(|response| response.status() == StatusCode::OK)
        }
        _ => false,
    }
}

pub(super) async fn verified_ready(
    conn: &hosts::Connection,
    verify: impl std::future::Future<Output = bool>,
) -> bool {
    verify.await && probe_managed_health(conn).await
}

impl Runtime {
    pub fn running(&self) -> bool {
        self.status.load().is_some()
    }

    pub fn loaded(&self) -> Option<LocalLoadedModel> {
        self.status.load().as_ref().clone()
    }

    pub(super) fn refresh_status(&self) {
        let Ok(mut managed) = self.managed.try_lock() else {
            return;
        };
        let Some(process) = managed.as_mut() else {
            return;
        };
        let exited = match process.process.child.try_wait() {
            Ok(None) => {
                let mut model = process.loaded.clone();
                if let Some(rss) = process.process.child.id().and_then(memory_bytes) {
                    model.memory_bytes = rss;
                }
                self.status.replace(Some(model));
                None
            }
            Ok(Some(_)) => {
                self.status.replace(None);
                managed.take()
            }
            Err(_) => {
                self.status.replace(None);
                None
            }
        };
        drop(managed);
        if let Some(exited) = exited {
            self.stop_in_background(exited.process);
        }
    }

    #[cfg(test)]
    pub(super) fn with_managed_lock(&self, action: impl FnOnce()) {
        let _managed = lock(&self.managed);
        action();
    }

    pub async fn verify_listener(&self, model_id: &str, port: u16) -> Result<()> {
        let child_pid = || {
            let mut managed = lock(&self.managed);
            let process = managed.as_mut()?;
            (process.loaded.model_id == model_id
                && process.port == port
                && matches!(process.process.child.try_wait(), Ok(None)))
            .then(|| process.process.child.id())
            .flatten()
        };
        if let Some(pid) = child_pid() {
            if owns_listener(pid, port).await && child_pid() == Some(pid) {
                return Ok(());
            }
        }
        Err("The managed MLX process no longer owns the 127.0.0.1 listener.".into())
    }

    /// The caller holds `exclusive` for the management operation or inference round.
    pub async fn start(
        &self,
        state: &LocalModelsState,
        model: &LocalCatalogModel,
        identity: installer::MlxIdentity,
        configured_host: &hosts::Host,
        epoch: u64,
    ) -> Result<()> {
        if !super::hardware::mlx_supported() {
            return Err("MLX requires Apple Silicon (macOS), or connect a LAN Mac host.".into());
        }
        let host = managed_host(configured_host)?;
        let path = identity.path.clone();
        self.start_at(
            state,
            model,
            &host,
            identity,
            Some((configured_host, epoch)),
            |port| async move {
                if !installed().await {
                    return Err(MLX_SETUP.into());
                }
                let (program, args) = executable().ok_or(MLX_SETUP)?;
                let mut command = Command::new(program);
                command
                    .args(args)
                    .arg("--model")
                    .arg(path)
                    .args(["--host", "127.0.0.1", "--port"])
                    .arg(port.to_string())
                    .env("HF_HUB_OFFLINE", "1")
                    .env("TRANSFORMERS_OFFLINE", "1")
                    .env("HF_HUB_DISABLE_TELEMETRY", "1");
                Ok(command)
            },
        )
        .await
    }

    async fn start_at<F>(
        &self,
        state: &LocalModelsState,
        model: &LocalCatalogModel,
        host: &hosts::Host,
        identity: installer::MlxIdentity,
        revision: Option<(&hosts::Host, u64)>,
        prepare: impl FnOnce(u16) -> F,
    ) -> Result<()>
    where
        F: std::future::Future<Output = Result<Command>>,
    {
        let port = hosts::validate_endpoint_url(&host.url)?
            .url
            .port_or_known_default()
            .ok_or("The MLX endpoint needs a port.")?;
        let check_host = || {
            let config = lock(&state.config);
            if state.stopped.is_cancelled() {
                return Err("PandaCode is shutting down.".into());
            }
            if revision.is_some_and(|(host, epoch)| {
                !host.enabled
                    || config.config_epoch(&host.id) != epoch
                    || !config
                        .hosts()
                        .iter()
                        .any(|current| current.same_config(host))
            }) {
                return Err("The MLX host changed while loading.".to_owned());
            }
            Ok(config)
        };
        drop(check_host()?);
        let conn = hosts::Connection::new(host, None).await?;
        self.refresh_status();
        let serving_install = || lock(&self.managed).as_ref().is_some_and(|loaded| {
            loaded.loaded.model_id == model.id && loaded.identity == identity
        });
        if serving_install()            && self.verify_listener(&model.id, port).await.is_ok()
            && probe_managed_health(&conn).await
            && self.verify_listener(&model.id, port).await.is_ok()
            && serving_install()
        {
            return Ok(());
        }
        drop(check_host()?);
        self.shutdown_async().await?;
        {
            let config = check_host()?;
            state.publish_monitor(&config);
        }
        let mut command = prepare(port).await?;
        // Never take over a listener owned by another process.
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).map_err(|_| {
            format!("Port {port} is in use. Add the existing server as a custom MLX host or stop it before loading.")
        })?;
        drop(listener);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let (startup, mut stderr) = {
            let _config = check_host()?;
            let child = command.spawn().map_err(|error| format!("Could not start mlx-lm: {error}"))?;
            let pid = child.id().ok_or("Could not identify the managed MLX process.")?;
            let mut process = OwnedChild { child, group: Some(ProcessGroup::register(Some(pid))) };
            let stderr = process.child.stderr.take().ok_or("Could not capture MLX startup errors.")?;
            let old = lock(&self.startup).replace(StartingChild { pid, process });
            debug_assert!(old.is_none(), "MLX startup must hold the exclusive operation lock");
            (Startup { runtime: self, pid }, tokio::spawn(read_stderr(stderr)))
        };
        let pid = startup.pid;
        let deadline = Instant::now() + Duration::from_secs(150);
        loop {
            if let Some(status) = startup.poll_child()? {
                let detail = tokio::time::timeout(Duration::from_millis(200), &mut stderr)
                    .await
                    .ok()
                    .and_then(|result| result.ok())
                    .flatten();
                return Err(match detail {
                    Some(detail) => format!("The MLX server exited during startup ({status}): {detail}"),
                    None => format!("The MLX server exited during startup ({status}). Check that mlx-lm supports this model."),
                });
            }
            if Instant::now() >= deadline {
                return Err("The MLX server did not become ready in time.".into());
            }
            let ready = tokio::select! {
                _ = state.stopped.cancelled() => return Err("PandaCode is shutting down.".into()),
                response = verified_ready(&conn, owns_listener(pid, port)) => response,
            };
            if ready
                && owns_listener(pid, port).await
                && startup.poll_child()?.is_none()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let config = check_host()?;
        let mut managed = lock(&self.managed);
        if state.stopped.is_cancelled() {
            return Err("PandaCode is shutting down.".into());
        }
        let process = startup.take().ok_or("The managed MLX startup was cancelled.")?.process;
        let next = Managed {
            process,
            port,
            identity,
            _stderr: stderr,
            loaded: LocalLoadedModel {
                can_unload: true,
                model_id: model.id.clone(),
                name: model.name.clone(),
                runtime: LocalRuntime::Mlx,
                host_id: host.id.clone(),
                host_name: host.name.clone(),
                memory_bytes: model.download_bytes,
                vram_bytes: None,
                context_window: (model.context_window > 0).then_some(model.context_window),
                expires_at_ms: None,
            },
        };
        self.status.replace(Some(next.loaded.clone()));
        let previous = managed.replace(next);
        drop(managed);
        drop(config);
        if let Some(previous) = previous {
            self.stop_in_background(previous.process);
        }
        state.monitor.wake.notify_one();
        Ok(())
    }

    pub async fn retire_replaced_install(&self, id: &str, identity: &installer::MlxIdentity) -> Result<()> {
        self.reap_matching_async(|managed| managed.loaded.model_id == id && managed.identity != *identity).await
    }

    pub async fn unload(&self, id: &str) -> Result<()> {
        self.reap_matching_async(|managed| managed.loaded.model_id == id).await
    }

    async fn shutdown_async(&self) -> Result<()> {
        let startup = lock(&self.startup).take();
        if let Some(startup) = startup {
            self.stop_in_background(startup.process);
        }
        self.reap_matching_async(|_| true).await
    }

    // Keep a completion receipt even if a startup future is dropped. The
    // next operation must wait for the previous listener to be reaped.
    fn stop_in_background(&self, process: OwnedChild) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            drop(process);
            return;
        };
        let (finished, pending) = tokio::sync::watch::channel(None);
        lock(&self.pending_stops).push(pending);
        runtime.spawn(async move {
            finished.send_replace(Some(process.stop_async().await));
        });
    }

    async fn reap_matching_async(&self, matches: impl FnOnce(&Managed) -> bool) -> Result<()> {
        if let Some(process) = self.take_matching(matches) {
            self.stop_in_background(process.process);
        }
        let pending = lock(&self.pending_stops).clone();
        let mut outcome = Ok(());
        for mut stop in pending {
            match stop.wait_for(Option::is_some).await {
                Ok(result) => outcome = outcome.and(result.clone().expect("completed stop")),
                Err(_) => outcome = outcome.and(Err("Managed MLX process cleanup was interrupted.".into())),
            }
        }
        lock(&self.pending_stops).retain(|stop| stop.borrow().is_none() && stop.has_changed().is_ok());
        outcome
    }

    pub fn shutdown(&self) -> Result<()> {
        let startup = lock(&self.startup).take();
        let stopped = startup.map_or(Ok(()), |mut child| child.process.stop());
        stopped.and(self.reap_matching(|_| true, stop))
    }

    fn reap_matching(
        &self,
        matches: impl FnOnce(&Managed) -> bool,
        reap: impl FnOnce(Managed) -> Result<()>,
    ) -> Result<()> {
        self.take_matching(matches).map_or(Ok(()), reap)
    }

    fn take_matching(&self, matches: impl FnOnce(&Managed) -> bool) -> Option<Managed> {
        let mut managed = lock(&self.managed);
        if !managed.as_ref().is_some_and(matches) {
            return None;
        }
        self.status.replace(None);
        managed.take()
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[tokio::test]
async fn listener_identity_matches_the_exact_pid_and_ipv4_address() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    assert!(owns_listener(std::process::id(), port).await);
    assert!(!owns_listener(u32::MAX, port).await);

    let wildcard = std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap();
    assert!(!owns_listener(std::process::id(), wildcard.local_addr().unwrap().port()).await);
}

#[cfg(all(test, unix))]
#[test]
fn mlx_reap_socket_child_fixture() {
    use std::io::Write;
    let Some(port) = std::env::var_os("PANDACODE_TEST_MLX_REBIND_PORT") else {
        return;
    };
    let port = port.to_str().unwrap().parse::<u16>().unwrap();
    let _listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    std::io::stdout().write_all(b"R").unwrap();
    std::io::stdout().flush().unwrap();
    std::thread::sleep(Duration::from_secs(10));
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn mlx_stop_reaps_child_before_immediately_rebinding_its_port() {
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let runtime = Runtime::default();
    for attempt in 0..10 {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "local_models::mlx_runtime::mlx_reap_socket_child_fixture",
                "--nocapture",
            ])
            .env("PANDACODE_TEST_MLX_REBIND_PORT", port.to_string())
            .process_group(0)
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let group = ProcessGroup::register(child.id());
        let process = OwnedChild {
            child,
            group: Some(group),
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            while stdout.read_u8().await.unwrap() != b'R' {}
        })
        .await
        .unwrap();
        let pid = process.child.id().unwrap();
        if attempt % 2 == 0 {
            process.stop_async().await.unwrap();
        } else {
            runtime.stop_in_background(process);
            runtime.shutdown_async().await.unwrap();
        }
        assert_eq!(unsafe { libc::kill(pid as libc::pid_t, 0) }, -1);
        std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn mlx_health_child_fixture() {
    use std::io::{BufRead, BufReader, Write};
    let Ok(port) = std::env::var("PANDACODE_TEST_MLX_HEALTH_PORT") else {
        return;
    };
    let legacy = std::env::var_os("PANDACODE_TEST_MLX_LEGACY_HEALTH").is_some();
    let unavailable = PathBuf::from(std::env::var_os("PANDACODE_TEST_MLX_UNAVAILABLE").unwrap());
    let listener =
        std::net::TcpListener::bind(("127.0.0.1", port.parse::<u16>().unwrap())).unwrap();
    for incoming in listener.incoming() {
        let mut socket = incoming.unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 { continue; }
        let models = line.starts_with("GET /v1/models ");
        assert!(line.starts_with("GET /health ") || (legacy && models));
        while line != "\r\n" {
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) == 0 { break; }
        }
        if line.is_empty() { continue; }
        let status = if legacy && !models {
            "404 Not Found"
        } else if legacy || !unavailable.exists() {
            "200 OK"
        } else {
            "503 Service Unavailable"
        };
        let _ = write!(
            socket,
            "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[tokio::test]
async fn managed_mlx_reaps_and_restarts_a_listener_returning_503_on_reuse() {
    check_managed_reuse(false).await;
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[tokio::test]
async fn managed_mlx_reuses_legacy_listener_returning_404_with_models() {
    check_managed_reuse(true).await;
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
async fn check_managed_reuse(legacy: bool) {
    let dir = super::tests::Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let runtime = &state.mlx;
    let model = &super::catalog::curated()
        .iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Mlx)
        .unwrap()
        .model;
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut host = state.host(hosts::MLX).unwrap();
    host.url = format!("http://127.0.0.1:{port}");
    let unavailable = dir.0.join("health-unavailable");
    let child = |_| async {
        if unavailable.exists() {
            std::fs::remove_file(&unavailable).unwrap();
        }
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "local_models::mlx_runtime::mlx_health_child_fixture",
            ])
            .env("PANDACODE_TEST_MLX_HEALTH_PORT", port.to_string())
            .env("PANDACODE_TEST_MLX_UNAVAILABLE", &unavailable);
        if legacy {
            command.env("PANDACODE_TEST_MLX_LEGACY_HEALTH", "1");
        }
        Ok(command)
    };
    let _exclusive = runtime.exclusive.lock().await;
    let identity = |path, manifest| {
        let path = dir.0.join(path);
        std::fs::create_dir_all(&path).unwrap();
        installer::MlxIdentity::new(&path, manifest).unwrap()
    };
    let imported = identity("imported", None);
    let verified = identity("verified", Some([1; 32]));
    let task = async {
        runtime
            .start_at(&state, model, &host, imported.clone(), None, child)
            .await
            .unwrap();
        let first = lock(&runtime.managed)
            .as_ref()
            .unwrap()
            .process
            .child
            .id()
            .unwrap();
        assert!(owns_listener(first, port).await);
        if legacy {
            runtime.start_at(&state, model, &host, imported.clone(), None, |_| async {
                panic!("healthy process on the same installation should be reused")
            }).await.unwrap();
        } else {
            // Switch health only after startup completes, independently of probe retries.
            std::fs::write(&unavailable, b"").unwrap();
        }
        let second_install = if legacy { verified.clone() } else { imported.clone() };
        runtime.start_at(&state, model, &host, second_install.clone(), None, child)
            .await.unwrap();
        let restarted = lock(&runtime.managed).as_ref().unwrap().process.child.id().unwrap();
        assert_ne!(first, restarted);
        assert!(!owns_listener(first, port).await);
        runtime.start_at(&state, model, &host, second_install, None, |_| async {
            panic!("healthy process on the same installation should be reused")
        }).await.unwrap();
        assert!(owns_listener(restarted, port).await);
        if legacy {
            // A repaired install swaps the directory while keeping its path and manifest bytes.
            std::fs::rename(&verified.path, dir.0.join("damaged")).unwrap();
            let repaired = identity("verified", Some([1; 32]));
            assert_eq!(verified.path, repaired.path);
            assert_eq!(verified.manifest, repaired.manifest);
            assert_ne!(verified, repaired);
            runtime.start_at(&state, model, &host, repaired.clone(), None, child).await.unwrap();
            let repaired_pid = lock(&runtime.managed).as_ref().unwrap().process.child.id().unwrap();
            assert_ne!(restarted, repaired_pid);
            assert!(!owns_listener(restarted, port).await);
            runtime.retire_replaced_install(&model.id, &identity("verified", Some([2; 32]))).await.unwrap();
            assert!(!owns_listener(repaired_pid, port).await);
            assert!(runtime.loaded().is_none());
        }
        runtime.shutdown_async().await.unwrap();
    };
    tokio::time::timeout(Duration::from_secs(45), task)
        .await
        .unwrap();
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn catalog_and_monitor_are_readable_while_mlx_child_is_being_reaped() {
    let dir = super::tests::Temp::new();
    let state = std::sync::Arc::new(LocalModelsState::new(dir.0.clone()).unwrap());
    let child = Command::new("sh")
        .args(["-c", "exec sleep 30"])
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let process = OwnedChild {
        group: Some(ProcessGroup::register(child.id())),
        child,
    };
    let loaded = LocalLoadedModel {
        model_id: "local-mlx/mlx-fixture".into(),
        name: "Fixture".into(),
        runtime: LocalRuntime::Mlx,
        host_id: hosts::MLX.into(),
        host_name: "Local MLX".into(),
        memory_bytes: 1,
        vram_bytes: None,
        context_window: None,
        expires_at_ms: None,
        can_unload: true,
    };
    state.mlx.status.replace(Some(loaded.clone()));
    *lock(&state.mlx.managed) = Some(Managed {
        process,
        loaded,
        port: 1,
        identity: installer::MlxIdentity::new(&dir.0, None).unwrap(),
        _stderr: tokio::spawn(async { None }),
    });
    let (reaping, in_reap) = std::sync::mpsc::channel();
    let (finish, allow_exit) = std::sync::mpsc::channel();
    let worker = state.clone();
    let reap = std::thread::spawn(move || {
        worker.mlx.reap_matching(|_| true, |process| {
            reaping.send(()).unwrap();
            let _ = allow_exit.recv();
            stop(process)
        })
    });
    in_reap.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(state.mlx.managed.try_lock().is_ok());

    let config = lock(&state.config);
    let worker = state.clone();
    let runtime = tokio::runtime::Handle::current();
    let (done, result) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let _enter = runtime.enter();
        let snapshot = super::monitor_window::snapshot(&worker);
        let models = super::catalog::models(&worker, &snapshot.hardware);
        done.send((snapshot, models.len())).unwrap();
    });
    let observed = result.recv_timeout(Duration::from_millis(500));
    drop(config);
    finish.send(()).unwrap();
    reader.join().unwrap();
    reap.join().unwrap().unwrap();
    let (snapshot, models) = observed.unwrap();
    assert!(models > 0);
    assert!(snapshot.loaded_models.is_empty());
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn manual_mlx_startup_is_cancelled_and_reaped_when_host_is_revoked() {
    use super::{installer::manual_mlx_load, HostRevision};

    for disable in [true, false] {
        let dir = super::tests::Temp::new();
        let state = LocalModelsState::new(dir.0.clone()).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let host = hosts::save_host_fixture(&state, LocalHostInput {
            id: Some(hosts::MLX.into()), name: "Local MLX".into(), runtime: LocalRuntime::Mlx,
            url: format!("http://127.0.0.1:{port}"), enabled: true,
            api_key: None, clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        }).unwrap();
        let revision = HostRevision::new(host.clone(), &state.config_snapshot_for_test());
        let model = &super::catalog::curated().iter()
            .find(|entry| entry.runtime == LocalCatalogRuntime::Mlx).unwrap().model;
        let runtime = &state.mlx;
        let load = manual_mlx_load(&state, &revision, runtime.start_at(
            &state, model, &host, installer::MlxIdentity::new(&dir.0, None).unwrap(), Some((&host, revision.epoch)), |_| async {
                let mut command = Command::new("/bin/sleep");
                command.arg("150");
                Ok(command)
            },
        ));
        let revoke = async {
            let pid = loop {
                let pid = lock(&runtime.startup).as_ref().map(|child| child.pid);
                if let Some(pid) = pid {
                    break pid;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            assert!(runtime.exclusive.try_lock().is_err());
            hosts::save_host_fixture(&state, LocalHostInput {
                id: Some(host.id.clone()), name: host.name.clone(), runtime: host.runtime,
                url: if disable { host.url.clone() } else { "http://127.0.0.1:1".into() },
                enabled: !disable, api_key: None, clear_api_key: None,
                allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
            }).unwrap();
            assert!(lock(&runtime.startup).is_none());
            // SAFETY: Signal 0 checks liveness without sending a signal.
            assert_eq!(unsafe { libc::kill(pid as libc::pid_t, 0) }, -1);
            assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(load, revoke)
        }).await.unwrap();
        assert!(result.unwrap_err().contains("host was disabled"));
        assert!(runtime.exclusive.try_lock().is_ok());
        assert!(!runtime.running());
    }
}

mod process;
pub(super) use process::*;
