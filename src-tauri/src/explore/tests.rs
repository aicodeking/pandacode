use super::{
    grep::{matching_lines_recording, FileView},
    index::{parallel, Policy, Snapshot},
    limit::Limit,
    *,
};
use std::{collections::BTreeSet, fs};
#[cfg(unix)]
use std::time::Duration;

mod languages;
mod metadata;
mod paths;
mod replies;
mod walker;

pub(super) struct Repo(pub(super) PathBuf);

/// A fresh, unique folder path for one test's fixture (`prefix-<uuid>`), not yet created.
pub(super) fn scratch_dir(prefix: &str) -> PathBuf {
    scratch_base().join(format!("{prefix}-{}", uuid::Uuid::new_v4().simple()))
}

#[cfg(not(windows))]
fn scratch_base() -> PathBuf {
    std::env::temp_dir()
}

/// Windows' temp_dir() lives under %USERPROFILE%\AppData\Local\Temp, which explore refuses as
/// app-data, so fixtures go in the runner's temp folder (outside the checkout, so no parent
/// `.gitignore` applies) when explore accepts it, else in Cargo's (gitignored) target folder.
#[cfg(windows)]
fn scratch_base() -> PathBuf {
    let explorable = |path: &PathBuf| {
        path.canonicalize()
            .ok()
            .is_some_and(|real| crate::workspace::root_refusal(&real, home_folder().as_deref(), true).is_none())
    };
    std::env::var_os("RUNNER_TEMP")
        .map(PathBuf::from)
        .filter(explorable)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("explore-test-tmp"))
}

impl Repo {
    pub(super) fn new() -> Self {
        let root = scratch_dir("pandacode-explore");
        fs::create_dir_all(root.join(".git")).unwrap();
        Self(root.canonicalize().unwrap())
    }
    pub(super) fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    pub(super) fn explore(&self, args: Value) -> Value {
        run(&self.0, &args).unwrap()
    }
    fn strict(&self, args: Value) -> Value {
        run_checked(&self.0, &args, true, Arc::default()).unwrap()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn limit() -> Limit {
    Limit::new(Arc::default())
}

/// Every matching file+line for one pattern, with the given index policy, past all output caps.
pub(super) fn hits(root: &Path, pattern: &str, policy: Policy) -> BTreeSet<(String, usize)> {
    let compiled = plan::compile(pattern, false).unwrap();
    let limit = limit();
    // Another test refreshing the same root's index makes this one scan; wait until it is done.
    let mut snapshot = Snapshot::open(root, policy, false, &limit);
    for _ in 0..600 {
        if snapshot.indexed() == (policy == Policy::AlwaysIndex) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        snapshot = Snapshot::open(root, policy, false, &limit);
    }
    assert_eq!(snapshot.indexed(), policy == Policy::AlwaysIndex, "{pattern}");
    let paths: Vec<Arc<str>> = snapshot.candidates(&compiled.plan).unwrap_or_else(|| snapshot.walk.files.iter().map(|file| file.path.clone()).collect());
    let found = parallel(paths.len(), |at| {
        let bytes = super::read_file(root, &root.join(&*paths[at]), crate::workspace::MAX_READ_BYTES, false)?;
        if bytes.contains(&0) {
            return None;
        }
        let view = FileView::new(&paths[at], &bytes, &limit);
        let matches = matching_lines_recording(&compiled, &bytes, &limit, usize::MAX);
        Some(matches.starts.into_iter().map(|start| (paths[at].to_string(), view.line_at(start).unwrap())).collect::<Vec<_>>())
    });
    found.into_iter().flatten().collect()
}

/// The files a search or symbols reply shows, from its text: the lines that are neither a line
/// of code (`12:`, `12-`) nor a symbol (`@ `), less any ` (N hits)`.
pub(super) fn shown_paths(item: &Value) -> Vec<String> {
    let text = item["text"].as_str().unwrap_or("");
    let file_line = |line: &&str| !line.is_empty() && !line.starts_with("@ ") && !line.split([':', '-']).next().is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    text.lines().filter(file_line).map(|line| line.split(" (").next().unwrap_or(line).to_owned()).collect()
}

fn pairs(list: &[(&str, usize)]) -> BTreeSet<(String, usize)> {
    list.iter().map(|(path, line)| ((*path).to_owned(), *line)).collect()
}

fn both(root: &Path, pattern: &str) -> BTreeSet<(String, usize)> {
    let scanned = hits(root, pattern, Policy::NeverIndex);
    assert_eq!(scanned, hits(root, pattern, Policy::AlwaysIndex), "{pattern}");
    scanned
}

fn skipped_files_repo() -> Repo {
    let repo = Repo::new();
    repo.write(".gitignore", "ignored.txt\n*.log\n");
    repo.write("ignored.txt", "needle");
    repo.write("a.log", "needle");
    repo.write("node_modules/p/i.js", "needle");
    repo.write("image.bin", b"needle\0\x01");
    repo.write("late_nul.bin", [b"needle\n".repeat(20_000), vec![0]].concat());
    repo.write("big.txt", format!("needle{}", "x".repeat(1024 * 1024 + 1)));
    repo.write(".env", "needle");
    repo.write(".ssh/config", "needle");
    repo.write("certs/a.pem", "needle");
    repo.write(".github/ci.yml", "needle");
    repo.write("latin1.txt", b"caf\xe9 needle\n");
    repo.write("keep.rs", "needle");
    repo
}

#[cfg(windows)]
#[test]
fn ordinary_windows_reads_and_globs_work_with_a_canonical_root() {
    let repo = Repo::new();
    repo.write("src/a.rs", "needle\n");
    repo.write("other.rs", "needle\n");
    let root = crate::path_match::ordinary_windows_path(repo.0.to_str().unwrap()).unwrap();
    let backslash = format!(r"{root}\src\a.rs");
    let forward_slash = backslash.replace('\\', "/");
    let reply = repo.explore(json!({
        "read": [&backslash, &forward_slash],
        "outline": [format!("{backslash}:stream")],
        "search": ["needle"],
        "glob": [format!("{}/src/**", root.replace('\\', "/"))],
    }));
    assert_eq!(reply["read"][0]["text"], "1:needle\n", "{reply}");
    assert_eq!(reply["read"][1]["text"], "1:needle\n", "{reply}");
    assert_eq!(shown_paths(&reply["search"][0]), ["src/a.rs"], "{reply}");
    assert!(reply["outline"][0]["error"].as_str().unwrap().contains("colon"), "{reply}");
}

/// Restore the calling test thread's cap even when an assertion panics.
struct WalkCapGuard(usize);

impl WalkCapGuard {
    fn set(value: usize) -> Self {
        Self(super::index::WALK_CAP.with(|cap| cap.replace(value)))
    }
}

impl Drop for WalkCapGuard {
    fn drop(&mut self) {
        super::index::WALK_CAP.with(|cap| cap.set(self.0));
    }
}

/// `symbols`, `outline` and `path#name` for each lookup: one definition, read from its line.
fn assert_lookups(repo: &Repo, path: &str, lookups: &[(&str, &str)]) -> Value {
    let symbols: Vec<_> = lookups.iter().map(|(name, _)| *name).collect();
    let reads: Vec<_> = lookups.iter().map(|(name, _)| format!("{path}#{name}")).collect();
    let reply = repo.explore(json!({"symbols":symbols,"outline":[path],"read":reads}));
    for (at, (name, line)) in lookups.iter().enumerate() {
        assert_eq!(reply["symbols"][at]["definitions"], 1, "{name}: {reply}");
        assert!(reply["symbols"][at].get("note").is_none(), "{name} narrows without a fallback: {reply}");
        assert!(reply["symbols"][at]["text"].as_str().unwrap().contains(line), "{name}: {reply}");
        assert!(reply["read"][at].get("error").is_none(), "{name}: {reply}");
        assert!(reply["read"][at]["text"].as_str().unwrap().contains(line), "{name}: {reply}");
    }
    reply
}
