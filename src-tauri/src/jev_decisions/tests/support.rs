//! Shared fixtures for the `jev_decisions` tests.
use super::*;

pub(super) fn fixture() -> (Store, Session) {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store
        .create_session(&project.id, "codex", "test-model", "full")
        .unwrap();
    (store, task)
}

pub(super) fn save_diff(store: &Store, sid: &str, files: usize) -> String {
    let id = storage::id();
    let changes: Vec<_> = (0..files)
        .map(|index| ChangedFile {
            path: format!("src/file{index}.ts"),
            old_path: None,
            status: "M".into(),
            additions: Some(1),
            deletions: Some(0),
            binary: false,
            truncated: false,
        })
        .collect();
    let details = changes
        .iter()
        .map(|file| TurnChangeDiff {
            path: file.path.clone(),
            old_path: None,
            patch: format!(
                "diff --git a/{} b/{}\n@@ -0,0 +1 @@\n+const keyboard = true;",
                file.path, file.path
            ),
            binary: false,
            truncated: false,
            error: None,
        })
        .collect();
    crate::turn_changes::persist(
        store,
        sid,
        Captured {
            summary: TurnChanges {
                id: id.clone(),
                files: changes,
                additions: files,
                deletions: 0,
                truncated: false,
                concurrent: false,
                attributed: true,
                error: None,
            },
            details,
        },
    )
    .unwrap();
    id
}
