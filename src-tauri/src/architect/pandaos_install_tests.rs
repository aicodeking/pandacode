use super::*;

#[test]
fn database_install_lock_blocks_team_setup_start_and_worker_dispatch() {
    let (state, project) = crate::concurrent_task_tests::test_state();
    let task = {
        let store = state.store.lock().unwrap();
        let task = store.create_session(&project, "claude", "default", "ask").unwrap();
        store.mark_pandaos_install_locked(&task.id, "", "install-usb").unwrap();
        task
    };
    let config: TeamConfig = serde_json::from_value(json!({
        "auto": true, "workers": [], "maxParallel": 0, "maxRounds": 8,
        "maxAssignments": 24, "workspace": "shared", "summaryLimit": 3072
    })).unwrap();
    let setup = profiles::TeamSetup {
        architect: profiles::ModelSelection::from_session(&task),
        config: config.clone(),
    };
    let sid = &task.id;
    assert_eq!(configure_state(&state, sid, Some(config.clone()), None, None).unwrap_err(), INSTALL_TEAM_ERROR);
    assert_eq!(start_state(&state, sid, "Install", None, None).err().unwrap(), INSTALL_TEAM_ERROR);
    {
        let store = state.store.lock().unwrap();
        let mut team = new_team(sid.clone(), config);
        assert_eq!(apply_setup(&store, &mut team, &setup).unwrap_err(), INSTALL_TEAM_ERROR);
        assert_eq!(save(&store, &mut team).unwrap_err(), INSTALL_TEAM_ERROR);
        assert!(!leads_team(&store, sid).unwrap());
        // Model a team configured before the lock was enforced.
        team.status = "running".into();
        team.generation = 1;
        write_snapshot(&store, &team, &serde_json::to_string(&team).unwrap()).unwrap();
        assert_eq!(validate_admission(&store, sid, Some(&Admission { parent: sid.clone(), generation: 1 })).unwrap_err(), INSTALL_TEAM_ERROR);
    }
    let args = json!({"assignments":[{"key":"worker","name":"Worker","prompt":"Install","files":[]}]});
    assert_eq!(dispatch_state(&state, sid, 1, "pandacode_dispatch_workers", args, &AtomicBool::new(false)).unwrap_err(), INSTALL_TEAM_ERROR);
    assert!(load(&state.store.lock().unwrap(), sid).unwrap().unwrap().workers.is_empty());
}
