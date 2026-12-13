//! Platform-aware harness launch without putting model settings through a batch shell.
use std::{
    collections::BinaryHeap,
    ffi::OsString,
    io::Read,
    path::{Component, Path, PathBuf},
};

struct Launch {
    program: PathBuf,
    args: Vec<OsString>,
    /// Environment defaults the launch choice itself implies (`ELECTRON_RUN_AS_NODE`
    /// when a desktop app's own runtime runs its bundled CLI, or ZCode's bundled
    /// built-in and personal provider config paths). Saved provider environment is
    /// applied later and wins.
    env: Vec<(&'static str, OsString)>,
}

const ZCODE_BUILTIN_CONFIG_ENV: &str = "ZCODE_BUILTIN_PROVIDER_CONFIG_FILE";
const ZCODE_PERSONAL_CONFIG_ENV: &str = "ZCODE_PERSONAL_PROVIDER_CONFIG_FILE";
const ZCODE_DATA_BASE_DIR_ENV: &str = "ZCODE_DATA_BASE_DIR";
const ZCODE_CONFIG_DIRECTORY_LIMIT: usize = 512;
const ZCODE_SETTING_LIMIT: u64 = 1024 * 1024;

/// Canonical Windows paths are useful for native file operations, but Node and
/// ACP servers may interpret the extended namespace as part of the drive name.
/// Only simplify paths with ordinary Win32 semantics; device/long/special paths
/// must retain their prefix rather than silently refer to a different file.
pub(crate) fn external_path(path: &Path) -> PathBuf {
    external_path_for(path, cfg!(windows))
}

fn external_path_for(path: &Path, windows: bool) -> PathBuf {
    if windows {
        if let Some(text) = path.to_str() {
            if let Some(path) = ordinary_windows_path(text) {
                return path.into();
            }
        }
    }
    path.to_owned()
}

fn ordinary_windows_path(path: &str) -> Option<String> {
    let extended = path.strip_prefix(r"\\?\")?;
    let ordinary = if let Some(unc) = extended.strip_prefix(r"UNC\") {
        if unc.split('\\').filter(|part| !part.is_empty()).count() < 2 {
            return None;
        }
        format!(r"\\{unc}")
    } else if extended.as_bytes().get(1..3) == Some(b":\\")
        && extended.as_bytes()[0].is_ascii_alphabetic()
    {
        extended.to_owned()
    } else {
        return None;
    };
    if ordinary.encode_utf16().count() >= 260 {
        return None;
    }
    for part in ordinary.split('\\').filter(|part| !part.is_empty()) {
        let name = part.split('.').next().unwrap_or_default().to_ascii_uppercase();
        if part.ends_with([' ', '.'])
            || part.contains(['/', '*', '?'])
            || matches!(name.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || (name.len() == 4
                && (name.starts_with("COM") || name.starts_with("LPT"))
                && matches!(name.as_bytes()[3], b'1'..=b'9'))
            || ["COM¹", "COM²", "COM³", "LPT¹", "LPT²", "LPT³"].contains(&name.as_str())
        {
            return None;
        }
    }
    Some(ordinary)
}

fn resolve(path: &Path, windows: bool) -> Result<Launch, String> {
    resolve_for(path, windows, &|key| std::env::var_os(key))
}

fn resolve_for(
    path: &Path,
    windows: bool,
    env: &impl Fn(&str) -> Option<OsString>,
) -> Result<Launch, String> {
    let target = windows_launcher_target(path, windows)?;
    let path = target.as_deref().unwrap_or(path);
    if windows
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("ps1"))
    {
        if let (Some(directory), Some(stem)) = (path.parent(), path.file_stem()) {
            for extension in [".exe", ".com", ".cmd", ".bat"] {
                let mut file_name = stem.to_os_string();
                file_name.push(extension);
                let sibling = directory.join(file_name);
                if sibling.is_file() {
                    let target = windows_launcher_target(&sibling, windows)?;
                    let launcher = target.as_deref().unwrap_or(&sibling);
                    if !launcher.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ps1")) {
                        return classify_launcher(launcher, windows, env);
                    }
                }
            }
        }
        return Err(
            "PowerShell (.ps1) scripts cannot be launched directly on Windows. Select the .cmd or .exe launcher instead."
                .into(),
        );
    }
    classify_launcher(path, windows, env)
}

/// Inspect the current target on every launch. Settings retains the original alias.
fn windows_launcher_target(path: &Path, windows: bool) -> Result<Option<PathBuf>, String> {
    if windows && path.symlink_metadata().is_ok_and(|meta| meta.file_type().is_symlink()) {
        return path.canonicalize().map(Some)
            .map_err(|error| format!("Could not resolve executable link {}: {error}", path.display()));
    }
    Ok(None)
}

fn classify_launcher(
    path: &Path,
    windows: bool,
    env: &impl Fn(&str) -> Option<OsString>,
) -> Result<Launch, String> {
    let batch = path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
    });
    let node_script = path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("js")
            || extension.eq_ignore_ascii_case("mjs")
            || extension.eq_ignore_ascii_case("cjs")
    });
    if node_script {
        // ZCode's bundled CLI (`glm/zcode.cjs`) is built for the app's own Electron
        // runtime, which exists even where no system node does. Nothing else gets
        // ELECTRON_RUN_AS_NODE, however it sits inside an app bundle.
        let bundled_zcode = name_eq(path, "zcode.cjs", windows)
            && path.parent().is_some_and(|dir| name_eq(dir, "glm", windows));
        let builtin_config = bundled_zcode
            .then(|| zcode_builtin_config(path, windows, env))
            .flatten();
        // ZCode 4.x resolves the two provider config paths as a pair and refuses
        // a launch that sets exactly one, so the personal path rides along with
        // the builtin one whenever that side ends up set.
        let builtin_is_set = builtin_config.is_some()
            || env(ZCODE_BUILTIN_CONFIG_ENV).is_some_and(|value| !value.is_empty());
        let personal_config = bundled_zcode
            .then(|| zcode_personal_config(windows, env, builtin_is_set))
            .flatten()
            .map(|config| {
                (ZCODE_PERSONAL_CONFIG_ENV, external_path_for(&config, windows).into_os_string())
            });
        let builtin_config = builtin_config.map(|config| {
            (ZCODE_BUILTIN_CONFIG_ENV, external_path_for(&config, windows).into_os_string())
        });
        if let Some(runtime) = bundled_zcode.then(|| electron_runtime_for(path, windows)).flatten() {
            let mut vars = vec![("ELECTRON_RUN_AS_NODE", OsString::from("1"))];
            vars.extend(builtin_config);
            vars.extend(personal_config);
            return Ok(Launch {
                program: external_path_for(&runtime, windows),
                args: vec![external_path_for(path, windows).into_os_string()],
                env: vars,
            });
        }
        if !windows {
            // Unix: an executable shebang script runs directly.
            return Ok(Launch {
                program: external_path_for(path, windows),
                args: Vec::new(),
                env: builtin_config.into_iter().chain(personal_config).collect(),
            });
        }
        // Windows cannot exec a Node script directly; start it under node.
        let directory =
            path.parent().ok_or("The Node script has no installation folder.")?;
        let mut launch = node_launch(path, directory)?;
        launch.env.extend(builtin_config);
        launch.env.extend(personal_config);
        return Ok(launch);
    }
    if !windows || !batch {
        return Ok(Launch {
            program: external_path_for(path, windows),
            args: Vec::new(),
            env: Vec::new(),
        });
    }
    // npm shims forward arguments through cmd.exe. Launch their declared bin
    // directly instead, so paths, JSON and model names never become shell syntax.
    let name = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let packages: &[&str] = match name.as_str() {
        "codex" => &["@openai/codex"],
        "claude" => &["@anthropic-ai/claude-code"],
        "opencode" => &["@opencode/cli", "opencode-ai"],
        "pi" => &["@earendil-works/pi-coding-agent"],
        "dsh" => &["@deepseek-ai/dsh"],
        "command-code" | "cmdc" | "commandcode" => &["command-code"],
        "copilot" => &["@github/copilot"],
        "cline" => &["cline"],
        "kilo" | "kilocode" => &["@kilocode/cli"],
        "qwen" => &["@qwen-code/qwen-code"],
        "letta-acp" => &["@letta-ai/letta-acp"],
        "netlify" => &["netlify-cli"],
        "npx" => &["npm"],
        _ => {
            return Err(
                "This batch launcher is unsupported. Select the native harness executable instead."
                    .into(),
            )
        }
    };
    let directory = path
        .parent()
        .ok_or("The npm launcher has no installation folder.")?;
    let modules = if directory.file_name().is_some_and(|name| name == ".bin") {
        directory
            .parent()
            .ok_or("The npm launcher has no package folder.")?
            .to_path_buf()
    } else {
        directory.join("node_modules")
    };
    let mut installed_error = None;
    let mut declared = None;
    for package in packages {
        if let Ok(package_dir) = modules.join(package).canonicalize() {
            match declared_entry(&package_dir, &name) {
                Ok(entry) => {
                    declared = Some(entry);
                    break;
                }
                Err(error) => {
                    installed_error.get_or_insert(error);
                }
            }
        }
    }
    let script = match declared {
        Some(entry) => entry,
        None => {
            if let Some(error) = installed_error {
                return Err(error);
            }
            shim_entry(path, directory, &name)
                .or_else(|| sibling_launcher(path, directory))
                .ok_or_else(|| {
                    let install_hint = packages
                        .iter()
                        .map(|package| format!("`npm install -g {package}`"))
                        .collect::<Vec<_>>()
                        .join(" or ");
                    format!("The npm harness package could not be found. Reinstall it with {install_hint} or select its native executable.")
                })?
        }
    };
    let host = script.file_name().and_then(|name| name.to_str()).unwrap_or("").to_ascii_lowercase();
    if ["cmd.exe", "powershell.exe", "pwsh.exe", "wscript.exe", "cscript.exe", "mshta.exe"].contains(&host.as_str()) {
        return Err("The npm harness executable must not be a shell.".into());
    }
    if script
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        return Ok(Launch {
            program: external_path_for(&script, windows),
            args: Vec::new(),
            env: Vec::new(),
        });
    }
    node_launch(&script, directory)
}

fn name_eq(path: &Path, expected: &str, windows: bool) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| if windows { name.eq_ignore_ascii_case(expected) } else { name == expected })
}

/// ZCode 3.18.2's bundled CLI looks for `zcode-builtin.json` in a `provider/`
/// folder beside the script or five directories above it, while the desktop
/// bundle keeps it under `<resources>/config/provider/`. Supply
/// `ZCODE_BUILTIN_PROVIDER_CONFIG_FILE` only when the CLI's own lookups miss
/// and the inherited environment has not already set it.
fn zcode_builtin_config(
    script: &Path,
    windows: bool,
    env: &impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    if env(ZCODE_BUILTIN_CONFIG_ENV).is_some_and(|value| !value.is_empty()) {
        return None;
    }
    let script_dir = script.parent()?;
    if script_dir.join("provider/zcode-builtin.json").is_file()
        || script_dir
            .ancestors()
            .nth(5)
            .is_some_and(|root| root.join("config/provider/zcode-builtin.json").is_file())
    {
        return None;
    }
    let resources = script_dir.parent()?;
    let direct = resources.join("config/provider/zcode-builtin.json");
    if direct.is_file() {
        return Some(direct);
    }
    find_zcode_builtin_config(resources, windows)
}

/// Bounded fallback: finds `config/provider/zcode-builtin.json` or
/// `provider/zcode-builtin.json` at most three directory levels below `resources`,
/// visiting at most 512 directories per level in sorted order, never entering
/// `node_modules` and never following directory symlinks.
fn find_zcode_builtin_config(resources: &Path, windows: bool) -> Option<PathBuf> {
    let mut level = vec![resources.to_path_buf()];
    for _ in 1..=3 {
        let mut next = BinaryHeap::new();
        for dir in level {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    continue;
                }
                let path = entry.path();
                if name_eq(&path, "node_modules", windows) {
                    continue;
                }
                // Keep only the first sorted frontier without collecting an unbounded tree.
                next.push(path);
                if next.len() > ZCODE_CONFIG_DIRECTORY_LIMIT {
                    next.pop();
                }
            }
        }
        let next = next.into_sorted_vec();
        if next.is_empty() {
            break;
        }
        for prefer_config in [true, false] {
            for dir in &next {
                if !name_eq(dir, "provider", windows) {
                    continue;
                }
                let under_config = dir.parent().is_some_and(|parent| name_eq(parent, "config", windows));
                if under_config != prefer_config {
                    continue;
                }
                let candidate = dir.join("zcode-builtin.json");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        level = next;
    }
    None
}

/// ZCode 4.x resolves the built-in and personal provider config paths as a pair
/// (`resolveNodeProviderRuntimePaths` throws when exactly one is set), and the
/// desktop app always passes both: personal = `{dataBaseDir}/.zcode/v2/provider_config.json`.
/// It picks its data base dir the way `getDataBaseDir()` does — the `dataBaseDir`
/// saved in `~/.zcode/v2/setting.json` (its early bootstrap reads exactly that
/// file), then `ZCODE_DATA_BASE_DIR`, then home. Supply the personal path only
/// alongside a builtin one, and only when the inherited environment has not set
/// it already: the first base whose file exists, else the plain home default so
/// a fresh install still gets the pair. `None` when the personal side is already
/// spoken for or no builtin side ends up set (an unset pair stays unset, which
/// both 3.18.2 and the CLI's own resolution accept).
fn zcode_personal_config(
    windows: bool,
    env: &impl Fn(&str) -> Option<OsString>,
    builtin_is_set: bool,
) -> Option<PathBuf> {
    if !builtin_is_set || env(ZCODE_PERSONAL_CONFIG_ENV).is_some_and(|value| !value.is_empty()) {
        return None;
    }
    let personal = |base: &Path| base.join(".zcode/v2/provider_config.json");
    let home = home_directory(windows, env);
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(saved) = home.as_deref().and_then(read_zcode_data_base_dir_setting) {
        bases.push(saved);
    }
    if let Some(dir) = env(ZCODE_DATA_BASE_DIR_ENV).filter(|value| !value.is_empty()) {
        bases.push(dir.into());
    }
    bases.extend(home.clone());
    bases
        .iter()
        .map(|base| personal(base))
        .find(|path| path.is_file())
        .or_else(|| home.as_deref().map(personal))
}

/// The `dataBaseDir` the ZCode desktop app saves in `~/.zcode/v2/setting.json`,
/// which its early bootstrap reads to move its data root off home.
fn read_zcode_data_base_dir_setting(home: &Path) -> Option<PathBuf> {
    let file = std::fs::File::open(home.join(".zcode/v2/setting.json")).ok()?;
    let mut bytes = Vec::new();
    file.take(ZCODE_SETTING_LIMIT).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > ZCODE_SETTING_LIMIT {
        return None;
    }
    let settings: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let dir = settings["dataBaseDir"].as_str()?.trim();
    (!dir.is_empty()).then(|| PathBuf::from(dir))
}

/// A Node script next to its own runtime, else any node on the searched PATH.
fn node_launch(script: &Path, directory: &Path) -> Result<Launch, String> {
    let adjacent_node = directory.join("node.exe");
    let node = adjacent_node.is_file().then_some(adjacent_node)
        .or_else(|| find_native_node(search_directories(true, &|key| std::env::var_os(key))))
        .ok_or("Node.js is required by this harness. Install Node.js or use the native harness installer.")?;
    Ok(Launch {
        program: external_path_for(&node, true),
        args: vec![external_path_for(script, true).into_os_string()],
        env: Vec::new(),
    })
}

fn electron_runtime_for(script: &Path, windows: bool) -> Option<PathBuf> {
    if windows {
        windows_electron_runtime(script)
    } else {
        electron_runtime(script)
    }
}

fn windows_electron_runtime(script: &Path) -> Option<PathBuf> {
    // <root>\resources\<…>\cli.cjs runs on <root>\<name>.exe.
    let resources = script.ancestors().nth(2)?;
    if !resources.file_name()?.to_str()?.eq_ignore_ascii_case("resources") {
        return None;
    }
    let root = resources.parent()?;
    let name = root.file_name()?.to_str()?;
    [name, &name.to_lowercase()]
        .into_iter()
        .map(|name| root.join(format!("{name}.exe")))
        .find(|binary| binary.is_file())
}

/// The Electron binary a desktop app bundles beside a Node script. Run-as-node is
/// a plain node, and the bundled CLIs (ZCode) are built for exactly that runtime,
/// which is there even where no system node is.
#[cfg(target_os = "macos")]
pub(super) fn electron_runtime(script: &Path) -> Option<PathBuf> {
    // …/ZCode.app/Contents/Resources/<…>/cli.cjs runs on …/Contents/MacOS/ZCode.
    let contents = script.ancestors().nth(3)?;
    if contents.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let app = contents.parent()?;
    let name = app.file_name()?.to_str()?.strip_suffix(".app")?;
    let binary = contents.join("MacOS").join(name);
    binary.is_file().then_some(binary)
}

#[cfg(target_os = "windows")]
pub(super) fn electron_runtime(script: &Path) -> Option<PathBuf> {
    windows_electron_runtime(script)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(super) fn electron_runtime(script: &Path) -> Option<PathBuf> {
    // <root>/resources/<…>/cli.cjs runs on <root>/<executable name>.
    let resources = script.ancestors().nth(2)?;
    if resources.file_name()?.to_str()? != "resources" {
        return None;
    }
    let root = resources.parent()?;
    let name = root.file_name()?.to_str()?;
    [name, &name.to_lowercase()].into_iter().map(|name| root.join(name))
        .find(|binary| binary.is_file())
}

/// The executable a package declares in `package.json` `bin`, kept inside the package.
fn declared_entry(package: &Path, name: &str) -> Result<PathBuf, String> {
    let file = std::fs::File::open(package.join("package.json"))
        .map_err(|_| "Could not read the npm harness package metadata.")?;
    let mut bytes = Vec::new();
    file.take(64 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the npm harness package metadata.")?;
    if bytes.len() > 64 * 1024 {
        return Err("The npm harness metadata is too large.".into());
    }
    let metadata: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|_| "The npm harness package metadata is invalid.")?;
    let bin = metadata["bin"]
        .as_str()
        .or_else(|| metadata["bin"][name].as_str())
        .ok_or("The npm harness package has no matching executable entry.")?
        .replace('\\', "/");
    if bin.is_empty()
        || bin.chars().any(char::is_control)
        || Path::new(&bin)
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err("The npm harness executable must stay inside its package.".into());
    }
    let script = package
        .join(bin)
        .canonicalize()
        .map_err(|_| "The npm harness executable could not be found.")?;
    if !script.starts_with(package) || !script.is_file() {
        return Err("The npm harness executable must stay inside its package.".into());
    }
    Ok(script)
}

/// pnpm global shims point into a hashed store instead of a `node_modules` beside
/// them. Accept a `%~dp0`-relative target the shim names only when it is exactly the
/// entry its own package declares, so the shim never chooses what runs.
fn shim_entry(shim: &Path, directory: &Path, name: &str) -> Option<PathBuf> {
    shim_tokens(shim)?.into_iter().find_map(|token| {
        let target = shim_target(directory, &token)?;
        target
            .ancestors()
            .skip(1)
            .take(8)
            .any(|package| declared_entry(package, name).ok().as_ref() == Some(&target))
            .then_some(target)
    })
}

/// Standalone installers (pi.dev's managed install) write `"%node%" "%~dp0pi-launcher.js" %*`.
/// Accept only a Node script that sits beside the shim itself and is started by node.
fn sibling_launcher(shim: &Path, directory: &Path) -> Option<PathBuf> {
    let directory = directory.canonicalize().ok()?;
    shim_tokens(shim)?.windows(2).find_map(|pair| {
        let host = pair[0].rsplit(['\\', '/']).next()?.to_ascii_lowercase();
        if !matches!(host.as_str(), "%node%" | "node" | "node.exe") {
            return None;
        }
        let target = shim_target(&directory, &pair[1])?;
        (target.parent() == Some(directory.as_path())
            && target.is_file()
            && target.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("js")))
        .then_some(target)
    })
}

/// The quoted words of a batch shim, retaining a literal unquoted Node command.
fn shim_tokens(shim: &Path) -> Option<Vec<String>> {
    let mut text = String::new();
    std::fs::File::open(shim)
        .ok()?
        .take(64 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    Some(text.lines().flat_map(|line| {
        let head = line.split('"').next().unwrap_or_default().trim().trim_start_matches('@');
        let node = matches!(head.to_ascii_lowercase().as_str(), "node" | "node.exe")
            .then(|| head.to_owned());
        node.into_iter().chain(line.split('"').skip(1).step_by(2).map(str::to_owned))
    }).collect())
}

/// A `%~dp0`-relative shim word as a real path, refusing other variables.
fn shim_target(directory: &Path, token: &str) -> Option<PathBuf> {
    let prefix = token.get(..5)?;
    if !prefix.eq_ignore_ascii_case("%~dp0") && !prefix.eq_ignore_ascii_case("%dp0%") {
        return None;
    }
    let relative = token[5..].trim_start_matches(['\\', '/']).replace('\\', "/");
    if relative.contains(['%', '!']) {
        return None;
    }
    directory.join(relative).canonicalize().ok()
}

fn find_native_node(directories: Vec<PathBuf>) -> Option<PathBuf> {
    directories
        .into_iter()
        .map(|dir| dir.join("node.exe"))
        .find(|path| path.is_file())
}
/// Which harness `path` starts, for per-harness switches: `codex` for `codex.cmd`, or for any
/// path chosen as Codex's executable in Settings.
fn harness_name(path: &Path) -> String {
    if crate::provider_settings::executable_override("codex").is_some_and(|codex| codex == path) {
        return "codex".into();
    }
    path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `disclaim::wrap` with its refusal surfaced as a launch failure. Inside a run's
/// `disclaim::launching` scope an unattended run is isolated while computer use is on.
fn isolated(program: OsString, args: Vec<OsString>) -> Result<(OsString, Vec<OsString>), String> {
    crate::disclaim::wrap(program, args).map_err(refused)
}

fn refused(cause: String) -> String {
    format!("PandaCode couldn't start the agent isolated, so it did not start it: {cause}. Agents start isolated while Isolate agents is on, and so do unattended ones (schedules, bots, Connect, web tabs) while computer use is on.")
}

pub(crate) fn command(path: &Path) -> Result<tokio::process::Command, String> {
    let launch = resolve(path, cfg!(windows))?;
    let (program, args) = isolated(launch.program.into_os_string(), launch.args)?;
    let mut command = tokio::process::Command::new(program);
    command.args(args);
    for (key, value) in launch.env {
        command.env(key, value);
    }
    crate::child_env::sanitize(&mut command);
    command.args(super::privacy::arguments(&harness_name(path)));
    for (name, value) in super::privacy::environment() {
        command.env(name, value);
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW: stdio adapters have no console UI.
    Ok(command)
}

pub(crate) fn std_command(path: &Path) -> Result<std::process::Command, String> {
    let launch = resolve(path, cfg!(windows))?;
    let (program, args) = isolated(launch.program.into_os_string(), launch.args)?;
    let mut command = std::process::Command::new(program);
    command.args(args);
    for (key, value) in launch.env {
        command.env(key, value);
    }
    crate::child_env::sanitize(&mut command);
    command.args(super::privacy::arguments(&harness_name(path)));
    for (name, value) in super::privacy::environment() {
        command.env(name, value);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    Ok(command)
}

#[cfg(any(not(unix), test))]
pub(crate) fn pty_command(path: &Path) -> Result<portable_pty::CommandBuilder, String> {
    let launch = resolve(path, cfg!(windows))?;
    let (program, args) = isolated(launch.program.into_os_string(), launch.args)?;
    let mut command = portable_pty::CommandBuilder::new(program);
    command.args(args);
    for (key, value) in launch.env {
        command.env(key, value);
    }
    crate::child_env::sanitize(&mut command);
    command.args(super::privacy::arguments(&harness_name(path)));
    for (name, value) in super::privacy::environment() {
        command.env(name, value);
    }
    Ok(command)
}

fn home_directory(windows: bool, env: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let first = if windows { "USERPROFILE" } else { "HOME" };
    let second = if windows { "HOME" } else { "USERPROFILE" };
    env(first)
        .filter(|value| !value.is_empty())
        .or_else(|| env(second).filter(|value| !value.is_empty()))
        .map(PathBuf::from)
        .or_else(|| {
            windows
                .then(|| {
                    let mut drive = env("HOMEDRIVE")?;
                    drive.push(env("HOMEPATH")?);
                    Some(PathBuf::from(drive))
                })
                .flatten()
        })
}

fn search_directories(windows: bool, env: &impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = env("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .filter(|path| !path.as_os_str().is_empty())
                .collect()
        })
        .unwrap_or_default();
    let home = home_directory(windows, env);
    if let Some(home) = &home {
        for dir in [
            ".local/bin",
            ".kimi-code/bin",
            ".kimi-code/Scripts",
            ".opencode/bin",
            ".kilo/bin",
            ".cargo/bin",
            ".bun/bin",
            ".grok/bin",
            ".volta/bin",
            ".npm-global/bin",
        ] {
            dirs.push(home.join(dir));
        }
    }
    dirs.extend(node_manager_dirs(windows, env, home.as_deref()));
    if windows {
        if let Some(appdata) = env("APPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|home| home.join("AppData/Roaming")))
        {
            dirs.push(appdata.join("npm"));
        }
        if let Some(local) = env("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|home| home.join("AppData/Local")))
        {
            dirs.push(local.join("Microsoft/WinGet/Links"));
            // The standalone Node the pi.dev installer can add.
            dirs.push(local.join("pi-node/current"));
        }
        if let Some(programs) = env("ProgramFiles").filter(|value| !value.is_empty()) {
            dirs.push(PathBuf::from(programs).join("nodejs"));
        }
        if let Some(system) = env("SystemRoot").filter(|value| !value.is_empty()) {
            dirs.push(PathBuf::from(system).join("System32/WindowsPowerShell/v1.0"));
        }
    } else {
        for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
            dirs.push(PathBuf::from(dir));
        }
    }
    let npm = npm_global_bin(windows, env, home.as_deref(), &dirs);
    dirs.extend(npm);
    dirs.extend(pnpm_global_dir(windows, env, home.as_deref()));
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|dir| seen.insert(dir.clone()));
    dirs
}

/// Node installed by a version manager (fnm, nvm, mise, asdf, nvm-windows), whose shell
/// exports never reach an app opened from the Dock: its default version, else the newest.
fn node_manager_dirs(
    windows: bool,
    env: &impl Fn(&str) -> Option<OsString>,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let var = |key: &str| env(key).filter(|value| !value.is_empty()).map(PathBuf::from);
    let under_home = |dir: &str| home.map(|home| home.join(dir));
    let bin = |dir: PathBuf| if windows { dir } else { dir.join("bin") };
    let mut dirs = Vec::new();
    let fnm = [
        var("FNM_DIR"),
        under_home(".local/share/fnm"),
        under_home("Library/Application Support/fnm"),
        windows.then(|| var("APPDATA").map(|data| data.join("fnm"))).flatten(),
    ];
    for root in fnm.into_iter().flatten() {
        let default = root.join("aliases/default");
        let installation = if default.exists() {
            Some(default)
        } else {
            newest_version(&root.join("node-versions"), "").map(|dir| dir.join("installation"))
        };
        dirs.extend(installation.map(bin));
    }
    if let Some(root) = var("NVM_DIR").or_else(|| under_home(".nvm")) {
        let versions = root.join("versions/node");
        let alias = std::fs::read_to_string(root.join("alias/default")).unwrap_or_default();
        let alias = alias.trim();
        let prefix = match alias.strip_prefix('v').unwrap_or(alias) {
            number if number.starts_with(|c: char| c.is_ascii_digit()) => format!("v{number}"),
            _ => String::new(),
        };
        let version = newest_version(&versions, &prefix).or_else(|| newest_version(&versions, ""));
        dirs.extend(version.map(|dir| dir.join("bin")));
    }
    for (root, installs) in [
        (var("MISE_DATA_DIR").or_else(|| under_home(".local/share/mise")), "installs/node"),
        (var("ASDF_DATA_DIR").or_else(|| under_home(".asdf")), "installs/nodejs"),
    ] {
        dirs.extend(root.and_then(|root| newest_version(&root.join(installs), "")).map(bin));
    }
    if windows {
        dirs.extend(var("NVM_SYMLINK"));
        dirs.extend(var("NVM_HOME").and_then(|root| newest_version(&root, "")));
    }
    dirs
}

/// The newest `v1.2.3`/`1.2.3` folder in `dir` (numeric comparison), optionally only
/// those equal to `prefix` or under it (`v22` matches `v22.1.0`, not `v220.0.0`).
fn newest_version(dir: &Path, prefix: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !prefix.is_empty() && name != prefix && !name.starts_with(&format!("{prefix}.")) {
                return None;
            }
            let version = name
                .strip_prefix('v')
                .unwrap_or(&name)
                .split('.')
                .map(|part| part.parse::<u64>().ok())
                .collect::<Option<Vec<_>>>()?;
            Some((version, entry.path()))
        })
        .max()
        .map(|(_, path)| path)
}

/// Where `npm i -g` puts CLIs, located the way npm does, without running it: a configured
/// `prefix` (environment, then `~/.npmrc`), else the prefix of the real `node` binary, so
/// a node reached through a symlink (`~/.local/bin/node`, a version manager) still counts.
fn npm_global_bin(
    windows: bool,
    env: &impl Fn(&str) -> Option<OsString>,
    home: Option<&Path>,
    dirs: &[PathBuf],
) -> Option<PathBuf> {
    let npmrc = || {
        let text = std::fs::read_to_string(home?.join(".npmrc")).ok()?;
        let value = text.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == "prefix").then(|| value.trim().trim_matches('"').to_owned())
        })?;
        Some(match (value.strip_prefix("~/"), home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(value),
        })
    };
    let configured = ["NPM_CONFIG_PREFIX", "npm_config_prefix"]
        .iter()
        .find_map(|key| env(key).filter(|value| !value.is_empty()).map(PathBuf::from))
        .or_else(npmrc)
        .filter(|prefix| prefix.is_absolute());
    // Windows' default prefix (%APPDATA%\npm) is already searched and holds the shims itself.
    if windows {
        return configured;
    }
    let prefix = configured.or_else(|| {
        let node = find_in_directories("node", dirs.to_vec(), false)?.canonicalize().ok()?;
        Some(node.parent()?.parent()?.to_path_buf())
    })?;
    Some(prefix.join("bin"))
}

/// Where `pnpm add -g` puts CLIs: `$PNPM_HOME` when `pnpm setup` configured the shell, else
/// that command's own default. The rc file that exports PNPM_HOME never runs for an app
/// opened from Finder or the Dock, so the default is searched too.
fn pnpm_global_dir(
    windows: bool,
    env: &impl Fn(&str) -> Option<OsString>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    env("PNPM_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .or_else(|| {
        if windows {
            let local = env("LOCALAPPDATA")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .or_else(|| home.map(|home| home.join("AppData/Local")))?;
            Some(local.join("pnpm"))
        } else {
            home.map(|home| if cfg!(target_os = "macos") {
                home.join("Library/pnpm")
            } else {
                home.join(".local/share/pnpm")
            })
        }
    })
}

/// GUI launches inherit a minimal PATH. Use the same ordered locations as CLI
/// discovery for scripts, without evaluating a user's shell startup files.
pub(crate) fn executable_path() -> Result<OsString, String> {
    executable_path_for(cfg!(windows), &|name| std::env::var_os(name))
}

/// Widens this process's PATH to the installed-tool locations, once, at startup. Apps opened
/// from Finder or the Dock start with PATH=/usr/bin:/bin, and every agent, script and helper
/// PandaCode launches inherits it: without this, an agent cannot run `gh`, `node` or anything
/// else installed with Homebrew, even though the user's terminal can. Existing entries keep
/// their order; missing standard locations are appended.
pub(crate) fn widen_process_path() {
    if let Ok(path) = executable_path() {
        std::env::set_var("PATH", path);
    }
}

fn executable_path_for(
    windows: bool,
    env: &impl Fn(&str) -> Option<OsString>,
) -> Result<OsString, String> {
    std::env::join_paths(search_directories(windows, env))
        .map_err(|_| "Could not prepare the installed tools search path.".into())
}

fn find_in_directories(name: &str, dirs: Vec<PathBuf>, windows: bool) -> Option<PathBuf> {
    let extensions: &[&str] = if windows {
        &[".exe", ".com", ".cmd", ".bat"]
    } else {
        &[""]
    };
    for dir in dirs {
        for extension in extensions {
            let path = dir.join(format!("{name}{extension}"));
            let Ok(metadata) = path.metadata() else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            #[cfg(unix)]
            if !windows {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {
                    continue;
                }
            }
            return Some(path);
        }
    }
    None
}

pub(super) fn find(name: &str) -> Option<PathBuf> {
    find_in_directories(
        name,
        search_directories(cfg!(windows), &|key| std::env::var_os(key)),
        cfg!(windows),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(target_os = "macos")]
    #[test]
    fn an_unattended_run_starts_isolated_while_computer_use_is_on() {
        use crate::disclaim::{launching_as, set_computer_use, FLAG};
        let sh = Path::new("/bin/sh");
        let isolated = |unattended: bool| {
            let command = launching_as(unattended, || std_command(sh)).unwrap();
            command.get_args().next().is_some_and(|arg| arg == FLAG)
        };
        set_computer_use(Some(true));
        let (unattended, attended) = (isolated(true), isolated(false));
        set_computer_use(Some(false));
        let off = isolated(true);
        set_computer_use(None);
        assert!(unattended, "forced, whatever Isolate agents says");
        assert!(!attended, "attended follows Isolate agents (off)");
        assert!(!off, "computer use off: as before");
        assert!(!isolated(true), "outside a test override computer use reads off");
        assert!(refused("gone".into()).contains("did not start it: gone"));
    }
    /// A run's agent command and the warm spare it may adopt are both built inside the run's
    /// `disclaim::launching` scope, so an unattended run is isolated either way.
    #[test]
    fn a_run_keys_its_spare_and_builds_its_command_inside_its_launch_scope() {
        let providers = include_str!("../providers.rs");
        let start = providers.find("fn run_inner_with").expect("run_inner_with");
        let body = &providers[start..start + providers[start..].find("\n}\n").unwrap()];
        for build in ["warm::take_for_run(", "provider_command("] {
            let at = body.find(build).unwrap_or_else(|| panic!("{build}"));
            let line = &body[body[..at].rfind('\n').unwrap()..at];
            assert!(line.contains("crate::disclaim::launching(&config.session_id, ||"), "{build} is built outside the launch scope: {line}");
        }
    }
    #[test]
    fn windows_external_paths_remove_only_safe_namespace_prefixes() {
        for (extended, ordinary) in [
            (r"\\?\C:\project", r"C:\project"),
            (r"\\?\D:\npm path & spaces\node_modules\@openai\codex\bin\codex.js", r"D:\npm path & spaces\node_modules\@openai\codex\bin\codex.js"),
            (r"\\?\UNC\server\share\project", r"\\server\share\project"),
            (r"\\?\C:\", r"C:\"),
        ] {
            assert_eq!(ordinary_windows_path(extended).as_deref(), Some(ordinary));
            assert_eq!(external_path_for(Path::new(extended), true), Path::new(ordinary));
            assert_eq!(external_path_for(Path::new(extended), false), Path::new(extended));
        }
        for path in [r"C:\project", "/tmp/project", r"\\.\pipe\agent", r"\\?\Volume{abc}\project", r"\\?\C:\trailing.", r"\\?\C:\trailing ", r"\\?\C:\NUL.txt", r"\\?\C:\COM1", r"\\?\C:\a\..\b", r"\\?\UNC\server"] {
            assert_eq!(ordinary_windows_path(path), None, "{path}");
            assert_eq!(external_path_for(Path::new(path), true), Path::new(path));
        }
        assert!(ordinary_windows_path(&format!(r"\\?\C:\{}", "x".repeat(260))).is_none());
    }
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("pandacode-launch-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&root).unwrap();
            Self(root.canonicalize().unwrap())
        }
        fn file(&self, name: &str, contents: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, contents).unwrap();
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    fn executable(f: &Fixture, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = f.file(name, "#!/bin/sh\n");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn npm_global_clis_are_found_beside_the_real_node_or_a_configured_prefix() {
        let f = Fixture::new();
        // node installed under its own prefix, reached only through a symlink on PATH.
        let node = executable(&f, "runtime/bin/node");
        // A name no system directory holds, so a real Homebrew CLI cannot answer first.
        let cli = "pandacode-fixture-npm-cli";
        let dsh = executable(&f, &format!("runtime/bin/{cli}"));
        fs::create_dir_all(f.0.join("links")).unwrap();
        std::os::unix::fs::symlink(&node, f.0.join("links/node")).unwrap();
        let path = f.0.join("links").into_os_string();
        let home = f.0.join("home").into_os_string();
        let env = |key: &str| match key {
            "PATH" => Some(path.clone()),
            "HOME" => Some(home.clone()),
            _ => None,
        };
        assert_eq!(find_in_directories(cli, search_directories(false, &env), false), Some(dsh));
        // A prefix set with `npm config set prefix` wins over node's own.
        let configured = executable(&f, &format!("home/.npm-packages/bin/{cli}"));
        f.file("home/.npmrc", "fund=false\nprefix = ~/.npm-packages\n");
        assert_eq!(find_in_directories(cli, search_directories(false, &env), false), Some(configured));
    }

    #[cfg(unix)]
    #[test]
    fn grok_installer_directory_is_searched() {
        let f = Fixture::new();
        // The official Grok Build installer puts the CLI in ~/.grok/bin only.
        let grok = executable(&f, "home/.grok/bin/pandacode-fixture-grok");
        let home = f.0.join("home").into_os_string();
        let env = |key: &str| (key == "HOME").then(|| home.clone());
        assert_eq!(
            find_in_directories("pandacode-fixture-grok", search_directories(false, &env), false),
            Some(grok)
        );
    }

    #[cfg(unix)]
    #[test]
    fn pnpm_global_shims_are_searched() {
        let f = Fixture::new();
        // The store sits where `pnpm setup` left it, reached through the default location,
        // itself a symlink (`~/Library/pnpm` points across volumes on some machines).
        let cli = "pandacode-fixture-pnpm-cli";
        let pinned = executable(&f, &format!("store/pnpm/{cli}"));
        let default = if cfg!(target_os = "macos") {
            "home/Library/pnpm"
        } else {
            "home/.local/share/pnpm"
        };
        fs::create_dir_all(f.0.join(default).parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(f.0.join("store/pnpm"), f.0.join(default)).unwrap();
        let home = f.0.join("home").into_os_string();
        let env = |name: &str| (name == "HOME").then(|| home.clone());
        assert_eq!(
            find_in_directories(cli, search_directories(false, &env), false),
            Some(f.0.join(default).join(cli))
        );
        // An explicit PNPM_HOME wins over the default and can sit anywhere.
        let pnpm = f.0.join("store/pnpm").into_os_string();
        let env = |name: &str| match name {
            "HOME" => Some(home.clone()),
            "PNPM_HOME" => Some(pnpm.clone()),
            _ => None,
        };
        assert_eq!(find_in_directories(cli, search_directories(false, &env), false), Some(pinned));
        // A relative PNPM_HOME is ignored, like npm's configured prefix.
        let env = |name: &str| (name == "PNPM_HOME").then(|| OsString::from("store/pnpm"));
        assert_eq!(find_in_directories(cli, search_directories(false, &env), false), None);
    }

    #[test]
    fn windows_npm_launches_node_entry_without_a_batch_shell() {
        let f = Fixture::new();
        let shim = f.file("npm path & spaces/codex.cmd", "@echo off\r\n");
        let node = f.file("npm path & spaces/node.exe", "");
        f.file(
            "npm path & spaces/node_modules/@openai/codex/package.json",
            r#"{"bin":{"codex":"bin/codex.js"}}"#,
        );
        let script = f.file(
            "npm path & spaces/node_modules/@openai/codex/bin/codex.js",
            "#!/usr/bin/env node\n",
        );
        let launch = resolve(&shim, true).unwrap();
        assert_eq!(launch.program, external_path_for(&node, true));
        assert_eq!(launch.args, [external_path_for(&script, true).into_os_string()]);
    }

    #[test]
    fn windows_node_scripts_launch_under_adjacent_node() {
        let f = Fixture::new();
        let script = f.file("ZCode/resources/glm/zcode.cjs", "#!/usr/bin/env node\n");
        let node = f.file("ZCode/resources/glm/node.exe", "");
        let launch = resolve(&script, true).unwrap();
        assert_eq!(launch.program, external_path_for(&node, true));
        assert_eq!(launch.args, [external_path_for(&script, true).into_os_string()]);
    }

    #[cfg(unix)]
    #[test]
    fn windows_launch_classifies_the_current_symlink_target() {
        let f = Fixture::new();
        let script = f.file("tools/tool.cjs", "");
        let node = f.file("tools/node.exe", "");
        let ps1 = f.file("other/tool.ps1", "");
        let executable = f.file("other/tool.exe", "");
        let alias = f.0.join("launcher");

        std::os::unix::fs::symlink(&script, &alias).unwrap();
        let launch = resolve(&alias, true).unwrap();
        assert_eq!(launch.program, node);
        assert_eq!(launch.args, [script.into_os_string()]);

        fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&ps1, &alias).unwrap();
        assert_eq!(resolve(&alias, true).unwrap().program, executable);
    }

    #[test]
    fn unix_node_scripts_launch_directly() {
        let f = Fixture::new();
        let script = f.file("glm/zcode.cjs", "#!/usr/bin/env node\n");
        let launch = resolve_for(&script, false, &|_| None).unwrap();
        assert_eq!(launch.program, external_path_for(&script, false));
        assert!(launch.args.is_empty());
        assert!(launch.env.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bundled_app_scripts_run_on_the_apps_electron_runtime() {
        let f = Fixture::new();
        let script = f.file("ZCode.app/Contents/Resources/glm/zcode.cjs", "#!/usr/bin/env node\n");
        let binary = f.file("ZCode.app/Contents/MacOS/ZCode", "");
        let launch = resolve_for(&script, false, &|_| None).unwrap();
        assert_eq!(launch.program, external_path_for(&binary, false));
        assert_eq!(launch.args, [script.into_os_string()]);
        assert_eq!(launch.env, [("ELECTRON_RUN_AS_NODE", OsString::from("1"))]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn bundled_app_scripts_run_on_the_apps_electron_runtime() {
        let f = Fixture::new();
        let script = f.file("ZCode/resources/glm/zcode.cjs", "#!/usr/bin/env node\n");
        let binary = f.file("ZCode/zcode", "");
        let launch = resolve_for(&script, false, &|_| None).unwrap();
        assert_eq!(launch.program, external_path_for(&binary, false));
        assert_eq!(launch.args, [script.into_os_string()]);
        assert_eq!(launch.env, [("ELECTRON_RUN_AS_NODE", OsString::from("1"))]);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn bundled_app_scripts_run_on_the_apps_electron_runtime() {
        let f = Fixture::new();
        let script = f.file("ZCode/resources/glm/zcode.cjs", "#!/usr/bin/env node\n");
        let binary = f.file("ZCode/ZCode.exe", "");
        let launch = resolve_for(&script, true, &|_| None).unwrap();
        assert_eq!(launch.program, external_path_for(&binary, true));
        assert_eq!(launch.args, [external_path_for(&script, true).into_os_string()]);
        assert_eq!(launch.env, [("ELECTRON_RUN_AS_NODE", OsString::from("1"))]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bundled_zcode_passes_builtin_config_on_macos_unless_cli_candidate_exists() {
        let f = Fixture::new();
        let script = f.file("ZCode.app/Contents/Resources/glm/zcode.cjs", "#!/usr/bin/env node\n");
        let binary = f.file("ZCode.app/Contents/MacOS/ZCode", "");
        let config = f.file("ZCode.app/Contents/Resources/config/provider/zcode-builtin.json", "{}");
        let home = f.0.join("home").into_os_string();
        let env = |key: &str| (key == "HOME").then(|| home.clone());
        let personal = f.0.join("home/.zcode/v2/provider_config.json").into_os_string();
        let launch = resolve_for(&script, false, &env).unwrap();
        assert_eq!(launch.program, external_path_for(&binary, false));
        assert_eq!(
            launch.env,
            [
                ("ELECTRON_RUN_AS_NODE", OsString::from("1")),
                (ZCODE_BUILTIN_CONFIG_ENV, config.clone().into_os_string()),
                (ZCODE_PERSONAL_CONFIG_ENV, personal),
            ]
        );
        // When the CLI's own adjacent candidate exists, leave the variables unset:
        // an unset pair is what the CLI's own resolution accepts.
        f.file("ZCode.app/Contents/Resources/glm/provider/zcode-builtin.json", "{}");
        let launch = resolve_for(&script, false, &env).unwrap();
        assert_eq!(launch.env, [("ELECTRON_RUN_AS_NODE", OsString::from("1"))]);

        // When the CLI's five-levels-up candidate exists, leave the variables unset too.
        let deep = Fixture::new();
        let deep_script = deep.file("a/ZCode.app/Contents/Resources/glm/zcode.cjs", "#!/usr/bin/env node\n");
        deep.file("a/ZCode.app/Contents/MacOS/ZCode", "");
        deep.file("a/ZCode.app/Contents/Resources/config/provider/zcode-builtin.json", "{}");
        deep.file("config/provider/zcode-builtin.json", "{}");
        let launch = resolve_for(&deep_script, false, &|_| None).unwrap();
        assert_eq!(launch.env, [("ELECTRON_RUN_AS_NODE", OsString::from("1"))]);
    }

    #[test]
    fn bundled_zcode_passes_builtin_config_on_windows_and_lowercase_layout() {
        for (root, binary_rel, script_rel, config_rel) in [
            ("ZCode", "ZCode/ZCode.exe", "ZCode/resources/glm/zcode.cjs", "ZCode/resources/config/provider/zcode-builtin.json"),
            ("zcode", "zcode/zcode.exe", "zcode/resources/glm/zcode.cjs", "zcode/resources/config/provider/zcode-builtin.json"),
            ("ZCode", "ZCode/ZCode.exe", "ZCode/Resources/GLM/ZCode.cjs", "ZCode/Resources/config/provider/zcode-builtin.json"),
        ] {
            let f = Fixture::new();
            let binary = f.file(binary_rel, "");
            let script = f.file(script_rel, "#!/usr/bin/env node\n");
            let config = f.file(config_rel, "{}");
            let home = f.0.join("home").into_os_string();
            let env = |key: &str| (key == "USERPROFILE").then(|| home.clone());
            let launch = resolve_for(&script, true, &env).unwrap();
            let expected_config = external_path_for(&config, true).into_os_string();
            let expected_personal =
                external_path_for(&f.0.join("home/.zcode/v2/provider_config.json"), true)
                    .into_os_string();
            assert!(!expected_config.to_string_lossy().starts_with(r"\\?\"), "{root}");
            assert_eq!(launch.program, external_path_for(&binary, true), "{root}");
            assert_eq!(launch.args, [external_path_for(&script, true).into_os_string()], "{root}");
            assert_eq!(
                launch.env,
                [
                    ("ELECTRON_RUN_AS_NODE", OsString::from("1")),
                    (ZCODE_BUILTIN_CONFIG_ENV, expected_config),
                    (ZCODE_PERSONAL_CONFIG_ENV, expected_personal),
                ],
                "{root}"
            );
        }
        // Extended-length Windows paths are stripped before entering the environment.
        let extended = Path::new(r"\\?\C:\Users\me\AppData\Local\Programs\ZCode\resources\config\provider\zcode-builtin.json");
        assert_eq!(
            external_path_for(extended, true),
            Path::new(r"C:\Users\me\AppData\Local\Programs\ZCode\resources\config\provider\zcode-builtin.json")
        );
    }

    #[test]
    fn bundled_zcode_fallback_finds_config_within_three_levels_and_skips_node_modules() {
        let f = Fixture::new();
        let script = f.file("ZCode/resources/glm/zcode.cjs", "#!/usr/bin/env node\n");
        f.file("ZCode/ZCode.exe", "");
        let home = f.0.join("home").into_os_string();
        let env = |key: &str| (key == "USERPROFILE").then(|| home.clone());
        let expected_personal =
            external_path_for(&f.0.join("home/.zcode/v2/provider_config.json"), true)
                .into_os_string();
        // Never enter node_modules or descend past three levels below resources.
        f.file("ZCode/resources/node_modules/provider/zcode-builtin.json", "{}");
        f.file("ZCode/resources/a/node_modules/provider/zcode-builtin.json", "{}");
        f.file("ZCode/resources/a/b/c/provider/zcode-builtin.json", "{}");
        #[cfg(unix)]
        {
            let target = f.file("outside/provider/zcode-builtin.json", "{}");
            std::os::unix::fs::symlink(target.parent().unwrap().parent().unwrap(), f.0.join("ZCode/resources/linked")).unwrap();
        }
        // Builtin missing: the pair stays unset together.
        let launch = resolve_for(&script, true, &env).unwrap();
        assert_eq!(launch.env, [("ELECTRON_RUN_AS_NODE", OsString::from("1"))]);

        // Three levels below resources is found.
        let three_down = f.file("ZCode/resources/a/b/provider/zcode-builtin.json", "{}");
        let launch = resolve_for(&script, true, &env).unwrap();
        assert_eq!(
            launch.env,
            [
                ("ELECTRON_RUN_AS_NODE", OsString::from("1")),
                (ZCODE_BUILTIN_CONFIG_ENV, external_path_for(&three_down, true).into_os_string()),
                (ZCODE_PERSONAL_CONFIG_ENV, expected_personal.clone()),
            ]
        );
        // `config/provider/zcode-builtin.json` at the same depth wins over bare `provider/`.
        let under_config = f.file("ZCode/resources/a/config/provider/zcode-builtin.json", "{}");
        let launch = resolve_for(&script, true, &env).unwrap();
        assert_eq!(
            launch.env,
            [
                ("ELECTRON_RUN_AS_NODE", OsString::from("1")),
                (ZCODE_BUILTIN_CONFIG_ENV, external_path_for(&under_config, true).into_os_string()),
                (ZCODE_PERSONAL_CONFIG_ENV, expected_personal),
            ]
        );
    }

    #[test]
    fn bundled_zcode_fallback_stops_at_the_sorted_directory_budget() {
        let f = Fixture::new();
        let script = f.file("ZCode/resources/glm/zcode.cjs", "#!/usr/bin/env node\n");
        f.file("ZCode/ZCode.exe", "");
        for index in 0..=512 {
            fs::create_dir_all(f.0.join(format!("ZCode/resources/a{index:03}"))).unwrap();
        }
        f.file("ZCode/resources/provider/zcode-builtin.json", "{}");
        assert!(find_zcode_builtin_config(&f.0.join("ZCode/resources"), true).is_none());
        let launch = resolve_for(&script, true, &|_| None).unwrap();
        assert_eq!(launch.env, [("ELECTRON_RUN_AS_NODE", OsString::from("1"))]);
    }

    #[test]
    fn bundled_zcode_respects_inherited_env_and_works_without_electron_runtime() {
        let f = Fixture::new();
        let script = f.file("standalone/resources/glm/zcode.cjs", "#!/usr/bin/env node\n");
        let config = f.file("standalone/resources/config/provider/zcode-builtin.json", "{}");
        let home = f.0.join("home").into_os_string();
        let personal = f.0.join("home/.zcode/v2/provider_config.json").into_os_string();
        // No Electron runtime on Unix: runs directly and still gets the config vars, not ELECTRON_RUN_AS_NODE.
        let launch = resolve_for(&script, false, &|key: &str| {
            (key == "HOME").then(|| home.clone())
        })
        .unwrap();
        assert_eq!(launch.program, external_path_for(&script, false));
        assert!(launch.args.is_empty());
        assert_eq!(
            launch.env,
            [
                (ZCODE_BUILTIN_CONFIG_ENV, config.clone().into_os_string()),
                (ZCODE_PERSONAL_CONFIG_ENV, personal.clone()),
            ]
        );

        // An inherited empty variable still gets populated, with its pair kept.
        let empty = |key: &str| (key == ZCODE_BUILTIN_CONFIG_ENV).then(|| OsString::from(""));
        let launch = resolve_for(&script, false, &empty).unwrap();
        assert_eq!(launch.env, [(ZCODE_BUILTIN_CONFIG_ENV, config.into_os_string())]);

        // An inherited builtin is left untouched; its missing personal partner
        // is supplied so the pair ZCode 4.x requires stays complete.
        let custom = |key: &str| match key {
            ZCODE_BUILTIN_CONFIG_ENV => Some(OsString::from("/custom/zcode-builtin.json")),
            "HOME" => Some(home.clone()),
            _ => None,
        };
        let launch = resolve_for(&script, false, &custom).unwrap();
        assert_eq!(launch.env, [(ZCODE_PERSONAL_CONFIG_ENV, personal)]);
    }

    /// The personal provider config is discovered the way the ZCode desktop app
    /// resolves its data base dir: the `dataBaseDir` saved in the home settings
    /// file first, then `ZCODE_DATA_BASE_DIR`, then home itself.
    #[test]
    fn bundled_zcode_pairs_personal_config_from_the_desktop_data_base_dir() {
        let f = Fixture::new();
        let script = f.file("standalone/resources/glm/zcode.cjs", "#!/usr/bin/env node\n");
        let config = f.file("standalone/resources/config/provider/zcode-builtin.json", "{}");
        let home = f.0.join("home");
        let saved = f.0.join("data");
        let env_base = f.0.join("env-base");
        let personal_of = |base: &Path| base.join(".zcode/v2/provider_config.json");
        for base in [&home, &saved, &env_base] {
            f.file(&personal_of(base).to_string_lossy(), r#"{"providers":{}}"#);
        }
        f.file(
            "home/.zcode/v2/setting.json",
            &format!(r#"{{"dataBaseDir": {}}}"#, serde_json::to_string(&saved.to_string_lossy().to_string()).unwrap()),
        );
        let env = |values: &[(&str, OsString)]| {
            let owned: Vec<(String, OsString)> = values
                .iter()
                .map(|(key, value)| (key.to_string(), value.clone()))
                .collect();
            move |key: &str| {
                owned
                    .iter()
                    .find(|(name, _)| name == key)
                    .map(|(_, value)| value.clone())
            }
        };
        let with_home = [("HOME", home.clone().into_os_string())];

        // The saved data base dir wins over everything (desktop getDataBaseDir order).
        let launch = resolve_for(&script, false, &env(&with_home)).unwrap();
        assert_eq!(
            launch.env,
            [
                (ZCODE_BUILTIN_CONFIG_ENV, config.clone().into_os_string()),
                (ZCODE_PERSONAL_CONFIG_ENV, personal_of(&saved).into_os_string()),
            ]
        );

        // `ZCODE_DATA_BASE_DIR` supplies the base when the saved one has no file.
        std::fs::remove_file(personal_of(&saved)).unwrap();
        let launch = resolve_for(
            &script,
            false,
            &env(&[
                with_home[0].clone(),
                ("ZCODE_DATA_BASE_DIR", env_base.clone().into_os_string()),
            ]),
        )
        .unwrap();
        assert_eq!(
            launch.env,
            [
                (ZCODE_BUILTIN_CONFIG_ENV, config.clone().into_os_string()),
                (ZCODE_PERSONAL_CONFIG_ENV, personal_of(&env_base).into_os_string()),
            ]
        );

        // With neither base holding a file, an existing personal file in home is found.
        std::fs::remove_file(personal_of(&env_base)).unwrap();
        let launch = resolve_for(
            &script,
            false,
            &env(&[
                with_home[0].clone(),
                ("ZCODE_DATA_BASE_DIR", env_base.into_os_string()),
            ]),
        )
        .unwrap();
        assert_eq!(
            launch.env,
            [
                (ZCODE_BUILTIN_CONFIG_ENV, config.into_os_string()),
                (ZCODE_PERSONAL_CONFIG_ENV, personal_of(&home).into_os_string()),
            ]
        );
    }

    /// A broken settings file is skipped, and a fresh install with no personal
    /// file anywhere still gets the pair via the plain home default.
    #[test]
    fn bundled_zcode_defaults_personal_config_for_fresh_installs() {
        let f = Fixture::new();
        let script = f.file("standalone/resources/glm/zcode.cjs", "#!/usr/bin/env node\n");
        let config = f.file("standalone/resources/config/provider/zcode-builtin.json", "{}");
        let home = f.0.join("home");
        let default_personal = home.join(".zcode/v2/provider_config.json");
        for broken in ["not json", r#"{"dataBaseDir": ""}"#, r#"{"dataBaseDir": 3}"#] {
            f.file("home/.zcode/v2/setting.json", broken);
            let env = |key: &str| (key == "HOME").then(|| home.clone().into_os_string());
            let launch = resolve_for(&script, false, &env).unwrap();
            assert_eq!(
                launch.env,
                [
                    (ZCODE_BUILTIN_CONFIG_ENV, config.clone().into_os_string()),
                    (ZCODE_PERSONAL_CONFIG_ENV, default_personal.clone().into_os_string()),
                ],
                "{broken}"
            );
        }
    }

    /// An inherited personal path is never overridden; it completes the pair
    /// started by the discovered builtin path, and an inherited personal value
    /// that is empty still gets populated.
    #[test]
    fn bundled_zcode_respects_an_inherited_personal_config() {
        let f = Fixture::new();
        let script = f.file("standalone/resources/glm/zcode.cjs", "#!/usr/bin/env node\n");
        let config = f.file("standalone/resources/config/provider/zcode-builtin.json", "{}");
        let home = f.0.join("home");
        let default_personal = home.join(".zcode/v2/provider_config.json").into_os_string();
        let inherited = f.0.join("elsewhere/provider_config.json").into_os_string();
        let base = |personal: Option<OsString>| {
            let home = home.clone().into_os_string();
            let owned = (
                ZCODE_PERSONAL_CONFIG_ENV.to_string(),
                personal.unwrap_or_default(),
            );
            move |key: &str| match key {
                "HOME" => Some(home.clone()),
                name if name == ZCODE_PERSONAL_CONFIG_ENV && !owned.1.is_empty() => {
                    Some(owned.1.clone())
                }
                _ => None,
            }
        };
        // Inherited non-empty personal: left alone, the pair holds through it.
        let launch = resolve_for(&script, false, &base(Some(inherited.clone()))).unwrap();
        assert_eq!(launch.env, [(ZCODE_BUILTIN_CONFIG_ENV, config.clone().into_os_string())]);
        // Inherited empty personal: populated with the home default.
        let launch = resolve_for(&script, false, &base(None)).unwrap();
        assert_eq!(
            launch.env,
            [
                (ZCODE_BUILTIN_CONFIG_ENV, config.into_os_string()),
                (ZCODE_PERSONAL_CONFIG_ENV, default_personal),
            ]
        );
    }

    #[test]
    fn bundled_zcode_command_exposes_electron_and_builtin_config_env() {
        let f = Fixture::new();
        let (resources, binary) = if cfg!(target_os = "macos") {
            ("ZCode.app/Contents/Resources", "ZCode.app/Contents/MacOS/ZCode")
        } else if cfg!(windows) {
            ("ZCode/resources", "ZCode/ZCode.exe")
        } else {
            ("ZCode/resources", "ZCode/zcode")
        };
        f.file(binary, "");
        let script = f.file(&format!("{resources}/glm/zcode.cjs"), "#!/usr/bin/env node\n");
        let config = f.file(&format!("{resources}/config/provider/zcode-builtin.json"), "{}");
        let expected_config = external_path_for(&config, cfg!(windows)).into_os_string();
        let has_env = |command: &std::process::Command, key: &str, expected: &OsString| {
            command
                .get_envs()
                .any(|(name, value)| name == key && value == Some(expected.as_os_str()))
        };
        let tokio_cmd = command(&script).unwrap();
        let std_cmd = std_command(&script).unwrap();
        let pty_cmd = pty_command(&script).unwrap();
        for cmd in [tokio_cmd.as_std(), &std_cmd] {
            assert!(has_env(cmd, "ELECTRON_RUN_AS_NODE", &OsString::from("1")));
            assert!(has_env(cmd, ZCODE_BUILTIN_CONFIG_ENV, &expected_config));
            // The personal path pairs with the builtin one through every command
            // kind; its value depends on this machine's ZCode settings, so only
            // a non-empty presence is pinned here.
            assert!(cmd
                .get_envs()
                .any(|(name, value)| name == ZCODE_PERSONAL_CONFIG_ENV
                    && value.is_some_and(|value| !value.is_empty())));
        }
        assert_eq!(pty_cmd.get_env("ELECTRON_RUN_AS_NODE"), Some(std::ffi::OsStr::new("1")));
        assert_eq!(pty_cmd.get_env(ZCODE_BUILTIN_CONFIG_ENV), Some(expected_config.as_os_str()));
        assert!(pty_cmd
            .get_env(ZCODE_PERSONAL_CONFIG_ENV)
            .is_some_and(|value| !value.is_empty()));
    }

    /// Any other script at the bundled CLI's depth stays out of the app's runtime,
    /// even with a runtime binary right there for it to find.
    #[test]
    fn only_glm_zcode_cjs_runs_on_the_apps_electron_runtime() {
        let f = Fixture::new();
        let (resources, binary) = if cfg!(target_os = "macos") {
            ("ZCode.app/Contents/Resources", "ZCode.app/Contents/MacOS/ZCode")
        } else if cfg!(windows) {
            ("ZCode/resources", "ZCode/ZCode.exe")
        } else {
            ("ZCode/resources", "ZCode/zcode")
        };
        f.file(binary, "");
        f.file(&format!("{resources}/config/provider/zcode-builtin.json"), "{}");
        for name in ["glm/other.cjs", "glm/zcode.js", "tools/zcode.cjs"] {
            let script = f.file(&format!("{resources}/{name}"), "#!/usr/bin/env node\n");
            fs::write(script.with_file_name("node.exe"), "").unwrap();
            let launch = resolve_for(&script, cfg!(windows), &|_| None).unwrap();
            assert!(launch.env.is_empty(), "{name}");
            assert_ne!(launch.program, f.0.join(binary), "{name}");
        }
    }

    #[test]
    fn windows_netlify_and_npx_shims_use_node_without_a_batch_shell() {
        for (name, package) in [("netlify", "netlify-cli"), ("npx", "npm")] {
            let f = Fixture::new();
            let node = f.file("npm/node.exe", "");
            let shim = f.file(&format!("npm/{name}.cmd"), "@echo off\r\n");
            f.file(&format!("npm/node_modules/{package}/package.json"),
                &serde_json::json!({"bin": {name: format!("bin/{name}.js")}}).to_string());
            let script = f.file(&format!("npm/node_modules/{package}/bin/{name}.js"), "");
            let launch = resolve(&shim, true).unwrap();
            assert_eq!(launch.program, external_path_for(&node, true));
            assert_eq!(launch.args, [external_path_for(&script, true).into_os_string()]);
        }
    }

    #[test]
    fn windows_pnpm_shims_run_only_the_entry_their_package_declares() {
        let f = Fixture::new();
        let package = "pnpm/global/v11/hash/node_modules/opencode-ai";
        f.file(&format!("{package}/package.json"), r#"{"bin":{"opencode":"./bin/opencode.exe"}}"#);
        let binary = f.file(&format!("{package}/bin/opencode.exe"), "");
        f.file(&format!("{package}/bin/other.exe"), "");
        let shim = f.file(
            "pnpm/bin/opencode.cmd",
            "@SETLOCAL\r\n@\"%~dp0\\..\\global\\v11\\hash\\node_modules\\opencode-ai\\bin\\opencode.exe\"  %*\r\n",
        );
        let launch = resolve(&shim, true).unwrap();
        assert_eq!(launch.program, external_path_for(&binary, true));
        assert!(launch.args.is_empty());
        f.file(
            "pnpm/bin/opencode.cmd",
            "@\"%~dp0\\..\\global\\v11\\hash\\node_modules\\opencode-ai\\bin\\other.exe\" %*\r\n",
        );
        assert!(resolve(&shim, true).is_err());
    }

    #[test]
    fn windows_pnpm_node_shims_run_the_declared_script_with_the_adjacent_node() {
        let f = Fixture::new();
        let node = f.file("pnpm/bin/node.exe", "");
        let package = "pnpm/global/v11/hash/node_modules/@earendil-works/pi-coding-agent";
        f.file(&format!("{package}/package.json"), r#"{"bin":{"pi":"dist/bundle/cli.js"}}"#);
        let script = f.file(&format!("{package}/dist/bundle/cli.js"), "");
        let shim = f.file(
            "pnpm/bin/pi.cmd",
            "@SETLOCAL\r\n@IF EXIST \"%~dp0\\node.exe\" (\r\n  \"%~dp0\\node.exe\"  \"%~dp0\\..\\global\\v11\\hash\\node_modules\\@earendil-works\\pi-coding-agent\\dist\\bundle\\cli.js\" %*\r\n)\r\n",
        );
        let launch = resolve(&shim, true).unwrap();
        assert_eq!(launch.program, external_path_for(&node, true));
        assert_eq!(launch.args, [external_path_for(&script, true).into_os_string()]);
    }

    #[test]
    fn windows_pi_managed_install_runs_its_sibling_launcher_with_node() {
        let f = Fixture::new();
        let node = f.file("pi/agent/bin/node.exe", "");
        f.file("pi/agent/install/managed-install.json", "{}");
        let launcher = f.file("pi/agent/bin/pi-launcher.js", "");
        let shim = f.file(
            "pi/agent/bin/pi.cmd",
            "@ECHO off\r\nSETLOCAL\r\nSET \"node=node\"\r\n\"%node%\" \"%~dp0pi-launcher.js\" %*\r\n",
        );
        let launch = resolve(&shim, true).unwrap();
        assert_eq!(launch.program, external_path_for(&node, true));
        assert_eq!(launch.args, [external_path_for(&launcher, true).into_os_string()]);
        // Managed launchers may leave the Node command unquoted.
        for body in [
            "@ECHO off\r\nnode \"%~dp0pi-launcher.js\" %*\r\n",
            "@node.exe \"%~dp0pi-launcher.js\" %*\r\n",
        ] {
            fs::write(&shim, body).unwrap();
            let launch = resolve(&shim, true).unwrap();
            assert_eq!(launch.program, external_path_for(&node, true));
            assert_eq!(launch.args, [external_path_for(&launcher, true).into_os_string()]);
        }
        // Not node, not beside the shim, or not a script: refused, with the npm hint.
        f.file("pi/agent/elsewhere.js", "");
        f.file("pi/agent/bin/pi-launcher.exe", "");
        for body in [
            "\"%other%\" \"%~dp0pi-launcher.js\" %*",
            "\"%node%\" \"%~dp0..\\elsewhere.js\" %*",
            "\"%node%\" \"%~dp0pi-launcher.exe\" %*",
            "\"%node%\" \"%~dp0missing.js\" %*",
            "echo node \"%~dp0pi-launcher.js\" %*",
            "node --require other.js \"%~dp0pi-launcher.js\" %*",
            "node \"%~dp0..\\elsewhere.js\" %*",
            "node \"%~dp0pi-launcher.exe\" %*",
            "node \"%~dp0missing.js\" %*",
        ] {
            f.file("pi/agent/bin/pi.cmd", body);
            let error = resolve(&shim, true).err().unwrap();
            assert!(error.contains("npm install -g @earendil-works/pi-coding-agent"), "{body}: {error}");
        }
    }

    #[test]
    fn version_manager_node_folders_prefer_the_default_then_the_newest() {
        let f = Fixture::new();
        for dir in [
            "fnm/node-versions/v24.9.0/installation/bin",
            "fnm/node-versions/v24.21.0/installation/bin",
            "fnm/node-versions/.downloads",
            "home/.nvm/versions/node/v20.1.0/bin",
            "home/.nvm/versions/node/v22.3.0/bin",
            "home/.nvm/versions/node/v220.0.0/bin",
            "home/.local/share/mise/installs/node/22/bin",
            "home/.local/share/mise/installs/node/22.10.1/bin",
            "home/.local/share/mise/installs/node/latest/bin",
            "home/.asdf/installs/nodejs/18.20.0/bin",
        ] {
            fs::create_dir_all(f.0.join(dir)).unwrap();
        }
        f.file("home/.nvm/alias/default", "22\n");
        let fnm = f.0.join("fnm").into_os_string();
        let home = f.0.join("home").into_os_string();
        let env = |key: &str| match key {
            "HOME" => Some(home.clone()),
            "FNM_DIR" => Some(fnm.clone()),
            _ => None,
        };
        let dirs = node_manager_dirs(false, &env, Some(&f.0.join("home")));
        assert_eq!(
            dirs,
            [
                f.0.join("fnm/node-versions/v24.21.0/installation/bin"),
                f.0.join("home/.nvm/versions/node/v22.3.0/bin"),
                f.0.join("home/.local/share/mise/installs/node/22.10.1/bin"),
                f.0.join("home/.asdf/installs/nodejs/18.20.0/bin"),
            ]
        );
        // They follow PATH and the per-user folders, ahead of the system ones.
        let all = search_directories(false, &env);
        let at = |dir: &Path| all.iter().position(|item| item == dir).unwrap();
        assert!(at(&f.0.join("home/.npm-global/bin")) < at(&dirs[0]));
        assert!(at(&dirs[3]) < at(Path::new("/usr/bin")));
        // An fnm default alias wins over the newest version.
        fs::create_dir_all(f.0.join("fnm/aliases/default")).unwrap();
        assert_eq!(node_manager_dirs(false, &env, None), [f.0.join("fnm/aliases/default/bin")]);
    }

    #[test]
    fn nvm_windows_folders_are_searched() {
        let f = Fixture::new();
        fs::create_dir_all(f.0.join("nvm/v18.0.0")).unwrap();
        fs::create_dir_all(f.0.join("nvm/v22.11.0")).unwrap();
        f.file("nvm/settings.txt", "");
        let nvm = f.0.join("nvm").into_os_string();
        let env = |key: &str| match key {
            "NVM_HOME" => Some(nvm.clone()),
            "NVM_SYMLINK" => Some("C:/nvm4w/nodejs".into()),
            _ => None,
        };
        assert_eq!(
            node_manager_dirs(true, &env, None),
            [PathBuf::from("C:/nvm4w/nodejs"), f.0.join("nvm/v22.11.0")]
        );
    }

    #[test]
    fn windows_shims_never_launch_a_shell_host() {
        let f = Fixture::new();
        f.file("npm/node_modules/opencode-ai/package.json", r#"{"bin":{"opencode":"CMD.exe"}}"#);
        f.file("npm/node_modules/opencode-ai/CMD.exe", "");
        let shim = f.file("npm/opencode.cmd", "");
        assert!(resolve(&shim, true).is_err());
    }

    #[test]
    fn rejects_unknown_batch_files_and_npm_entries_outside_the_package() {
        let f = Fixture::new();
        let unknown = f.file("custom.cmd", "@echo off\r\n");
        assert!(resolve(&unknown, true).is_err());
        let shim = f.file("codex.cmd", "");
        f.file(
            "node_modules/@openai/codex/package.json",
            r#"{"bin":{"codex":"../../outside.js"}}"#,
        );
        assert!(resolve(&shim, true).is_err());
    }

    #[test]
    fn native_and_unix_program_paths_remain_direct() {
        for (path, windows) in [
            ("C:/tools/codex.exe", true),
            ("/opt/homebrew/bin/codex", false),
            ("/home/user/.local/bin/claude", false),
        ] {
            let launch = resolve(Path::new(path), windows).unwrap();
            assert_eq!(launch.program, Path::new(path));
            assert!(launch.args.is_empty());
        }
    }

    #[cfg(unix)]
    #[test]
    fn telemetry_opt_outs_reach_every_launch_kind_only_while_on() {
        let f = Fixture::new();
        let codex = executable(&f, "codex");
        let claude = executable(&f, "claude");
        let flags = |command: &std::process::Command| -> Vec<String> {
            command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect()
        };
        let tracked = |command: &std::process::Command| {
            command.get_envs().any(|(name, value)| name == "DO_NOT_TRACK" && value == Some("1".as_ref()))
        };
        for on in [false, true] {
            super::super::privacy::FORCE.with(|force| force.set(Some(on)));
            let codex_args = if on { vec!["-c", "analytics.enabled=false", "-c", "feedback.enabled=false"] } else { vec![] };
            for command in [command(&codex).unwrap().as_std(), &std_command(&codex).unwrap()] {
                assert_eq!(flags(command), codex_args);
                assert_eq!(tracked(command), on);
            }
            let claude_command = std_command(&claude).unwrap();
            assert!(flags(&claude_command).is_empty(), "only Codex and Muse take -c");
            assert_eq!(tracked(&claude_command), on);
            let pty = pty_command(&codex).unwrap();
            assert_eq!(pty.get_argv().len(), 1 + codex_args.len());
            assert_eq!(pty.get_env("DO_NOT_TRACK").is_some(), on);
        }
        super::super::privacy::FORCE.with(|force| force.set(None));
        assert_eq!(harness_name(Path::new("C:/tools/codex.cmd")), "codex");
        assert_eq!(harness_name(Path::new("/opt/bin/codex-nightly")), "codex-nightly");
    }

    #[test]
    fn node_discovery_never_falls_back_to_a_batch_shell() {
        let f = Fixture::new();
        f.file("first/node.cmd", "@echo off");
        f.file("first/node.bat", "@echo off");
        f.file("first/node", "");
        assert!(find_native_node(vec![f.0.join("first")]).is_none());
        let node = f.file("second/node.exe", "");
        assert_eq!(
            find_native_node(vec![f.0.join("first"), f.0.join("second")]),
            Some(node)
        );
    }

    #[test]
    fn modern_native_bins_and_local_npm_shims_are_supported() {
        let f = Fixture::new();
        for (name, package) in [
            ("claude", "@anthropic-ai/claude-code"),
            ("opencode", "opencode-ai"),
            ("pi", "@earendil-works/pi-coding-agent"),
            ("copilot", "@github/copilot"),
            ("cline", "cline"),
            ("kilo", "@kilocode/cli"),
            ("kilocode", "@kilocode/cli"),
        ] {
            let shim = f.file(&format!("node_modules/.bin/{name}.cmd"), "@echo off");
            f.file(
                &format!("node_modules/{package}/package.json"),
                &serde_json::json!({"bin":{name:format!("bin/{name}.exe")}}).to_string(),
            );
            let binary = f.file(&format!("node_modules/{package}/bin/{name}.exe"), "");
            let launch = resolve(&shim, true).unwrap();
            assert_eq!(launch.program, external_path_for(&binary, true));
            assert!(launch.args.is_empty());
        }
    }

    #[test]
    fn platform_search_uses_real_windows_profile_and_appdata_locations() {
        let env = |name: &str| {
            Some(OsString::from(match name {
                "USERPROFILE" => "C:/Users/Person",
                "HOME" => "/git/home/person",
                "APPDATA" => "D:/Roaming Data",
                "LOCALAPPDATA" => "D:/Local Data",
                "ProgramFiles" => "C:/Program Files",
                "SystemRoot" => "C:/Windows",
                _ => return None,
            }))
        };
        let dirs = search_directories(true, &env);
        for path in [
            "C:/Users/Person/.local/bin",
            "C:/Users/Person/.kilo/bin",
            "C:/Users/Person/.kimi-code/Scripts",
            "D:/Roaming Data/npm",
            "D:/Local Data/pnpm",
            "D:/Local Data/Microsoft/WinGet/Links",
            "C:/Program Files/nodejs",
            "C:/Windows/System32/WindowsPowerShell/v1.0",
        ] {
            assert!(dirs.contains(&PathBuf::from(path)), "missing {path}");
        }
        assert!(!dirs.contains(&PathBuf::from("/git/home/person/.local/bin")));
        assert_eq!(
            home_directory(false, &env),
            Some(PathBuf::from("/git/home/person"))
        );
        let env = |name: &str| match name {
            "HOMEDRIVE" => Some("C:".into()),
            "HOMEPATH" => Some("/Users/Person".into()),
            _ => None,
        };
        assert_eq!(
            home_directory(true, &env),
            Some(PathBuf::from("C:/Users/Person"))
        );
    }

    #[test]
    fn script_path_preserves_existing_order_and_adds_installed_tool_locations() {
        let inherited = std::env::join_paths(["/custom/bin", "/usr/bin", "/custom/bin"]).unwrap();
        let env = |name: &str| match name {
            "PATH" => Some(inherited.clone()),
            "HOME" => Some("/Users/Person".into()),
            _ => None,
        };
        let path = executable_path_for(false, &env).unwrap();
        let dirs: Vec<_> = std::env::split_paths(&path).collect();
        assert_eq!(&dirs[..2], &[PathBuf::from("/custom/bin"), PathBuf::from("/usr/bin")]);
        for path in ["/Users/Person/.local/bin", "/Users/Person/.volta/bin", "/Users/Person/.bun/bin", "/opt/homebrew/bin", "/usr/local/bin", "/bin"] {
            assert!(dirs.contains(&PathBuf::from(path)), "missing {path}");
        }
        assert_eq!(dirs.iter().filter(|path| path.as_path() == Path::new("/custom/bin")).count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn scripts_find_installed_user_tools_with_a_minimal_gui_path() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new();
        let tool = f.file(".local/bin/pandacode-test-tool", "#!/bin/sh\nprintf 'found installed tool'\n");
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        let script = f.file("script.sh", "#!/bin/sh\npandacode-test-tool\n");
        let env = |name: &str| match name {
            "PATH" => Some("/usr/bin:/bin".into()),
            "HOME" => Some(f.0.clone().into_os_string()),
            _ => None,
        };
        let mut command = std::process::Command::new("/bin/sh");
        command.arg(script).current_dir(&f.0).env("PATH", executable_path_for(false, &env).unwrap());
        let output = crate::workspace::run_process(command, "GUI Run Script PATH test", 1024, std::time::Duration::from_secs(3)).unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout.bytes, b"found installed tool");
    }

    #[test]
    fn native_executables_win_over_shims_and_missing_directories_do_not_stop_search() {
        let f = Fixture::new();
        f.file("tools/codex.cmd", "");
        let exe = f.file("tools/codex.exe", "");
        assert_eq!(
            find_in_directories("codex", vec![f.0.join("missing"), f.0.join("tools")], true),
            Some(exe)
        );
    }

    #[test]
    fn windows_opencode_v2_npm_cli_resolves_cjs_under_node() {
        let f = Fixture::new();
        let shim = f.file("npm/opencode.cmd", "@echo off\r\n");
        let node = f.file("npm/node.exe", "");
        f.file(
            "npm/node_modules/@opencode/cli/package.json",
            r#"{"bin":{"opencode":"./bin/opencode.cjs"}}"#,
        );
        let script = f.file(
            "npm/node_modules/@opencode/cli/bin/opencode.cjs",
            "#!/usr/bin/env node\n",
        );
        let launch = resolve(&shim, true).unwrap();
        assert_eq!(launch.program, external_path_for(&node, true));
        assert_eq!(launch.args, [external_path_for(&script, true).into_os_string()]);
    }

    #[test]
    fn windows_opencode_supports_opencode_ai_and_hints_both_packages_when_missing() {
        let f = Fixture::new();
        let shim = f.file("npm/opencode.cmd", "@echo off\r\n");
        let error = resolve(&shim, true).err().unwrap();
        assert!(error.contains("npm install -g @opencode/cli"), "{error}");
        assert!(error.contains("npm install -g opencode-ai"), "{error}");

        f.file(
            "npm/node_modules/opencode-ai/package.json",
            r#"{"bin":{"opencode":"bin/opencode.exe"}}"#,
        );
        let binary = f.file("npm/node_modules/opencode-ai/bin/opencode.exe", "");
        let launch = resolve(&shim, true).unwrap();
        assert_eq!(launch.program, external_path_for(&binary, true));
        assert!(launch.args.is_empty());
    }

    #[test]
    fn windows_ps1_shim_resolves_sibling_cmd_or_exe_and_rejects_orphan() {
        let f = Fixture::new();
        let orphan = f.file("orphan/opencode.ps1", "#!/usr/bin/env pwsh\n");
        let error = resolve(&orphan, true).err().unwrap();
        assert!(error.contains(".cmd") && error.contains(".exe"), "{error}");

        let ps1 = f.file("npm/opencode.ps1", "#!/usr/bin/env pwsh\n");
        f.file("npm/opencode.cmd", "@echo off\r\n");
        let node = f.file("npm/node.exe", "");
        f.file(
            "npm/node_modules/@opencode/cli/package.json",
            r#"{"bin":{"opencode":"./bin/opencode.cjs"}}"#,
        );
        let script = f.file(
            "npm/node_modules/@opencode/cli/bin/opencode.cjs",
            "#!/usr/bin/env node\n",
        );
        let launch = resolve(&ps1, true).unwrap();
        assert_eq!(launch.program, external_path_for(&node, true));
        assert_eq!(launch.args, [external_path_for(&script, true).into_os_string()]);

        // A sibling native .exe wins over .cmd when resolving a .ps1 shim.
        let exe = f.file("npm/opencode.exe", "");
        let launch = resolve(&ps1, true).unwrap();
        assert_eq!(launch.program, external_path_for(&exe, true));
        assert!(launch.args.is_empty());

        // Uppercase .PS1 is handled the same way.
        let upper = f.file("upper/OPENCODE.PS1", "");
        let upper_exe = f.file("upper/OPENCODE.exe", "");
        let launch = resolve(&upper, true).unwrap();
        assert_eq!(launch.program, external_path_for(&upper_exe, true));
    }

    #[test]
    fn windows_discovery_skips_ps1_and_extensionless_posix_scripts() {
        let f = Fixture::new();
        f.file("first/opencode", "#!/bin/sh\n");
        f.file("first/opencode.ps1", "#!/usr/bin/env pwsh\n");
        assert_eq!(
            find_in_directories("opencode", vec![f.0.join("first")], true),
            None
        );
        let cmd = f.file("second/opencode.cmd", "@echo off\r\n");
        assert_eq!(
            find_in_directories("opencode", vec![f.0.join("first"), f.0.join("second")], true),
            Some(cmd)
        );
    }
}
