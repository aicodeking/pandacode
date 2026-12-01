//! The `ACTIVE_TEAMS` snapshot fallback with damaged team snapshots.
use super::*;

/// The snapshot fallback skips a damaged snapshot instead of failing the whole listing.
#[test]
fn the_active_teams_fallback_skips_damaged_snapshots() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let sid = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let mut team = new_team(sid.clone(), config());
    team.status = "running".into();
    save(&store, &mut team).unwrap();
    for content in [
        rusqlite::types::Value::Text("{\"status\":\"running\",\"workers\":[".into()),
        rusqlite::types::Value::Blob(vec![0xde, 0xad, 0xbe, 0xef, 0x00]),
    ] {
        let damaged = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
        store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", rusqlite::params![damaged, content]).unwrap();
    }
    store.db.execute_batch("DROP TABLE architect_team_meta").unwrap();
    let active = active_team_session_ids(&store).unwrap();
    assert_eq!(active, std::collections::HashSet::from([sid]), "only the valid running team");
    assert!(!store.team_meta_usable(), "the snapshot fallback answered");
}
