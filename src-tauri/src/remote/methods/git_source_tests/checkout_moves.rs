//! The Connect checkout lock and reservation follow a task moved into its worktree.
use super::*;

#[tokio::test]
async fn checkout_reservation_follows_a_desktop_attach_after_the_connect_lock() {
    let task = MovingTask::new();
    let task = &task;
    let main_key = crate::checkout_busy::checkout_identity(&task.main);
    let mut attempts = 0;
    let (guard, reservation, root) = lock_and_reserve_current_task_checkout_with(
        || task_root(&task.state, &task.session_id),
        CheckoutWait::Try,
        |root| {
            attempts += 1;
            let attempt = attempts;
            let main_key = main_key.clone();
            async move {
                let key = crate::checkout_busy::checkout_identity(&root);
                assert_eq!(try_lock_checkouts(vec![key]).err().as_deref(), Some(CHECKOUT_BUSY));
                if attempt == 1 {
                    assert_eq!(root, task.main);
                    let desktop = crate::checkout_busy::reserve_idle_checkouts(
                        &task.state, vec![root.clone()], "desktop busy",
                    ).await.unwrap();
                    task.attach();
                    drop(desktop);
                } else {
                    assert_eq!(root, task.worktree.path);
                    assert!(!crate::checkout_busy::checkout_reserved(&task.state.agents, &task.main));
                    assert!(try_lock_checkouts(vec![main_key]).is_ok());
                }
                crate::checkout_busy::reserve_idle_checkouts(&task.state, vec![root], RUNNING).await
            }
        },
    ).await.unwrap();

    assert_eq!(attempts, 2);
    assert_eq!(root, task.worktree.path);
    assert!(crate::checkout_busy::checkout_reserved(&task.state.agents, &root));
    assert!(try_lock_checkouts(vec![crate::checkout_busy::checkout_identity(&root)]).is_err());
    drop(reservation);
    drop(guard);
    assert!(!crate::checkout_busy::checkout_reserved(&task.state.agents, &root));
    assert!(try_lock_checkouts(vec![crate::checkout_busy::checkout_identity(&root)]).is_ok());
}

#[tokio::test]
async fn checkout_reservation_stops_retrying_when_the_task_keeps_moving() {
    let task = MovingTask::new();
    let mut reads = [&task.main, &task.worktree.path].into_iter().cycle();
    let mut attempts = 0;
    let result = lock_and_reserve_current_task_checkout_with(
        || std::future::ready(Ok(reads.next().unwrap().clone())),
        CheckoutWait::Try,
        |root| {
            attempts += 1;
            crate::checkout_busy::reserve_idle_checkouts(&task.state, vec![root], RUNNING)
        },
    ).await;

    assert_eq!(result.err().as_deref(), Some(CHECKOUT_BUSY));
    assert_eq!(attempts, CHECKOUT_LOCK_ATTEMPTS);
    for root in [&task.main, &task.worktree.path] {
        assert!(!crate::checkout_busy::checkout_reserved(&task.state.agents, root));
        assert!(try_lock_checkouts(vec![crate::checkout_busy::checkout_identity(root)]).is_ok());
    }
}

#[tokio::test]
async fn push_follows_a_task_moved_after_the_request_starts() {
    let task = MovingTask::new();
    let remote = task.main.with_file_name("remote.git");
    std::fs::create_dir(&remote).unwrap();
    fixture_git(&remote, &["init", "--bare", "-b", "main"]);
    let remote_url = crate::path_match::external_path(&remote);
    fixture_git(&task.main, &["remote", "add", "origin", remote_url.to_str().unwrap()]);
    fixture_git(&task.worktree.path, &["-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false", "commit", "--allow-empty", "-m", "Worktree commit"]);
    let head = fixture_git(&task.worktree.path, &["rev-parse", "HEAD"]);

    let root = task_root(&task.state, &task.session_id).await.unwrap();
    assert_eq!(root, task.main);
    let main_lock = lock_checkouts(vec![crate::checkout_busy::checkout_identity(&root)]).await;
    let request = Push { session_id: task.session_id.clone() };
    // Full access permits the test's local bare remote.
    let push = request.push(&task.state, Trust::phone(true));
    tokio::pin!(push);
    std::future::poll_fn(|cx| {
        // Start the request while the task still points to the main checkout.
        assert!(std::future::Future::poll(push.as_mut(), cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    task.attach();
    drop(main_lock);
    tokio::time::timeout(Duration::from_secs(20), push).await.unwrap().unwrap();

    assert_eq!(fixture_git(&remote, &["show-ref", "--heads"]), format!("{head} refs/heads/{}", task.worktree.branch));
}

#[tokio::test]
async fn stage_all_follows_a_task_moved_before_it_can_try_the_checkout_lock() {
    let task = MovingTask::new();
    std::fs::write(task.main.join("main.txt"), "main change\n").unwrap();
    std::fs::write(task.worktree.path.join("worktree.txt"), "worktree change\n").unwrap();
    let root = task_root(&task.state, &task.session_id).await.unwrap();
    assert_eq!(root, task.main);
    let main_lock = lock_checkouts(vec![crate::checkout_busy::checkout_identity(&root)]).await;
    task.attach();
    drop(main_lock);

    let request = Stage { session_id: task.session_id.clone(), paths: None, unstage: false };
    assert_eq!(request.stage(&task.state, Trust::phone(false)).await.unwrap(), json!({"count": 1, "skipped": 0}));
    assert_eq!(fixture_git(&task.worktree.path, &["diff", "--cached", "--name-only"]), "worktree.txt");
    assert!(fixture_git(&task.main, &["diff", "--cached", "--name-only"]).is_empty());
}
