use super::*;
use crate::storage::Store;

#[test]
fn comments_check_the_modes_of_every_task_sharing_the_checkout() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let main = Target::Project(project.id.clone());
    assert!(allow_comment(&store, &main).is_ok());
    let ask = store.create_session(&project.id, "codex", "m", "ask").unwrap();
    let task = Target::Task(ask.id.clone());
    let full = store.create_session(&project.id, "codex", "m", "full").unwrap();
    store.db.execute("UPDATE sessions SET updated_at=X'FF' WHERE id=?1", [&full.id]).unwrap();
    for target in [&main, &task] {
        assert!(allow_comment(&store, target).unwrap_err().starts_with("Full access is off"));
    }
    store.db.execute("UPDATE sessions SET worktree_path='separate' WHERE id=?1", [&full.id]).unwrap();
    assert!(allow_comment(&store, &main).is_ok());
    assert!(allow_comment(&store, &task).is_ok());
    store.db.execute("UPDATE sessions SET worktree_path='separate' WHERE id=?1", [&ask.id]).unwrap();
    assert!(allow_comment(&store, &task).is_err(), "a fork can share a worktree");
    store.db.execute("UPDATE sessions SET mode='ask' WHERE id=?1", [&full.id]).unwrap();
    assert!(allow_comment(&store, &task).is_ok());
    for mode in ["X'FF'", "'unknown'"] {
        store.db.execute(&format!("UPDATE sessions SET mode={mode} WHERE id=?1"), [&full.id]).unwrap();
        assert!(allow_comment(&store, &task).is_err());
    }
    store.db.execute("UPDATE sessions SET worktree_path=X'FF' WHERE id=?1", [&full.id]).unwrap();
    assert!(allow_comment(&store, &main).is_err());
    assert!(allow_comment(&store, &Target::Task(full.id)).is_err());
}
