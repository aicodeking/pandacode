use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
#[cfg(unix)]
use std::os::fd::FromRawFd;
use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    ffi::OsString,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, LazyLock, Mutex,
    },
};
use tauri::{AppHandle, Emitter};

// Linux can keep a blocking PTY write asleep after its child exits. The writer
// must observe close independently, and its destructor must never send input.
#[cfg(any(target_os = "linux", all(test, unix)))]
struct LinuxPtyWriter {
    file: std::fs::File,
    closed: Arc<AtomicBool>,
}

#[cfg(any(target_os = "linux", all(test, unix)))]
impl LinuxPtyWriter {
    fn new(master: &dyn MasterPty, closed: Arc<AtomicBool>) -> Result<Self, String> {
        use std::os::fd::AsRawFd;
        // SAFETY: duplication produces an owned descriptor. Preserve the
        // original flags; O_NONBLOCK is shared with the separately owned reader.
        let fd = unsafe {
            libc::fcntl(
                master.as_raw_fd().ok_or("PTY descriptor unavailable")?,
                libc::F_DUPFD_CLOEXEC,
                0,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let file = unsafe { std::fs::File::from_raw_fd(fd) };
        let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
        if flags < 0
            || unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(Self { file, closed })
    }
}

#[cfg(any(target_os = "linux", all(test, unix)))]
impl Write for LinuxPtyWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        use std::{io::ErrorKind, os::fd::AsRawFd};
        loop {
            if self.closed.load(Ordering::SeqCst) {
                return Err(std::io::Error::new(
                    ErrorKind::BrokenPipe,
                    "Terminal is closed.",
                ));
            }
            match self.file.write(bytes) {
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                result => return result,
            }
            let mut poll = libc::pollfd {
                fd: self.file.as_raw_fd(),
                events: libc::POLLOUT,
                revents: 0,
            };
            let result = unsafe { libc::poll(&mut poll, 1, 100) };
            if result < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() != ErrorKind::Interrupted {
                    return Err(error);
                }
            } else if poll.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                return Err(std::io::Error::new(
                    ErrorKind::BrokenPipe,
                    "Terminal is closed.",
                ));
            }
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub struct Terminal {
    master: Box<dyn MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    #[cfg(not(unix))]
    killer: Box<dyn portable_pty::ChildKiller + Send + Sync>,
    shell_pid: Option<u32>,
    shell_name: String,
    #[cfg(windows)]
    _job: Option<crate::providers::windows_job::Job>,
    closed: Arc<AtomicBool>,
    harness_session: Option<String>,
    run_script: bool,
}
impl Drop for Terminal {
    fn drop(&mut self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            #[cfg(windows)]
            drop(self._job.take());
            return;
        }
        #[cfg(windows)]
        if let Some(job) = self._job.take() {
            // Terminate descendants before dropping the ConPTY, whose close can
            // otherwise wait for a surviving process to release its output pipe.
            drop(job);
        } else if let Some(pid) = self.shell_pid {
            crate::providers::kill_group(pid);
        }
        #[cfg(unix)]
        unsafe {
            // Shells may ignore HUP, and foreground jobs have a separate process group.
            if let Some(group) = self.master.process_group_leader().filter(|pid| *pid > 1) {
                libc::kill(-group, libc::SIGKILL);
            }
            if let Some(pid) = self.shell_pid.filter(|pid| *pid > 1) {
                libc::kill(-(pid as i32), libc::SIGKILL);
                libc::kill(pid as i32, libc::SIGKILL);
            }
        }
        #[cfg(not(unix))]
        let _ = self.killer.kill();
    }
}
pub type Terminals = Arc<Mutex<HashMap<String, Terminal>>>;

// Closing a tab removes its Terminal before the reader has reaped the child.
static LIVE_HARNESS_TERMINALS: LazyLock<Mutex<HashMap<(usize, String), String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

struct LiveHarnessGuard {
    key: Option<(usize, String)>,
}

impl LiveHarnessGuard {
    // The caller holds the terms lock. Always acquire it before the live registry lock.
    fn register(terms: &Terminals, id: &str, session_id: Option<&str>) -> Self {
        let key = session_id.map(|session_id| {
            let key = (Arc::as_ptr(terms) as usize, id.to_owned());
            LIVE_HARNESS_TERMINALS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(key.clone(), session_id.to_owned());
            key
        });
        Self { key }
    }
}

impl Drop for LiveHarnessGuard {
    fn drop(&mut self) {
        if let Some(key) = &self.key {
            LIVE_HARNESS_TERMINALS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(key);
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TerminalEvent {
    terminal_id: String,
    data: String,
    exit: bool,
    /// The output log's end offset after `data`, so a webview attaching to a running
    /// terminal can replay [`read_output`] and skip events it already replayed.
    #[serde(skip_serializing_if = "Option::is_none")]
    offset: Option<u64>,
}


/// Output a remote viewer polls (PandaConnect `terminal.read`), recorded next to the
/// webview's `terminal-event`. Each terminal keeps its last [`OUTPUT_LOG_BYTES`] at
/// monotonically increasing byte offsets; a log outlives its terminal so a viewer can read
/// the end of the output and the exit code, and only the newest [`KEPT_EXITED`] are kept.
pub const OUTPUT_LOG_BYTES: usize = 256 * 1024;
const KEPT_EXITED: usize = 8;

static OUTPUT_LOGS: LazyLock<Mutex<HashMap<String, OutputLog>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static OUTPUT_ORDER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
struct OutputLog {
    /// Always valid UTF-8: whole decoded chunks go in, eviction stops at a char boundary.
    bytes: VecDeque<u8>,
    /// The offset of `bytes[0]`.
    start: u64,
    capacity: usize,
    info: TerminalInfo,
}

/// What `terminal.list` shows for one terminal.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInfo {
    pub id: String,
    pub title: String,
    pub cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// `shell`, `script` (the project's run script) or `harness` (a harness console).
    pub kind: &'static str,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip)]
    order: u64,
}

/// One page of output after a viewer's offset.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputChunk {
    pub data: String,
    /// The offset to ask for next.
    pub next: u64,
    /// Bytes the viewer missed because they left the buffer before it asked.
    pub dropped: u64,
    /// True once the terminal ended and `data` reaches the end of its output.
    pub exited: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

/// The bytes a char costs inside a JSON string.
fn json_cost(character: char) -> usize {
    match character {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8(),
    }
}

impl OutputLog {
    fn new(info: TerminalInfo, capacity: usize) -> Self {
        Self { bytes: VecDeque::new(), start: 0, capacity, info }
    }

    fn end(&self) -> u64 {
        self.start + self.bytes.len() as u64
    }

    fn push(&mut self, data: &str) {
        self.bytes.extend(data.as_bytes());
        if self.bytes.len() > self.capacity {
            let mut excess = self.bytes.len() - self.capacity;
            // Never leave a partial codepoint at the front.
            while self.bytes.get(excess).is_some_and(|byte| byte & 0xC0 == 0x80) {
                excess += 1;
            }
            self.bytes.drain(..excess);
            self.start += excess as u64;
        }
    }

    /// Output after `after`, at most `budget` bytes once JSON-escaped, cut at a char boundary.
    fn read(&self, after: u64, budget: usize) -> OutputChunk {
        let dropped = self.start.saturating_sub(after);
        // An offset past the end (a viewer from before a restart) resumes at the end.
        let mut index = (after.clamp(self.start, self.end()) - self.start) as usize;
        while self.bytes.get(index).is_some_and(|byte| byte & 0xC0 == 0x80) {
            index += 1;
        }
        let raw: Vec<u8> = self.bytes.range(index..).take(budget).copied().collect();
        let valid = match std::str::from_utf8(&raw) {
            Ok(text) => text.len(),
            Err(error) => error.valid_up_to(),
        };
        let text = std::str::from_utf8(&raw[..valid]).unwrap_or_default();
        let (mut cost, mut taken) = (0, 0);
        for character in text.chars() {
            cost += json_cost(character);
            if cost > budget {
                break;
            }
            taken += character.len_utf8();
        }
        let next = self.start + (index + taken) as u64;
        let exited = !self.info.running && next == self.end();
        OutputChunk {
            data: text[..taken].to_owned(),
            next,
            dropped,
            exited,
            exit_code: if exited { self.info.exit_code } else { None },
        }
    }
}

fn output_logs() -> std::sync::MutexGuard<'static, HashMap<String, OutputLog>> {
    OUTPUT_LOGS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn log_start(id: &str, cwd: &Path, title: String, kind: &'static str, session_id: Option<String>) {
    let info = TerminalInfo {
        id: id.to_owned(),
        title,
        cwd: cwd.to_string_lossy().into_owned(),
        session_id,
        kind,
        running: true,
        exit_code: None,
        order: OUTPUT_ORDER.fetch_add(1, Ordering::SeqCst),
    };
    output_logs().insert(id.to_owned(), OutputLog::new(info, OUTPUT_LOG_BYTES));
}

/// Appends output and returns the log's new end offset.
fn log_output(id: &str, data: &str) -> Option<u64> {
    output_logs().get_mut(id).map(|log| {
        log.push(data);
        log.end()
    })
}

fn log_exit(id: &str, exit_code: Option<i32>) {
    let mut logs = output_logs();
    if let Some(log) = logs.get_mut(id) {
        log.info.running = false;
        log.info.exit_code = exit_code;
    }
    prune_exited(&mut logs, KEPT_EXITED);
}

/// Drops all but the newest `keep` logs of ended terminals.
fn prune_exited(logs: &mut HashMap<String, OutputLog>, keep: usize) {
    let mut exited: Vec<(u64, String)> = logs
        .values()
        .filter(|log| !log.info.running)
        .map(|log| (log.info.order, log.info.id.clone()))
        .collect();
    if exited.len() <= keep {
        return;
    }
    exited.sort_unstable();
    for (_, id) in &exited[..exited.len() - keep] {
        logs.remove(id);
    }
}

/// Every terminal with output a viewer can read, newest first.
pub fn output_list() -> Vec<TerminalInfo> {
    let mut list: Vec<TerminalInfo> = output_logs().values().map(|log| log.info.clone()).collect();
    list.sort_unstable_by_key(|info| std::cmp::Reverse(info.order));
    list
}

/// Output of terminal `id` after offset `after`, at most `budget` bytes of JSON string.
pub fn read_output(id: &str, after: u64, budget: usize) -> Result<OutputChunk, String> {
    output_logs()
        .get(id)
        .map(|log| log.read(after, budget))
        .ok_or_else(|| "Terminal is closed.".into())
}

/// Records which task a terminal belongs to (set by whoever opened it for that task).
pub fn tag_output(id: &str, session_id: &str) {
    if let Some(log) = output_logs().get_mut(id) {
        log.info.session_id = Some(session_id.to_owned());
    }
}

fn emit_output(app: &AppHandle, id: &str, data: String) {
    let offset = log_output(id, &data);
    let _ = app.emit(
        "terminal-event",
        TerminalEvent {
            terminal_id: id.to_owned(),
            data,
            exit: false,
            offset,
        },
    );
}

pub fn start(
    app: AppHandle,
    terms: Terminals,
    root: &Path,
    cols: u16,
    rows: u16,
) -> Result<String, String> {
    let cmd = shell_command(
        cfg!(windows),
        &|name| std::env::var_os(name),
        &crate::providers::executable,
    );
    start_command(app, terms, root, size(cols, rows), cmd, None, false)
}

pub fn start_script(
    app: AppHandle,
    terms: Terminals,
    root: &Path,
    cols: u16,
    rows: u16,
) -> Result<String, String> {
    let cmd = crate::run_script::command(root)?;
    start_command(app, terms, root, size(cols, rows), cmd, None, true)
}

fn shell_command(
    windows: bool,
    env: &impl Fn(&str) -> Option<OsString>,
    find: &impl Fn(&str) -> Option<PathBuf>,
) -> CommandBuilder {
    if windows {
        // Git Bash may export /bin/bash in SHELL, which ConPTY cannot execute.
        // Use a native Windows shell and pass flags as argv, never a command string.
        let native = |path: &PathBuf| {
            path.extension().is_some_and(|extension| {
                extension.eq_ignore_ascii_case("exe") || extension.eq_ignore_ascii_case("com")
            })
        };
        if let Some(shell) = find("pwsh")
            .filter(native)
            .or_else(|| find("powershell").filter(native))
        {
            let mut cmd = CommandBuilder::new(shell);
            cmd.arg("-NoLogo");
            return cmd;
        }
        let mut cmd = CommandBuilder::new(
            env("ComSpec")
                .filter(|path| !path.is_empty())
                .unwrap_or_else(|| "cmd.exe".into()),
        );
        cmd.arg("/D");
        return cmd;
    }
    let mut cmd = CommandBuilder::new(
        env("SHELL")
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| "/bin/sh".into()),
    );
    cmd.arg("-l");
    cmd
}

pub struct HarnessContext<'a> {
    pub session_id: &'a str,
    pub provider: &'a str,
    pub resume_id: Option<&'a str>,
    pub model: Option<&'a str>,
    pub reasoning_effort: Option<&'a str>,
    pub mode: &'a str,
}

/// The caller must receive Ok from `providers::await_exit` before resuming a session here.
pub fn start_harness(
    app: AppHandle,
    terms: Terminals,
    root: &Path,
    context: HarnessContext<'_>,
    cols: u16,
    rows: u16,
) -> Result<String, String> {
    let cmd = harness_command(&context, root)?;
    start_command(
        app,
        terms,
        root,
        size(cols, rows),
        cmd,
        Some(context.session_id.into()),
        false,
    )
}

fn scrub_harness_environment(
    cmd: &mut CommandBuilder, provider: &str, model: Option<&str>, mode: crate::providers::claude_auth::Mode,
) {
    use crate::providers::claude_auth;
    if provider == "claude" {
        let explicit = model.is_some_and(|model| !model.is_empty() && model != "default");
        for name in claude_auth::claude_environment_to_remove(mode, explicit) {
            cmd.env_remove(name);
        }
    } else {
        for name in claude_auth::removed_environment(provider) {
            cmd.env_remove(name);
        }
    }
}

#[cfg(test)]
#[test]
fn claude_console_scrubs_model_aliases_for_subscription_or_an_explicit_model() {
    use crate::providers::claude_auth::Mode;
    for mode in [Mode::Inherit, Mode::Subscription] {
        for model in [None, Some(""), Some("default"), Some("opus")] {
            let mut cmd = CommandBuilder::new("claude");
            for name in ["ANTHROPIC_API_KEY", "ANTHROPIC_MODEL", "ANTHROPIC_DEFAULT_OPUS_MODEL"] {
                cmd.env(name, "configured");
            }
            scrub_harness_environment(&mut cmd, "claude", model, mode);
            assert_eq!(cmd.get_env("ANTHROPIC_API_KEY").is_some(), mode == Mode::Inherit);
            for name in ["ANTHROPIC_MODEL", "ANTHROPIC_DEFAULT_OPUS_MODEL"] {
                assert_eq!(cmd.get_env(name).is_some(), mode == Mode::Inherit && model != Some("opus"));
            }
        }
    }
}

/// Reads SQLite, skill settings and skill folders: `start_harness` runs only inside
/// `crate::blocking` (`task_controls::start_harness_terminal`), never on the async runtime.
fn harness_command(context: &HarnessContext<'_>, root: &Path) -> Result<CommandBuilder, String> {
    check_antigravity_connection(context)?;
    crate::skill_manager::begin_launch(context.session_id);
    // Unrecoverable switches never refuse a console: they deny or ask (`launch_disabled`).
    let disabled = crate::skill_manager::launch_disabled(
        context.provider,
        root,
        crate::skill_manager::disabled_for(context.session_id),
    );
    let args = harness_arguments_with_skills(context, &disabled)?;
    let executable = resolve_harness_executable(
        context.provider,
        crate::providers::executable(context.provider),
    )?;
    let mut cmd = crate::providers::pty_command(&executable)?;
    crate::provider_settings::apply_environment(context.provider, &mut cmd);
    scrub_harness_environment(
        &mut cmd, context.provider, context.model, crate::provider_settings::claude_connection_mode(),
    );
    if let Some((key, value)) = console_update_environment(context.provider) {
        cmd.env(key, value);
    }
    cmd.args(args);
    let existing = |key: &str| {
        crate::provider_settings::environment(context.provider)
            .into_iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .or_else(|| std::env::var(key).ok())
            .unwrap_or_default()
    };
    if let Some((key, value)) =
        crate::skill_manager::console_environment(context.provider, &disabled, || {
            existing("HERMES_EPHEMERAL_SYSTEM_PROMPT")
        })
    {
        cmd.env(key, value);
    }
    if matches!(context.provider, "claude" | "glm" | "mimo" | "alibaba") {
        cmd.env_remove("CLAUDECODE");
    }
    if matches!(context.provider, "glm" | "mimo" | "alibaba") {
        apply_claude_endpoint(&mut cmd, context.provider)?;
    }
    if context.provider == "devin" {
        // The REPL runs its agent as a `devin acp` child, which would otherwise
        // wait for host credentials when PandaCode starts inside Devin Desktop.
        cmd.env_remove("ACP_BACKEND");
    }
    if context.provider == "opencode" {
        apply_opencode_console(&mut cmd, context.mode, &disabled, root);
    }
    Ok(cmd)
}

/// A GLM, MiMo or Alibaba console runs Claude Code against that provider's endpoint: its
/// arguments, with every other Anthropic credential and cloud switch removed, and its environment.
fn apply_claude_endpoint(cmd: &mut CommandBuilder, provider: &str) -> Result<(), String> {
    let (arguments, environment) = if provider == "glm" {
        (
            crate::providers::glm_arguments(),
            crate::providers::glm_environment()?,
        )
    } else if provider == "mimo" {
        (
            crate::providers::mimo_arguments()?,
            crate::providers::mimo_environment()?,
        )
    } else {
        (
            crate::providers::alibaba_arguments(),
            crate::providers::alibaba_environment()?,
        )
    };
    cmd.args(arguments);
    for name in [
        "ANTHROPIC_API_KEY",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "ZAI_API_KEY",
        "MIMO_API_KEY",
        "ALIBABA_TOKEN_PLAN_API_KEY",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ] {
        cmd.env_remove(name);
    }
    for (key, value) in environment {
        cmd.env(key, value);
    }
    Ok(())
}

/// An OpenCode console's mode policy and skill denies, over the provider environment's own
/// `OPENCODE_PERMISSION` and inline configuration (`opencode_console_environment`).
fn apply_opencode_console(cmd: &mut CommandBuilder, mode: &str, disabled: &BTreeSet<String>, root: &Path) {
    let env = opencode_command_environment(cmd);
    let permission = cmd
        .get_env("OPENCODE_PERMISSION")
        .and_then(std::ffi::OsStr::to_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let inline = cmd
        .get_env("OPENCODE_CONFIG_CONTENT")
        .and_then(std::ffi::OsStr::to_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    for (key, value) in opencode_console_environment(
        mode,
        disabled,
        root,
        permission.as_deref(),
        inline.as_deref(),
        &env,
    ) {
        cmd.env(key, value);
    }
}

/// Effective OpenCode discovery paths on the PTY command after saved provider overrides.
fn opencode_command_environment(cmd: &CommandBuilder) -> crate::skill_manager::OpenCodeEnv {
    crate::skill_manager::OpenCodeEnv::from_environment(|name| {
        cmd.get_env(name).map(std::ffi::OsStr::to_os_string)
    })
}

fn opencode_mode_permission(mode: &str) -> serde_json::Value {
    match mode {
        "full" => serde_json::json!({"*":"allow"}),
        "auto" => serde_json::json!({"*":"ask","read":"allow","glob":"allow","grep":"allow","edit":"allow"}),
        "plan" => serde_json::json!({"*":"deny","read":"allow","glob":"allow","grep":"allow","list":"allow","lsp":"allow","webfetch":"allow","websearch":"allow","external_directory":"ask"}),
        _ => serde_json::json!({"*":"ask","read":"allow","glob":"allow","grep":"allow"}),
    }
}

/// An OpenCode console's skill denies: merged into the inline configuration, and also through
/// `OPENCODE_PERMISSION` (merged by OpenCode after every config layer), keeping any rules the
/// provider environment already set there. An agent the denies can't reach is only logged:
/// consoles have no reminder channel, and the Skills page reports that folder's OpenCode modes
/// as asked/none.
fn opencode_console_environment(
    mode: &str,
    disabled: &BTreeSet<String>,
    root: &Path,
    permission: Option<&str>,
    inline: Option<&str>,
    env: &crate::skill_manager::OpenCodeEnv,
) -> Vec<(&'static str, String)> {
    let content = if let Some(inline) = inline.filter(|text| !text.trim().is_empty()) {
        let agents = crate::skill_manager::opencode_agents_at_with_env(disabled, root, env);
        let launch =
            crate::skill_manager::opencode_launch_with(inline, permission, disabled, &agents);
        if launch.enforced {
            let policy = opencode_mode_permission(mode);
            crate::skill_manager::opencode_enforcement_with(
                inline,
                disabled,
                &agents,
                Some(&policy),
            )
        } else {
            launch.content
        }
    } else {
        crate::skill_manager::opencode_configuration_at_with_env(
            &crate::providers::opencode_configuration(mode),
            disabled,
            root,
            env,
        )
    };
    let mut environment = vec![("OPENCODE_CONFIG_CONTENT", content)];
    if let Some(permission) = crate::skill_manager::opencode_permission(permission, disabled) {
        environment.push(("OPENCODE_PERMISSION", permission));
    }
    environment
}

fn harness_arguments_with_skills(
    context: &HarnessContext<'_>,
    disabled: &BTreeSet<String>,
) -> Result<Vec<String>, String> {
    let mut args = harness_arguments(context)?;
    args.extend(crate::skill_manager::console_arguments(
        context.provider,
        disabled,
    ));
    Ok(args)
}

const ANTIGRAVITY_ACP_CONSOLE_ERROR: &str = "Antigravity's ACP server does not have an interactive console. Use its synced commands in the composer, or open the agy CLI separately.";

fn is_agy_executable(path: &Path) -> bool {
    path.file_stem()
        .is_some_and(|stem| stem.eq_ignore_ascii_case("agy"))
}

/// The `agy` CLI an Antigravity console starts; its arguments and executable come from this one
/// lookup. `executable` prefers the standalone ACP server when both are installed, and that
/// server has no console, so the CLI is then looked up where a shell finds it, as `executable`
/// itself does when the server is absent. `Err` says why there is no console.
fn agy_console_executable(
    executable: Option<PathBuf>,
    find_cli: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf, String> {
    match executable {
        // `executable` already falls back to `agy`: nothing of Antigravity is installed.
        None => Err("Install this harness before opening its console.".into()),
        Some(path) if is_agy_executable(&path) => Ok(path),
        // Only the server, or an override that is not the CLI: a console still needs the CLI.
        Some(_) => find_cli().ok_or_else(|| ANTIGRAVITY_ACP_CONSOLE_ERROR.into()),
    }
}

fn agy_cli_on_path() -> Option<PathBuf> {
    crate::providers::tool_path("agy")
}

fn resolve_harness_executable(
    provider: &str,
    executable: Option<PathBuf>,
) -> Result<PathBuf, String> {
    if provider == "antigravity" {
        return agy_console_executable(executable, agy_cli_on_path);
    }
    let executable = executable.ok_or("Install this harness before opening its console.")?;
    if provider == "hermes" && executable.file_stem().is_some_and(|s| s == "hermes-acp") {
        return Err("Hermes ACP server does not have an interactive console. Install the `hermes` CLI for terminal chat, or continue in PandaCode.".into());
    }
    Ok(executable)
}

/// agy checks for its own update when it starts, which would replace the CLI under a console
/// the user is typing in. ACP launches (`providers::acp::antigravity_base_args`) and version
/// probes (`providers::version`) set this; the console only starts the `agy` CLI, so it gets
/// the same guard. Nothing for any other console.
fn console_update_environment(provider: &str) -> Option<(&'static str, &'static str)> {
    (provider == "antigravity").then_some(("AGY_CLI_DISABLE_AUTO_UPDATE", "true"))
}

const ANTIGRAVITY_CONNECTION_CONSOLE_ERROR: &str = "This task uses a named Antigravity connection, which the console cannot open. Continue the task in PandaCode instead.";

/// `Some(message)` when a task's named Antigravity connection cannot be continued in a console.
/// The console applies the provider environment only, so a connection that moves agy's account
/// or Gemini, app data or CLI directory would have its conversation resume under the default account. Checked by
/// name only and case-insensitively, as the ACP launch's own checks: refusing is the safe side.
/// No connection, or one that sets none of these, does not block the console.
fn antigravity_connection_console_error(
    launch: Option<&crate::connections::Launch>,
) -> Option<&'static str> {
    let switches = launch.is_some_and(|launch| {
        let env = launch.env.iter().any(|(name, _)| {
            ["HOME", "USERPROFILE", "GEMINI_DIR", "ANTIGRAVITY_GEMINI_DIR"]
                .iter()
                .any(|key| name.eq_ignore_ascii_case(key))
        });
        let args = launch.args.iter().any(|arg| {
            ["--gemini-dir", "--gemini_dir", "--app-data-dir", "--app_data_dir", "--cli_dir_name"]
                .iter()
                .any(|flag| arg.strip_prefix(flag).is_some_and(|rest| rest.is_empty() || rest.starts_with('=')))
        });
        env || args
    });
    switches.then_some(ANTIGRAVITY_CONNECTION_CONSOLE_ERROR)
}

const ANTIGRAVITY_PROVIDER_ENV_CONSOLE_ERROR: &str = "Antigravity provider settings specify a custom GEMINI_DIR, which the agy CLI console cannot target. Continue the task in PandaCode instead.";

/// `Some(message)` when Antigravity's provider settings move its Gemini directory. `agy acp`
/// turns `GEMINI_DIR`/`ANTIGRAVITY_GEMINI_DIR` into `--gemini-dir`, but the top-level `agy`
/// console has no such flag and ignores both variables, so it would resume under the default one.
fn antigravity_provider_env_console_error(env: &[(String, String)]) -> Option<&'static str> {
    env.iter()
        .any(|(name, value)| {
            !value.trim().is_empty()
                && ["GEMINI_DIR", "ANTIGRAVITY_GEMINI_DIR"]
                    .iter()
                    .any(|key| name.eq_ignore_ascii_case(key))
        })
        .then_some(ANTIGRAVITY_PROVIDER_ENV_CONSOLE_ERROR)
}

/// Reads the task's connection for `harness_command`, which runs this before anything is started.
fn check_antigravity_connection(context: &HarnessContext<'_>) -> Result<(), String> {
    if context.provider != "antigravity" {
        return Ok(());
    }
    if let Some(error) =
        antigravity_provider_env_console_error(&crate::provider_settings::environment("antigravity"))
    {
        return Err(error.into());
    }
    // A launch that cannot be built (a missing secret) refuses the console with its own reason:
    // the task cannot run on that connection either.
    let launch = crate::connections::for_task(context.session_id, "antigravity")
        .map(|connection| crate::connections::launch(&connection))
        .transpose()?;
    match antigravity_connection_console_error(launch.as_ref()) {
        Some(error) => Err(error.into()),
        None => Ok(()),
    }
}

fn harness_arguments(context: &HarnessContext<'_>) -> Result<Vec<String>, String> {
    if context.provider == "antigravity" {
        // The lookup that picks the executable refuses here too, before any argument is built,
        // so the two can never disagree.
        agy_console_executable(crate::providers::executable("antigravity"), agy_cli_on_path)?;
    }
    harness_arguments_for(context)
}

/// The arguments alone; `harness_arguments` adds the checks that need the installed CLIs.
fn harness_arguments_for(context: &HarnessContext<'_>) -> Result<Vec<String>, String> {
    let provider = context.provider;
    let resume_id = context.resume_id;
    if provider == "hermes" {
        if let Some(exe) = crate::providers::executable("hermes") {
            if exe.file_stem().is_some_and(|s| s == "hermes-acp") {
                return Err("Hermes ACP server does not have an interactive console. Install the `hermes` CLI for terminal chat, or continue in PandaCode.".into());
            }
        }
    }
    if provider == "vibe" {
        return Err("Mistral Vibe is connected through its ACP server, which has no interactive console. Continue the task in PandaCode.".into());
    }
    if !matches!(provider, "codex" | "claude" | "kimi" | "glm" | "opencode" | "antigravity" | "grok" | "mimo" | "alibaba" | "pi" | "omp" | "github-copilot" | "muse" | "cline" | "devin" | "hermes" | "cursor") {
        return Err("Choose a supported coding harness.".into());
    }
    if provider == "github-copilot" {
        if resume_id.is_some() {
            return Err("Copilot CLI's interactive console cannot resume an ACP task. Continue the task in PandaCode instead.".into());
        }
        if context.mode != "ask" {
            return Err("Copilot CLI's interactive console cannot enforce this task's approval mode. Use task chat instead.".into());
        }
        if context.reasoning_effort.is_some() {
            return Err("Copilot CLI's interactive console does not accept PandaCode reasoning overrides.".into());
        }
        let mut args = vec!["--no-auto-update".into()];
        if let Some(model) = context
            .model
            .filter(|model| !model.is_empty() && *model != "default")
        {
            if model.len() > 200 || model.chars().any(char::is_control) {
                return Err("Invalid harness model.".into());
            }
            args.push(format!("--model={model}"));
        }
        return Ok(args);
    }
    if resume_id.is_some_and(|id| {
        id.is_empty()
            || id.len() > 160
            || !id.as_bytes()[0].is_ascii_alphanumeric()
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    }) {
        return Err("This harness session cannot be resumed in a console.".into());
    }
    let mut args = Vec::new();
    if let Some(id) = resume_id {
        args.push(
            match provider {
                "codex" | "muse" => "resume",
                "claude" | "glm" | "mimo" | "alibaba" | "grok" | "devin" | "hermes" | "cursor" => "--resume",
                "antigravity" => "--conversation",
                "cline" => "--id",
                _ => "--session",
            }
            .into(),
        );
        args.push(id.into());
    }
    if !crate::storage::valid_permission_mode(context.mode) {
        return Err("Choose a supported permission mode.".into());
    }
    match provider {
        "pi" | "omp" => {
            if context.mode != "full" { return Err("Pi console requires Full access. Use task chat for approval modes.".into()); }
        }
        "codex" => {
            let (sandbox, approval) = match context.mode {
                "plan" => ("read-only", "never"),
                "full" => ("danger-full-access", "never"),
                _ => ("workspace-write", "on-request"),
            };
            args.extend([
                "--sandbox".into(),
                sandbox.into(),
                "--ask-for-approval".into(),
                approval.into(),
            ]);
            if context.mode == "auto" {
                args.push("--approve-for-me".into());
            }
        }
        "claude" | "glm" | "mimo" | "alibaba" => {
            let mode = match context.mode {
                "plan" => "plan",
                "full" => "bypassPermissions",
                "auto" => "acceptEdits",
                "review" => "auto",
                _ => "default",
            };
            args.extend(["--permission-mode".into(), mode.into()]);
            if context.mode == "full" {
                args.push("--allow-dangerously-skip-permissions".into());
            }
        }
        "muse" => {
            // The TUI's flags: approval policy plus the same sandbox posture as task runs.
            let approval = match context.mode {
                "auto" => "on-request",
                "full" => "never",
                _ => "untrusted",
            };
            args.extend(["--approval-mode".into(), approval.into()]);
            if context.mode == "full" {
                args.push("--disable-approval".into());
            }
            args.extend(crate::providers::muse_sandbox_args(context.mode).iter().map(|arg| (*arg).into()));
            // After `resume <id>` too: Muse takes options only after its subcommand.
            args.extend(crate::providers::privacy::muse_arguments().iter().map(|arg| (*arg).into()));
        }
        "opencode" => {
            args.extend([
                "--agent".into(),
                if context.mode == "plan" {
                    "plan"
                } else {
                    "build"
                }
                .into(),
            ]);
        }
        "grok" => {
            // The TUI has a native plan mode; ACP turns approximate it instead.
            let mode = if context.mode == "plan" {
                "plan"
            } else {
                crate::providers::grok_permission_mode(context.mode)
            };
            args.extend(["--no-auto-update".into(), "--permission-mode".into(), mode.into()]);
        }
        "devin" => {
            // The REPL's permission modes have no Plan; ACP tasks get Devin's own Plan mode.
            let mode = match context.mode {
                "plan" => return Err("Devin's console cannot start in Plan mode. Use task chat, or type /plan in the console.".into()),
                "full" => "dangerous",
                _ => "accept-edits",
            };
            args.extend(["--permission-mode".into(), mode.into()]);
        }
        "hermes" => {
            if context.mode == "full" {
                args.push("--yolo".into());
            }
        }
        "cursor" => match context.mode {
            "plan" => args.push("--plan".into()),
            "full" => args.push("--force".into()),
            _ => {}
        },
        "antigravity" => match context.mode {
            "plan" => args.extend(["--mode".into(), "plan".into()]),
            "auto" => args.extend(["--mode".into(), "accept-edits".into()]),
            "review" => {
                return Err("Antigravity does not support Approve for me mode. Switch the task to Standard, Accept edits, Plan, or Full access before opening the console.".into());
            }
            "full" => args.push("--dangerously-skip-permissions".into()),
            // `--mode` takes only accept-edits, auto or plan and has no default value, so
            // `--mode default` is not a fix. Standard is the settings key's documented pin:
            // agentMode "" starts in default mode, for this session only through --settings,
            // overriding the Auto that agy 1.5.7+ starts in (or a permissive saved agentMode).
            _ => args.extend(["--settings".into(), r#"{"agentMode":""}"#.into()]),
        },
        "cline" => {
            args.push("-i".into());
            if context.mode == "plan" {
                args.push("--plan".into());
            } else if context.mode == "full" {
                args.extend(["--auto-approve".into(), "true".into()]);
            } else {
                // Cline CLI defaults --auto-approve to true unless explicitly turned off.
                // For approval modes (ask, review, auto), enforce manual tool confirmation.
                args.extend(["--auto-approve".into(), "false".into()]);
            }
        }
        _ => {
            match context.mode {
                "plan" => args.push("--plan".into()),
                // Kimi's names differ: YOLO uses automatic review; auto bypasses it.
                "auto" => args.push("--yolo".into()),
                "full" => args.push("--auto".into()),
                _ => {}
            }
        }
    }
    if let Some(model) = context
        .model
        .filter(|model| !model.is_empty() && *model != "default")
    {
        if model.len() > 200 || model.chars().any(char::is_control) {
            return Err("Invalid harness model.".into());
        }
        args.extend(["--model".into(), model.into()]);
    } else if provider == "glm" {
        args.extend(["--model".into(), "glm-5.3".into()]);
    } else if provider == "mimo" {
        args.extend(["--model".into(), "mimo-v2.6-pro".into()]);
    } else if provider == "alibaba" {
        args.extend(["--model".into(), "qwen3.8-max".into()]);
    }
    if let Some(effort) = context.reasoning_effort {
        crate::providers::validate_reasoning_effort(provider, Some(effort))?;
        match provider {
            "codex" => args.extend([
                "--config".into(),
                format!("model_reasoning_effort=\"{effort}\""),
            ]),
            "claude" | "glm" | "mimo" | "alibaba" => args.extend(["--effort".into(), effort.into()]),
            "antigravity" if matches!(effort, "low" | "medium" | "high" | "xhigh" | "max") => {
                args.extend(["--effort".into(), effort.into()])
            }
            "grok" => args.extend(["--reasoning-effort".into(), effort.into()]),
            "pi" | "omp" | "cline" => args.extend(["--thinking".into(), effort.into()]),
            "muse" => args.extend(["--reasoning-effort".into(), effort.into()]),
            // The Kimi TUI restores its persisted thinking setting; Cursor's
            // effort parameter is named per model, so its CLI keeps the saved one.
            _ => {}
        }
    }
    // Never pass a slash command as a positional prompt, invoke a shell, or alter
    // the harness's approval policy. TUI input is supplied by the user after launch.
    Ok(args)
}

pub fn harness_running(terms: &Terminals, session_id: &str) -> Result<bool, String> {
    let owner = Arc::as_ptr(terms) as usize;
    let registry = terms
        .lock()
        .map_err(|_| "Terminal registry is unavailable")?;
    let live = LIVE_HARNESS_TERMINALS
        .lock()
        .map_err(|_| "Live harness terminal registry is unavailable")?;
    Ok(registry.values().any(|terminal| {
        terminal.harness_session.as_deref() == Some(session_id)
            && !terminal.closed.load(Ordering::SeqCst)
    }) || live
        .iter()
        .any(|((registry_owner, _), session)| *registry_owner == owner && session == session_id))
}

pub fn active_harness_sessions(terms: &Terminals) -> Result<Vec<String>, String> {
    let owner = Arc::as_ptr(terms) as usize;
    let registry = terms
        .lock()
        .map_err(|_| "Terminal registry is unavailable")?;
    let live = LIVE_HARNESS_TERMINALS
        .lock()
        .map_err(|_| "Live harness terminal registry is unavailable")?;
    let sessions: HashSet<_> = registry
        .values()
        .filter(|terminal| !terminal.closed.load(Ordering::SeqCst))
        .filter_map(|terminal| terminal.harness_session.as_ref())
        .chain(
            live.iter()
                .filter(|((registry_owner, _), _)| *registry_owner == owner)
                .map(|(_, session)| session),
        )
        .cloned()
        .collect();
    Ok(sessions.into_iter().collect())
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalActivity {
    pub running: bool,
    pub process_names: Vec<String>,
    pub uncertain: bool,
}

#[derive(Debug)]
struct TerminalProcess {
    pid: u32,
    parent: u32,
    name: String,
    exited: bool,
}

fn process_name(command: &str) -> String {
    command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(command)
        .trim_start_matches('-')
        .chars()
        .filter(|character| !character.is_control())
        .take(80)
        .collect()
}

/// Closing is the only time we inspect processes. Never hold the terminal
/// registry while querying the OS, so output, input, and resizing stay responsive.
pub fn activity(terms: &Terminals, id: &str) -> Result<TerminalActivity, String> {
    let (pid, shell_name, managed_command, closed) = {
        let terms = terms
            .lock()
            .map_err(|_| "Terminal registry is unavailable")?;
        let Some(terminal) = terms.get(id) else {
            return Ok(TerminalActivity::default());
        };
        (
            terminal.shell_pid,
            terminal.shell_name.clone(),
            terminal.harness_session.is_some() || terminal.run_script,
            terminal.closed.clone(),
        )
    };
    if closed.load(Ordering::SeqCst) {
        return Ok(TerminalActivity::default());
    }
    if managed_command {
        return Ok(TerminalActivity {
            running: true,
            process_names: vec![shell_name],
            uncertain: false,
        });
    }
    let result = pid
        .and_then(|pid| {
            process_snapshot()
                .ok()
                .map(|processes| activity_from_processes(pid, &shell_name, &processes))
        })
        .unwrap_or(TerminalActivity {
            uncertain: true,
            ..TerminalActivity::default()
        });
    // The terminal may have exited or been closed while the snapshot was taken.
    Ok(if closed.load(Ordering::SeqCst) {
        TerminalActivity::default()
    } else {
        result
    })
}

fn activity_from_processes(
    pid: u32,
    shell_name: &str,
    processes: &[TerminalProcess],
) -> TerminalActivity {
    let Some(root) = processes.iter().find(|process| process.pid == pid) else {
        return TerminalActivity::default();
    };
    let mut children: HashMap<u32, Vec<&TerminalProcess>> = HashMap::new();
    for process in processes {
        children.entry(process.parent).or_default().push(process);
    }
    let mut names = BTreeSet::new();
    // An `exec server` replaces the shell without adding a descendant.
    if !root.exited && !root.name.eq_ignore_ascii_case(shell_name) {
        names.insert(root.name.clone());
    }
    let mut pending = vec![pid];
    let mut visited = HashSet::from([pid]);
    while let Some(parent) = pending.pop() {
        for process in children.get(&parent).into_iter().flatten() {
            if !visited.insert(process.pid) {
                continue;
            }
            pending.push(process.pid);
            // ConPTY's host belongs to the terminal itself, not a user's job.
            let console_host = cfg!(windows)
                && matches!(
                    process.name.to_ascii_lowercase().as_str(),
                    "conhost.exe" | "openconsole.exe"
                );
            if !process.exited && !console_host {
                names.insert(process.name.clone());
            }
        }
    }
    TerminalActivity {
        running: !names.is_empty(),
        process_names: names.into_iter().take(8).collect(),
        uncertain: false,
    }
}

#[cfg(unix)]
fn process_snapshot() -> Result<Vec<TerminalProcess>, String> {
    let mut command = std::process::Command::new("/bin/ps");
    // `comm` supplies executable names only: arguments may contain credentials.
    command
        .args(["-A", "-o", "pid=,ppid=,stat=,comm="])
        .env("LC_ALL", "C");
    let output = crate::workspace::run_process(
        command,
        "Terminal activity",
        2 * 1024 * 1024,
        std::time::Duration::from_secs(2),
    )?;
    if !output.status.success() || output.stdout.truncated {
        return Err("Process snapshot is unavailable".into());
    }
    parse_unix_processes(&String::from_utf8_lossy(&output.stdout.bytes))
}

#[cfg(any(unix, test))]
fn parse_unix_processes(text: &str) -> Result<Vec<TerminalProcess>, String> {
    fn word<'a>(line: &mut &'a str) -> Option<&'a str> {
        *line = line.trim_start();
        let end = line.find(char::is_whitespace)?;
        let result = &line[..end];
        *line = &line[end..];
        Some(result)
    }
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|mut line| {
            let pid = word(&mut line)
                .and_then(|value| value.parse().ok())
                .ok_or("Invalid process ID")?;
            let parent = word(&mut line)
                .and_then(|value| value.parse().ok())
                .ok_or("Invalid parent process ID")?;
            let exited = word(&mut line)
                .ok_or("Invalid process state")?
                .starts_with('Z');
            let name = process_name(line.trim());
            if name.is_empty() {
                return Err("Missing process name".into());
            }
            Ok(TerminalProcess {
                pid,
                parent,
                name,
                exited,
            })
        })
        .collect()
}

#[cfg(windows)]
fn process_snapshot() -> Result<Vec<TerminalProcess>, String> {
    let system = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    let mut command =
        std::process::Command::new(system.join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command",
        "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[System.Text.UTF8Encoding]::new(); ConvertTo-Json -Compress -InputObject @(Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,Name)"]);
    let output = crate::workspace::run_process(
        command,
        "Terminal activity",
        2 * 1024 * 1024,
        std::time::Duration::from_secs(3),
    )?;
    if !output.status.success() || output.stdout.truncated {
        return Err("Process snapshot is unavailable".into());
    }
    parse_windows_processes(&String::from_utf8_lossy(&output.stdout.bytes))
}

#[cfg(any(windows, test))]
fn parse_windows_processes(text: &str) -> Result<Vec<TerminalProcess>, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Process {
        process_id: u32,
        parent_process_id: u32,
        name: String,
    }
    let processes: Vec<Process> = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| "Invalid process snapshot")?;
    Ok(processes
        .into_iter()
        .map(|process| TerminalProcess {
            pid: process.process_id,
            parent: process.parent_process_id,
            name: process_name(&process.name),
            exited: false,
        })
        .collect())
}

#[cfg(not(any(unix, windows)))]
fn process_snapshot() -> Result<Vec<TerminalProcess>, String> {
    Err("Process inspection is unavailable".into())
}

// Shell tabs are created on demand per task; only duplicate harness sessions are blocked.
fn check_start<'a>(
    terminals: impl Iterator<Item = (Option<&'a str>, bool)>,
    harness_session: Option<&str>,
) -> Result<(), String> {
    for (session, closed) in terminals {
        if harness_session.is_some() && session == harness_session && !closed {
            return Err("This task already has an open harness console.".into());
        }
    }
    Ok(())
}

fn start_command(
    app: AppHandle,
    terms: Terminals,
    root: &Path,
    pty_size: PtySize,
    mut cmd: CommandBuilder,
    harness_session: Option<String>,
    run_script: bool,
) -> Result<String, String> {
    crate::child_env::sanitize(&mut cmd);
    let mut registry = terms.lock().map_err(|e| e.to_string())?;
    check_start(
        registry.values().map(|terminal| {
            (terminal.harness_session.as_deref(), terminal.closed.load(Ordering::SeqCst))
        }),
        harness_session.as_deref(),
    )?;
    let pty = native_pty_system()
        .openpty(pty_size)
        .map_err(|e| e.to_string())?;
    cmd.cwd(root);
    cmd.env("TERM", "xterm-256color");
    // Allocate handles before spawning, so an allocation error cannot orphan a shell.
    #[cfg(unix)]
    let (mut reader, reader_fd) = {
        let fd = unsafe {
            libc::fcntl(
                pty.master.as_raw_fd().ok_or("PTY descriptor unavailable")?,
                libc::F_DUPFD_CLOEXEC,
                0,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let reader = unsafe { std::fs::File::from_raw_fd(fd) };
        (Box::new(reader) as Box<dyn Read + Send>, fd)
    };
    #[cfg(not(unix))]
    let mut reader = pty.master.try_clone_reader().map_err(|e| e.to_string())?;
    let closed = Arc::new(AtomicBool::new(false));
    #[cfg(target_os = "linux")]
    let writer: Box<dyn Write + Send> =
        Box::new(LinuxPtyWriter::new(pty.master.as_ref(), closed.clone())?);
    #[cfg(not(target_os = "linux"))]
    let writer = pty.master.take_writer().map_err(|e| e.to_string())?;
    let writer = Arc::new(Mutex::new(writer));
    let shell_name = cmd.get_argv().first().map(|name| process_name(&name.to_string_lossy())).unwrap_or_default();
    let title = if run_script { "Run script".to_owned() } else { shell_name.clone() };
    let mut child = pty
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("Cannot start terminal: {e}"))?;
    #[cfg(windows)]
    let job = child
        .process_id()
        .and_then(crate::providers::windows_job::Job::attach);
    #[cfg(not(unix))]
    let killer = child.clone_killer();
    let shell_pid = child.process_id();
    let reader_closed = closed.clone();
    drop(pty.slave);
    let id = crate::storage::id();
    let log_session = harness_session.clone();
    let live_harness = LiveHarnessGuard::register(&terms, &id, harness_session.as_deref());
    registry.insert(
        id.clone(),
        Terminal {
            master: pty.master,
            writer,
            #[cfg(not(unix))]
            killer,
            shell_pid,
            shell_name,
            #[cfg(windows)]
            _job: job,
            closed,
            harness_session,
            run_script,
        },
    );
    drop(registry);
    let kind = if log_session.is_some() {
        "harness"
    } else if run_script {
        "script"
    } else {
        "shell"
    };
    log_start(&id, root, title, kind, log_session);
    let tid = id.clone();
    let registry = terms.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let mut pending = Vec::new();
        loop {
            // ClosePseudoConsole may block while unread output remains on older
            // Windows. Keep draining there until EOF, even after UI closure.
            #[cfg(not(windows))]
            if reader_closed.load(Ordering::SeqCst) {
                break;
            }
            #[cfg(unix)]
            {
                // Poll an owned descriptor so close can stop the reader even if a
                // descendant keeps the slave descriptor open without producing output.
                let mut poll = libc::pollfd {
                    fd: reader_fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                let result = unsafe { libc::poll(&mut poll, 1, 100) };
                if result == 0 {
                    continue;
                }
                if result < 0 {
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
            }
            match reader.read(&mut buf) {
                #[cfg(target_os = "linux")]
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    continue
                }
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if reader_closed.load(Ordering::SeqCst) {
                        pending.clear();
                        continue;
                    }
                    pending.extend_from_slice(&buf[..n]);
                    // Preserve UTF-8 codepoints split across PTY reads.
                    let valid = match std::str::from_utf8(&pending) {
                        Ok(_) => pending.len(),
                        Err(e) => e.valid_up_to(),
                    };
                    if valid > 0 {
                        let data = String::from_utf8_lossy(&pending[..valid]).to_string();
                        pending.drain(..valid);
                        emit_output(&app, &tid, data);
                    }
                    if pending.len() > 4 {
                        let data = String::from_utf8_lossy(&pending).to_string();
                        pending.clear();
                        emit_output(&app, &tid, data);
                    }
                }
            }
        }
        drop(reader);
        let status = child.wait();
        log_exit(&tid, status.ok().map(|status| status.exit_code() as i32));
        // The shell is reaped; do not signal a potentially reused process ID.
        reader_closed.store(true, Ordering::SeqCst);
        let terminal = registry.lock().ok().and_then(|mut m| m.remove(&tid));
        drop(terminal);
        drop(live_harness);
        let _ = app.emit(
            "terminal-event",
            TerminalEvent {
                terminal_id: tid,
                data: String::new(),
                exit: true,
                offset: None,
            },
        );
    });
    Ok(id)
}
fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols: cols.clamp(10, 500),
        rows: rows.clamp(2, 200),
        pixel_width: 0,
        pixel_height: 0,
    }
}
pub fn write(terms: &Terminals, id: &str, data: &str) -> Result<(), String> {
    if data.len() > 64 * 1024 {
        return Err("Terminal input exceeds 64 KiB.".into());
    }
    let writer = {
        let terms = terms.lock().map_err(|e| e.to_string())?;
        terms.get(id).ok_or("Terminal is closed.")?.writer.clone()
    };
    let mut writer = writer.lock().map_err(|e| e.to_string())?;
    writer
        .write_all(data.as_bytes())
        .map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}
pub fn resize(terms: &Terminals, id: &str, cols: u16, rows: u16) -> Result<(), String> {
    let terms = terms.lock().map_err(|e| e.to_string())?;
    terms
        .get(id)
        .ok_or("Terminal is closed.")?
        .master
        .resize(size(cols, rows))
        .map_err(|e| e.to_string())
}
pub fn close(terms: &Terminals, id: &str) -> Result<(), String> {
    output_logs().remove(id);
    let terminal = terms.lock().map_err(|e| e.to_string())?.remove(id);
    drop(terminal);
    Ok(())
}

#[cfg(all(test, unix))]
mod tests;

#[cfg(test)]
mod platform_tests;

#[cfg(test)]
mod output_tests;
