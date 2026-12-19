//! A project's chosen icon in `projects.custom_icon`: set, reset, keyed by id, persisted, and
//! the additive column repaired without a schema bump.
use super::*;
use crate::project_icon::custom::Choice;

fn folder(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("pandacode-icon-{tag}-{}", id()));
    std::fs::create_dir_all(root.join("Workbench")).unwrap();
    root
}

#[test]
fn a_project_icon_is_set_reset_and_never_listed_with_the_project() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let root = folder("set");
    let project = store.add_project(&root.join("Workbench")).unwrap();
    let other = store.add_project(&root).unwrap();
    assert_eq!(store.project_icon_choice(&project.id).unwrap(), None);

    let emoji = Choice::Emoji("🐼".into());
    store.set_project_icon(&project.id, Some(&emoji)).unwrap();
    assert_eq!(store.project_icon_choice(&project.id).unwrap(), Some(emoji.clone()));
    assert_eq!(store.project_icon_choice(&other.id).unwrap(), None, "keyed by project id");
    let color = Choice::Color("#30a46c".into());
    store.set_project_icon(&other.id, Some(&color)).unwrap();
    let all = store.project_icon_choices().unwrap();
    assert_eq!((all.len(), all.get(&project.id), all.get(&other.id)), (2, Some(&emoji), Some(&color)));

    // The project list carries no icon data; the folder name and path are untouched.
    let listed = serde_json::to_value(store.projects().unwrap()).unwrap().to_string();
    assert!(!listed.contains("🐼") && !listed.contains("custom"));
    assert_eq!(store.project(&project.id).unwrap().name, "Workbench");

    store.set_project_icon(&project.id, None).unwrap();
    assert_eq!(store.project_icon_choice(&project.id).unwrap(), None, "reset to Automatic");
    assert!(!store.project_icon_choices().unwrap().contains_key(&project.id));
    assert!(store.set_project_icon("missing", Some(&emoji)).is_err());
    assert!(store.project_icon_choice("missing").is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_damaged_or_invalid_stored_icon_reads_as_automatic() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    for stored in ["color:not-a-color", "emoji:two words", "image:data:image/png;base64,AAAA", "nonsense"] {
        store.db.execute("UPDATE projects SET custom_icon=?2 WHERE id=?1", params![project.id, stored]).unwrap();
        assert_eq!(store.project_icon_choice(&project.id).unwrap(), None, "{stored}");
        assert!(store.project_icon_choices().unwrap().is_empty(), "{stored}");
    }
    store.db.execute("UPDATE projects SET custom_icon=x'ff00' WHERE id=?1", [&project.id]).unwrap();
    assert_eq!(store.project_icon_choice(&project.id).unwrap(), None, "a blob is not text");
    assert!(store.project_icon_choices().unwrap().is_empty());
}

/// The icon is removed with its project: re-adding the folder starts on Automatic.
#[test]
fn a_readded_folder_does_not_inherit_a_removed_projects_icon() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let root = folder("readd");
    let first = store.add_project(&root.join("Workbench")).unwrap();
    store.set_project_icon(&first.id, Some(&Choice::Emoji("🐼".into()))).unwrap();
    store.remove_project(&first.id).unwrap();
    let second = store.add_project(&root.join("Workbench")).unwrap();
    assert_ne!(second.id, first.id);
    assert_eq!(store.project_icon_choice(&second.id).unwrap(), None);
    std::fs::remove_dir_all(root).unwrap();
}

/// The icon persists across restarts, and a writable open restores the additive column of a
/// database written by an older release without bumping `user_version`.
#[test]
fn a_project_icon_persists_and_the_additive_column_is_repaired() {
    let root = folder("persist");
    let path = root.join("db.sqlite");
    let project_id = {
        let store = Store::open(&path).unwrap();
        let project = store.add_project(&root.join("Workbench")).unwrap();
        store.set_project_icon(&project.id, Some(&Choice::Color("#3e63dd".into()))).unwrap();
        store.set_project_display_name(&project.id, "Workbench HQ").unwrap();
        project.id
    };
    let store = Store::open(&path).unwrap();
    assert_eq!(store.project_icon_choice(&project_id).unwrap(), Some(Choice::Color("#3e63dd".into())));
    drop(store);

    let present = |db: &Connection| -> bool {
        db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('projects') WHERE name='custom_icon')", [], |r| r.get(0)).unwrap()
    };
    {
        let db = Connection::open(&path).unwrap();
        db.execute_batch("ALTER TABLE projects DROP COLUMN custom_icon;").unwrap();
        assert!(!present(&db));
    }
    let store = Store::open(&path).unwrap();
    assert!(present(&store.db), "a writable open restores the additive column");
    assert_eq!(store.db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), SCHEMA_VERSION);
    assert_eq!(store.project_icon_choice(&project_id).unwrap(), None, "a restored column starts on Automatic");
    assert_eq!(store.project(&project_id).unwrap().display_name.as_deref(), Some("Workbench HQ"), "other columns kept");
    std::fs::remove_dir_all(root).unwrap();
}
