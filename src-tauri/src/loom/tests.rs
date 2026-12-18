use super::{
    cold_strata::{ColdStrata, Summary},
    interference::*,
    ir::*,
    observation::ObservationEngine,
    render_ir::{self, Op, RenderSegment},
    scheduler::*,
    slots::*,
    witness::*,
    LoomRuntime,
};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, SystemTime},
};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("loom-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn world(s: &str) -> WorldId {
    WorldId(s.into())
}
fn rev(n: u64) -> Revision {
    Revision(Epoch(1), n)
}
fn derive(query: &str) -> Derive {
    Derive {
        world: world("A"),
        query: query.into(),
        dependencies: vec!["input".into()],
        evaluator: "v1".into(),
        effect: EffectClass::ClosedVfs,
    }
}
fn fence(name: &str, kind: FenceKind) -> Fence {
    Fence {
        world: world(name),
        frontier: rev(100),
        kind,
        required_observations: vec![ConsumerId::Ui("host".into())],
    }
}
fn put(key: &str, n: u64, delta: Delta) -> Put {
    Put {
        world: world("A"),
        key: key.into(),
        revision: rev(n),
        delta,
    }
}

#[test]
fn resolver_exhausts_729_world_pairs() {
    // Prefer the first of three candidates, each absent, version a or version b.
    // Result identity includes both the chosen path and content.
    let paths = ["a.ts", "a.js", "a/index.ts"];
    let mut worlds = Vec::new();
    for mut n in 0..27 {
        let mut snapshot = Snapshot::default();
        let mut expected = None;
        for (i, path) in paths.iter().enumerate() {
            let version = n % 3;
            if version == 0 {
                snapshot.absent(path);
            } else {
                snapshot.file(path, vec![version]);
                expected.get_or_insert((i, version));
            }
            n /= 3;
        }
        worlds.push((snapshot, expected));
    }
    let (mut pairs, mut positive_errors, mut certified_errors, mut hits) = (0, 0, 0, 0);
    for (i, (source, expected)) in worlds.iter().enumerate() {
        let mut store = WitnessStore::default();
        let mut task = derive("resolve");
        task.world = world(&i.to_string());
        let result = store
            .certify(&task, source, |r| {
                paths
                    .iter()
                    .enumerate()
                    .find_map(|(idx, p)| r.read(p).map(|b| (idx, b[0])))
            })
            .unwrap();
        assert_eq!(&result.value, expected);
        let witnesses = result.witnesses.clone();
        for (j, (target, truth)) in worlds.iter().enumerate() {
            pairs += 1;
            task.world = world(&j.to_string());
            if witnesses
                .iter()
                .filter(|w| matches!(w, DependencyWitness::Read(_)))
                .all(|w| w.holds(target))
                && expected != truth
            {
                positive_errors += 1;
            }
            if let Some(cached) = store.reuse(&task, target) {
                hits += 1;
                if cached != truth {
                    certified_errors += 1;
                }
            }
        }
    }
    assert_eq!(
        (pairs, positive_errors, certified_errors, hits),
        (729, 78, 0, 183)
    );
}

#[test]
fn witnesses_require_closed_reads_absences_sorted_listings_and_environment() {
    let mut source = Snapshot::default();
    source.directory("src", vec!["ab".into(), "c".into()]);
    source.env("MODE", Some("dev".into()));
    source.env("OPTIONAL", None);
    source.absent("config");
    source.file("src/c", vec![1]);
    let mut store = WitnessStore::default();
    let mut task = derive("check");
    store
        .certify(&task, &source, |r| {
            r.list("src");
            r.env("MODE");
            r.env("OPTIONAL");
            r.read("config");
            r.read("src/c");
            true
        })
        .unwrap();
    task.world = world("B");
    source.directory("src", vec!["c".into(), "ab".into()]);
    assert_eq!(store.reuse(&task, &source), Some(&true));
    source.directory("src", vec!["a".into(), "bc".into()]);
    assert!(store.reuse(&task, &source).is_none());
    source.directory("src", vec!["ab".into(), "c".into()]);
    source.env("MODE", Some("prod".into()));
    assert!(store.reuse(&task, &source).is_none());
    source.env("MODE", Some("dev".into()));
    source.env("OPTIONAL", Some("".into()));
    assert!(store.reuse(&task, &source).is_none());
    assert!(store.reuse(&task, &Snapshot::default()).is_none());
    assert!(store
        .certify(&task, &source, |r| r.read("undeclared").is_none())
        .is_none());
    task.effect = EffectClass::Open;
    assert!(store
        .certify(&task, &source, |_| panic!("open evaluator ran"))
        .is_none());
    assert!(store.reuse(&task, &source).is_none());
}

#[test]
fn scheduler_orders_tiers_and_deadlines_and_caps_waste() {
    use AttentionTier::*;
    let mut queue = Scheduler::default();
    let speculate = |q: &mut Scheduler, units| {
        q.schedule(
            derive("guess"),
            Direction::Speculation,
            HiddenWorker,
            Deadline(1),
            units,
        )
    };
    assert!(speculate(&mut queue, 1).is_none());
    for (i, tier) in [
        VisibleThread,
        VisibleThread,
        PendingApprovalOrFence,
        WriteFenceWorker,
        InterferenceOverlap,
        HiddenWorker,
    ]
    .iter()
    .enumerate()
    .rev()
    {
        queue
            .schedule(
                derive(&i.to_string()),
                Direction::Demand,
                *tier,
                Deadline(i as u64),
                3,
            )
            .unwrap();
    }
    for i in 0..6 {
        let job = queue.dispatch().unwrap();
        assert_eq!(job.task.query, i.to_string());
        assert!(queue.finish(job.id, true));
    }
    // 18 useful units allow exactly two speculative units, including queued work.
    assert!(speculate(&mut queue, 3).is_none());
    let first = speculate(&mut queue, 2).unwrap();
    assert!(speculate(&mut queue, 1).is_none());
    assert!(queue.cancel(first));
    let id = speculate(&mut queue, 2).unwrap();
    let running = queue.dispatch().unwrap();
    assert!(queue.cancel(id));
    assert!(running.token.cancelled());
    assert!(!queue.finish(id, true));
    assert!(speculate(&mut queue, 1).is_none());
}

#[test]
fn invalidation_follows_dependencies_and_last_observer_erases_demand() {
    let scratch = Scratch::new();
    let mut runtime = LoomRuntime::<Vec<u8>>::new(&scratch.0.join("slots"), 1).unwrap();
    let schedule = |r: &mut LoomRuntime, task| {
        r.scheduler
            .schedule(
                task,
                Direction::Demand,
                AttentionTier::VisibleThread,
                Deadline(1),
                1,
            )
            .unwrap()
    };
    let mut indirect = derive("view");
    indirect.dependencies = vec!["output".into()];
    schedule(&mut runtime, indirect);
    schedule(&mut runtime, derive("output"));
    let job = runtime.scheduler.dispatch().unwrap();
    runtime.put(put("input", 1, Delta::Reduce(2))).unwrap();
    assert!(job.token.cancelled());
    assert!(runtime.scheduler.dispatch().is_none());
    let id = schedule(&mut runtime, derive("output"));
    assert!(runtime.put(put("input", 1, Delta::Reduce(2))).is_none());
    for name in ["x", "y"] {
        runtime.observation.observe(Observe {
            world: world("A"),
            consumer: ConsumerId::Tile(name.into()),
            interest: Interest::Key("output".into()),
            deadline: Deadline(2),
            authority: Authority::Preview,
        });
    }
    runtime.unobserve(&world("A"), &ConsumerId::Tile("x".into()));
    let job = runtime.scheduler.dispatch().unwrap();
    assert_eq!(job.id, id);
    runtime.unobserve(&world("A"), &ConsumerId::Tile("y".into()));
    assert!(job.token.cancelled());
}

#[test]
fn hidden_folding_preserves_control_path_and_bounds_visibility_snapshot() {
    use FenceKind::*;
    let mut engine = ObservationEngine::default();
    for event in [
        put("count", 1, Delta::Reduce(3)),
        put("count", 2, Delta::Reduce(4)),
        put("tool", 3, Delta::Replace("pending".into())),
        put("tool", 4, Delta::Replace("done".into())),
        put("text", 5, Delta::Append("hi".into())),
        put("text", 6, Delta::Append("🌍!".into())),
    ] {
        assert!(engine.put(event).unwrap().is_empty());
    }
    for kind in [
        Approval,
        Write,
        Completion,
        Done,
        SideEffect,
        Notification,
        QueueDispatch,
        PrDetect,
        BotReply,
        UnreadMark,
        Promotion,
        Seal,
    ] {
        let f = fence("A", kind);
        let out = engine.fence(f.clone(), 0, 0);
        assert_eq!(out.fence, f);
        assert!(out.catch_up.is_none());
    }
    let window = engine
        .fence(fence("A", VisibilityFlip), 3, 100)
        .catch_up
        .unwrap();
    assert!(!window.truncated);
    assert_eq!(
        window
            .rows
            .iter()
            .map(|r| r.delta.clone())
            .collect::<Vec<_>>(),
        vec![
            Delta::Reduce(7),
            Delta::Replace("done".into()),
            Delta::Replace("hi🌍!".into())
        ]
    );
    let clipped = engine.window(&world("A"), 1, 8);
    assert!(clipped.truncated);
    assert_eq!(clipped.rows[0].delta, Delta::Replace("!".into()));
    let remote = ConsumerId::Remote("R".into());
    engine.observe(Observe {
        world: world("A"),
        consumer: remote.clone(),
        interest: Interest::Key("text".into()),
        deadline: Deadline(1),
        authority: Authority::Authoritative,
    });
    assert_eq!(
        engine
            .put(put("text", 7, Delta::Append("x".into())))
            .unwrap(),
        vec![remote]
    );
    assert!(engine
        .put(put("tool", 8, Delta::Replace("x".into())))
        .unwrap()
        .is_empty());
}

#[test]
fn sparse_overlap_preserves_landed_edits_and_retires_worlds() {
    use IntentKind::*;
    let mut lattice = InterferenceLattice::default();
    let (a, b, c) = (world("a"), world("b"), world("c"));
    lattice.record(&a, "x", PendingWrite);
    lattice.record(&b, "x", LandedEdit);
    lattice.record(&b, "x", PendingWrite);
    lattice.record(&c, "y", PendingWrite);
    lattice.record(&c, "z", LandedEdit);
    assert_eq!(
        lattice.overlaps(&a, ["x", "y"]).collect::<Vec<_>>(),
        vec![("x", &b, LandedEdit), ("y", &c, PendingWrite)]
    );
    lattice.retire(&c);
    assert_eq!(lattice.overlaps(&a, ["x", "y", "z"]).count(), 1);
}

#[test]
fn lmrs_matches_frontend_v1_golden_for_every_opcode() {
    let message_id = 0xfedcba9876543210;
    let segment = RenderSegment {
        strings: vec!["π".into(), "a.ts".into()],
        ops: vec![
            Op::OpenAllowedTag(0),
            Op::Text(0),
            Op::Close,
            Op::CodeTokens(0, 1),
            Op::LinkCandidate(0, 1, 1),
            Op::ToolSummary {
                tool_name: 1,
                status: 0,
                summary: 1,
                output_bytes: 256,
                message_id,
            },
            Op::MathPlaceholder(1, false),
            Op::DeferredBody {
                message_id,
                byte_len: 257,
                preview: 0,
            },
            Op::TurnBoundary(1, 0),
        ],
    };
    let bytes = segment.encode().unwrap();
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    // Shared fixture with tests/loom-frontend.test.mjs, independent of decode().
    assert_eq!(
        hex,
        concat!(
            "4c4d5253010000000200000009000000",
            "02000000cf8004000000612e7473",
            "0100",
            "0200000000",
            "03",
            "040000000001000000",
            "05000000000100000001",
            "06010000000000000001000000000100001032547698badcfe",
            "070100000000",
            "081032547698badcfe0101000000000000",
            "090100000000000000"
        )
    );
    assert_eq!(render_ir::decode(&bytes).unwrap(), segment);
    for n in 0..bytes.len() {
        assert!(render_ir::decode(&bytes[..n]).is_err());
    }
}

#[test]
fn markdown_compiles_blocks_inlines_code_and_inert_html() {
    let mut compiler = render_ir::Compiler::default();
    compiler.markdown("# Title\n**bold** *em* `code` ~~del~~\n- one\n- two\n1. ordered\n> quote\n---\n| A | B |\n| --- | --- |\n| 1 | 2 |\n```rust\n<x>\n```\n[web](https://example.org) [file](src/lib.rs)\n<img onerror=run()>").unwrap();
    compiler
        .tool_summary("shell", "done", "ok", 9000, 42)
        .unwrap();
    let result = compiler.finish().unwrap();
    let bytes = result.encode().unwrap();
    assert_eq!(render_ir::decode(&bytes).unwrap(), result);
    for tag in [0, 1, 2, 3, 5, 6, 7, 8, 9, 13, 15, 16, 17, 18, 19, 20, 21] {
        assert!(result.ops.contains(&Op::OpenAllowedTag(tag)), "tag {tag}");
    }
    assert!(result.ops.iter().any(|op|matches!(op,Op::CodeTokens(lang,body) if result.strings[*lang as usize]=="rust" && result.strings[*body as usize]=="<x>\n")));
    for kind in [0, 1] {
        assert!(result
            .ops
            .iter()
            .any(|op| matches!(op,Op::LinkCandidate(_,_,k) if *k==kind)));
    }
    assert!(matches!(
        result.ops.last(),
        Some(Op::ToolSummary {
            message_id: 42,
            output_bytes: 9000,
            ..
        })
    ));
    assert!(result
        .ops
        .iter()
        .any(|op| matches!(op, Op::Text(i) if result.strings[*i as usize]=="<img onerror=run()>")));
}

#[test]
fn lmrs_rejects_malformed_frames_before_rendering() {
    let bytes = render_ir::compile("π").unwrap();
    for offset in [0, 4, 6, 8, 12, 19, 20, 22, 23, 25, 29] {
        let mut bad = bytes.clone();
        bad[offset] = 255;
        assert!(render_ir::decode(&bad).is_err(), "offset {offset}");
    }
    let mut trailing = bytes;
    trailing.push(0);
    assert!(render_ir::decode(&trailing).is_err());
    for n in [64, 65] {
        let mut ops = vec![Op::OpenAllowedTag(22); n];
        ops.extend(vec![Op::Close; n]);
        let segment = RenderSegment {
            strings: vec![],
            ops,
        };
        assert_eq!(segment.encode().is_ok(), n == 64);
    }
    for op in [Op::OpenAllowedTag(1), Op::Close, Op::Text(0)] {
        assert!(RenderSegment {
            strings: vec![],
            ops: vec![op]
        }
        .encode()
        .is_err());
    }
}

#[test]
fn markdown_compilation_limits_total_input_bytes_and_emitted_ops() {
    // Separate paragraphs keep every individual string below MAX_STRING.
    let mut input = format!("{}\n\n{}", "a".repeat(524_286), "π".repeat(262_144));
    assert_eq!(input.len(), 1_048_576);
    assert!(render_ir::compile(&input).is_ok());
    input.push('x');
    assert_eq!(render_ir::compile(&input), Err("markdown input too large"));

    // Each horizontal rule emits exactly an open and a close.
    let mut rules = "---\n".repeat(50_000);
    assert!(render_ir::compile(&rules).is_ok());
    rules.push_str("---");
    assert_eq!(render_ir::compile(&rules), Err("too many operations"));
}

#[test]
fn unterminated_links_stay_literal_without_swallowing_other_markup() {
    let malformed = "[x](".repeat(16_384);
    assert_eq!(malformed.len(), 64 * 1024);
    let bytes = render_ir::compile(&format!("{malformed}**bold**")).unwrap();
    let segment = render_ir::decode(&bytes).unwrap();
    assert_eq!(segment.strings, [malformed, "bold".into()]);
    assert_eq!(
        segment.ops,
        [
            Op::OpenAllowedTag(0),
            Op::Text(0),
            Op::OpenAllowedTag(1),
            Op::Text(1),
            Op::Close,
            Op::Close
        ]
    );
}

#[test]
fn links_reject_scripts_controls_and_encoded_path_escapes() {
    for target in [
        "javascript:alert(1)",
        "JaVaScript:x",
        "data:text/html,x",
        "vbscript:x",
        "mailto:a%0db",
        "https://a\nx",
        "../a",
        "a/%2e%2e/b",
        "%252e%252e/b",
        "//host",
        "javascript%3ax",
        "x\\..\\y",
        "file:///tmp",
    ] {
        for kind in [0, 1] {
            let segment = RenderSegment {
                strings: vec![target.into()],
                ops: vec![Op::LinkCandidate(0, 0, kind)],
            };
            assert!(segment.encode().is_err(), "{target}");
        }
        if !target.contains('\n') {
            assert!(
                render_ir::compile(&format!("[x]({target})")).is_err(),
                "{target}"
            );
        }
    }
    let mut forged = render_ir::compile("[x](src/file.rs)").unwrap();
    let index = forged
        .windows(11)
        .position(|s| s == b"src/file.rs")
        .unwrap();
    forged[index..index + 11].copy_from_slice(b"vbscript:xx");
    assert!(render_ir::decode(&forged).is_err());
}

fn key(tool: &str) -> ExecutionKey {
    ExecutionKey {
        environment: "dev".into(),
        toolchain: tool.into(),
    }
}

#[test]
fn slot_leases_are_exclusive_sticky_lru_and_recycled() {
    let scratch = Scratch::new();
    let pool = SlotPool::new(&scratch.0.join("pool"), 2).unwrap();
    let lease = |name: &str, tool: &str| pool.lease(name, key(tool)).unwrap().unwrap();
    let mut a = lease("a", "v1");
    let mut b = lease("b", "v1");
    let pa = a.path().to_owned();
    let pb = b.path().to_owned();
    assert_ne!(pa, pb);
    assert!(pool.lease("a", key("v1")).unwrap().is_none());
    a.materialize(&[Change::Write("cached", b"a")]).unwrap();
    b.materialize(&[Change::Write("cached", b"b")]).unwrap();
    b.release_clean();
    a.release_clean();
    let a = lease("a", "v1");
    assert_eq!(a.path(), pa);
    assert!(!a.needs_baseline);
    a.release_clean();
    let c = lease("c", "v1");
    assert_eq!(c.path(), pb);
    assert!(!pb.join("cached").exists());
    fs::write(pb.join("poison"), b"?").unwrap();
    drop(c);
    let a = lease("a", "v2");
    assert!(a.needs_baseline && !pa.join("cached").exists());
    let c = lease("c", "v1");
    assert!(c.needs_baseline && !pb.join("poison").exists());
}

#[test]
fn slot_delta_writes_fresh_mtimes_and_preserves_untouched_files() {
    let scratch = Scratch::new();
    let pool = SlotPool::new(&scratch.0.join("pool"), 1).unwrap();
    let mut lease = pool.lease("a", key("v1")).unwrap().unwrap();
    lease
        .materialize(&[
            Change::Write("src/a", b"a"),
            Change::Write("b", b"b"),
            Change::Write("c", b"c"),
            Change::Write("keep", b"k"),
        ])
        .unwrap();
    let root = lease.path().to_owned();
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    for path in ["src/a", "b", "keep"] {
        fs::File::options()
            .write(true)
            .open(root.join(path))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    lease
        .materialize(&[
            Change::Write("src/a", b"new"),
            Change::Rename {
                from: "b",
                to: "src/b",
                bytes: b"b",
            },
            Change::Delete("c"),
        ])
        .unwrap();
    let modified = |path: &str| fs::metadata(root.join(path)).unwrap().modified().unwrap();
    assert!(modified("src/a") > old && modified("src/b") > old);
    assert_eq!(modified("keep"), old);
    assert_eq!(fs::read(root.join("src/a")).unwrap(), b"new");
    assert_eq!(fs::read(root.join("src/b")).unwrap(), b"b");
    assert!(!root.join("b").exists() && !root.join("c").exists());
    assert!(lease
        .materialize(&[Change::Write("../escape", b"x")])
        .is_err());
    assert!(!root.parent().unwrap().join("escape").exists());
}

#[cfg(unix)]
#[test]
fn slot_writes_never_follow_symlinks_or_truncate_hardlinks() {
    let scratch = Scratch::new();
    let pool = SlotPool::new(&scratch.0.join("pool"), 1).unwrap();
    let mut lease = pool.lease("a", key("v1")).unwrap().unwrap();
    let outside = scratch.0.join("outside");
    fs::write(&outside, b"original").unwrap();
    fs::hard_link(&outside, lease.path().join("hard")).unwrap();
    lease.materialize(&[Change::Write("hard", b"x")]).unwrap();
    std::os::unix::fs::symlink(&scratch.0, lease.path().join("link")).unwrap();
    assert!(lease
        .materialize(&[Change::Write("link/outside", b"x")])
        .is_err());
    assert_eq!(fs::read(outside).unwrap(), b"original");
}

#[test]
fn cold_fts5_ranks_summaries_and_cascades_session_delete() {
    use Summary::*;
    let scratch = Scratch::new();
    let mut cold = ColdStrata::open(&scratch.0).unwrap();
    let payload = vec![42; 131_073];
    assert!(cold
        .seal(&fence("z", FenceKind::Completion), &payload, &[])
        .is_err());
    cold.seal(
        &fence("z", FenceKind::Seal),
        &payload,
        &[
            User("panda panda panda"),
            Assistant("café"),
            Worker("bamboo"),
            ToolOutput("secret"),
        ],
    )
    .unwrap();
    cold.seal(
        &fence("a", FenceKind::Seal),
        b"",
        &[Worker("panda other words in this longer summary")],
    )
    .unwrap();
    assert!(cold
        .seal(&fence("z", FenceKind::Seal), b"overwrite", &[])
        .is_err());
    assert_eq!(cold.search("pan", 5).unwrap(), ["z", "a"]);
    for query in ["cafe", "bam"] {
        assert_eq!(cold.search(query, 1).unwrap(), ["z"]);
    }
    assert!(cold.search("secret", 5).unwrap().is_empty());
    assert_eq!(cold.load("z").unwrap(), payload);
    assert!(cold.load("a").unwrap().is_empty());
    let db = rusqlite::Connection::open(scratch.0.join("kingcode-cold.sqlite3")).unwrap();
    let count = |sql| db.query_row::<i64, _, _>(sql, [], |r| r.get(0)).unwrap();
    assert_eq!(count("SELECT sqlite_compileoption_used('ENABLE_FTS5')"), 1);
    assert_eq!(count("SELECT count(*) FROM cold_segments"), 3);
    assert_eq!(count("SELECT count(summary) FROM cold_fts"), 0);
    assert!(cold.delete("z").unwrap());
    assert!(!cold.delete("z").unwrap());
    assert!(cold.load("z").is_err());
    assert_eq!(cold.search("panda", 10).unwrap(), ["a"]);
    assert_eq!(count("SELECT count(*) FROM cold_segments"), 0);
    assert_eq!(count("SELECT count(*) FROM cold_fts"), 1);
}

#[test]
fn cold_delete_purges_terms_from_fts_blocks() {
    let scratch = Scratch::new();
    let token = "uniqueerasableterm";
    let matching_blocks = || {
        let db = rusqlite::Connection::open(scratch.0.join("kingcode-cold.sqlite3")).unwrap();
        db.query_row(
            "SELECT count(*) FROM cold_fts_data WHERE instr(block, ?1) > 0",
            [token.as_bytes()],
            |row| row.get::<_, i64>(0),
        ).unwrap()
    };
    let mut cold = ColdStrata::open(&scratch.0).unwrap();
    cold.seal(&fence("z", FenceKind::Seal), b"raw", &[Summary::User(token)]).unwrap();
    assert!(matching_blocks() > 0);
    assert!(cold.delete("z").unwrap());
    drop(cold);
    assert_eq!(matching_blocks(), 0);
}

#[test]
fn cold_detects_truncation_and_missing_slabs() {
    let scratch = Scratch::new();
    let mut cold = ColdStrata::open(&scratch.0).unwrap();
    cold.seal(&fence("s", FenceKind::Seal), &vec![17; 65537], &[])
        .unwrap();
    let db = rusqlite::Connection::open(scratch.0.join("kingcode-cold.sqlite3")).unwrap();
    db.execute(
        "UPDATE cold_segments SET payload=substr(payload,1,length(payload)-1) WHERE seq=1",
        [],
    )
    .unwrap();
    assert!(cold.load("s").is_err());
    db.execute("DELETE FROM cold_segments WHERE seq=1", [])
        .unwrap();
    assert!(cold.load("s").is_err());
}

#[test]
fn shared_prerequisites_survive_until_last_observer_leaves() {
    let mut scheduler = Scheduler::default();
    for query in ["input", "x", "y", "write"] {
        let mut task = derive(query);
        if query == "input" {
            task.dependencies.clear();
        }
        if query == "write" {
            task.effect = EffectClass::Mutating;
            task.dependencies.clear();
        }
        scheduler
            .schedule(
                task,
                Direction::Demand,
                AttentionTier::VisibleThread,
                Deadline(1),
                1,
            )
            .unwrap();
    }
    assert_eq!(scheduler.erase_demand(&world("A"), |q| q == "y"), 1);
    let running = scheduler.dispatch().unwrap();
    assert_eq!(running.task.query, "input");
    assert_eq!(scheduler.erase_demand(&world("A"), |_| false), 2);
    assert!(running.token.cancelled());
    assert_eq!(scheduler.dispatch().unwrap().task.query, "write");
}

#[test]
fn invalidation_keeps_pure_verification_work_alive_without_ui_demand() {
    let scratch = Scratch::new();
    let mut runtime = LoomRuntime::<Vec<u8>>::new(&scratch.0.join("slots"), 1).unwrap();
    let lease = runtime.slots.lease("verifier", key("v1")).unwrap().unwrap();
    let mut task = derive("constant");
    task.effect = EffectClass::Pure;
    let observer = Observe {
        world: task.world.clone(),
        consumer: ConsumerId::Verifier("check".into()),
        interest: Interest::Key(task.query.clone()),
        deadline: Deadline(1),
        authority: Authority::Authoritative,
    };
    let id = runtime
        .scheduler
        .schedule(
            task.clone(),
            Direction::Invalidation,
            AttentionTier::WriteFenceWorker,
            observer.deadline,
            1,
        )
        .unwrap();
    runtime.observation.observe(observer.clone());
    let removed = runtime
        .observation
        .remove(&observer.world, &observer.consumer)
        .unwrap();
    assert_eq!(removed.authority, Authority::Authoritative);
    assert_eq!(runtime.scheduler.erase_demand(&task.world, |_| false), 0);
    assert_eq!(runtime.scheduler.dispatch().unwrap().id, id);
    let source = Snapshot::default();
    runtime
        .witnesses
        .certify(&task, &source, |_| vec![42])
        .unwrap();
    assert!(runtime.scheduler.finish(id, true));
    assert_eq!(runtime.witnesses.reuse(&task, &source).unwrap(), &[42]);
    lease.release_clean();
}
