//! Generated pure reducers. The owner runs effects under the indicated locks,
//! installs the new state only on success and then dispatches after_commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Agents,
    TryModeWrite,
    Store,
    Harnesses,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Claim,
    Persist,
    Finish,
    Append,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterCommit {
    Launch,
    Publish,
    Notify,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision<S> {
    Ignore,
    Commit {
        next: S,
        effect: Effect,
        transaction: &'static [Resource],
        after_commit: AfterCommit,
    },
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Context {
    pub generation: u64,
    pub event_generation: u64,
    pub ready: bool,
    pub cursor: usize,
    pub offset: usize,
}
enum Guard {
    Always,
    Ready,
    Contiguous,
}
impl Context {
    fn decide<S>(
        self,
        guard: Guard,
        next: S,
        effect: Effect,
        transaction: &'static [Resource],
        after_commit: AfterCommit,
    ) -> Decision<S> {
        let allowed = match guard {
            Guard::Always => true,
            Guard::Ready => self.ready,
            Guard::Contiguous => self.offset == self.cursor,
        };
        if allowed {
            Decision::Commit {
                next,
                effect,
                transaction,
                after_commit,
            }
        } else {
            Decision::Ignore
        }
    }
}

include!(concat!(env!("OUT_DIR"), "/loomlang_gen.rs"));
const _: () = assert!(SCHEMA == crate::storage::SCHEMA_VERSION);

#[cfg(test)]
#[path = "../../loomlang/compiler.rs"]
mod compiler;

#[cfg(test)]
mod tests {
    use super::*;
    const SOURCE: &str = include_str!("../../loomlang/runtime.loom");

    #[test]
    fn rejects_invalid_programs() {
        for (before, after, reason) in [
            ("schema 37", "schema 38", "schema 37"),
            (
                "resource Agents",
                "resource Store < Agents\nresource Agents",
                "native lock order",
            ),
            (
                "projection LiveTail",
                "resource Harnesses < Agents\nprojection LiveTail",
                "cyclic",
            ),
            ("Agents,Store", "Store,Agents", "out-of-order"),
            ("Agents,Store", "Agents,Agents", "out-of-order"),
            ("max_bytes 524288", "max_bytes 0", "unbounded"),
            ("max_bytes 524288", "", "unbounded"),
            ("stale -> Ignore", "", "missing stale"),
            (
                "Complete|Fail -> Ignore",
                "Complete -> Ignore",
                "non-exhaustive",
            ),
            (
                "Complete|Fail -> Ignore",
                "Complete|Fail|Start -> Ignore",
                "duplicate transition",
            ),
            ("where Ready", "where Unchecked", "guard"),
            ("after_commit Launch", "", "after_commit"),
        ] {
            let error = compiler::compile(&SOURCE.replacen(before, after, 1)).unwrap_err();
            assert!(error.contains(reason), "{before}: {error}");
        }
        assert_eq!(
            compiler::compile(SOURCE).unwrap(),
            include_str!(concat!(env!("OUT_DIR"), "/loomlang_gen.rs"))
        );
    }

    #[test]
    fn partial_order_requires_a_declared_path() {
        let spec = "schema 37
resource Agents < Store
resource TryModeWrite < Store
projection Tail max_bytes 16
machine Example
states Idle
events Tick
stale -> Ignore
Idle Tick -> Idle where Always effects Persist transaction Agents,Store after_commit Publish
end";
        assert!(compiler::compile(spec).is_ok());
        for (locks, reason) in [
            ("Agents,TryModeWrite", "out-of-order"),
            ("Harnesses", "undeclared"),
        ] {
            assert!(compiler::compile(&spec.replace("Agents,Store", locks))
                .unwrap_err()
                .contains(reason));
        }
    }

    #[test]
    fn generated_guards_and_commit_phases() {
        use Resource::*;
        let ctx = Context {
            ready: true,
            cursor: 2,
            offset: 2,
            ..Default::default()
        };
        assert_eq!(
            WorkerState::Queued.reduce(WorkerEvent::Start, ctx),
            Decision::Commit {
                next: WorkerState::Running,
                effect: Effect::Claim,
                transaction: &[Agents, TryModeWrite, Store, Harnesses],
                after_commit: AfterCommit::Launch
            }
        );
        assert_eq!(
            WorkerState::Queued.reduce(WorkerEvent::Start, Context::default()),
            Decision::Ignore
        );
        assert_eq!(
            WorkerState::Completed.reduce(WorkerEvent::Fail, ctx),
            Decision::Ignore
        );
        assert_eq!(
            WorkerState::Running.reduce(
                WorkerEvent::Complete,
                Context {
                    generation: 1,
                    ..ctx
                }
            ),
            Decision::Ignore
        );
        assert_eq!(
            LiveTextState::Open.reduce(LiveTextEvent::Delta, ctx),
            Decision::Commit {
                next: LiveTextState::Open,
                effect: Effect::Append,
                transaction: &[Agents],
                after_commit: AfterCommit::Publish
            }
        );
        for bad in [
            Context { offset: 1, ..ctx },
            Context {
                generation: 1,
                ..ctx
            },
        ] {
            assert_eq!(
                LiveTextState::Open.reduce(LiveTextEvent::Delta, bad),
                Decision::Ignore
            );
        }
        assert_eq!(LIVETAIL_MAX_BYTES, 512 * 1024);
    }
}
