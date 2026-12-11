use super::*;

const GIT_PROTECTION_TIMEOUT: Duration = Duration::from_secs(5);
const GIT_CONFIG_OVERRIDES: [&str; 5] = [
    "GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM", "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_COUNT", "GIT_CONFIG_PARAMETERS",
];

fn git_config_overridden(env: &impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    GIT_CONFIG_OVERRIDES.into_iter().any(|name| env(name).is_some())
}

pub(in crate::local_models) fn requires_approval(
    root: &Path,
    app_data: &Path,
    mode: &str,
    tool: Tool,
    path: &str,
) -> bool {
    requires_approval_with_git_env(root, app_data, mode, tool, path, |name| std::env::var_os(name))
}

pub(super) fn requires_approval_with_git_env(
    root: &Path,
    app_data: &Path,
    mode: &str,
    tool: Tool,
    path: &str,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> bool {
    tool.mutates()
        && (mode == "ask"
            || mode == "auto"
                && (tool == Tool::Command
                    || path.split('/').any(is_git_sensitive_component)
                    || GitMetadata::scan(root, app_data).map_or(true, |metadata| {
                        metadata.is_protected_config_or_hook(root, path, &env)
                    })))
}

pub(super) fn is_git_sensitive_component(part: &str) -> bool {
    [".gitattributes", ".gitmodules", ".gitconfig", ".husky", ".githooks"]
        .iter()
        .any(|protected| part.eq_ignore_ascii_case(protected))
}

#[derive(Default)]
pub(super) struct GitMetadata {
    pub(super) paths: std::collections::BTreeSet<PathBuf>,
    pub(super) repositories: Vec<(PathBuf, PathBuf)>,
    pub(super) unverified_gitdir: bool,
}

impl GitMetadata {
    pub(super) fn scan(root: &Path, app_data: &Path) -> Result<Self> {
        const MAX_DEPTH: usize = 32;
        const MAX_ENTRIES: usize = 100_000;
        let mut metadata = Self::default();
        for parent in root.ancestors().skip(1) {
            let entry = parent.join(".git");
            let Ok(info) = fs::symlink_metadata(&entry) else {
                continue;
            };
            metadata.add_entry(root, app_data, parent, entry, &info);
            break;
        }
        let mut pending = vec![(root.to_owned(), 0)];
        let mut seen = 0;
        while let Some((directory, depth)) = pending.pop() {
            if depth > MAX_DEPTH {
                return Err("The workspace is too deeply nested to check Git metadata.".into());
            }
            if is_git_directory(&directory) {
                metadata.paths.insert(directory.clone());
                metadata.repositories.push((root.to_owned(), directory));
                continue;
            }
            for entry in fs::read_dir(&directory).map_err(message)? {
                let entry = entry.map_err(message)?;
                let path = entry.path();
                if path == app_data {
                    continue;
                }
                seen += 1;
                if seen > MAX_ENTRIES {
                    return Err("The workspace has too many files to check Git metadata.".into());
                }
                let kind = entry.file_type().map_err(message)?;
                if entry.file_name().eq_ignore_ascii_case(".git") {
                    let info = fs::symlink_metadata(&path).map_err(message)?;
                    metadata.add_entry(root, app_data, &directory, path, &info);
                } else if kind.is_dir() && !linked(&fs::symlink_metadata(&path).map_err(message)?) {
                    pending.push((path, depth + 1));
                }
            }
        }
        Ok(metadata)
    }

    pub(super) fn add_entry(
        &mut self,
        root: &Path,
        app_data: &Path,
        worktree: &Path,
        entry: PathBuf,
        info: &fs::Metadata,
    ) {
        if linked(info) {
            self.unverified_gitdir = true;
            return;
        }
        self.paths.insert(entry.clone());
        if info.is_dir() {
            self.repositories.push((worktree.to_owned(), entry));
            return;
        }
        let Some(directory) = git_pointer(worktree, &entry)
            .filter(|dir| !root.starts_with(dir) && !dir.starts_with(app_data))
        else {
            self.unverified_gitdir = true;
            return;
        };
        let verified_worktree = has_git_backlink(&directory, &entry);
        if directory.starts_with(root) || verified_worktree {
            self.paths.insert(directory.clone());
        }
        if verified_worktree
            || is_git_directory(&directory) && fs::File::open(directory.join("config")).is_ok()
        {
            // A separate git-dir can supply hooks even when its directory is outside the sandbox.
            self.repositories.push((worktree.to_owned(), directory));
        } else {
            self.unverified_gitdir = true;
        }
    }

    pub(super) fn config_scopes<'a>(&'a self, root: &'a Path) -> Vec<(&'a Path, Option<&'a Path>)> {
        if self.repositories.is_empty() {
            return vec![(root, None)];
        }
        self.repositories.iter().map(|(tree, dir)| (tree.as_path(), Some(dir.as_path()))).collect()
    }

    pub(super) fn is_protected_config_or_hook(
        &self,
        root: &Path,
        path: &str,
        env: &impl Fn(&str) -> Option<std::ffi::OsString>,
    ) -> bool {
        let target = root.join(path);
        let deadline = std::time::Instant::now() + GIT_PROTECTION_TIMEOUT;
        self.unverified_gitdir || self.config_scopes(root).iter().any(|&(worktree, git_dir)| {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            remaining.is_zero()
                || inspect_both_git_configs(worktree, git_dir, deadline, env, |path| {
                    same_git_config_path(path, &target)
                }).unwrap_or(true)
                || protected_hooks_paths(worktree, git_dir, deadline, env).map_or(true, |hooks| {
                    target.ancestors().any(|ancestor| hooks.iter().any(|path| same_git_config_path(path, ancestor)))
                })
        })
    }

    #[cfg(any(target_os = "macos", target_os = "linux", all(unix, test)))]
    pub(super) fn protected_paths_for_shell(
        &self,
        root: &Path,
        env: &impl Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Result<std::collections::BTreeMap<PathBuf, GitMountKind>> {
        if self.unverified_gitdir {
            return Err("Workspace shell blocked: could not verify Git paths for hard link containment.".into());
        }
        let deadline = std::time::Instant::now() + GIT_PROTECTION_TIMEOUT;
        let mut paths: std::collections::BTreeMap<_, _> = self.paths.iter().cloned()
            .map(|path| (path, GitMountKind::Directory)).collect();
        for (worktree, git_dir) in self.config_scopes(root) {
            if let Some(dir) = git_dir {
                paths.insert(dir.to_owned(), GitMountKind::Directory);
            }
            inspect_both_git_configs(worktree, git_dir, deadline, env, |path| {
                paths.entry(path.to_owned()).or_insert(GitMountKind::File);
                // The sandbox matches the resolved path. Keep the lexical
                // entry too, including aliases and missing include targets.
                paths.entry(normalize_git_path(path.to_owned())).or_insert(GitMountKind::File);
                false
            })?;
            for path in protected_hooks_paths(worktree, git_dir, deadline, env)? {
                paths.insert(normalize_git_path(path.clone()), GitMountKind::Directory);
                paths.insert(path, GitMountKind::Directory);
            }
        }
        Ok(paths)
    }

}

pub(super) fn is_git_directory(directory: &Path) -> bool {
    ["HEAD", "config"].iter().all(|name| {
        fs::symlink_metadata(directory.join(name))
            .is_ok_and(|meta| meta.is_file() && !linked(&meta))
    }) && fs::symlink_metadata(directory.join("objects"))
        .is_ok_and(|meta| meta.is_dir() && !linked(&meta))
}

pub(super) fn read_git_pointer(path: &Path) -> Option<String> {
    if !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && !linked(&meta)) {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    if !file
        .metadata()
        .is_ok_and(|meta| meta.is_file() && !linked(&meta))
    {
        return None;
    }
    let mut text = String::new();
    file.take(4097).read_to_string(&mut text).ok()?;
    let text = text.trim_end_matches(['\r', '\n']);
    (!text.is_empty() && text.len() <= 4096 && !text.contains(['\r', '\n', '\0']))
        .then(|| text.to_owned())
}

pub(super) fn git_pointer(worktree: &Path, entry: &Path) -> Option<PathBuf> {
    let contents = read_git_pointer(entry)?;
    let directory = worktree
        .join(contents.strip_prefix("gitdir: ")?)
        .canonicalize()
        .ok()?;
    directory.is_dir().then_some(directory)
}

pub(super) fn has_git_backlink(directory: &Path, entry: &Path) -> bool {
    let Some(worktrees) = directory.parent() else {
        return false;
    };
    let Some(common) = worktrees.parent() else {
        return false;
    };
    let resolve = |name: &str| {
        directory
            .join(read_git_pointer(&directory.join(name))?)
            .canonicalize()
            .ok()
    };
    worktrees
        .file_name()
        .is_some_and(|name| name == "worktrees")
        && is_git_directory(common)
        && fs::symlink_metadata(directory.join("HEAD"))
            .is_ok_and(|meta| meta.is_file() && !linked(&meta))
        && resolve("commondir").as_deref() == Some(common)
        && resolve("gitdir").as_deref() == Some(entry)
}

pub(super) fn config_command(
    worktree: &Path,
    env: &impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<std::process::Command> {
    let mut command = std::process::Command::new("git");
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name.starts_with("GIT_CONFIG_KEY_") || name.starts_with("GIT_CONFIG_VALUE_") {
            command.env_remove(&key);
            if let Some(value) = env(&name) {
                command.env(&key, value);
            }
        } else if name.starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    for name in GIT_CONFIG_OVERRIDES.into_iter().chain(["XDG_CONFIG_HOME", "HOME"]) {
        if let Some(value) = env(name) {
            command.env(name, value);
        } else {
            command.env_remove(name);
        }
    }
    if let Some(count) = env("GIT_CONFIG_COUNT").filter(|count| !count.is_empty()) {
        let count = count.to_str().and_then(|count| count.parse::<usize>().ok())
            .filter(|&count| count <= 4096).ok_or("Could not verify Git configuration overrides.")?;
        for index in 0..count {
            for prefix in ["GIT_CONFIG_KEY_", "GIT_CONFIG_VALUE_"] {
                let name = format!("{prefix}{index}");
                let value = env(&name).ok_or("A Git configuration override is missing its key or value.")?;
                command.env(name, value);
            }
        }
    }
    // These commands only inspect config. Keep fsmonitor disabled and leave
    // core.hooksPath intact so this same command can read its effective value.
    command.current_dir(worktree).args(["-c", "core.fsmonitor=false"]);
    Ok(command)
}

pub(super) fn config_origins(
    mut command: std::process::Command,
    worktree: &Path,
    deadline: std::time::Instant,
) -> Result<Vec<PathBuf>> {
    let home = command.get_envs().find_map(|(name, value)| {
        (name == "HOME").then(|| value.map(PathBuf::from)).flatten()
    });
    command.args(["config", "--list", "--show-origin", "--includes", "--null"]);
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    let output = crate::workspace::run_process(command, "Git", 256 * 1024, remaining)?;
    if !output.status.success() || output.stdout.truncated {
        return Err("Could not verify the origins of Git configuration.".into());
    }
    let output = std::str::from_utf8(&output.stdout.bytes).map_err(|error| error.to_string())?;
    let mut fields = output.split_terminator('\0');
    let mut files = std::collections::BTreeSet::new();
    while let Some(origin) = fields.next() {
        let entry = fields.next().ok_or("Missing Git configuration entry.")?;
        if let Some(path) = origin.strip_prefix("file:") {
            files.insert(worktree.join(path));
        } else if origin == "command line:" {
            if let Some((key, value)) = entry.split_once('\n') {
                let key = key.to_ascii_lowercase();
                if key == "include.path" || key.starts_with("includeif.") && key.ends_with(".path") {
                    let path = if let Some(relative) = value.strip_prefix("~/") {
                        home.as_ref().ok_or("Could not verify the Git configuration include path.")?.join(relative)
                    } else if Path::new(value).is_absolute() {
                        PathBuf::from(value)
                    } else {
                        return Err("Could not verify the Git configuration include path.".into());
                    };
                    files.insert(path);
                }
            }
        }
    }
    Ok(files.into_iter().collect())
}

pub(super) fn git_entry_paths(
    worktree: &Path,
    deadline: std::time::Instant,
    env: &impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    if let Some(path) = env("GIT_CONFIG_GLOBAL") {
        paths.push(worktree.join(path));
    } else {
        let home = env("HOME").filter(|value| !value.is_empty()).map(PathBuf::from)
            .or_else(dirs::home_dir);
        if let Some(home) = home.as_ref() {
            paths.push(home.join(".gitconfig"));
            paths.push(home.join(".config/git/config"));
        }
        if let Some(xdg) = env("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
            paths.push(worktree.join(xdg).join("git/config"));
        }
    }
    let no_system = env("GIT_CONFIG_NOSYSTEM").is_some_and(|value| {
        let value = value.to_string_lossy();
        !matches!(value.to_ascii_lowercase().as_str(), "" | "false" | "no" | "off")
            && value.parse::<i64>() != Ok(0)
    });
    if !no_system {
        if let Some(path) = env("GIT_CONFIG_SYSTEM") {
            paths.push(worktree.join(path));
        } else {
            paths.push(PathBuf::from("/etc/gitconfig"));
            let mut command = config_command(worktree, env)?;
            command.args(["var", "GIT_CONFIG_SYSTEM"]);
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let output = crate::workspace::run_process(command, "Git", 32 * 1024, remaining)?;
            if output.status.success() && !output.stdout.truncated {
                let output = std::str::from_utf8(&output.stdout.bytes)
                    .map_err(|_| "Git returned an invalid system config path.")?;
                paths.extend(output.lines().filter(|line| !line.is_empty()).map(|line| worktree.join(line)));
            }
        }
    }
    paths.retain(|path| path != Path::new("/dev/null"));
    Ok(paths)
}

pub(super) fn desktop_git_env(name: &str, env: &impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<std::ffi::OsString> {
    // Desktop Git clears GIT_* but retains HOME and XDG_CONFIG_HOME.
    (!name.starts_with("GIT_")).then(|| env(name)).flatten()
}

pub(super) fn inspect_both_git_configs(
    worktree: &Path,
    git_dir: Option<&Path>,
    deadline: std::time::Instant,
    env: &impl Fn(&str) -> Option<std::ffi::OsString>,
    mut visit: impl FnMut(&Path) -> bool,
) -> Result<bool> {
    if inspect_git_configs(worktree, git_dir, deadline, env, &mut visit)? {
        return Ok(true);
    }
    if git_config_overridden(env) {
        inspect_git_configs(worktree, git_dir, deadline, &|name| desktop_git_env(name, env), visit)
    } else {
        // In the common case both commands see the same HOME, XDG and Git settings.
        Ok(false)
    }
}

pub(super) fn inspect_git_configs(
    worktree: &Path,
    git_dir: Option<&Path>,
    deadline: std::time::Instant,
    env: &impl Fn(&str) -> Option<std::ffi::OsString>,
    mut visit: impl FnMut(&Path) -> bool,
) -> Result<bool> {
    let mut entries = git_entry_paths(worktree, deadline, env)?;
    if let Some(git_dir) = git_dir {
        let common = read_git_pointer(&git_dir.join("commondir"))
            .map_or_else(|| git_dir.to_owned(), |path| git_dir.join(path));
        entries.extend([common.join("config"), git_dir.join("config.worktree")]);
    }
    if entries.iter().any(|path| visit(path)) {
        return Ok(true);
    }
    let mut command = config_command(worktree, env)?;
    set_git_dir(&mut command, worktree, git_dir);
    let mut pending: Vec<_> = entries.into_iter().map(|path| (path, 0)).collect();
    pending.extend(config_origins(command, worktree, deadline)?
        .into_iter()
        .map(|path| (path, 1)));
    visit_git_config_paths(worktree, pending, deadline, env, visit)
}

pub(super) fn set_git_dir(command: &mut std::process::Command, worktree: &Path, git_dir: Option<&Path>) {
    if let Some(git_dir) = git_dir {
        command.arg("--git-dir").arg(git_dir).arg("--work-tree").arg(worktree);
    }
}

pub(super) fn visit_git_config_paths(
    worktree: &Path,
    mut pending: Vec<(PathBuf, usize)>,
    deadline: std::time::Instant,
    env: &impl Fn(&str) -> Option<std::ffi::OsString>,
    mut visit: impl FnMut(&Path) -> bool,
) -> Result<bool> {
    let mut seen = std::collections::BTreeSet::new();
    while let Some((path, depth)) = pending.pop() {
        // Git resolves an include relative to the path it opened, including
        // when that path names a symlink. Canonicalize only for identity checks.
        if visit(&path) {
            return Ok(true);
        }
        if path == Path::new("/dev/null") || !seen.insert(path.clone()) || !path.exists() {
            continue;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if depth > 5 || seen.len() > 64 || remaining.is_zero() || !path.is_file() {
            return Err("Could not check Git configuration includes within the scan limit.".into());
        }
        let mut command = config_command(worktree, env)?;
        command
            .args(["config", "--no-includes", "--null", "--path", "--file"])
            .arg(&path)
            .args(["--get-regexp", r"^include(if\..*)?\.path$"]);
        let output = crate::workspace::run_process(command, "Git", 32 * 1024, remaining)?;
        if output.status.code() == Some(1) && output.stderr.bytes.is_empty() {
            continue;
        }
        if !output.status.success() || output.stdout.truncated {
            return Err("Could not verify Git configuration includes.".into());
        }
        let parent = path
            .parent()
            .ok_or("Git configuration directory is unavailable.")?;
        for row in std::str::from_utf8(&output.stdout.bytes)
            .map_err(|error| error.to_string())?
            .split_terminator('\0')
        {
            let (_, value) = row.split_once('\n').ok_or("Invalid Git include path.")?;
            if !value.is_empty() {
                // Conditions can change when a branch or remote is updated.
                pending.push((parent.join(value), depth + 1));
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
pub(super) fn config_paths_include_target(
    worktree: &Path,
    pending: Vec<(PathBuf, usize)>,
    target: &Path,
    deadline: std::time::Instant,
) -> Result<bool> {
    visit_git_config_paths(worktree, pending, deadline, &|name| std::env::var_os(name),
        |path| same_git_config_path(path, target))
}

pub(super) fn same_git_config_path(config: &Path, candidate: &Path) -> bool {
    if config == candidate {
        return true;
    }
    let (config_parent, config_suffix) = git_path_parts(config);
    let (candidate_parent, candidate_suffix) = git_path_parts(candidate);
    config_parent == candidate_parent
        && (config_suffix == candidate_suffix
            || if cfg!(any(target_os = "macos", windows)) {
                git_suffix_matches(&config_suffix, &candidate_suffix, !directory_is_case_sensitive(&config_parent))
            } else {
                conservative_git_suffix_match(&config_suffix, &candidate_suffix)
            })
}

pub(super) fn conservative_git_suffix_match(left: &Path, right: &Path) -> bool {
    let mut right = right.components();
    left.components().all(|left| {
        right.next().is_some_and(|right| match (left, right) {
            (Component::Normal(left), Component::Normal(right)) => {
                let (left, right) = (left.as_encoded_bytes(), right.as_encoded_bytes());
                // A missing component has no inode to compare. Unknown mounts
                // may fold ASCII case or use a different Unicode equivalence.
                !left.is_ascii() || !right.is_ascii() || left.eq_ignore_ascii_case(right)
            }
            _ => left == right,
        })
    }) && right.next().is_none()
}

pub(super) fn git_suffix_matches(left: &Path, right: &Path, ignore_case: bool) -> bool {
    let mut right = right.components();
    left.components().all(|left| {
        right.next().is_some_and(|right| {
            let (left, right) = (left.as_os_str(), right.as_os_str());
            if left == right {
                return true;
            }
            let (Some(left), Some(right)) = (left.to_str(), right.to_str()) else {
                return ignore_case
                    && left.as_encoded_bytes().eq_ignore_ascii_case(right.as_encoded_bytes());
            };
            let (left, right) = (normalize_git_component(left), normalize_git_component(right));
            if ignore_case {
                left.to_uppercase() == right.to_uppercase()
            } else {
                left == right
            }
        })
    }) && right.next().is_none()
}

pub(super) fn git_path_parts(path: &Path) -> (PathBuf, PathBuf) {
    for ancestor in path.ancestors() {
        if let Ok(real) = ancestor.canonicalize() {
            let remaining = path.strip_prefix(ancestor).expect("ancestor prefix");
            return (real, remaining.to_owned());
        }
    }
    (normalize_components(path), PathBuf::new())
}

#[cfg(target_os = "macos")]
pub(super) fn normalize_git_component(value: &str) -> String {
    objc2_foundation::NSString::from_str(value)
        .precomposedStringWithCanonicalMapping()
        .to_string()
}

#[cfg(windows)]
pub(super) fn normalize_git_component(value: &str) -> String {
    #[link(name = "kernel32")]
    extern "system" {
        fn NormalizeString(
            form: i32, input: *const u16, len: i32, output: *mut u16, capacity: i32,
        ) -> i32;
    }
    const NORMALIZATION_C: i32 = 1;
    let input: Vec<_> = value.encode_utf16().collect();
    let Ok(len) = i32::try_from(input.len()) else {
        return value.to_owned();
    };
    // SAFETY: The input slice has len UTF-16 units; a null output queries capacity.
    let size = unsafe {
        NormalizeString(NORMALIZATION_C, input.as_ptr(), len, std::ptr::null_mut(), 0)
    };
    if size <= 0 {
        return value.to_owned();
    }
    let mut output = vec![0; size as usize];
    // SAFETY: Both slices remain live and the output has size writable units.
    let written = unsafe {
        NormalizeString(NORMALIZATION_C, input.as_ptr(), len, output.as_mut_ptr(), size)
    };
    if written <= 0 || written > size {
        return value.to_owned();
    }
    String::from_utf16(&output[..written as usize]).unwrap_or_else(|_| value.to_owned())
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(super) fn normalize_git_component(value: &str) -> String {
    value.to_owned()
}

#[cfg(target_os = "macos")]
pub(super) fn directory_is_case_sensitive(parent: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(parent.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: path names the existing directory and is NUL-terminated.
    (unsafe { libc::pathconf(path.as_ptr(), libc::_PC_CASE_SENSITIVE) }) == 1
}

#[cfg(windows)]
pub(super) fn directory_is_case_sensitive(parent: &Path) -> bool {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            FileCaseSensitiveInfo, GetFileInformationByHandleEx, FILE_CASE_SENSITIVE_INFO,
            FILE_FLAG_BACKUP_SEMANTICS,
        },
    };
    let Ok(dir) = fs::File::options().read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(parent)
    else {
        return false;
    };
    let mut info = FILE_CASE_SENSITIVE_INFO::default();
    // SAFETY: The handle is live and info is writable storage of the requested type.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(dir.as_raw_handle()), FileCaseSensitiveInfo,
            (&mut info as *mut FILE_CASE_SENSITIVE_INFO).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    }.is_ok() && info.Flags & 1 != 0
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(super) fn directory_is_case_sensitive(_: &Path) -> bool {
    false
}

pub(super) fn normalize_git_path(path: PathBuf) -> PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(real) = ancestor.canonicalize() {
            let remaining = path.strip_prefix(ancestor).expect("ancestor prefix");
            if remaining.as_os_str().is_empty() {
                return real;
            }
            return normalize_components(&real.join(remaining));
        }
    }
    normalize_components(&path)
}

pub(super) fn normalize_components(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            part => normalized.push(part.as_os_str()),
        }
    }
    normalized
}

pub(super) fn protected_hooks_paths(
    worktree: &Path,
    git_dir: Option<&Path>,
    deadline: std::time::Instant,
    env: &impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<Vec<PathBuf>> {
    let ambient = configured_hooks_path(worktree, git_dir, deadline, env)?;
    let desktop = if git_config_overridden(env) {
        configured_hooks_path(worktree, git_dir, deadline, &|name| desktop_git_env(name, env))?
    } else {
        None
    };
    let default = git_dir.map_or_else(|| worktree.join(".git/hooks"), |dir| dir.join("hooks"));
    let mut paths = vec![default];
    for path in ambient.into_iter().chain(desktop) {
        let resolved = normalize_git_path(path.clone());
        for target in [&path, &resolved] {
            if let Some(husky) = target.ancestors().filter(|parent| {
                parent.file_name().is_some_and(|name| name.eq_ignore_ascii_case(".husky"))
            }).last() {
                paths.push(husky.to_owned());
            }
        }
        paths.push(path);
    }
    Ok(paths)
}

pub(super) fn configured_hooks_path(
    worktree: &Path,
    git_dir: Option<&Path>,
    deadline: std::time::Instant,
    env: &impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<Option<PathBuf>> {
    let mut command = config_command(worktree, env)?;
    set_git_dir(&mut command, worktree, git_dir);
    command.args(["config", "--includes", "--null", "--path", "--get", "core.hooksPath"]);
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    let output = crate::workspace::run_process(command, "Git", 4096, remaining)?;
    if output.status.code() == Some(1) && output.stderr.bytes.is_empty() {
        return Ok(None);
    }
    let value = std::str::from_utf8(&output.stdout.bytes)
        .ok()
        .and_then(|value| value.strip_suffix('\0'))
        .filter(|value| !value.contains('\0'));
    let Some(value) = value.filter(|_| output.status.success() && !output.stdout.truncated) else {
        return Err("Could not verify the configured Git hooks path.".into());
    };
    if value.is_empty() {
        return Ok(None);
    }
    Ok(Some(worktree.join(value)))
}
