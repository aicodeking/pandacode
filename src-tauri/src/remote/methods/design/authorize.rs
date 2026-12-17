//! Who may write a phone comment (pin, status change or reply) and in which checkout: the
//! route and mode gates, the Full-access checkout probes and the checkout pin, all run with
//! the exclusive design checkout lock held through the write.
use super::super::files::{allow_root, Target};
use super::super::{allow_remote_team, allow_task_mode, full_access_off};
use super::budgets::Attempt;
use super::{stored_route, StoredRoute};
use crate::design::{self as canvas, ConnectAccess};
use crate::storage::Store;
use crate::Result;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// What the Store says about a comment write, read under its lock without touching any
/// checkout: the target's stored root and, unless the caller has Full access, the stored
/// roots of every other local Full-access session.
pub(super) struct CommentCandidates {
    checkout: canvas::StoredCheckout,
    full_access_roots: Vec<PathBuf>,
}

/// Pure Store reads; the caller holds the Store lock for this call alone.
fn comment_candidates(
    store: &Store,
    target: &Target,
    full_access: bool,
    expected_route: Option<&StoredRoute>,
) -> Result<CommentCandidates> {
    let route = stored_route(store, target)?;
    if expected_route.is_some_and(|expected| !route.same_checkout(expected)) {
        return Err(canvas::CHECKOUT_CHANGED.into());
    }
    if let Target::Task(session_id) = target {
        if route.archived {
            return Err("This thread is archived. Restore it to edit designs.".into());
        }
        let completed: bool = store.db.query_row(
            "SELECT task_stage = 'completed' FROM sessions WHERE id = ?1",
            [session_id],
            |row| row.get(0),
        ).map_err(|error| error.to_string())?;
        if completed {
            return Err("This thread is completed. Reopen it to edit designs.".into());
        }
        allow_task_mode(route.mode.as_deref().ok_or("Conversation not found.")?, None, full_access)?;
        // A team's workers run with full access and read the pin, like the prompt path.
        allow_remote_team(store, session_id, full_access)?;
    }
    let full_access_roots = if full_access {
        Vec::new()
    } else {
        full_access_roots(store)?
    };
    Ok(CommentCandidates {
        checkout: route.checkout(store, target)?,
        full_access_roots,
    })
}

/// The stored checkout path of each local Full-access session (a remote device's session
/// runs elsewhere), counting every task that leads a team: its workers run with full access
/// in that checkout once dispatched. Stored paths, so checkout validation can tell absence
/// from other failures.
pub(super) fn full_access_roots(store: &Store) -> Result<Vec<PathBuf>> {
    let mut roots = Vec::new();
    let mut statement = store.db.prepare("SELECT id FROM sessions WHERE remote_device IS NOT NULL")
        .map_err(|e| e.to_string())?;
    let mut excluded = statement.query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<HashSet<_>>>()
        .map_err(|e| e.to_string())?;
    let sessions = store
        .full_mode_sessions()?
        .into_iter()
        .chain(crate::architect::team_lead_sessions(store)?);
    for (id, project_id, worktree) in sessions {
        if !excluded.insert(id) {
            continue;
        }
        roots.push(PathBuf::from(match worktree {
            Some(path) => path,
            None => store.project(&project_id)?.path,
        }));
    }
    Ok(roots)
}

/// Agents read both pin text and status from the shared checkout, so a comment is refused
/// when any Full-access session works in the same checkout. Opens checkouts on disk: call it
/// only after the Store lock is released. `probe` opens a candidate checkout without
/// following links (`None` when a path component is missing).
pub(super) fn allow_comment(
    target: &canvas::CheckoutIdentity,
    root: &Path,
    full_access_roots: &[PathBuf],
    probe: impl Fn(&Path) -> Result<Option<canvas::CheckoutIdentity>>,
) -> Result<()> {
    // Unpublished drafts can have live consoles. Their launch identity survives a rename.
    if crate::terminal::has_full_harness_checkout(root, target)? {
        return Err(full_access_off());
    }
    for other in full_access_roots {
        if other == root {
            return Err(full_access_off());
        }
        match probe(other) {
            Ok(None) => {}
            Ok(Some(identity)) if !identity.same_directory(target) => {}
            _ => return Err(full_access_off()),
        }
    }
    Ok(())
}

/// The checkout a comment write may touch and the token of the exact checkout that passed
/// [`allow_comment`]. Holds the app-wide Store lock only while collecting candidates from
/// memory; every checkout is opened and compared after the lock is released.
#[cfg(test)]
pub(super) fn authorize_comment(
    store: &Mutex<Store>,
    target: &Target,
    full_access: bool,
    probe: impl Fn(&Path) -> Result<Option<canvas::CheckoutIdentity>>,
) -> Result<(PathBuf, String)> {
    let candidates = {
        let store = store.lock().map_err(|e| e.to_string())?;
        comment_candidates(&store, target, full_access, None)?
    };
    authorize_comment_candidates(candidates, full_access, probe)
}

pub(super) fn authorize_comment_candidates(
    candidates: CommentCandidates,
    full_access: bool,
    probe: impl Fn(&Path) -> Result<Option<canvas::CheckoutIdentity>>,
) -> Result<(PathBuf, String)> {
    candidates.checkout.with_resolved(|root| {
        let (identity, checkout) = canvas::checkout_identity_and_token(root)?;
        if !full_access {
            allow_comment(&identity, root, &candidates.full_access_roots, probe)?;
        }
        Ok((root.to_owned(), checkout))
    })
}

/// The Connect access level a comment write records: the effective level, Full only when
/// the device's grant is Full and the host's Full-access switch is on
/// ([`comment_full_access`]), since agents treat a Full pin as confirmed by the user.
pub(super) fn effective_access(host_switch: bool, device_full: bool) -> ConnectAccess {
    if comment_full_access(host_switch, device_full) {
        ConnectAccess::Full
    } else {
        ConnectAccess::Control
    }
}

/// Whether a comment write may skip the Full-access checks: only a Full device while the
/// host's "Full access for remote tasks" switch is on. A device below Full is held to them
/// (no Full-mode task, no team lead, no checkout with a live Full-access console or task)
/// even with the switch on, since agents there read its pins and status changes.
pub(super) fn comment_full_access(host_switch: bool, device_full: bool) -> bool {
    host_switch && device_full
}

/// [`with_budgeted_comment_checkout`] outside any device budget, for tests.
#[cfg(test)]
pub(super) fn with_comment_checkout<T>(
    store: &Mutex<Store>,
    target: &Target,
    full_access: bool,
    device_full: bool,
    expected_checkout: Option<&str>,
    action: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    with_comment_checkout_probing(
        store,
        target,
        full_access,
        device_full,
        expected_checkout,
        canvas::checkout_identity_if_present,
        action,
    )
}

/// `with_comment_checkout` with the `probe` that opens each Full-access candidate checkout.
#[cfg(test)]
pub(super) fn with_comment_checkout_probing<T>(
    store: &Mutex<Store>,
    target: &Target,
    full_access: bool,
    device_full: bool,
    expected_checkout: Option<&str>,
    probe: impl Fn(&Path) -> Result<Option<canvas::CheckoutIdentity>>,
    action: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    let attempt = Attempt::default();
    let request = CommentRequest { target, full_access, device_full, expected_checkout };
    comment_checkout_locked(store, request, &attempt, probe, action)
}

/// Opens the mutation lock before authorizing the current route and preview token, then
/// runs `action` under it. `device_full` is the calling device's own scope: below Full, a
/// checkout that is the home folder or holds PandaCode's data is refused before anything is
/// locked ([`allow_root`]). Charges `attempt` before trying the exclusive checkout lock, so
/// checkout validation, recovery and later failures (route, mode or Full-access checks, a
/// stale pin or revision, a refused edit) keep the device's token spent.
pub(super) fn with_budgeted_comment_checkout<T>(
    store: &Mutex<Store>,
    request: CommentRequest<'_>,
    attempt: &Attempt,
    action: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    comment_checkout_locked(store, request, attempt, canvas::checkout_identity_if_present, action)
}

/// What a phone comment write asks for: its route, the host's Full-access switch, the
/// device's own grant and the checkout token the phone acted on.
#[derive(Clone, Copy)]
pub(super) struct CommentRequest<'a> {
    pub(super) target: &'a Target,
    pub(super) full_access: bool,
    pub(super) device_full: bool,
    pub(super) expected_checkout: Option<&'a str>,
}

fn comment_checkout_locked<T>(
    store: &Mutex<Store>,
    request: CommentRequest<'_>,
    attempt: &Attempt,
    probe: impl Fn(&Path) -> Result<Option<canvas::CheckoutIdentity>>,
    action: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    let CommentRequest { target, full_access, device_full, expected_checkout } = request;
    let full_access = comment_full_access(full_access, device_full);
    let stored = {
        let store = store.lock().map_err(|error| error.to_string())?;
        stored_route(&store, target)?
    };
    let root = stored.path();
    allow_root(root, device_full)?;
    // Checkout validation and recovery can fail before the locked action runs.
    attempt.charge();
    crate::checkout::with_expected_checkout_lock(root, expected_checkout, || {
        // Checkout lock → mode gate → Store. The gate covers only the route check and the
        // collection of Full-access candidates, both from memory; the candidates' checkouts
        // are opened and compared after it is released, so a slow or hung volume never
        // stalls task creation and mode changes. The gate never covered the write either:
        // the checkout lock, held to the end, reserves this checkout through it. A mode
        // change or live harness that lands after the candidates were taken sees the pin as
        // already written, like any pin saved before it.
        let candidates = {
            let _mode = crate::task_mode_gate::read();
            let store = store.lock().map_err(|error| error.to_string())?;
            comment_candidates(&store, target, full_access, Some(&stored))?
        };
        let checkout = authorize_comment_candidates(candidates, full_access, probe)?.1;
        if expected_checkout.is_some_and(|expected| expected != checkout) {
            return Err(canvas::CHECKOUT_CHANGED.into());
        }
        canvas::recheck_live_checkout(root, &checkout)?;
        action(root)
    })
}

/// The caller holds the outer checkout lock through the discard. Each affected Design
/// checkout (`.pandacode/design` or root `DESIGN.md`) has its own authorization, even
/// when Git operates from an enclosing root.
pub(in crate::remote::methods) fn authorize_design_discard<'a>(
    store: &Mutex<Store>,
    session_id: &str,
    root: &Path,
    full_access: bool,
    device_full: bool,
    paths: impl Iterator<Item = &'a String> + Clone,
    probe: impl Fn(&Path) -> Result<Option<canvas::CheckoutIdentity>>,
) -> Result<()> {
    let outer = canvas::any_design_entry(root, paths.clone())?;
    let nested = crate::checkout::in_checkout(root, |checkout| {
        checkout.nested_design_roots(root, paths)
    })?;
    if !outer && nested.is_empty() {
        return Ok(());
    }

    let full_access = comment_full_access(full_access, device_full);
    let (candidates, bot_roots) = {
        let store = crate::task_mode_gate::read_then_lock(store)?;
        let candidates = comment_candidates(&store, &Target::Task(session_id.to_owned()), full_access, None)?;
        let bot_roots = if nested.is_empty() { Vec::new() } else { bot_checkout_roots(&store)? };
        (candidates, bot_roots)
    };
    // As with a phone comment, the mode snapshot orders the authorization against task
    // changes. Neither the gate nor the Store is held while candidate volumes are probed.
    let (active, token) = candidates.checkout.with_resolved(|active| {
        let (identity, token) = canvas::checkout_identity_and_token(active)?;
        if canvas::checkout_token(root)? != token {
            return Err(canvas::CHECKOUT_CHANGED.into());
        }
        if outer && !full_access {
            allow_comment(&identity, active, &candidates.full_access_roots, &probe)?;
        }
        Ok((active.to_owned(), token))
    })?;
    let bot_identities = bot_roots
        .iter()
        .map(|path| probe(path))
        .collect::<Result<Vec<_>>>()?;
    let mut checked = Vec::new();
    for owner in nested {
        allow_root(&owner, device_full)?;
        let (identity, token) = canvas::checkout_identity_and_token(&owner)?;
        if bot_identities.iter().flatten().any(|bot| bot.same_directory(&identity)) {
            return Err("That project belongs to a bot.".into());
        }
        if !full_access {
            allow_comment(&identity, &owner, &candidates.full_access_roots, &probe)?;
        }
        checked.push((owner, token));
    }
    for (owner, token) in checked {
        canvas::recheck_live_checkout(&owner, &token)?;
    }
    canvas::recheck_live_checkout(&active, &token)?;
    canvas::recheck_live_checkout(root, &token)
}

fn bot_checkout_roots(store: &Store) -> Result<Vec<PathBuf>> {
    let mut statement = store.db.prepare(
        "SELECT projects.path FROM projects JOIN bots ON bots.project_id = projects.id
         UNION
         SELECT worktree_path FROM sessions JOIN bots ON bots.project_id = sessions.project_id
         WHERE worktree_path IS NOT NULL AND remote_device IS NULL AND cloud IS NULL",
    ).map_err(|error| error.to_string())?;
    let paths = statement.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))
        .map_err(|error| error.to_string())?;
    paths.collect::<rusqlite::Result<_>>().map_err(|error| error.to_string())
}

#[cfg(test)]
pub(super) fn with_comment_checkout_using<T>(
    authorize: impl Fn() -> Result<(PathBuf, String)>,
    action: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    let (root, checkout) = authorize()?;
    canvas::with_expected_checkout_lock(&root, Some(&checkout), || {
        // Checkout lock → mode gate → Store. The Store is released before disk I/O, and the
        // gate covers only the authorization, never the write.
        let authorization = {
            let _mode = crate::task_mode_gate::read();
            authorize()
        };
        // The locked descriptor can still name the original directory after its path
        // has been replaced. Reopen the live path before committing anything.
        canvas::recheck_live_checkout(&root, &checkout)?;
        let (current_root, current_checkout) = authorization?;
        if current_root != root || current_checkout != checkout {
            return Err(canvas::CHECKOUT_CHANGED.into());
        }
        action(&root)
    })
}

#[test]
fn completed_task_refuses_connect_design_mutations_until_reopened() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::current_dir().unwrap()).unwrap();
    let task = store.create_session(&project.id, "codex", "m", "ask").unwrap();
    let target = Target::Task(task.id.clone());
    store.set_task_stage(&task.id, "completed").unwrap();
    for full_access in [true, false] {
        let refusal = comment_candidates(&store, &target, full_access, None).err();
        assert_eq!(
            refusal.as_deref(),
            Some("This thread is completed. Reopen it to edit designs.")
        );
    }
    store.set_task_stage(&task.id, "review").unwrap();
    assert!(comment_candidates(&store, &target, true, None).is_ok());
}

#[test]
fn authorize_design_discard_checks_nested_root_design_doc_for_full_bot_and_aliases() {
    let dir = std::env::temp_dir().join(format!("pandacode-auth-nested-doc-{}", uuid::Uuid::new_v4()));
    let nested = dir.join("nested");
    let bot_dir = dir.join("bot_nested");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir_all(&bot_dir).unwrap();
    let root = dir.canonicalize().unwrap();
    let nested = root.join("nested");
    let bot_dir = root.join("bot_nested");
    std::fs::write(nested.join("DESIGN.md"), "# Nested\n").unwrap();
    std::fs::write(bot_dir.join("DESIGN.md"), "# Bot\n").unwrap();
    #[cfg(any(unix, windows))]
    std::fs::hard_link(nested.join("DESIGN.md"), nested.join("alias.md")).unwrap();

    let store = Store::open(Path::new(":memory:")).unwrap();
    let outer_project = store.add_project(&root).unwrap();
    let ask = store.create_session(&outer_project.id, "codex", "m", "ask").unwrap();
    let nested_project = store.add_project(&nested).unwrap();
    let full = store.create_session(&nested_project.id, "codex", "m", "full").unwrap();
    let bot_project = store.add_project(&bot_dir).unwrap();
    store
        .db
        .execute(
            "INSERT INTO bots(id,name,project_id,provider,model,mode,created_at,updated_at) VALUES('b','Bot',?1,'claude','sonnet','full',0,0)",
            [&bot_project.id],
        )
        .unwrap();
    let store = Mutex::new(store);

    let authorize = |path: &str, full_access: bool, device_full: bool| {
        let paths = [path.to_owned()];
        crate::checkout::with_checkout_lock(&root, || {
            authorize_design_discard(
                &store,
                &ask.id,
                &root,
                full_access,
                device_full,
                paths.iter(),
                canvas::checkout_identity_if_present,
            )
        })
    };

    // Unrelated file in nested full/bot dirs is unaffected.
    assert!(authorize("nested/README.md", false, false).is_ok());
    assert!(authorize("bot_nested/README.md", false, false).is_ok());

    // Nested full-access project: Control device refused even with switch on; Full + switch allowed.
    assert_eq!(authorize("nested/DESIGN.md", false, false).unwrap_err(), full_access_off());
    assert_eq!(authorize("nested/DESIGN.md", true, false).unwrap_err(), full_access_off());
    assert_eq!(authorize("nested/DESIGN.md", false, true).unwrap_err(), full_access_off());
    assert!(authorize("nested/DESIGN.md", true, true).is_ok());

    // Hard-link alias of nested DESIGN.md follows the same rule.
    #[cfg(any(unix, windows))]
    {
        assert_eq!(authorize("nested/alias.md", true, false).unwrap_err(), full_access_off());
        assert!(authorize("nested/alias.md", true, true).is_ok());
    }

    // Case-variant spelling on case-insensitive filesystems (e.g. macOS/Windows).
    #[cfg(any(windows, target_os = "macos"))]
    {
        assert_eq!(authorize("NESTED/dEsIgN.Md", true, false).unwrap_err(), full_access_off());
        assert_eq!(
            authorize("BOT_NESTED/dEsIgN.Md", true, true).unwrap_err(),
            "That project belongs to a bot."
        );
    }

    // Nested bot project: refused for every device, including Full with switch on.
    assert_eq!(
        authorize("bot_nested/DESIGN.md", false, false).unwrap_err(),
        "That project belongs to a bot."
    );
    assert_eq!(
        authorize("bot_nested/DESIGN.md", true, true).unwrap_err(),
        "That project belongs to a bot."
    );

    // Removing full-access on the nested project allows Control discard.
    store
        .lock()
        .unwrap()
        .update(&full.id, None, None, None, Some("ask".into()), None)
        .unwrap();
    assert!(authorize("nested/DESIGN.md", false, false).is_ok());

    std::fs::remove_dir_all(root).unwrap();
}
