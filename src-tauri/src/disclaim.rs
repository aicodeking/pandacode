//! Agent processes as their own TCC "responsible process" (macOS).
//!
//! macOS charges Accessibility and Screen Recording to the responsible process, which for a
//! child is PandaCode, so every harness CLI (and every shell it runs) inherits PandaCode's
//! grants. `wrap` starts a harness (or the run script) through PandaCode itself as a
//! trampoline (`--pandacode-disclaim-exec program args…`); `handle` (first thing in `main`)
//! then `posix_spawn`s the program with `POSIX_SPAWN_SETEXEC` and the private
//! `responsibility_spawnattrs_setdisclaim`, so the program replaces the trampoline (same
//! pid, stdio, cwd, process group, controlling terminal) and answers for itself. The same
//! approach as Chromium and LLDB.
//!
//! Fails closed: while opted in, a missing exe path, a missing symbol or any spawn-attribute
//! error refuses the start; nothing is ever exec'd unisolated by the trampoline.
//!
//! Off by default (`set_isolated`): a disclaimed agent also answers for its own file
//! permissions, and on macOS 27 it is refused `~/Documents`, `~/Desktop`
//! and `~/Downloads` (no prompt),
//! where most projects live. The computer use setting `isolateAgents` drives it, whether or
//! not computer use itself is on (the grants stay on PandaCode either way).
//!
//! One exception is forced: while computer use is on, a launch nobody at this Mac asked for
//! (an unattended run, see `launching`; a terminal a web tab or Connect opened, see
//! `forced`; a check, run script or Git change they started, see `lib.rs`'s `blocking_as`;
//! anything a Connect request reaches, see `unattended`) starts isolated whatever `isolateAgents` says, or not at all. Otherwise it
//! would inherit PandaCode's Accessibility and Screen Recording grants and could drive the
//! Mac (`osascript`, `screencapture`) past computer use's approvals, app list and Stop.

use std::ffi::OsString;

pub const FLAG: &str = "--pandacode-disclaim-exec";
/// The trampoline's exit code when it refuses to start the program.
const REFUSED: i32 = 126;

#[cfg(not(test))]
static ISOLATED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
thread_local! {
    // Per test thread, so a test that opts in does not wrap another test's commands.
    static ISOLATED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The user's opt-in (computer use setting `isolateAgents`, default off). Applies to agents
/// started afterwards; running ones keep how they were started.
pub(crate) fn set_isolated(on: bool) {
    #[cfg(not(test))]
    ISOLATED.store(on, std::sync::atomic::Ordering::SeqCst);
    #[cfg(test)]
    ISOLATED.with(|cell| cell.set(on));
}

fn opted_in() -> bool {
    #[cfg(not(test))]
    let on = ISOLATED.load(std::sync::atomic::Ordering::SeqCst);
    #[cfg(test)]
    let on = ISOLATED.with(|cell| cell.get());
    on
}

thread_local! {
    /// Whether the launch being built on this thread is for an unattended run (`launching`).
    static UNATTENDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `launch` (synchronous: building a run's agent command, or keying the warm spare it
/// may adopt) as a launch for `session_id`'s run, whose origin native code recorded at
/// admission (`turn_origin::record_run`; none recorded reads unattended). Agent commands
/// built inside (`wrap`, `active`) start isolated for an unattended run while computer use
/// is on. Synchronous on purpose: the scope can't leak across an await or another thread.
pub(crate) fn launching<T>(session_id: &str, launch: impl FnOnce() -> T) -> T {
    launching_as(crate::turn_origin::follow_up_unattended(session_id), launch)
}

/// `launching` with the origin given.
pub(crate) fn launching_as<T>(unattended: bool, launch: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            UNATTENDED.with(|cell| cell.set(self.0));
        }
    }
    let _restore = Restore(UNATTENDED.with(|cell| cell.replace(unattended)));
    launch()
}

tokio::task_local! {
    /// Set for the whole of a call nobody at this Mac made (`unattended`): Connect's dispatch.
    static TASK_UNATTENDED: bool;
}

/// Runs `call` (an async dispatch: every Connect request, see `remote::host::handle`) as
/// unattended. `crate::blocking` carries the scope onto its pool thread and `carry` onto any
/// thread or task spawned inside, so every Git, Jujutsu, `gh`, check or run script it reaches
/// starts isolated while computer use is on, or not at all. A handler can't opt out: a
/// `launching_as(false, ..)` or `blocking_as(false, ..)` inside stays unattended.
pub(crate) async fn unattended<F: std::future::Future>(call: F) -> F::Output {
    TASK_UNATTENDED.scope(true, call).await
}

/// `call` keeping the caller's unattended scope, for a future handed to `spawn` (tasks don't
/// inherit task-locals).
pub(crate) fn carried<F: std::future::Future>(call: F) -> impl std::future::Future<Output = F::Output> {
    let unattended = scoped_unattended();
    async move { if unattended { TASK_UNATTENDED.scope(true, call).await } else { call.await } }
}

thread_local! {
    /// Whether this thread runs work `carry` brought from an unattended dispatch. Unlike
    /// `UNATTENDED`, a `launching_as(false, ..)` inside does not clear it.
    static CARRIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `work` keeping the caller's unattended scope, for a closure run on another thread
/// (`spawn_blocking`, `std::thread::spawn`). The thread is restored afterwards, even after a panic.
pub(crate) fn carry<T>(work: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let unattended = scoped_unattended();
    move || {
        if !unattended {
            return work();
        }
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                CARRIED.with(|cell| cell.set(self.0));
            }
        }
        let _restore = Restore(CARRIED.with(|cell| cell.replace(true)));
        work()
    }
}

/// Whether this thread is inside an unattended `launching` scope, runs carried unattended work,
/// or this task runs inside an `unattended` dispatch, for a nested scope that must keep it.
pub(crate) fn scoped_unattended() -> bool {
    UNATTENDED.with(|cell| cell.get()) || CARRIED.with(|cell| cell.get()) || TASK_UNATTENDED.try_with(|on| *on).unwrap_or(false)
}

/// Why a launch here is isolated, for its refusal message: the opt-in, or else computer use
/// forcing an unattended launch.
pub(crate) fn reason() -> &'static str {
    if opted_in() {
        "Isolate agents is on"
    } else {
        "Computer use is on and nobody at this Mac started this"
    }
}

/// Whether agent processes started here are disclaimed: on macOS whenever opted in
/// (independent of the computer use switch and the organization's lock), and inside an
/// unattended `launching` scope while computer use is on.
pub(crate) fn active() -> bool {
    active_for(scoped_unattended())
}

/// `active` for a launch whose origin the caller knows.
pub(crate) fn active_for(unattended: bool) -> bool {
    // The settings lock is read only for an unattended launch.
    decide(opted_in(), unattended && computer_use_on())
}

/// Whether computer use forces this launch isolated (unattended while computer use is on),
/// leaving the opt-in aside: for plain terminals, which `isolateAgents` never covered.
pub(crate) fn forced(unattended: bool) -> bool {
    decide(false, unattended && computer_use_on())
}

fn computer_use_on() -> bool {
    #[cfg(test)]
    if let Some(on) = COMPUTER_USE.with(|cell| cell.get()) {
        return on;
    }
    crate::computer::switches().enabled
}

#[cfg(test)]
thread_local! {
    static COMPUTER_USE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Tests: computer use reads `on` on this thread (`None`: the real switch, off in tests).
#[cfg(test)]
pub(crate) fn set_computer_use(on: Option<bool>) {
    COMPUTER_USE.with(|cell| cell.set(on));
}

/// Opted in, or forced: an unattended launch while computer use is on.
fn decide(opted_in: bool, forced: bool) -> bool {
    cfg!(target_os = "macos") && (opted_in || forced)
}

/// `(program, args)` routed through the trampoline when `active()`, else unchanged. Errors
/// (naming the cause) when isolation is on but PandaCode's own path can't be resolved.
pub(crate) fn wrap(program: OsString, args: Vec<OsString>) -> Result<(OsString, Vec<OsString>), String> {
    wrap_if(active(), std::env::current_exe(), program, args)
}

/// `(program, args)` behind the trampoline when `on`, PandaCode's path read from `exe`.
pub(crate) fn wrap_if(on: bool, exe: std::io::Result<std::path::PathBuf>, program: OsString, args: Vec<OsString>) -> Result<(OsString, Vec<OsString>), String> {
    if !on {
        return Ok((program, args));
    }
    wrap_in(exe, program, args)
}

fn wrap_in(exe: std::io::Result<std::path::PathBuf>, program: OsString, args: Vec<OsString>) -> Result<(OsString, Vec<OsString>), String> {
    let exe = exe.map_err(|e| format!("PandaCode's own path is unreadable ({e})"))?;
    Ok(wrap_with(exe.into_os_string(), program, args))
}

fn wrap_with(exe: OsString, program: OsString, args: Vec<OsString>) -> (OsString, Vec<OsString>) {
    let mut wrapped = Vec::with_capacity(args.len() + 2);
    wrapped.push(FLAG.into());
    wrapped.push(program);
    wrapped.extend(args);
    (exe, wrapped)
}

/// Runs the trampoline when argv[1] is `FLAG`: never returns then. Otherwise returns false.
pub fn handle() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|first| first != FLAG) {
        return false;
    }
    let argv: Vec<OsString> = args.collect();
    if argv.is_empty() {
        eprintln!("pandacode: {FLAG} needs a program");
        std::process::exit(REFUSED);
    }
    let error = exec(&argv);
    eprintln!("pandacode: refused to start {} isolated: {error}", argv[0].to_string_lossy());
    std::process::exit(REFUSED)
}

/// Replaces this process with `argv` (PATH searched), disclaimed. Returns only on failure,
/// with the cause.
#[cfg(target_os = "macos")]
fn exec(argv: &[OsString]) -> String {
    exec_with(argv, setdisclaim)
}

/// `exec` with the symbol lookup injected. Every libc return is checked; any failure
/// returns before the spawn, so nothing runs unisolated.
#[cfg(target_os = "macos")]
fn exec_with(argv: &[OsString], lookup: fn() -> Option<SetDisclaim>) -> String {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let failed = |call: &str, code: libc::c_int| format!("{call} failed: {}", std::io::Error::from_raw_os_error(code));
    let Some(disclaim) = lookup() else {
        return "responsibility_spawnattrs_setdisclaim is missing on this macOS".into();
    };
    let Ok(owned) = argv.iter().map(|a| CString::new(a.as_bytes())).collect::<Result<Vec<_>, _>>() else {
        return "an argument contains a NUL byte".into();
    };
    let mut pointers: Vec<*mut libc::c_char> = owned.iter().map(|a| a.as_ptr() as *mut _).collect();
    pointers.push(std::ptr::null_mut());
    unsafe extern "C" {
        static environ: *const *mut libc::c_char;
    }
    unsafe {
        let mut attr: libc::posix_spawnattr_t = std::ptr::null_mut();
        let code = libc::posix_spawnattr_init(&mut attr);
        if code != 0 {
            return failed("posix_spawnattr_init", code);
        }
        let error = (|| {
            // Rust's runtime ignores SIGPIPE in this trampoline; the program gets the default
            // back, as it would from `Command::spawn`.
            let mut defaults: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut defaults);
            libc::sigaddset(&mut defaults, libc::SIGPIPE);
            let code = libc::posix_spawnattr_setsigdefault(&mut attr, &defaults);
            if code != 0 {
                return failed("posix_spawnattr_setsigdefault", code);
            }
            let flags = libc::POSIX_SPAWN_SETEXEC | libc::POSIX_SPAWN_SETSIGDEF;
            let code = libc::posix_spawnattr_setflags(&mut attr, flags as libc::c_short);
            if code != 0 {
                return failed("posix_spawnattr_setflags", code);
            }
            let code = disclaim(&mut attr, 1);
            if code != 0 {
                return failed("responsibility_spawnattrs_setdisclaim", code);
            }
            let mut pid: libc::pid_t = 0;
            let code = libc::posix_spawnp(&mut pid, pointers[0], std::ptr::null(), &attr, pointers.as_ptr(), environ);
            failed("posix_spawnp", code)
        })();
        libc::posix_spawnattr_destroy(&mut attr);
        error
    }
}

#[cfg(target_os = "macos")]
type SetDisclaim = unsafe extern "C" fn(*mut libc::posix_spawnattr_t, libc::c_int) -> libc::c_int;

/// The private libSystem call, looked up at run time; without it the trampoline refuses.
#[cfg(target_os = "macos")]
fn setdisclaim() -> Option<SetDisclaim> {
    let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_spawnattrs_setdisclaim".as_ptr()) };
    (!symbol.is_null()).then(|| unsafe { std::mem::transmute::<*mut libc::c_void, SetDisclaim>(symbol) })
}

/// Elsewhere nothing is wrapped, so a stray flag is refused rather than run unisolated.
#[cfg(not(target_os = "macos"))]
fn exec(_argv: &[OsString]) -> String {
    "agent isolation is only available on macOS".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_puts_the_program_behind_the_trampoline_flag() {
        let (program, args) = wrap_with("/app/pandacode".into(), "/bin/claude".into(), vec!["-p".into(), "hi".into()]);
        assert_eq!(program, "/app/pandacode");
        assert_eq!(args, ["--pandacode-disclaim-exec", "/bin/claude", "-p", "hi"].map(OsString::from));
    }

    #[test]
    fn wrap_isolates_while_opted_in_even_with_computer_use_off() {
        // Tests run without `computer::setup`: computer use reads off.
        assert!(!crate::computer::switches().enabled);
        set_isolated(true);
        let wrapped = wrap("/bin/claude".into(), vec!["-p".into()]);
        set_isolated(false);
        let (program, args) = wrapped.unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(program, std::env::current_exe().unwrap().into_os_string());
            assert_eq!(args, ["--pandacode-disclaim-exec", "/bin/claude", "-p"].map(OsString::from));
        } else {
            assert_eq!(program, "/bin/claude");
        }
        let (program, args) = wrap("/bin/claude".into(), vec!["-p".into()]).unwrap();
        assert_eq!((program, args), (OsString::from("/bin/claude"), vec![OsString::from("-p")]), "not opted in: unchanged");
    }

    #[test]
    fn computer_use_forces_isolation_only_for_unattended_launches() {
        let mac = cfg!(target_os = "macos");
        // (opted in, computer use on, unattended) -> isolated
        for (opted, computer, unattended, isolated) in [
            (false, true, true, mac),   // forced: unattended while computer use is on
            (false, true, false, false), // attended: follows the setting
            (true, true, false, mac),
            (false, false, true, false), // computer use off: as before
            (true, false, true, mac),
            (true, false, false, mac),
        ] {
            assert_eq!(decide(opted, computer && unattended), isolated, "{opted} {computer} {unattended}");
        }
    }

    #[test]
    fn launching_scopes_the_origin_to_the_call() {
        let seen = || UNATTENDED.with(|cell| cell.get());
        assert!(!seen(), "outside a launch: attended, git and the run script unchanged");
        assert!(launching_as(true, || !launching_as(false, seen) && seen()), "nested scopes restore");
        assert!(!seen());
        let task = uuid::Uuid::new_v4().to_string();
        assert!(launching(&task, seen), "no recorded run reads unattended");
        crate::turn_origin::record_run(&task, crate::turn_origin::Origin::Attended);
        assert!(!launching(&task, seen));
        crate::turn_origin::record_run(&task, crate::turn_origin::Origin::Unattended);
        assert!(launching(&task, seen));
        let caught = std::panic::catch_unwind(|| launching_as(true, || panic!("launch failed")));
        assert!(caught.is_err() && !seen(), "a panicking launch restores the scope");
        // Tests run without `computer::setup`: computer use reads off, so nothing is forced.
        assert!(!launching_as(true, active));
        set_computer_use(Some(true));
        let (unattended, attended) = (launching_as(true, active), launching_as(false, active));
        set_computer_use(None);
        assert_eq!(unattended, cfg!(target_os = "macos"), "forced while computer use is on");
        assert!(!attended, "attended follows Isolate agents (off)");
    }

    /// `blocking_as` scopes the pool thread it runs on and restores it, even after a panic, so a
    /// later plain `blocking` on that thread is never unattended.
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn blocking_as_scopes_the_worker_thread_and_restores_it() {
        assert!(crate::blocking_as(true, || Ok(scoped_unattended())).await.unwrap());
        assert!(crate::blocking_as(true, || -> crate::Result<()> { panic!("launch failed") }).await.is_err());
        for _ in 0..8 {
            assert!(!crate::blocking(|| Ok(scoped_unattended())).await.unwrap());
        }
    }

    /// Computer use on for this one check, on whatever thread it runs.
    fn isolated_here() -> bool {
        set_computer_use(Some(true));
        let on = active();
        set_computer_use(None);
        on
    }

    /// A Connect request runs inside `unattended` (`remote::host::handle`), a web tab's checkout
    /// read inside it too (`lib.rs`'s `tab_scoped`): the scope reaches `crate::blocking`'s pool
    /// thread, a thread spawned there and a spawned task, and a handler's `launching_as(false)`
    /// or `blocking_as(false)` can't leave it. Nothing leaks past the dispatch.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unattended_dispatch_reaches_blocking_and_the_threads_it_spawns() {
        let mac = cfg!(target_os = "macos");
        let (pool, attended_pool, task) = unattended(async {
            let pool = crate::blocking(|| {
                let nested = std::thread::spawn(carry(|| (scoped_unattended(), isolated_here()))).join().unwrap();
                Ok((scoped_unattended(), isolated_here(), nested, launching_as(false, scoped_unattended)))
            })
            .await
            .unwrap();
            let attended_pool = crate::blocking_as(false, || Ok(scoped_unattended())).await.unwrap();
            let task = tokio::spawn(carried(async { scoped_unattended() })).await.unwrap();
            (pool, attended_pool, task)
        })
        .await;
        assert_eq!(pool, (true, mac, (true, mac), true), "pool thread, its isolation, a nested thread, a handler's attended scope");
        assert!(attended_pool && task, "blocking_as(false) and a spawned task stay unattended");
        // Outside the dispatch nothing is unattended, on the pool or a spawned task.
        for _ in 0..4 {
            assert!(!crate::blocking(|| Ok(scoped_unattended())).await.unwrap());
        }
        assert!(!tokio::spawn(carried(async { scoped_unattended() })).await.unwrap());
        assert!(!crate::blocking(|| Ok(std::thread::spawn(carry(scoped_unattended)).join().unwrap())).await.unwrap());
    }

    #[test]
    fn a_refusal_names_why_the_launch_is_isolated() {
        assert!(reason().starts_with("Computer use is on"), "forced, not opted in");
        set_isolated(true);
        let opted = reason();
        set_isolated(false);
        assert_eq!(opted, "Isolate agents is on");
    }

    #[test]
    fn a_forced_launch_is_refused_without_the_trampoline() {
        let unknown = || Err(std::io::Error::new(std::io::ErrorKind::NotFound, "gone"));
        let error = wrap_if(true, unknown(), "/bin/claude".into(), Vec::new()).unwrap_err();
        assert!(error.contains("own path"), "{error}");
        let plain = wrap_if(false, unknown(), "/bin/claude".into(), Vec::new()).unwrap();
        assert_eq!(plain.0, "/bin/claude", "not isolated: the exe is never needed");
    }

    #[test]
    fn wrap_errors_when_the_exe_path_is_unknown() {
        let unknown = Err(std::io::Error::new(std::io::ErrorKind::NotFound, "gone"));
        let error = wrap_in(unknown, "/bin/claude".into(), Vec::new()).unwrap_err();
        assert!(error.contains("own path"), "{error}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn trampoline_refuses_without_the_symbol() {
        // Returns before any spawn: with POSIX_SPAWN_SETEXEC a spawn would replace the test.
        let error = exec_with(&["/usr/bin/true".into()], || None);
        assert!(error.contains("responsibility_spawnattrs_setdisclaim is missing"), "{error}");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn trampoline_refuses_off_macos() {
        assert!(exec(&["/bin/true".into()]).contains("only available on macOS"));
    }

    /// The trampoline end of `live_disclaimed_child_is_its_own_responsible_process`: this
    /// test binary stands in for PandaCode's `main` and execs the argv it is handed.
    #[test]
    #[ignore]
    fn trampoline_child() {
        let Some(argv) = std::env::var_os("PANDACODE_DISCLAIM_TEST_ARGV") else { return };
        let argv: Vec<OsString> = argv.to_string_lossy().split('\u{1f}').map(OsString::from).collect();
        panic!("exec failed: {}", exec(&argv));
    }

    #[cfg(target_os = "macos")]
    fn responsible_for(pid: libc::pid_t) -> libc::pid_t {
        type Get = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;
        let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_get_pid_responsible_for_pid".as_ptr()) };
        assert!(!symbol.is_null(), "responsibility_get_pid_responsible_for_pid is missing");
        unsafe { std::mem::transmute::<*mut libc::c_void, Get>(symbol)(pid) }
    }

    /// `cargo test --lib disclaim::tests::live -- --ignored --nocapture` on a Mac.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn live_disclaimed_child_is_its_own_responsible_process() {
        use std::io::{BufRead, BufReader};
        assert!(setdisclaim().is_some(), "responsibility_spawnattrs_setdisclaim is missing");
        let script = "echo pid=$$; sleep 1; echo disclaimed-ok; ls \"$HOME/Documents\" >/dev/null 2>&1 && echo documents=readable || echo documents=refused";
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["disclaim::tests::trampoline_child", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env("PANDACODE_DISCLAIM_TEST_ARGV", ["/bin/sh", "-c", script].join("\u{1f}"))
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok);
        // libtest's "test … ... " prefix shares the line.
        let pid_line = lines.by_ref().find(|l| l.contains("pid=")).expect("the shell ran");
        let pid: libc::pid_t = pid_line.rsplit("pid=").next().unwrap().trim().parse().unwrap();
        assert_eq!(pid as u32, child.id(), "the program replaced the trampoline (same pid)");
        let responsible = responsible_for(pid);
        let rest: Vec<String> = lines.collect();
        child.wait().unwrap();
        println!("child {pid} responsible={responsible} (test {}, its responsible {}); {rest:?}", std::process::id(), responsible_for(std::process::id() as _));
        assert_eq!(responsible, pid, "the disclaimed child answers for itself");
        assert!(rest.iter().any(|l| l == "disclaimed-ok"), "{rest:?}");
    }
}
