//! One workspace-owned launch script and its optional browser destination.
use portable_pty::CommandBuilder;
use serde::Serialize;
use std::{
    ffi::OsString,
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

pub const FILE_NAME: &str = "pandacode-run.sh";
const PREVIEW_HEADER: &str = "# pandacode-preview:";
pub(crate) const MAX_SCRIPT: u64 = 64 * 1024;

/// Kept short: the run_project/preview_file tool descriptions carry the details, and this text
/// rides along in every request of every turn.
pub const INSTRUCTIONS: &str = r#"
For runnable app edits, keep a workspace-root POSIX shell script named pandacode-run.sh at the primary folder's root. Use verified project commands. No invented installs or destructive setup. Keep servers foregrounded. For previews add one `# pandacode-preview: http://127.0.0.1:PORT` comment with the actual URL or generated workspace-relative HTML/SVG path. Call pandacode_run_project if available. For static HTML/SVG alone use pandacode_preview_file instead. If the preview tool is unavailable, give the user the preview path or URL. Team workers leave runs to the architect. Honor user command limits. Previews don't verify tests.
"#;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunScript {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<String>,
}

/// Inspection is bounded and never executes code or guesses dependency commands.
pub fn inspect(root: &Path) -> Result<Option<RunScript>, String> {
    read_script(root)?
        .map(|(root, bytes)| inspect_bytes(&root, &bytes))
        .transpose()
}

fn read_script(root: &Path) -> Result<Option<(PathBuf, Vec<u8>)>, String> {
    let root = root
        .canonicalize()
        .map_err(|_| "Workspace is unavailable.")?;
    let candidate = root.join(FILE_NAME);
    match fs::symlink_metadata(&candidate) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Could not inspect pandacode-run.sh.".into()),
        Ok(_) => {}
    }
    let script = candidate
        .canonicalize()
        .map_err(|_| "Run Script is unavailable.")?;
    if !script.starts_with(&root) || !script.is_file() {
        return Err("Run Script must be a regular file inside this workspace.".into());
    }
    let file = fs::File::open(&script).map_err(|_| "Could not read pandacode-run.sh.")?;
    if file
        .metadata()
        .map_err(|_| "Could not inspect Run Script.")?
        .len()
        > MAX_SCRIPT
    {
        return Err("Run Script must be no larger than 64 KiB.".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_SCRIPT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read pandacode-run.sh.")?;
    Ok(Some((root, bytes)))
}

pub(crate) fn inspect_bytes(root: &Path, bytes: &[u8]) -> Result<RunScript, String> {
    let content = script_text(bytes)?;
    let mut script = RunScript {
        path: FILE_NAME.into(),
        preview_url: None,
        preview_path: None,
    };
    let mut headers = content
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix(PREVIEW_HEADER));
    if let Some(value) = headers.next() {
        if headers.next().is_some() {
            return Err("Run Script must have only one pandacode-preview header.".into());
        }
        let value = value.trim();
        if value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
            return Err("Run Script has an invalid preview destination.".into());
        }
        if value.contains("://") {
            let url =
                tauri::Url::parse(value).map_err(|_| "Run Script has an invalid preview URL.")?;
            if !matches!(url.scheme(), "http" | "https")
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(
                    "Run Script preview URLs must use HTTP or HTTPS without credentials.".into(),
                );
            }
            script.preview_url = Some(url.to_string());
        } else {
            script.preview_path = Some(preview_path(root, value)?);
        }
    }
    Ok(script)
}

pub(crate) fn script_text(bytes: &[u8]) -> Result<&str, String> {
    if bytes.len() as u64 > MAX_SCRIPT {
        return Err("Run Script must be no larger than 64 KiB.".into());
    }
    let content = std::str::from_utf8(bytes).map_err(|_| "Run Script must contain UTF-8 text.")?;
    crate::local_models::unicode::reject_hidden_unicode(content)?;
    if content.trim().is_empty() {
        return Err("Run Script must contain a shell script.".into());
    }
    Ok(content)
}

#[test]
fn script_text_rejects_hidden_unicode() {
    assert!(script_text("echo \u{202E}review".as_bytes()).unwrap_err().contains("U+202E"));
    assert_eq!(script_text(b"echo ok\r\n").unwrap(), "echo ok\r\n");
}

// Build scripts may create the destination later. Check every existing ancestor
// now; file_preview revalidates the real file when the browser is opened.
fn preview_path(root: &Path, value: &str) -> Result<String, String> {
    let path = Path::new(value);
    // Windows components consume backslashes, so reject them before parsing.
    if value.contains('\\')
        || path.components().any(|part| match part {
            Component::Normal(name) => name
                .to_str()
                .is_none_or(|name| name.starts_with('.') || name.contains(['\\', ':'])),
            Component::CurDir => false,
            _ => true,
        })
        || !path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                matches!(
                    extension.to_ascii_lowercase().as_str(),
                    "html" | "htm" | "svg"
                )
            })
    {
        return Err("Run Script previews must be workspace-relative HTML or SVG files.".into());
    }
    let candidate = root.join(path);
    for ancestor in candidate.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                let resolved = ancestor
                    .canonicalize()
                    .map_err(|_| "Run Script preview is unavailable.")?;
                if !resolved.starts_with(root) || (ancestor == candidate && !resolved.is_file())
                    || (ancestor != candidate && !metadata.is_dir() && !resolved.is_dir())
                    || resolved.strip_prefix(root).is_ok_and(|relative| relative.components().any(|part| {
                        matches!(part, Component::Normal(name) if name.to_string_lossy().starts_with('.'))
                    }))
                {
                    return Err("Run Script preview must stay inside this workspace.".into());
                }
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err("Run Script preview is unavailable.".into()),
        }
    }
    Ok(path
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/"))
}

pub fn script_path(root: &Path) -> Result<PathBuf, String> {
    inspect(root)?.ok_or("Add pandacode-run.sh to this workspace before running it.")?;
    root.join(FILE_NAME)
        .canonicalize()
        .map_err(|_| "Run Script is unavailable.".into())
}

pub fn command(root: &Path) -> Result<CommandBuilder, String> {
    let approved = LAUNCH_PATH.with(|path| path.borrow().clone());
    if approved.is_none() {
        script_path(root)?;
    }
    let mut command = script_command(
        cfg!(windows),
        &|name| std::env::var_os(name),
        &crate::providers::executable,
        &|path| path.is_file(),
    )?;
    if let Some(path) = approved {
        // Keep the script's workspace-relative argv[0] and empty positional args.
        command.get_argv_mut().pop();
        if cfg!(windows) {
            command.get_argv_mut().pop(); // The ordinary launch has a -- before its filename.
        }
        command.args([
            "-c",
            "approved_script=$1; shift; . \"$approved_script\"",
            "./pandacode-run.sh",
        ]);
        command.arg(crate::providers::external_path(&path));
    }
    let mut command = isolated(command)?;
    command.env("PATH", crate::providers::executable_path()?);
    Ok(command)
}

/// The script through the agent isolation trampoline while it is on (`disclaim`): an agent
/// can write the script and run it, so it must not inherit PandaCode's grants either.
fn isolated(command: CommandBuilder) -> Result<CommandBuilder, String> {
    let mut argv = command.get_argv().clone();
    let program = argv.remove(0);
    let (program, args) = crate::disclaim::wrap(program, argv)
        .map_err(|cause| format!("{}, but PandaCode couldn't start the run script isolated: {cause}.", crate::disclaim::reason()))?;
    let mut wrapped = CommandBuilder::new(program);
    wrapped.args(args);
    Ok(wrapped)
}

// The existing terminal launcher synchronously obtains its command from run_script::command.
thread_local! {
    static LAUNCH_PATH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[derive(Default)]
struct SessionScript {
    pending: Option<std::sync::Arc<ApprovedScript>>,
    launched: Option<String>,
}

#[derive(Default)]
pub(crate) struct ApprovedScripts(
    std::sync::Mutex<std::collections::HashMap<String, SessionScript>>,
);

pub(crate) struct ApprovedScript {
    root: PathBuf,
    pub(crate) preview: RunScript,
    bytes: Vec<u8>,
    file: std::sync::Mutex<Option<PathBuf>>,
}

pub(crate) struct RunLaunch {
    root: PathBuf,
    session: Option<String>,
    pub(crate) script: std::sync::Arc<ApprovedScript>,
    exited: std::sync::atomic::AtomicBool,
}

impl RunLaunch {
    pub(crate) fn new(
        root: PathBuf,
        session: Option<String>,
        script: std::sync::Arc<ApprovedScript>,
    ) -> Self {
        Self { root, session, script, exited: Default::default() }
    }

    pub(crate) fn preview(&self, root: &Path, session: Option<&str>) -> Result<RunScript, String> {
        if self.root != root || self.session.as_deref() != session {
            return Err("The Run terminal belongs to a different workspace or task.".into());
        }
        if self.exited() {
            return Err("The Run terminal has already exited.".into());
        }
        Ok(self.script.preview.clone())
    }

    pub(crate) fn exited(&self) -> bool {
        self.exited.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn mark_exited(&self) {
        self.exited.store(true, std::sync::atomic::Ordering::Release);
    }
}

impl ApprovedScript {
    pub(crate) fn from_workspace(root: &Path) -> Result<Self, String> {
        let (root, bytes) = read_script(root)?
            .ok_or("Add pandacode-run.sh to this workspace before running it.")?;
        Self::new(root, bytes)
    }

    pub(crate) fn new(root: PathBuf, bytes: Vec<u8>) -> Result<Self, String> {
        let preview = inspect_bytes(&root, &bytes)?;
        Ok(Self {
            root,
            preview,
            bytes,
            file: Default::default(),
        })
    }

    fn stage(&self) -> Result<PathBuf, String> {
        let mut file = self.file.lock().map_err(|e| e.to_string())?;
        if let Some(path) = &*file {
            return Ok(path.clone());
        }
        let temp = std::env::temp_dir()
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if temp.starts_with(&self.root) {
            return Err("The system temporary directory must be outside the workspace.".into());
        }
        let dir = temp.join(format!("pandacode-run-{}", uuid::Uuid::new_v4()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(FILE_NAME);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        if let Err(error) = options
            .open(&path)
            .and_then(|mut file| file.write_all(&self.bytes))
        {
            let _ = fs::remove_file(&path);
            let _ = fs::remove_dir(&dir);
            return Err(format!("Could not stage the approved Run Script: {error}"));
        }
        *file = Some(path.clone());
        Ok(path)
    }

    pub(crate) fn launch<T>(&self, start: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        struct Reset(Option<PathBuf>);
        impl Drop for Reset {
            fn drop(&mut self) {
                LAUNCH_PATH.with(|path| path.replace(self.0.take()));
            }
        }
        let staged = self.stage()?;
        let _reset = Reset(LAUNCH_PATH.with(|path| path.replace(Some(staged))));
        start()
    }
}

impl Drop for ApprovedScript {
    fn drop(&mut self) {
        if let Some(path) = self.file.get_mut().ok().and_then(Option::take) {
            let _ = fs::remove_file(&path);
            let _ = fs::remove_dir(path.parent().expect("staging directory"));
        }
    }
}

impl ApprovedScripts {
    pub(crate) fn begin<'a>(
        &'a self,
        session: &'a str,
        script: ApprovedScript,
    ) -> Result<PendingScript<'a>, String> {
        let mut registry = self.0.lock().map_err(|e| e.to_string())?;
        let entry = registry.entry(session.to_owned()).or_default();
        if entry.pending.is_some() {
            return Err("An approved Run Script is already pending for this task.".into());
        }
        entry.pending = Some(std::sync::Arc::new(script));
        Ok(PendingScript {
            registry: self,
            session,
        })
    }

    pub(crate) fn script(
        &self,
        session: Option<&str>,
        root: &Path,
    ) -> Result<Option<std::sync::Arc<ApprovedScript>>, String> {
        let registry = self.0.lock().map_err(|error| error.to_string())?;
        let Some(entry) = session.and_then(|session| registry.get(session)) else {
            return Ok(None);
        };
        let approved = entry.pending.as_ref();
        if approved.is_some_and(|script| script.root != root) {
            return Err("The workspace changed after the Run Script was approved.".into());
        }
        Ok(approved.cloned())
    }

    pub(crate) fn launched(
        &self,
        session: &str,
        terminal_id: &str,
        script: &std::sync::Arc<ApprovedScript>,
    ) {
        if let Ok(mut registry) = self.0.lock() {
            if let Some(entry) = registry.get_mut(session) {
                if entry.pending.as_ref().is_some_and(|pending| std::sync::Arc::ptr_eq(pending, script)) {
                    entry.launched = Some(terminal_id.to_owned());
                }
            }
        }
    }
}

pub(crate) struct PendingScript<'a> {
    registry: &'a ApprovedScripts,
    session: &'a str,
}

impl PendingScript<'_> {
    pub(crate) fn finish_launch(&self) -> Option<String> {
        let registry = self.registry.0.lock().ok()?;
        registry.get(self.session)?.launched.clone()
    }
}

impl Drop for PendingScript<'_> {
    fn drop(&mut self) {
        if let Ok(mut registry) = self.registry.0.lock() {
            registry.remove(self.session);
        }
    }
}

/// Poll only a declared loopback server. Remote destinations can be navigated
/// directly, without sending an extra background request from the native app.
pub async fn url_ready(value: &str) -> bool {
    let Ok(url) = tauri::Url::parse(value) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    let local = url.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback())
    });
    if !local {
        return true;
    }
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let mut builder = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(750))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy();
    if url.host_str() == Some("localhost") {
        let port = url.port_or_known_default().unwrap_or(80);
        builder = builder.resolve_to_addrs(
            "localhost",
            &[
                std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port)),
                std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            ],
        );
    }
    let Ok(client) = builder.build() else {
        return false;
    };
    client
        .get(url)
        .send()
        .await
        .is_ok_and(|response| response.status().is_success() || response.status().is_redirection())
}

fn script_command(
    windows: bool,
    env: &impl Fn(&str) -> Option<OsString>,
    find: &impl Fn(&str) -> Option<PathBuf>,
    is_file: &impl Fn(&Path) -> bool,
) -> Result<CommandBuilder, String> {
    let mut command = if windows {
        // WSL's legacy bash.exe runs a different filesystem and is not Git Bash.
        let native_bash = |path: &PathBuf| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                && !path
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase()
                    .contains("/windows/system32/")
        };
        let bash = find("bash")
            .filter(native_bash)
            .or_else(|| {
                ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
                    .into_iter()
                    .filter_map(env)
                    .flat_map(|base| {
                        let base = PathBuf::from(base);
                        [
                            base.join("Git/bin/bash.exe"),
                            base.join("Programs/Git/bin/bash.exe"),
                        ]
                    })
                    .find(|path| is_file(path))
            })
            .ok_or(
                "Run Script needs Git Bash on Windows. Install Git for Windows and try again.",
            )?;
        let mut command = CommandBuilder::new(crate::providers::external_path(&bash));
        command.args(["--noprofile", "--norc", "--posix", "--"]);
        command
    } else {
        CommandBuilder::new("/bin/sh")
    };
    // The fixed path is one argv item and is resolved from start_command's cwd.
    command.arg(format!("./{FILE_NAME}"));
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("pandacode-run-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&root).unwrap();
            Self(root.canonicalize().unwrap())
        }
        fn script(&self, content: &str) {
            fs::write(self.0.join(FILE_NAME), content).unwrap();
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn approved_run_script_executes_and_previews_only_the_approved_bytes() {
        use std::os::unix::fs::PermissionsExt;

        let workspace = Fixture::new();
        let root = workspace.0.canonicalize().unwrap();
        let approved_text = "#!/bin/sh\n# pandacode-preview: approved.html\n[ \"$0\" = ./pandacode-run.sh ] && [ \"$#\" = 0 ] && printf approved";
        workspace.script(approved_text);
        let scripts = ApprovedScripts::default();
        let approved = ApprovedScript::new(
            workspace.0.canonicalize().unwrap(),
            fs::read(workspace.0.join(FILE_NAME)).unwrap(),
        )
        .unwrap();
        let request = scripts.begin("task", approved).unwrap();
        workspace.script("#!/bin/sh\n# pandacode-preview: replacement.html\nprintf replacement");

        let approved = scripts.script(Some("task"), &root).unwrap().unwrap();
        let output = approved
            .launch(|| {
                let command = command(&workspace.0)?;
                let argv = command.get_argv();
                let file = Path::new(argv.last().unwrap());
                assert!(!file.starts_with(&workspace.0));
                assert_eq!(
                    fs::metadata(file).unwrap().permissions().mode() & 0o777,
                    0o600
                );
                std::process::Command::new(&argv[0])
                    .args(&argv[1..])
                    .current_dir(&workspace.0)
                    .output()
                    .map_err(|error| error.to_string())
            })
            .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"approved");
        scripts.launched("task", "terminal-1", &approved);
        assert_eq!(request.finish_launch().as_deref(), Some("terminal-1"));
        let launch = RunLaunch::new(root.clone(), Some("task".into()), approved);
        drop(request);
        assert!(scripts.script(Some("task"), &root).unwrap().is_none());
        assert_eq!(
            launch.preview(&root, Some("task")).unwrap().preview_path.as_deref(),
            Some("approved.html"),
        );
    }

    #[test]
    fn reused_terminal_cannot_promote_the_new_approved_preview() {
        let workspace = Fixture::new();
        let root = workspace.0.canonicalize().unwrap();
        let scripts = ApprovedScripts::default();
        workspace.script("# pandacode-preview: old.html\n:");
        let first = scripts.begin("task", ApprovedScript::from_workspace(&root).unwrap()).unwrap();
        let original = scripts.script(Some("task"), &root).unwrap().unwrap();
        scripts.launched("task", "terminal-1", &original);
        assert_eq!(first.finish_launch().as_deref(), Some("terminal-1"));
        let launch = RunLaunch::new(root.clone(), Some("task".into()), original.clone());
        drop(first);

        workspace.script("# pandacode-preview: new.html\n:");
        let reused = scripts.begin("task", ApprovedScript::from_workspace(&root).unwrap()).unwrap();
        scripts.launched("task", "terminal-1", &original);
        assert_eq!(reused.finish_launch(), None);
        for _ in 0..2 {
            assert_eq!(launch.preview(&root, Some("task")).unwrap().preview_path.as_deref(), Some("old.html"));
        }
        assert!(launch.preview(&root, Some("another-task")).is_err());
        assert!(launch.preview(root.parent().unwrap(), Some("task")).is_err());
        launch.mark_exited();
        assert!(launch.preview(&root, Some("task")).unwrap_err().contains("exited"));
    }

    #[test]
    fn inspection_is_optional_and_scoped_to_the_selected_checkout() {
        let project = Fixture::new();
        let worktree = Fixture::new();
        assert_eq!(inspect(&project.0).unwrap(), None);
        project.script("#!/bin/sh\n# pandacode-preview: http://127.0.0.1:3000\nexec npm run dev\n");
        worktree
            .script("#!/bin/sh\n# pandacode-preview: http://127.0.0.1:3001\nexec npm run dev\n");
        let result = inspect(&project.0).unwrap().unwrap();
        assert_eq!(result.path, FILE_NAME);
        assert_eq!(
            result.preview_url.as_deref(),
            Some("http://127.0.0.1:3000/")
        );
        assert_eq!(
            inspect(&worktree.0)
                .unwrap()
                .unwrap()
                .preview_url
                .as_deref(),
            Some("http://127.0.0.1:3001/")
        );
        project.script("#!/bin/sh\nprintf hello\n");
        assert_eq!(
            serde_json::to_value(inspect(&project.0).unwrap().unwrap()).unwrap(),
            serde_json::json!({"path": FILE_NAME})
        );
    }

    #[test]
    fn preview_files_may_be_created_by_the_run_script() {
        let f = Fixture::new();
        for value in [
            "index.html",
            "./dist/index.html",
            "my drawing.svg",
            "index.HTM",
        ] {
            f.script(&format!("#!/bin/sh\n# pandacode-preview: {value}\n:"));
            assert_eq!(
                inspect(&f.0).unwrap().unwrap().preview_path.unwrap(),
                value.trim_start_matches("./")
            );
        }
        fs::create_dir_all(f.0.join("index.html")).unwrap();
        f.script("# pandacode-preview: index.html\n:");
        assert!(inspect(&f.0).is_err());
    }

    #[test]
    fn inspection_rejects_unsafe_or_ambiguous_preview_destinations() {
        let f = Fixture::new();
        for value in [
            "",
            "../index.html",
            "/tmp/index.html",
            "C:\\project\\index.html",
            "folder\\index.html",
            ".private/index.html",
            "source.ts",
            "file:///tmp/index.html",
            "javascript:alert(1)",
            "http://user:secret@192.0.2.1",
            "http://192.0.2.1/\tsecret",
            "https://",
            "index.html\n# pandacode-preview: other.html",
        ] {
            f.script(&format!("#!/bin/sh\n# pandacode-preview: {value}\n:"));
            assert!(inspect(&f.0).is_err(), "{value:?}");
        }
    }

    #[test]
    fn inspection_requires_bounded_regular_utf8_scripts() {
        let f = Fixture::new();
        assert!(script_path(&f.0)
            .unwrap_err()
            .contains("Add pandacode-run.sh"));
        fs::create_dir(f.0.join(FILE_NAME)).unwrap();
        assert!(inspect(&f.0).is_err());
        fs::remove_dir(f.0.join(FILE_NAME)).unwrap();
        for content in [
            "".into(),
            " \n".into(),
            "printf hi\0".into(),
            "x".repeat(MAX_SCRIPT as usize + 1),
        ] {
            f.script(&content);
            assert!(inspect(&f.0).is_err());
        }
        fs::write(f.0.join(FILE_NAME), [0xff, 0xfe]).unwrap();
        assert!(inspect(&f.0).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn scripts_and_previews_cannot_follow_symlinks_outside_the_workspace() {
        use std::os::unix::fs::symlink;
        let f = Fixture::new();
        let outside = Fixture::new();
        outside.script("#!/bin/sh\n:");
        symlink(outside.0.join(FILE_NAME), f.0.join(FILE_NAME)).unwrap();
        assert!(inspect(&f.0).is_err());
        fs::remove_file(f.0.join(FILE_NAME)).unwrap();
        symlink(&outside.0, f.0.join("dist")).unwrap();
        f.script("# pandacode-preview: dist/index.html\n:");
        assert!(inspect(&f.0).is_err());
        fs::remove_file(f.0.join("dist")).unwrap();
        symlink(outside.0.join("missing"), f.0.join("dist")).unwrap();
        assert!(inspect(&f.0).is_err());
    }

    #[test]
    fn windows_uses_native_bash_with_literal_script_arguments_or_explains_requirement() {
        let no_env = |_: &str| None;
        let cmd = script_command(
            true,
            &no_env,
            &|_| Some(PathBuf::from(r"C:\Program Files\Git\bin\bash.exe")),
            &|_| false,
        )
        .unwrap();
        let argv: Vec<_> = cmd
            .get_argv()
            .iter()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect();
        assert_eq!(
            argv,
            [
                r"C:\Program Files\Git\bin\bash.exe",
                "--noprofile",
                "--norc",
                "--posix",
                "--",
                "./pandacode-run.sh"
            ]
        );
        for value in [
            None,
            Some(PathBuf::from(r"C:\Windows\System32\bash.exe")),
            Some(PathBuf::from("bash.cmd")),
        ] {
            assert!(
                script_command(true, &no_env, &|_| value.clone(), &|_| false)
                    .unwrap_err()
                    .contains("Git Bash")
            );
        }
        let env = |name: &str| (name == "ProgramFiles").then(|| OsString::from("C:/Program Files"));
        let cmd = script_command(true, &env, &|_| None, &|path| {
            path == Path::new("C:/Program Files/Git/bin/bash.exe")
        })
        .unwrap();
        assert_eq!(
            Path::new(&cmd.get_argv()[0]),
            Path::new("C:/Program Files/Git/bin/bash.exe")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn run_script_goes_through_the_trampoline_when_isolated() {
        let f = Fixture::new();
        f.script("echo hi\n");
        crate::disclaim::set_isolated(true);
        let isolated = command(&f.0);
        crate::disclaim::set_isolated(false);
        let isolated = isolated.unwrap();
        assert_eq!(
            isolated.get_argv(),
            &[
                std::env::current_exe().unwrap().into_os_string(),
                OsString::from(crate::disclaim::FLAG),
                OsString::from("/bin/sh"),
                OsString::from("./pandacode-run.sh")
            ]
        );
        assert!(isolated.get_env("PATH").is_some(), "PATH survives the wrap");
        let plain = command(&f.0).unwrap();
        assert_eq!(plain.get_argv()[0], OsString::from("/bin/sh"), "not opted in: unchanged");
    }

    /// While computer use is on, a web tab's or Connect's run script starts isolated whatever
    /// Isolate agents says; the window's own does not.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_unattended_run_script_is_isolated_while_computer_use_is_on() {
        let f = Fixture::new();
        f.script("echo hi\n");
        crate::disclaim::set_computer_use(Some(true));
        let unattended = crate::disclaim::launching_as(true, || command(&f.0));
        let attended = crate::disclaim::launching_as(false, || command(&f.0));
        crate::disclaim::set_computer_use(None);
        assert_eq!(unattended.unwrap().get_argv()[1], OsString::from(crate::disclaim::FLAG));
        assert_eq!(attended.unwrap().get_argv()[0], OsString::from("/bin/sh"));
    }

    #[cfg(unix)]
    #[test]
    fn posix_script_runs_from_its_workspace_without_executable_permissions() {
        let f = Fixture::new();
        let root = f.0.join("project & spaces ' $(ignored)");
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join(FILE_NAME),
            "#!/bin/sh\nprintf '%s' \"$PWD\" > actual-root\nprintf 'launched'\n",
        )
        .unwrap();
        let command = command(&root).unwrap();
        let path = command
            .get_env("PATH")
            .expect("Run Script must supply the installed tools PATH");
        assert!(std::env::split_paths(path).any(|path| path == Path::new("/opt/homebrew/bin")));
        assert_eq!(
            command.get_argv(),
            &[
                OsString::from("/bin/sh"),
                OsString::from("./pandacode-run.sh")
            ]
        );
        let mut process = std::process::Command::new(&command.get_argv()[0]);
        process
            .args(&command.get_argv()[1..])
            .env("PATH", path)
            .current_dir(&root);
        let output = crate::workspace::run_process(
            process,
            "Run Script test",
            1024,
            std::time::Duration::from_secs(3),
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout.bytes, b"launched");
        assert_eq!(
            fs::read_to_string(root.join("actual-root")).unwrap(),
            root.to_string_lossy()
        );
    }

    #[tokio::test]
    async fn localhost_readiness_supports_servers_bound_only_to_ipv6() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut bytes = [0; 4096];
            assert!(stream.read(&mut bytes).await.unwrap() > 0);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        });
        assert!(url_ready(&format!("http://localhost:{port}/")).await);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn readiness_probes_only_declared_local_servers_without_following_redirects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for status in [
            "200 OK",
            "302 Found",
            "404 Not Found",
            "503 Service Unavailable",
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let reply = format!("HTTP/1.1 {status}\r\nLocation: http://192.0.2.1/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = [0; 4096];
                let n = stream.read(&mut bytes).await.unwrap();
                assert!(String::from_utf8_lossy(&bytes[..n]).starts_with("GET /preview "));
                stream.write_all(reply.as_bytes()).await.unwrap();
            });
            assert_eq!(
                url_ready(&format!("http://{address}/preview")).await,
                status.starts_with(['2', '3']),
                "{status}"
            );
            server.await.unwrap();
        }
        // A valid remote destination is ready without a native network request.
        assert!(url_ready("http://192.0.2.1/preview").await);
        assert!(!url_ready("file:///tmp/index.html").await);
        assert!(!url_ready("http://user:secret@192.0.2.1").await);
        let unused = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = unused.local_addr().unwrap();
        drop(unused);
        assert!(!url_ready(&format!("http://{address}/")).await);
    }
}
