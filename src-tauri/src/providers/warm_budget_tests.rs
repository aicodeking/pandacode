//! The spawn budget and how spares settle against it.

use super::*;

#[test]
fn the_spawn_cap_refuses_the_fourth_spawn_in_the_window_and_allows_again_after_it() {
    assert_eq!((SPAWN_CAP, SPAWN_WINDOW), (3, Duration::from_secs(60)));
    let mut budget = SpawnBudget::default();
    let start = std::time::Instant::now();
    assert!(budget.take(start));
    assert!(budget.take(start + Duration::from_secs(10)));
    assert!(budget.take(start + Duration::from_secs(20)));
    assert!(!budget.allows(start + Duration::from_secs(30)));
    assert!(!budget.take(start + Duration::from_secs(30)), "the 4th spawn in the window is refused");
    assert!(!budget.take(start + Duration::from_secs(59)), "a refusal takes no slot and the window still holds three");
    // The first spawn leaves the rolling window: one more fits, then it is full again.
    assert!(budget.take(start + SPAWN_WINDOW));
    assert!(!budget.take(start + SPAWN_WINDOW + Duration::from_secs(1)));
    assert!(budget.take(start + Duration::from_secs(10) + SPAWN_WINDOW));
}

/// A spawn reserved at `at`, then born a moment later, as `start` does.
pub(super) fn born_after(at: std::time::Instant) -> std::time::Instant {
    at + Duration::from_millis(300)
}

#[test]
fn adopted_spares_never_count_against_the_spawn_cap() {
    let mut budget = SpawnBudget::default();
    let start = std::time::Instant::now();
    for cycle in 0..10 {
        let at = start + Duration::from_secs(4 * cycle);
        assert!(budget.take(at), "send {cycle} within the window was refused");
        budget.refund(born_after(at));
    }
    assert!(budget.spawns.is_empty());
}

#[test]
fn spares_dropped_young_are_capped_at_three_per_window() {
    let mut budget = SpawnBudget::default();
    let start = std::time::Instant::now();
    // Each is replaced within a second of its birth: churn, no refund and no settling.
    for spare in 0..SPAWN_CAP as u64 {
        assert!(budget.take(start + Duration::from_secs(5 * spare)));
    }
    assert!(!budget.take(start + Duration::from_secs(20)), "the 4th churned spawn in the window is refused");
}

#[test]
fn spares_that_expire_unused_settle_and_only_the_ceiling_holds_them() {
    let mut budget = SpawnBudget::default();
    let start = std::time::Instant::now();
    let at = |s: u64| start + Duration::from_secs(s);
    // One spare every 5 s (a reader's pace), each dropped or expired at least SETTLED_AGE after its birth.
    let mut taken = 0;
    for spare in 0..12u64 {
        if budget.take(at(5 * spare)) {
            taken += 1;
            budget.settle(born_after(at(5 * spare)));
        }
    }
    assert_eq!(taken, SPAWN_CEILING, "the ceiling holds a reader's pace to {SPAWN_CEILING} a minute");
    assert!(budget.spawns.is_empty(), "settled spares leave the churn cap");
    assert!(budget.take(at(60)), "the first leaves the window");
}

#[test]
fn a_reservation_that_never_spawned_gives_its_slot_back() {
    let mut budget = SpawnBudget::default();
    let start = std::time::Instant::now();
    for i in 0..20u64 {
        let at = start + Duration::from_millis(100 * i);
        assert!(budget.take(at), "superseded request {i} was refused");
        budget.unreserve(at);
    }
    assert!(budget.spawns.is_empty() && budget.all.is_empty());
}

/// One flow's spawns against the budget. Each step: (seconds, what happened to that spawn).
/// `Adopted` refunds, `Settled` (dropped unused at a reader's pace, or superseded before
/// ready) settles, `Churned` keeps both slots, `Superseded` never spawned. Returns whether
/// every spawn the flow asked for was allowed.
#[derive(Clone, Copy)]
enum Fate { Adopted, Settled, Churned, Superseded }
fn flow(budget: &mut SpawnBudget, start: std::time::Instant, steps: &[(u64, Fate)]) -> bool {
    steps.iter().all(|&(second, fate)| {
        let at = start + Duration::from_millis(second * 1000);
        if !budget.take(at) {
            return false;
        }
        match fate {
            Fate::Adopted => budget.refund(born_after(at)),
            Fate::Settled => budget.settle(born_after(at)),
            Fate::Churned => {}
            Fate::Superseded => budget.unreserve(at),
        }
        true
    })
}

#[test]
fn realistic_flows_never_leave_a_typed_message_without_its_spare() {
    use Fate::*;
    let start = std::time::Instant::now();
    // Open a project (its restored thread warms, then the project's New task replaces it at
    // once), a key settling on the New task (model resolved) superseding a request before it
    // spawned, then type and send: the send's spare is allowed.
    let mut budget = SpawnBudget::default();
    assert!(flow(&mut budget, start, &[(1, Churned), (2, Superseded), (3, Adopted)]));
    // Then quick repeated sends in that thread, each run's end warming the next one.
    assert!(flow(&mut budget, start, &[(8, Adopted), (12, Adopted), (16, Adopted), (20, Adopted), (24, Settled)]));
    // Then browsing five threads (5 s settled dwell each), and typing in the last: its dwell
    // spare is adopted.
    assert!(flow(&mut budget, start, &[(30, Settled), (35, Settled), (40, Settled), (45, Settled), (50, Adopted)]));
    // And a New task right after: allowed.
    assert!(flow(&mut budget, start, &[(52, Adopted)]));
    // Seeding five threads the way W21's harness did (open, type, send, the run ends and the
    // reader moves straight on): with the page's run-end delay nothing is wasted, and even if
    // every run-end spare were churned the first typed send after them still starts warm.
    let mut seeded = SpawnBudget::default();
    let churned: Vec<(u64, Fate)> = (0..5).flat_map(|i| [(8 * i, Adopted), (8 * i + 7, if i < 2 { Churned } else { Settled })]).collect();
    assert!(flow(&mut seeded, start, &churned));
    assert!(flow(&mut seeded, start, &[(41, Adopted)]), "rep 1's spare after the seeding");
}

#[cfg(unix)]
#[tokio::test]
async fn a_reservation_dropped_unspawned_and_a_settled_retire_free_the_churn_slot() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    pool().budget = SpawnBudget::default();
    let session_id = crate::storage::id();
    let request = epoch(&session_id);
    let Reuse::Spawn(reservation) = reuse_or_reserve(&session_id, "launch", request.ticket) else { panic!("expected a spawn") };
    assert_eq!(pool().budget.all.len(), 1, "the slot is taken before any blocking work");
    drop(reservation);
    assert!(pool().budget.all.is_empty() && pool().budget.spawns.is_empty(), "nothing spawned: the slot is back");
    // A spare that lived SETTLED_AGE and is retired unused leaves the churn cap, not the ceiling.
    let reserved = std::time::Instant::now() - SETTLED_AGE - Duration::from_secs(1);
    pool().budget = SpawnBudget::holding([reserved]);
    let child = Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
    let born = born_after(reserved);
    retire(Spare { key: "launch".into(), child, group: ProcessGroup::register(None), server: None, connection: None, born, touched: born });
    assert!(pool().budget.spawns.is_empty());
    assert_eq!(pool().budget.all.len(), 1);
    // One superseded before it was ready, evicted by another thread's or cancelled by the page
    // settles at once, however young.
    let reserved = std::time::Instant::now();
    pool().budget = SpawnBudget::holding([reserved]);
    let child = Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
    let born = born_after(reserved);
    retire_settled(Spare { key: "launch".into(), child, group: ProcessGroup::register(None), server: None, connection: None, born, touched: born });
    assert!(pool().budget.spawns.is_empty());
    assert_eq!(pool().budget.all.len(), 1);
    pool().budget = SpawnBudget::default();
}

#[cfg(unix)]
#[tokio::test]
async fn another_threads_spare_evicted_or_a_page_cancel_settles_but_a_same_task_replacement_is_churn() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let (left, opened) = (crate::storage::id(), crate::storage::id());
    let spare = |born| Spare {
        key: "launch".into(),
        child: Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap(),
        group: ProcessGroup::register(None),
        server: None,
        connection: None,
        born,
        touched: born,
    };
    // The reader warmed `left`, then moved on and `opened` was warmed: `left`'s young spare is evicted.
    let first = std::time::Instant::now();
    let second = first + Duration::from_millis(400);
    pool().budget = SpawnBudget::holding([first, second]);
    assert!(register(&left, &epoch(&left), spare(born_after(first))) > 0);
    assert!(register(&opened, &epoch(&opened), spare(born_after(second))) > 0);
    assert_eq!(pool().budget.spawns, [second], "the evicted thread's slot left the churn cap");
    assert_eq!(pool().budget.all.len(), 2, "both stay under the ceiling");
    // The page cancels `opened` (the reader left it): settled too.
    let seq = pool().last_caller_seq.unwrap_or(0) + 1;
    cancel(Some(&opened), Some(seq));
    assert!(pool().budget.spawns.is_empty());
    // The same task's young spare replaced by another launch of it is churn: its slot stays.
    let third = std::time::Instant::now();
    let fourth = third + Duration::from_millis(400);
    pool().budget = SpawnBudget::holding([third, fourth]);
    assert!(register(&left, &epoch(&left), spare(born_after(third))) > 0);
    assert!(register(&left, &epoch(&left), spare(born_after(fourth))) > 0);
    assert_eq!(pool().budget.spawns.len(), 2, "a key flapping on one task is held to SPAWN_CAP");
    discard(&left);
    pool().budget = SpawnBudget::default();
}

#[test]
fn churn_is_still_capped() {
    let start = std::time::Instant::now();
    let mut budget = SpawnBudget::default();
    assert!(flow(&mut budget, start, &[(0, Fate::Churned), (1, Fate::Churned), (2, Fate::Churned)]));
    assert!(!budget.take(start + Duration::from_secs(3)), "a 4th spare dropped young in the window is refused");
    // Settling at a reader's pace without end is held by the ceiling.
    let mut paced = SpawnBudget::default();
    let steps: Vec<(u64, Fate)> = (0..SPAWN_CEILING as u64).map(|i| (i, Fate::Settled)).collect();
    assert!(flow(&mut paced, start, &steps));
    assert!(!paced.take(start + Duration::from_secs(30)), "the ceiling refuses the next");
}

#[test]
fn adoptions_between_wasted_spares_leave_the_cap_to_the_wasted_ones() {
    let mut budget = SpawnBudget::default();
    let start = std::time::Instant::now();
    let at = |s| start + Duration::from_secs(s);
    assert!(budget.take(at(0)), "wasted 1");
    assert!(budget.take(at(5)));
    budget.refund(born_after(at(5)));
    assert!(budget.take(at(10)), "wasted 2");
    for s in [15, 20, 25] {
        assert!(budget.take(at(s)), "an adopted send is allowed");
        budget.refund(born_after(at(s)));
    }
    assert!(budget.take(at(30)), "wasted 3");
    assert!(!budget.take(at(35)), "a 4th spawn while three wasted ones are in the window is refused");
    // The adopted ones' refunds only ever removed their own slots.
    assert_eq!(budget.spawns, [at(0), at(10), at(30)]);
}

#[test]
fn a_refund_for_a_spare_out_of_the_window_takes_no_other_slot() {
    let mut budget = SpawnBudget::default();
    let start = std::time::Instant::now();
    let later = start + SPAWN_WINDOW + Duration::from_secs(5);
    assert!(budget.take(later));
    // A spare reserved at `start`, kept alive by touches, adopted now: its slot was pruned.
    budget.prune(later);
    budget.refund(born_after(start));
    assert_eq!(budget.spawns, [later]);
}
