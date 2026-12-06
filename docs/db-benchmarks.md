# Database benchmarks

**Release evidence from InstaBox.** Sections 10, 11 and 13 cover the 0.3.172 candidate on InstaBox macOS 26.6.2 arm64 (12 vCPU). Sections 1–9 and 12 record earlier measurements from a shared Mac.

The SQLite fixture models a mature workspace with 20 projects, 665 sessions, about 25,000 messages, and teams, subagents, turn changes, bots, schedules, a moodboard and a Connect mirror. The [test-only harness](../src-tauri/src/storage_bench.rs) and its [seeded fixture](../src-tauri/src/storage_bench/fixture.rs) run against real file-backed databases.

> **Measurement note.** Measured on 2026-12-01 on a shared Apple M4 Max Mac (16 cores, 48 GiB, macOS 27.0.1) that other PandaCode workers were using at the same time. AFTER is commit `20e428f5` (v0.3.168) plus its uncommitted working tree, pinned as Git tree `d15b6726b2ef835c586529eadd7fa0777755b0bf` (the historical candidate tree when the A/B ran, then numbered 0.3.169 with its version files bumped to match); its test binary is `25e5c84db59a…`. BEFORE is `f7961a0a` (v0.3.129) with the checked-in baseline patches. The checked-in baseline patch does not apply to v0.3.154 (`e6de802e`, the parent of the storage work): its `lib.rs` hunk for the delete-project team check fails, so BEFORE stays at `f7961a0a` as in earlier runs. The 1-minute load across all 27 benchmark processes was 4.3–6.4, so small ratios are within noise; section 1 gives the controls and section 8 the load of every run. Section 9 repeats the A/B against `v0.3.165`. Section 10 times the first open of a 0.3.164-shaped database. Section 11 records the rollback and upgrade check with real older builds. Section 12 compares two earlier candidate trees. Section 13 records the release candidate's A/B comparisons on InstaBox. The raw logs, build records and binary hashes are in [`db-benchmarks-data/`](db-benchmarks-data/).

PandaCode keeps `PRAGMA user_version = 37`. Since 0.3.156 it installs the version 38 indexes and trackers additively on open (`schema_v38::upgrade_v38`, then `repair_v38_objects` on every writable open), with `PRAGMA temp_store = FILE` during DDL so index sorts can spill to disk. "Version 38" and "v38" below name those objects and settings, not a schema version bump.

## How to run

Run benchmarks on InstaBox, one process at a time to avoid overlapping disk I/O. Replaying the report below only reads archived logs.

```sh
# The 54 paired cases.
CARGO_INCREMENTAL=0 cargo test --manifest-path src-tauri/Cargo.toml --profile fast-release --lib storage_bench::db_bench_all -- --ignored --exact --nocapture --test-threads=1

# The one-time migration at two scales. Alternate 1x_first and 2x_first across invocations.
PANDACODE_BENCH_MIGRATION_ORDER=1x_first CARGO_INCREMENTAL=0 cargo test --manifest-path src-tauri/Cargo.toml --profile fast-release --lib storage_bench::db_bench_migration -- --ignored --exact --nocapture --test-threads=1
```

Each invocation prints a table and one JSON line per case. JSON timings are in milliseconds rounded to six fractional digits. Destructive workloads get a fresh copy per sample. Fast lookup workloads batch consecutive calls and report per-call time. Set `PANDACODE_STORAGE_BENCH_EXPORT=<file>` to retain the pristine fixture for `sqlite3` inspection.

Rebuild the v0.3.129 baseline using the checked-in harness, fixture and compatibility patch. Set `baseline_dir` to an absolute path for a detached worktree. [Baseline patch](../scripts/db-bench-baseline.patch) · [Connection settings patch](../scripts/db-bench-settings.patch)

```sh
git worktree add --detach "$baseline_dir" f7961a0a
mkdir -p "$baseline_dir/src-tauri/src/storage_bench"
cp src-tauri/src/storage_bench.rs "$baseline_dir/src-tauri/src/"
cp src-tauri/src/storage_bench/fixture.rs "$baseline_dir/src-tauri/src/storage_bench/"
git -C "$baseline_dir" apply "$PWD/scripts/db-bench-baseline.patch"

export CARGO_TARGET_DIR="$PWD/src-tauri/target" CARGO_INCREMENTAL=0
(cd "$baseline_dir" && cargo test --manifest-path src-tauri/Cargo.toml --profile fast-release --lib --no-run --message-format=json)
```

Copy the `pandacode_lib` test executable named in Cargo's JSON output to the artifact directory as `before_bin`. For the historical settings ablation, apply `git -C "$baseline_dir" apply "$PWD/scripts/db-bench-settings.patch"` and repeat the build in the detached worktree. Archive that executable as `before_settings_bin`. Build from the current checkout last and archive its executable as `after_bin`. Run `db_bench_all` from the archived executables in the schedules below and `db_bench_migration` from AFTER in alternating order. A tagged release that already ships the harness (v0.3.156 and later) builds as BEFORE without patches.

For the InstaBox release run, build the candidate, v0.3.165 and v0.3.171 without probe edits. The [run scripts](db-benchmarks-data/instabox-runner/) record the six randomized rounds and run the separate first-open and rollback probes. Each round runs an adjacent candidate/baseline pair for each baseline, for 12 invocations per comparison. Build every binary before starting the measurements.

To replay the comparison to stdout without writing files, run the analysis script:

```sh
python3 scripts/db-bench-compare.py <artifact-dir>
```

This file is generated. Regenerate it from the archived text logs with:

```sh
python3 scripts/db-bench-compare.py docs/db-benchmarks-data/baseline-f7961a0a --secondary docs/db-benchmarks-data/baseline-v0.3.165 --first-open docs/db-benchmarks-data/first-open-cold --first-open docs/db-benchmarks-data/first-open-warm --rollback docs/db-benchmarks-data/rollback --delta docs/db-benchmarks-data/delta-d15b6726 --recheck docs/db-benchmarks-data/recheck-v0.3.129 --recheck docs/db-benchmarks-data/recheck-v0.3.165 --recheck docs/db-benchmarks-data/recheck-v0.3.171 --prior docs/db-benchmarks-data/r9-2026-12-01/baseline-f7961a0a --prior docs/db-benchmarks-data/r9-2026-12-01/baseline-v0.3.165 --earlier docs/db-benchmarks-data/earlier/2026-11-26.txt --write-doc docs/db-benchmarks.md
```

Replay reads the pinned `BEFORE_REV` from `before_build.txt`. Use `--before-rev` to supply a missing revision or verify the recorded one. `prepare_cached_sites.txt` supplies the call-site counts when present, so replay produces the same stdout without a Git checkout even after `HEAD` advances. When the `*_bin` executables are not archived (as in `docs/db-benchmarks-data/`), `binaries.sha256` supplies their hashes, which must still match the build records. Because the binaries themselves are not archived, a replay (and `tests/db-benchmarks-doc.test.mjs`) proves that this file matches the archived logs, not that the logs came from the recorded builds.

Use `--write-doc docs/db-benchmarks.md` to save Markdown, `--write-inventory <path>` to save the call-site inventory, and `--repo <path>` to select the source checkout for the inventory. `--secondary <dir>` adds an A/B-only comparison against a second baseline (`before_bin`/`after_bin`, 12 logs and `run_all.out`), `--first-open <dir>` the first-open timing, `--rollback <dir>` the rollback check and `--delta <dir>` the paired check of the A/B's tree against the final tree (with `delta.txt`, and `final.txt` when the release tree was pinned after that check), and `--recheck <dir>` (repeatable, with `--delta`) an A/B-only run against a baseline, whose `recheck.txt` names the cases on a changed path. `RECHECK_TREE=` and `RECHECK_SUBTREE=` pin the archived A/B recheck when its build and the candidate pin are different. With `--delta`, the script recomputes the working tree's src-tauri subtree when Git and a measured release pin are available. `--check-src-tauri` requires a pin and a matching subtree. `PANDACODE_CHECK_PINS=1 node --test tests/release-notes-pins.test.mjs` checks that match when the release pin is available. Checks that need older Git objects skip in a shallow clone. The pinned trees that were never committed can be rebuilt from the patches in [`db-benchmarks-data/trees/`](db-benchmarks-data/trees/README.md). The [analysis script](../scripts/db-bench-compare.py) expects the three archived `*_bin` files (or their hashes), their `*_build.txt` records, `binaries.sha256`, `run_all.out` and the 27 historical primary run logs with their metadata headers and exit footers. Runs are named `b1.txt` through `b6.txt` and `a1.txt` through `a6.txt` for A/B, `ablation_b1.txt` through `ablation_b3.txt` (and the corresponding `p` and `a` files) for ablation, and `m1.txt` through `m6.txt` for migration. An optional `schedule.txt` records a randomized `AB_ORDER` and `ABLATION_ORDER` with its `SEED` and `METHOD`, and an optional `host.txt` records the host.
Optional `benchmark_build_overlap.log` and `migration_build_overlap.log` files record observed overlap with a build from another checkout.

The first line of each log records `RUN`, `SLOT` and one of `SIDE`, `CONFIG` or `ORDER`. Additional lines record `BIN_SHA256`, `CMD`, `START_UTC`, `START_LOAD`, `EXIT`, `END_UTC` and `END_LOAD`. Use timestamps in `YYYY-MM-DDTHH:MM:SSZ` format and 1/5/15-minute load averages. The runner transcript records each run ID and `EXIT` in sequence.

## How the numbers were made

- B (BEFORE) uses commit `f7961a0a` (v0.3.129) and its version 37 storage. The detached harness exposes the equivalent entry points and shares AFTER's fixture, case order, notes, batching, warm-ups and sample counts.
- P (BEFORE with v38 settings) changes only the four settings in `Store::open` described in section 6.
- A (AFTER) uses commit `20e428f5` (v0.3.168) plus its uncommitted working tree, pinned as Git tree `d15b6726b2ef835c586529eadd7fa0777755b0bf` (the historical candidate tree when the A/B ran, then numbered 0.3.169 with its version files bumped to match). All test binaries use `fast-release` with `CARGO_INCREMENTAL=0`. The 27 invocations ran sequentially on one shared host.

## Results

| Binary | SHA-256 |
|---|---|
| B | `f997c7133eaedf92e622cb3d660d7b09a71d0b96598f5cd9728315e7aaeb7918` |
| P | `f52564cfeacb8fa05d5ab94595075aa1b3a5f2312325bb2b0c2625f035ef7811` |
| A | `25e5c84db59a2dc02f0e47b66f4587ebf8603991198fe98d39b0210ad1b124ba` |

The A/B order was B1 A1 B2 A2 B3 A3 B4 A4 B5 A5 B6 A6. The BEFORE slots sum to 36 and the AFTER slots to 42. The unit of analysis is each process's p50 for the case. Ratios use BEFORE/AFTER, so > 1× means faster on AFTER. The ratio of minima shows the timing floor.

- `perm p` is the two-sided exact mean-log difference test over all 924 assignments. `FDR q` applies Benjamini–Hochberg to the 54 permutation p-values.
- `rank p` is the two-sided exact Mann–Whitney rank-sum test over those same assignments, using midranks for ties. The classification uses the primary FDR q.
- All 12 A/B and 9 ablation processes exited 0 with identical case names, notes, order and n. All 27 recorded hashes match the three distinct binaries. Sections 7 and 8 record the migration outcomes.

### 1. Host load and controls

The 16-core host was moderately loaded. The 1-minute load across A/B starts and ends was 4.6–6.4. Median start load was 5.8 on BEFORE and 5.5 on AFTER. The order of each adjacent pair was drawn at random (Python random.Random(secrets.randbits(64)): coin flip per adjacent A/B pair; random symbol and row permutation of a cyclic 3×3 Latin square, seed `0xb74f13158436ee6d`), so the six-pair sign-flip test is a randomization test of the run order actually used. The 924-way permutation p- and q-values additionally assume exchangeability across all 12 slots, including drift between pairs.

The controls bypass `Store::open` and use fixed settings. `control_pk_lookup_500` makes 500 primary-key lookups against each binary's fixture database, so the control still sees the schema. `control_write_50` makes 50 autocommit 2 KiB WAL writes to a separate database. The analysis uses the observed timings directly.

- `control_pk_lookup_500` p50 by run in ms. BEFORE 0.489, 0.514, 0.505, 0.509, 0.482, 0.507. AFTER 0.516, 0.512, 0.512, 0.506, 0.512, 0.512. Median ratio 0.99×, perm p 0.0584, rank p 0.0931, FDR q 0.0619.
- `control_write_50` p50 by run in ms. BEFORE 0.405, 0.462, 0.420, 0.420, 0.417, 0.451. AFTER 0.459, 0.415, 0.428, 0.440, 0.425, 0.434. Median ratio 0.97×, perm p 0.6818, rank p 0.5887, FDR q 0.6947.

### 2. Summary

- **Wins** — 45 (43 clear, 2 small).
- **Slowdowns** — 5 (4 trade-offs, 1 small). `remote_mirror_ops/save_subagents_5`, `remote_mirror_ops/save_subagents_5_changing`, `delete_project_cascade`, `architect_team_save`, `bots_log_and_shared_channels/activity_page`.
- **Neutral** — 4 (0 met nominal p ≤ 0.05 with q > 0.05).

**Every slowdown in every recorded run.** The table lists each case that was FDR-significantly slower on AFTER (trade-off or small slowdown) in the run named on the left. Ratios are BEFORE/AFTER medians of per-process p50, so < 1× is slower on AFTER.

| Run | Case | B median ms | A median ms | B/A | FDR q | pair q | Class |
|---|---|---:|---:|---:|---:|---:|---|
| 2026-12-01 (this report): v0.3.129 → AFTER tree `d15b6726`, 1-min load 4.6–6.4 | `bots_log_and_shared_channels/activity_page` | 0.02696 | 0.02763 | 0.98× | 0.0234 | 0.0338 | small slowdown |
| 2026-12-01 (this report): v0.3.129 → AFTER tree `d15b6726`, 1-min load 4.6–6.4 | `remote_mirror_ops/save_subagents_5` | 0.117 | 0.163 | 0.72× | 0.0024 | 0.0338 | trade-off |
| 2026-12-01 (this report): v0.3.129 → AFTER tree `d15b6726`, 1-min load 4.6–6.4 | `remote_mirror_ops/save_subagents_5_changing` | 0.153 | 0.217 | 0.71× | 0.0024 | 0.0338 | trade-off |
| 2026-12-01 (this report): v0.3.129 → AFTER tree `d15b6726`, 1-min load 4.6–6.4 | `delete_project_cascade` | 62.706 | 82.793 | 0.76× | 0.0024 | 0.0338 | trade-off |
| 2026-12-01 (this report): v0.3.129 → AFTER tree `d15b6726`, 1-min load 4.6–6.4 | `architect_team_save` | 0.08035 | 0.09252 | 0.87× | 0.0024 | 0.0338 | trade-off |
| 2026-12-01 (this report): v0.3.165 → AFTER tree `d15b6726`, 1-min load 4.3–5.4 | none | — | — | — | — | — | — |
| 2026-12-03 (this report): v0.3.129 → AFTER tree `b99ddcf8`, 1-min load 1.5–5.3 | `thread_open_subagent_rows` | 0.548 | 0.727 | 0.75× | 0.0024 | 0.0338 | trade-off |
| 2026-12-03 (this report): v0.3.129 → AFTER tree `b99ddcf8`, 1-min load 1.5–5.3 | `bots_log_and_shared_channels/activity_page` | 0.02079 | 0.02154 | 0.97× | 0.0024 | 0.0338 | small slowdown |
| 2026-12-03 (this report): v0.3.129 → AFTER tree `b99ddcf8`, 1-min load 1.5–5.3 | `remote_mirror_ops/save_subagents_5` | 0.113 | 0.140 | 0.81× | 0.0024 | 0.0338 | trade-off |
| 2026-12-03 (this report): v0.3.129 → AFTER tree `b99ddcf8`, 1-min load 1.5–5.3 | `remote_mirror_ops/save_subagents_5_changing` | 0.180 | 0.205 | 0.88× | 0.0024 | 0.0338 | trade-off |
| 2026-12-03 (this report): v0.3.129 → AFTER tree `b99ddcf8`, 1-min load 1.5–5.3 | `delete_project_cascade` | 71.534 | 88.442 | 0.81× | 0.0024 | 0.0338 | trade-off |
| 2026-12-03 (this report): v0.3.129 → AFTER tree `b99ddcf8`, 1-min load 1.5–5.3 | `architect_team_save` | 0.06475 | 0.07810 | 0.83× | 0.0024 | 0.0338 | trade-off |
| 2026-12-03 (this report): v0.3.165 → AFTER tree `b99ddcf8`, 1-min load 1.5–6.5 | `startup_open_recovery` | 10.530 | 39.548 | 0.27× | 0.0195 | 0.1688 | trade-off |
| 2026-12-03 (this report): v0.3.165 → AFTER tree `b99ddcf8`, 1-min load 1.5–6.5 | `startup_open_reopen` | 0.820 | 2.513 | 0.33× | 0.0195 | 0.1688 | trade-off |
| 2026-12-03 (this report): v0.3.165 → AFTER tree `b99ddcf8`, 1-min load 1.5–6.5 | `sidebar_sessions` | 0.564 | 0.578 | 0.98× | 0.0195 | 0.1688 | small slowdown |
| 2026-12-03 (this report): v0.3.165 → AFTER tree `b99ddcf8`, 1-min load 1.5–6.5 | `agents_dock_snapshot` | 0.678 | 0.689 | 0.98× | 0.0195 | 0.1688 | small slowdown |
| 2026-12-03 (this report): v0.3.165 → AFTER tree `b99ddcf8`, 1-min load 1.5–6.5 | `thread_open_subagent_rows` | 0.261 | 0.724 | 0.36× | 0.0195 | 0.1688 | trade-off |
| 2026-12-03 (this report): v0.3.171 → AFTER tree `b99ddcf8`, 1-min load 1.6–7.3 | `startup_open_recovery` | 10.320 | 37.722 | 0.27× | 0.0167 | 0.1298 | trade-off |
| 2026-12-03 (this report): v0.3.171 → AFTER tree `b99ddcf8`, 1-min load 1.6–7.3 | `startup_open_reopen` | 0.854 | 2.516 | 0.34× | 0.0167 | 0.1298 | trade-off |
| 2026-12-03 (this report): v0.3.171 → AFTER tree `b99ddcf8`, 1-min load 1.6–7.3 | `sidebar_sessions` | 0.562 | 0.587 | 0.96× | 0.0167 | 0.1298 | small slowdown |
| 2026-12-03 (this report): v0.3.171 → AFTER tree `b99ddcf8`, 1-min load 1.6–7.3 | `sidebar_sessions_and_reconcile` | 0.577 | 0.611 | 0.95× | 0.0167 | 0.1298 | small slowdown |
| 2026-12-03 (this report): v0.3.171 → AFTER tree `b99ddcf8`, 1-min load 1.6–7.3 | `agents_dock_snapshot` | 0.664 | 0.695 | 0.95× | 0.0167 | 0.1298 | small slowdown |
| 2026-12-03 (this report): v0.3.171 → AFTER tree `b99ddcf8`, 1-min load 1.6–7.3 | `thread_open_subagent_rows` | 0.262 | 0.722 | 0.36× | 0.0167 | 0.1298 | trade-off |
| 2026-12-03 (this report): v0.3.171 → AFTER tree `b99ddcf8`, 1-min load 1.6–7.3 | `prompt_activity_calendar` | 1.410 | 1.439 | 0.98× | 0.0292 | 0.1688 | small slowdown |
| 2026-12-03 (this report): v0.3.171 → AFTER tree `b99ddcf8`, 1-min load 1.6–7.3 | `reorder_sessions_500` | 0.859 | 0.884 | 0.97× | 0.0425 | 0.1688 | small slowdown |
| 2026-12-03 (this report): v0.3.171 → AFTER tree `b99ddcf8`, 1-min load 1.6–7.3 | `turn_changes_persist_merged_team` | 1.148 | 1.250 | 0.92× | 0.0167 | 0.1298 | small slowdown |
| 2026-12-01 (earlier): v0.3.129 → AFTER tree `ab84904c`, 1-min load 38.7–81.7 | `remote_mirror_ops/save_subagents_5` | 0.151 | 0.246 | 0.61× | 0.0210 | 0.0804 | trade-off |
| 2026-12-01 (earlier): v0.3.129 → AFTER tree `ab84904c`, 1-min load 38.7–81.7 | `delete_moodboard_64_images` | 25.997 | 44.553 | 0.58× | 0.0069 | 0.0456 | trade-off |
| 2026-12-01 (earlier): v0.3.165 → AFTER tree `ab84904c`, 1-min load 25.6–45.4 | none | — | — | — | — | — | — |
| 2026-11-26 (earlier, transcribed): v0.3.129 → the v38 development tree, 1-min load 10.3–18.7 | `remote_mirror_ops/save_subagents_5` | 0.116 | 0.164 | 0.71× | 0.0024 | 0.0344 | trade-off |
| 2026-11-26 (earlier, transcribed): v0.3.129 → the v38 development tree, 1-min load 10.3–18.7 | `remote_mirror_ops/save_subagents_5_changing` | 0.154 | 0.223 | 0.69× | 0.0024 | 0.0344 | trade-off |
| 2026-11-26 (earlier, transcribed): v0.3.129 → the v38 development tree, 1-min load 10.3–18.7 | `delete_project_cascade` | 70.353 | 88.958 | 0.79× | 0.0024 | 0.0344 | trade-off |
| 2026-11-26 (earlier, transcribed): v0.3.129 → the v38 development tree, 1-min load 10.3–18.7 | `architect_team_save` | 0.08081 | 0.09215 | 0.88× | 0.0024 | 0.0344 | trade-off |

- 2026-12-01 (this report): v0.3.129 → AFTER tree `d15b6726`, 1-min load 4.6–6.4: medians at least 10% slower on AFTER without significance (neutral) — `delete_moodboard_64_images` (0.83×, q 0.2113).
- 2026-12-01 (this report): v0.3.165 → AFTER tree `d15b6726`, 1-min load 4.3–5.4: medians at least 10% slower on AFTER without significance (neutral) — none.
- 2026-12-03 (this report): v0.3.129 → AFTER tree `b99ddcf8`, 1-min load 1.5–5.3: medians at least 10% slower on AFTER without significance (neutral) — none.
- 2026-12-03 (this report): v0.3.165 → AFTER tree `b99ddcf8`, 1-min load 1.5–6.5: medians at least 10% slower on AFTER without significance (neutral) — none.
- 2026-12-03 (this report): v0.3.171 → AFTER tree `b99ddcf8`, 1-min load 1.6–7.3: medians at least 10% slower on AFTER without significance (neutral) — `turn_changes_persist_solo_history` (0.88×, q 0.1252).
- 2026-12-01 (earlier): v0.3.129 → AFTER tree `ab84904c`, 1-min load 38.7–81.7: medians at least 10% slower on AFTER without significance (neutral) — `sidebar_sessions` (0.65×, q 0.2211), `remote_mirror_ops/save_subagents_5_changing` (0.71×, q 0.2435), `delete_project_cascade` (0.72×, q 0.1195), `architect_team_save` (0.71×, q 0.0627).
- 2026-12-01 (earlier): v0.3.165 → AFTER tree `ab84904c`, 1-min load 25.6–45.4: medians at least 10% slower on AFTER without significance (neutral) — `startup_open_recovery` (0.83×, q 0.9805), `sidebar_sessions` (0.68×, q 0.9805), `sidebar_sessions_and_reconcile` (0.65×, q 0.9805), `single_session_lookup` (0.81×, q 0.9805), `thread_open_subagent_rows` (0.88×, q 0.9805), `search_tasks_project` (0.71×, q 0.9805), `search_tasks_project_miss` (0.79×, q 0.9805), `user_turns_count` (0.83×, q 0.9805), `imported_task_lookup` (0.86×, q 0.9805), `due_limit_resumes` (0.89×, q 0.9805), `update_link_states_20` (0.63×, q 0.9805), `reorder_sessions_500` (0.74×, q 0.9805), `architect_active_scan/scheduler_query` (0.74×, q 0.9805), `architect_active_scan/watchdog_reconcile` (0.73×, q 0.9805), `architect_active_scan/watchdog_stale_candidates` (0.71×, q 0.9805), `architect_active_scan/is_active_500` (0.81×, q 0.9805), `architect_active_scan/load_active` (0.89×, q 0.9805), `remote_mirror_ops/of` (0.76×, q 0.9805), `remote_mirror_ops/unfinished_cut_lookup` (0.84×, q 0.9805), `remote_mirror_ops/message_page` (0.56×, q 0.9805), `bots_log_and_shared_channels/failover_switches` (0.69×, q 0.9805), `bots_log_and_shared_channels/log_interleaved` (0.83×, q 0.9805), `bots_log_and_shared_channels/detail` (0.77×, q 0.9805), `streaming_tool_upserts_50` (0.74×, q 0.9805), `turn_end_finish_tools_and_subagents` (0.90×, q 0.9805), `turn_changes_persist_solo_history` (0.91×, q 0.9805), `remote_mirror_ops/store_page_10` (0.66×, q 0.9805), `remote_mirror_ops/save_subagents_5_changing` (0.90×, q 0.9805), `message_queue_ops` (0.87×, q 0.9805), `subagent_state_flush` (0.79×, q 0.9805), `architect_team_save` (0.83×, q 0.9805).
- 2026-11-26 (earlier, transcribed): v0.3.129 → the v38 development tree, 1-min load 10.3–18.7: only the significant slowdowns were transcribed.

Sources:

- 2026-12-01 (this report): v0.3.129 → AFTER tree `d15b6726`, 1-min load 4.6–6.4: this report's logs (section 3).
- 2026-12-01 (this report): v0.3.165 → AFTER tree `d15b6726`, 1-min load 4.3–5.4: this report's logs (section 9).
- 2026-12-03 (this report): v0.3.129 → AFTER tree `b99ddcf8`, 1-min load 1.5–5.3: this report's logs (section 13).
- 2026-12-03 (this report): v0.3.165 → AFTER tree `b99ddcf8`, 1-min load 1.5–6.5: this report's logs (section 13).
- 2026-12-03 (this report): v0.3.171 → AFTER tree `b99ddcf8`, 1-min load 1.6–7.3: this report's logs (section 13).
- 2026-12-01 (earlier): v0.3.129 → AFTER tree `ab84904c`, 1-min load 38.7–81.7: logs in [`db-benchmarks-data/r9-2026-12-01/baseline-f7961a0a/`](db-benchmarks-data/r9-2026-12-01/baseline-f7961a0a/).
- 2026-12-01 (earlier): v0.3.165 → AFTER tree `ab84904c`, 1-min load 25.6–45.4: logs in [`db-benchmarks-data/r9-2026-12-01/baseline-v0.3.165/`](db-benchmarks-data/r9-2026-12-01/baseline-v0.3.165/).
- 2026-11-26: Transcribed from the published report, `git show 6fe0c5c3:docs/db-benchmarks.md` (section 3). The raw 2026-11-26 logs were not archived and could not be found locally on 2026-12-01. [`db-benchmarks-data/earlier/2026-11-26.txt`](db-benchmarks-data/earlier/2026-11-26.txt).

**Order sensitivity (6 adjacent pairs).** The sign-flip test enumerates all 64 sign assignments on the six adjacent log ratios and adjusts over the same cases. Primary FDR-significant cases with pair q > 0.05 (0) — none. Primary non-significant cases with pair q ≤ 0.05 (0) — none. The paired analysis has fewer possible assignments and tests the effect within neighboring runs.

At q ≤ 0.05, a ratio ≥ 1.10× is a clear win and a ratio ≤ 1/1.10× is a trade-off. Significant ratios between those bounds are small wins above 1× and small slowdowns below 1×. Equal medians or q > 0.05 are neutral.

### 3. Full 54-case paired table

The 924-way permutation p- and q-values assume exchangeability across the 12 slots of the schedule. The pair p- and q-values come from sign flips within the six adjacent pairs and show how results change when the comparison is restricted to neighboring runs.

| Case | n | B median ms | B min..max ms | A median ms | A min..max ms | B/A median | B/A min | perm p | FDR q | rank p | pair p | pair q | Class |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `startup_open_recovery` | 15 | 37.881 | 36.628..40.275 | 9.418 | 8.732..10.152 | 4.02× | 4.19× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `startup_open_reopen` | 15 | 7.765 | 7.511..8.134 | 1.051 | 1.026..1.110 | 7.39× | 7.32× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `sidebar_sessions` | 30 | 0.762 | 0.746..0.820 | 0.707 | 0.674..0.736 | 1.08× | 1.11× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | small win |
| `sidebar_sessions_and_reconcile` | 30 | 2.986 | 2.974..3.102 | 0.727 | 0.693..0.768 | 4.11× | 4.29× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `agents_dock_snapshot` | 30 | 3.074 | 3.019..3.338 | 0.799 | 0.778..0.850 | 3.85× | 3.88× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `single_session_lookup` | 25 | 0.07141 | 0.07083..0.07309 | 0.00415 | 0.00408..0.00418 | 17.2× | 17.3× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `control_pk_lookup_500` | 30 | 0.506 | 0.482..0.514 | 0.512 | 0.506..0.516 | 0.99× | 0.95× | 0.0584 | 0.0619 | 0.0931 | 0.1562 | 0.1654 | neutral |
| `control_write_50` | 20 | 0.420 | 0.405..0.462 | 0.431 | 0.415..0.459 | 0.97× | 0.98× | 0.6818 | 0.6947 | 0.5887 | 0.7188 | 0.7188 | neutral |
| `thread_open_message_page` | 50 | 0.364 | 0.358..0.379 | 0.192 | 0.190..0.198 | 1.90× | 1.88× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `thread_open_subagent_rows` | 50 | 0.649 | 0.628..0.654 | 0.334 | 0.327..0.339 | 1.94× | 1.92× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `prompt_activity_calendar` | 20 | 12.837 | 12.604..13.403 | 1.743 | 1.703..1.759 | 7.36× | 7.40× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `search_tasks_project` | 20 | 1.093 | 1.073..1.235 | 0.538 | 0.529..0.617 | 2.03× | 2.03× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `search_tasks_project_miss` | 20 | 0.943 | 0.906..1.072 | 0.350 | 0.348..0.359 | 2.70× | 2.60× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `workspace_root_lookup` | 25 | 0.08457 | 0.08281..0.08718 | 0.01084 | 0.01068..0.01107 | 7.80× | 7.75× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `workspace_root_lock_hold` | 25 | 0.08501 | 0.08349..0.08969 | 0.00211 | 0.00206..0.00215 | 40.4× | 40.4× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `user_turns_count` | 25 | 0.04404 | 0.04342..0.04538 | 0.01016 | 0.01007..0.01029 | 4.33× | 4.31× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `imported_task_lookup` | 25 | 0.03219 | 0.03198..0.03386 | 0.00103 | 0.00100..0.00106 | 31.3× | 31.9× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `due_limit_resumes` | 25 | 0.04671 | 0.04634..0.04819 | 0.00559 | 0.00548..0.00577 | 8.35× | 8.46× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `schedules_list_session` | 25 | 0.02947 | 0.02872..0.03072 | 0.00624 | 0.00613..0.00639 | 4.72× | 4.69× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `update_link_states_20` | 30 | 0.851 | 0.836..0.870 | 0.198 | 0.194..0.234 | 4.30× | 4.31× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `reorder_sessions_500` | 20 | 1.802 | 1.748..1.878 | 0.986 | 0.974..1.036 | 1.83× | 1.79× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `architect_active_scan/scheduler_query` | 30 | 1.992 | 1.926..2.056 | 0.219 | 0.216..0.223 | 9.11× | 8.93× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `architect_active_scan/watchdog_reconcile` | 15 | 1.744 | 1.738..1.797 | 0.00369 | 0.00359..0.00388 | 473× | 484× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `architect_active_scan/watchdog_stale_candidates` | 15 | 1.782 | 1.743..1.836 | 0.01578 | 0.01553..0.01615 | 113× | 112× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `architect_active_scan/is_active_500` | 30 | 2.216 | 2.197..2.332 | 0.465 | 0.464..0.466 | 4.76× | 4.74× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `architect_active_scan/load_active` | 30 | 0.142 | 0.139..0.170 | 0.130 | 0.127..0.136 | 1.10× | 1.10× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | small win |
| `remote_mirror_ops/of` | 25 | 0.00190 | 0.00186..0.00227 | 0.00190 | 0.00184..0.00197 | 1.00× | 1.01× | 0.7316 | 0.7316 | 1.0000 | 0.5312 | 0.5413 | neutral |
| `remote_mirror_ops/unfinished_cut_lookup` | 20 | 0.171 | 0.168..0.174 | 0.00130 | 0.00126..0.00134 | 131× | 133× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `remote_mirror_ops/message_page` | 30 | 0.330 | 0.320..0.336 | 0.172 | 0.171..0.173 | 1.92× | 1.87× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `bots_log_and_shared_channels/failover_switches` | 20 | 0.436 | 0.425..0.445 | 0.01083 | 0.01068..0.01097 | 40.3× | 39.8× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `bots_log_and_shared_channels/log` | 160 | 0.09633 | 0.09408..0.102 | 0.02106 | 0.02071..0.02154 | 4.57× | 4.54× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `bots_log_and_shared_channels/log_interleaved` | 160 | 0.104 | 0.101..0.107 | 0.02113 | 0.02063..0.02133 | 4.93× | 4.91× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `bots_log_and_shared_channels/activity_page` | 50 | 0.02696 | 0.02679..0.02763 | 0.02763 | 0.02712..0.02817 | 0.98× | 0.99× | 0.0216 | 0.0234 | 0.0260 | 0.0312 | 0.0338 | small slowdown |
| `bots_log_and_shared_channels/list` | 50 | 0.05544 | 0.05471..0.05708 | 0.00827 | 0.00825..0.00838 | 6.70× | 6.63× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `bots_log_and_shared_channels/detail` | 50 | 0.08921 | 0.08800..0.09200 | 0.05167 | 0.05029..0.05217 | 1.73× | 1.75× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `bots_log_and_shared_channels/delivery_lookups` | 25 | 0.05990 | 0.05881..0.06235 | 0.01746 | 0.01727..0.01773 | 3.43× | 3.40× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `streaming_tool_upserts_50` | 30 | 3.342 | 3.226..3.586 | 2.575 | 2.540..2.633 | 1.30× | 1.27× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `streaming_message_inserts_50` | 30 | 3.438 | 3.384..3.741 | 2.002 | 1.974..2.121 | 1.72× | 1.71× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `turn_end_finish_tools_and_subagents` | 20 | 2.669 | 2.586..3.037 | 0.278 | 0.274..0.288 | 9.58× | 9.43× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `turn_changes_persist` | 20 | 0.446 | 0.433..0.485 | 0.252 | 0.233..0.300 | 1.77× | 1.86× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `turn_changes_persist_solo_history` | 20 | 0.461 | 0.440..0.548 | 0.274 | 0.263..0.283 | 1.68× | 1.68× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `turn_changes_persist_dense_team` | 10 | 16.484 | 16.017..16.823 | 1.283 | 1.271..1.351 | 12.8× | 12.6× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `turn_changes_persist_merged_team` | 10 | 28.002 | 27.595..28.854 | 1.231 | 1.188..1.286 | 22.7× | 23.2× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `remote_mirror_ops/store_page_10` | 20 | 0.518 | 0.499..0.538 | 0.220 | 0.218..0.227 | 2.36× | 2.29× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `remote_mirror_ops/save_subagents_5` | 30 | 0.117 | 0.112..0.123 | 0.163 | 0.162..0.166 | 0.72× | 0.69× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | trade-off |
| `remote_mirror_ops/save_subagents_5_changing` | 30 | 0.153 | 0.146..0.161 | 0.217 | 0.216..0.219 | 0.71× | 0.68× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | trade-off |
| `message_queue_ops` | 30 | 0.124 | 0.121..0.129 | 0.04658 | 0.04575..0.04767 | 2.65× | 2.64× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `attachments_link_batch` | 20 | 2.634 | 2.488..2.750 | 0.901 | 0.870..0.926 | 2.92× | 2.86× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `subagent_state_flush` | 20 | 1.117 | 1.061..1.202 | 0.472 | 0.461..0.478 | 2.37× | 2.30× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `conversation_fork_200` | 20 | 17.741 | 16.726..18.403 | 12.121 | 10.764..12.677 | 1.46× | 1.55× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |
| `delete_moodboard_64_images` | 15 | 13.652 | 13.350..21.854 | 16.547 | 15.934..17.050 | 0.83× | 0.84× | 0.2035 | 0.2113 | 0.0649 | 0.2500 | 0.2596 | neutral |
| `delete_project_cascade` | 15 | 62.706 | 59.737..65.275 | 82.793 | 81.153..85.462 | 0.76× | 0.74× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | trade-off |
| `architect_team_save` | 30 | 0.08035 | 0.07767..0.08154 | 0.09252 | 0.09087..0.09550 | 0.87× | 0.85× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | trade-off |
| `architect_team_save_1mb` | 30 | 0.661 | 0.631..0.722 | 0.551 | 0.537..0.596 | 1.20× | 1.17× | 0.0022 | 0.0024 | 0.0022 | 0.0312 | 0.0338 | clear win |

<details>
<summary>Workload notes</summary>

- `startup_open_recovery` — first Store::open + discard_empty_drafts after a quit with 2 running teams, 3+2 running tasks, 5 drafts (fresh copy each)
- `startup_open_reopen` — Store::open + discard_empty_drafts on the populated DB (close untimed)
- `sidebar_sessions` — store.sessions() (500 tasks, task_links attached)
- `sidebar_sessions_and_reconcile` — store.sessions() + crate::reconcile_listed, as listed_sessions (empty agents map, 2 active teams)
- `agents_dock_snapshot` — agents_dock::snapshot_in_store, as agents_dock::snapshot after its locks (empty agents map, 2 active teams)
- `single_session_lookup` — store.session(heavy) (batched ×100/sample)
- `control_pk_lookup_500` — pragma-invariant control: 500 sessions primary-key lookups through prepare (not prepare_cached) on its own plain rusqlite connection with fixed PRAGMA cache_size=-1024 and temp_store=DEFAULT, so Store::open's pragmas (cache_size, temp_store) cannot reach it; SQL, connection settings and Rust are identical before and after and only the sessions primary key is used, close to, not completely, schema-independent (reads sessions by primary key on the fixture file itself, whose size and sessions indexes differ between v37 and v38; control_write_50 uses a standalone file outside the fixture)
- `control_write_50` — disk-write control: 50 autocommit INSERT OR REPLACE INTO kv(k,v) of a 2 KiB row (each its own WAL commit) on a standalone file with fixed PRAGMA journal_mode=WAL, synchronous=NORMAL, cache_size=-1024, temp_store=DEFAULT and one table, independent of Store::open and the schema; wal_checkpoint(TRUNCATE) untimed before each sample; a shift measures disk/WAL write skew between runs, not the change
- `thread_open_message_page` — store.message_page(heavy, None): 300 rows, 200 tool rows of ~12 KiB
- `thread_open_subagent_rows` — store.finish_subagents(heavy, stopped) + store.subagent_rows(heavy) (24 children); startup recovery settles the running subagents before warm-up, so every timed call sees the already-settled steady state, as when reopening an existing thread
- `prompt_activity_calendar` — store.prompt_activity(now - 366 d), as the command
- `search_tasks_project` — store.search_tasks(project, "deploy_pipeline", 20)
- `search_tasks_project_miss` — store.search_tasks(project, "zz_no_such_token", 20): scans every chat row
- `workspace_root_lookup` — store.workspace_root(project, Some(heavy)) (worktree with .git file) (batched ×50/sample)
- `workspace_root_lock_hold` — uncontended store-mutex lock/unlock + SQL critical section of AppState::root (BEFORE holds the lock across workspace_root including disk checks; AFTER holds it only across workspace_paths) (batched ×100/sample)
- `user_turns_count` — store.user_turns(heavy) (batched ×100/sample)
- `imported_task_lookup` — store.imported_task("claude", resume_id) (batched ×100/sample)
- `due_limit_resumes` — store.due_limit_resumes(now) (batched ×100/sample)
- `schedules_list_session` — schedules::list(Some(task)) on the task holding the most of the 100 schedules, as schedules_list for a thread (batched ×100/sample)
- `update_link_states_20` — store.update_link_states(project, 20 links), alternating open/closed states and title suffixes each sample
- `reorder_sessions_500` — store.reorder_sessions(10 of 500 ranked tasks), order flipped each run; includes its sessions() reply
- `architect_active_scan/scheduler_query` — architect::runnable_team_rows + TeamSnapshot parse, as next_action_state
- `architect_active_scan/watchdog_reconcile` — watchdog::reconcile_candidates: the active-team query watchdog::reconcile runs every 30 s (batched ×50/sample)
- `architect_active_scan/watchdog_stale_candidates` — watchdog::stale_candidates: settle_stale's one-time startup candidate selection (settle_stale then loads each candidate's full team snapshot, not timed here) (batched ×50/sample)
- `architect_active_scan/is_active_500` — architect::is_active for every listed task: the single-task fallback (listed_sessions uses active_team_session_ids)
- `architect_active_scan/load_active` — architect::load for both active team snapshots (~60 KiB each); two-team total per sample
- `remote_mirror_ops/of` — remote::mirror::of(mirror) (batched ×100/sample)
- `remote_mirror_ops/unfinished_cut_lookup` — remote::mirror::cut_copies(mirror); 2 cut rows of 500 (batched ×100/sample)
- `remote_mirror_ops/message_page` — store.message_page(mirror, None)
- `bots_log_and_shared_channels/failover_switches` — bots::failover::switches(delivery task): the 12 model-switch rows among the 5,500 bot_activity rows, as bot_model_switches (batched ×50/sample)
- `bots_log_and_shared_channels/log` — bots::log on one bot near its 5,000-row cap: 160 consecutive inserts cross a 128-row trim boundary within the window. max_ms is the unattributed tail maximum of the 160 samples
- `bots_log_and_shared_channels/log_interleaved` — bots::log alternating two bots near their 5,000-row caps: 160 consecutive interleaved inserts crossing a 128-row global row-ID trim boundary. max_ms is the unattributed tail maximum of the 160 samples
- `bots_log_and_shared_channels/activity_page` — bots::activity(bot, None, 50)
- `bots_log_and_shared_channels/list` — bots::shared_channels::list (10 channels)
- `bots_log_and_shared_channels/detail` — shared_channels::detail(channel, 200)
- `bots_log_and_shared_channels/delivery_lookups` — shared_channels::current_hop_depth + open_posts for both bots (batched ×50/sample)
- `streaming_tool_upserts_50` — 50 store.tool_message(heavy): 10 new tools × 5 snapshots of ~8 KiB
- `streaming_message_inserts_50` — 50 store.message(heavy), alternating user (300 B) / assistant (2 KiB)
- `turn_end_finish_tools_and_subagents` — store.finish_tools(heavy) + finish_subagents(heavy, stopped); 2 running tools and 1 running child added untimed
- `turn_changes_persist` — turn_changes::persist(heavy) with 10 changed files of ~4 KiB patches
- `turn_changes_persist_solo_history` — turn_changes::persist under the Store mutex with 10 changed files of ~4 KiB patches; solo thread seeded with 250 ~8 KiB summaries on its own fresh copy
- `turn_changes_persist_dense_team` — turn_changes::persist under the Store mutex on its own fresh copy: 4 finished workers with 1,000 interleaved attributed captures (250 each), the newest 250 already rolled up across multiple pages; seeded history restored between samples
- `turn_changes_persist_merged_team` — turn_changes::persist under the Store mutex on its own fresh copy: 4 finished workers with 1,000 interleaved attributed captures (250 each), all 1,000 already rolled up (zero new sources); seeded history restored between samples
- `remote_mirror_ops/store_page_10` — remote::mirror::store_page with 10 new host messages
- `remote_mirror_ops/save_subagents_5` — remote::mirror::save_subagents_in_store with 5 unchanged children (duplicate-replay upsert + trigger check)
- `remote_mirror_ops/save_subagents_5_changing` — remote::mirror::save_subagents_in_store (each sample updates all 5 children with fresh timestamps and tool output text)
- `message_queue_ops` — message_queue::add + list(Some(heavy)) + take of the added entry: a queued follow-up delivered
- `attachments_link_batch` — attachments::link_message_attachments: 4 8×8 PNG captures copied into app data + the 64-image moodboard named in the prompt (68 rows) for a new message in a new task of the moodboard's project (task, message and capture files created untimed)
- `subagent_state_flush` — subagent_state::SubagentState::finish(heavy, stopped): flushes 5 running children (recorded untimed through record, ~10-20 tools each) and settles the task's unfinished children, as at turn end
- `conversation_fork_200` — conversation_fork::at_message on a 200-message task (one copy; forks accumulate)
- `delete_moodboard_64_images` — moodboards::delete_in_store(project, moodboard_id) (the exact DB work of delete_moodboard: targeted board lookup + DELETE cascade of 64 images and 144 attachments); fresh copy each
- `delete_project_cascade` — remove_project_with_team_check on a project of 25 tasks (the exact DB work of remove_project: active/malformed team check + cascade delete of teams, links, changes, schedules); fresh copy each
- `architect_team_save` — the real architect::save of a working team (62.7 KiB snapshot, no Council or lead failure): stamp, refresh_council (no query without Council), serde_json::to_string, then one SAVEPOINT that sets its architect_team_meta row with skip_sync=1 and upserts the snapshot, so the update triggers parse no JSON for an existing team
- `architect_team_save_1mb` — architect::save of the second working team with its objective padded with corpus text to a 1033.8 KiB snapshot (saved once untimed first): the same SAVEPOINT + skip_sync path, so the cost is serializing and writing the large row

</details>

### 4. Trade-offs and write/delete costs

**Tail latency (descriptive median of per-run p95).** AFTER was faster in 47 cases, slower in 7 and tied in 0 across all 54 cases (41 single-call and 13 batch-average). The table includes each non-control case with an AFTER p95 at least 10% higher (B/A ≤ 1/1.10×).

| Case | BEFORE p95 ms | AFTER p95 ms | B/A p95 | Adjacent pairs slower on AFTER |
|---|---:|---:|---:|---:|
| `delete_project_cascade` (single-call p95) | 67.102 | 89.311 | 0.75× | 4 of 6 |
| `remote_mirror_ops/save_subagents_5_changing` (single-call p95) | 0.172 | 0.229 | 0.75× | 6 of 6 |
| `delete_moodboard_64_images` (single-call p95) | 15.555 | 20.034 | 0.78× | 4 of 6 |
| `remote_mirror_ops/save_subagents_5` (single-call p95) | 0.146 | 0.173 | 0.84× | 4 of 6 |
| `architect_team_save` (single-call p95) | 0.08785 | 0.104 | 0.85× | 6 of 6 |

The timings include each workload's application-level database work. Section 3 gives the primary A/B status for each case.

- `delete_project_cascade` — BEFORE 62.706 ms, AFTER 82.793 ms (0.76×, FDR q 0.0024, trade-off). Both paths check the `architect_teams` base table directly and run the full cascade. Inside an immediate transaction, AFTER first checks `json_valid(t.content, 2)`, reads the status only from valid snapshots and refuses a project with a malformed one. The cascade also maintains the v38 indexes and removes tracker rows through foreign keys.
- `architect_team_save` — BEFORE 0.08035 ms, AFTER 0.09252 ms (0.87×, FDR q 0.0024, trade-off). AFTER's savepoint sets `skip_sync=1` in `architect_team_meta` before upserting the team. That fixed work keeps scheduler, watchdog and listing queries off the snapshot JSON.
- `architect_team_save_1mb` — BEFORE 0.661 ms, AFTER 0.551 ms (1.20×, FDR q 0.0024, clear win). Serialization and the snapshot write account for more of the total at 1 MiB.
- `remote_mirror_ops/save_subagents_5` — BEFORE 0.117 ms, AFTER 0.163 ms (0.72×, FDR q 0.0024, trade-off). Each timed sample replays the same five child snapshots. BEFORE upserts each row through `Store::save_subagent`. AFTER uses one batch transaction with per-row savepoints and checks the `running_subagents` trigger predicates.
- `remote_mirror_ops/save_subagents_5_changing` — BEFORE 0.153 ms, AFTER 0.217 ms (0.71×, FDR q 0.0024, trade-off). Each sample advances all five timestamps and changes tool output, so the upserts write WAL frames. AFTER commits the changing snapshots through the batch path. BEFORE saves each row individually.
- `conversation_fork_200` — BEFORE 17.741 ms, AFTER 12.121 ms (1.46×, FDR q 0.0024, clear win). Forking inserts a session and copies 200 messages. The v38 writes update the applicable indexes and check the running-tool trigger predicate.
- `delete_moodboard_64_images` — BEFORE 13.652 ms, AFTER 16.547 ms (0.83×, FDR q 0.2113, neutral). Both paths look up the targeted board, then delete it. The cascade removes 64 images and 144 attachments and maintains the two new attachment indexes on AFTER.

**Other writes:**

- `update_link_states_20` — BEFORE 0.851 ms, AFTER 0.198 ms (4.30×, FDR q 0.0024, clear win).
- `reorder_sessions_500` — BEFORE 1.802 ms, AFTER 0.986 ms (1.83×, FDR q 0.0024, clear win).
- `bots_log_and_shared_channels/log` — BEFORE 0.09633 ms, AFTER 0.02106 ms (4.57×, FDR q 0.0024, clear win).
- `bots_log_and_shared_channels/log_interleaved` — BEFORE 0.104 ms, AFTER 0.02113 ms (4.93×, FDR q 0.0024, clear win).
- `streaming_tool_upserts_50` — BEFORE 3.342 ms, AFTER 2.575 ms (1.30×, FDR q 0.0024, clear win).
- `streaming_message_inserts_50` — BEFORE 3.438 ms, AFTER 2.002 ms (1.72×, FDR q 0.0024, clear win).
- `turn_end_finish_tools_and_subagents` — BEFORE 2.669 ms, AFTER 0.278 ms (9.58×, FDR q 0.0024, clear win).
- `turn_changes_persist` — BEFORE 0.446 ms, AFTER 0.252 ms (1.77×, FDR q 0.0024, clear win).
- `turn_changes_persist_solo_history` — BEFORE 0.461 ms, AFTER 0.274 ms (1.68×, FDR q 0.0024, clear win).
- `turn_changes_persist_dense_team` — BEFORE 16.484 ms, AFTER 1.283 ms (12.8×, FDR q 0.0024, clear win).
- `turn_changes_persist_merged_team` — BEFORE 28.002 ms, AFTER 1.231 ms (22.7×, FDR q 0.0024, clear win).
- `remote_mirror_ops/store_page_10` — BEFORE 0.518 ms, AFTER 0.220 ms (2.36×, FDR q 0.0024, clear win).
- `message_queue_ops` — BEFORE 0.124 ms, AFTER 0.04658 ms (2.65×, FDR q 0.0024, clear win).
- `attachments_link_batch` — BEFORE 2.634 ms, AFTER 0.901 ms (2.92×, FDR q 0.0024, clear win).
- `subagent_state_flush` — BEFORE 1.117 ms, AFTER 0.472 ms (2.37×, FDR q 0.0024, clear win).

The 160-insert windows capture consecutive inserts on one bot (`log`) and alternating inserts on two bots near their 5,000-row caps (`log_interleaved`).

| Case | Window statistic | BEFORE median ms | AFTER median ms | B/A | Adjacent pairs slower on AFTER |
|---|---|---:|---:|---:|---:|
| `bots_log_and_shared_channels/log` | Per-run mean (`mean_ms`) | 0.109 | 0.02590 | 4.19× | 0 of 6 |
| `bots_log_and_shared_channels/log` | Per-run maximum (`max_ms`) | 1.649 | 0.386 | 4.27× | 0 of 6 |
| `bots_log_and_shared_channels/log_interleaved` | Per-run mean (`mean_ms`) | 0.110 | 0.02535 | 4.33× | 0 of 6 |
| `bots_log_and_shared_channels/log_interleaved` | Per-run maximum (`max_ms`) | 0.220 | 0.219 | 1.00× | 3 of 6 |

`max_ms` is the unattributed window maximum. The benchmark does not identify which calls hit the trim boundary. `bots::log` trims once per 128 consecutive single-bot inserts, so activity can briefly exceed the cap. With interleaved bots, a quiet bot that logs once per global row-ID block can hit a trim boundary on each insert and scan 5,000 index entries on that insert.

Each team case seeds four finished workers with 250 interleaved attributed captures per worker. `turn_changes_persist_dense_team` starts with the newest 250 pre-merged. `turn_changes_persist_merged_team` starts with all 1,000 pre-merged and zero new sources. The fixture stops at 1,000 captures. Above that, a fully merged team still revisits eligible worker history in adaptive 32→2,048-row index pages over `turn_changes_session` and materializes the parent `teamSources` in linear time under the Store mutex. BEFORE's quadratic `NOT EXISTS` repeatedly re-parses the parent's JSON rollups. `prune_retained` runs `RETAINED_BYTES_SQL` over only the compact covering partial index `turn_changes_retained_bytes WHERE diff_bytes > 0`, whose size is bounded by the `RETAINED_BYTES` retention cap.

### 5. Lock hold and watchdog

- `workspace_root_lock_hold` — BEFORE 0.08501 ms, AFTER 0.00211 ms (40.4×, FDR q 0.0024, clear win). Each call measures uncontended `Mutex::lock`, the SQL critical section and guard release. AFTER calls `workspace_paths` under the guard and ends the timed call at release. In production, the AFTER path performs the disk checks after releasing the guard. BEFORE calls `workspace_root` under the guard, so the same section also includes `canonicalize`, `is_dir` and the `.git` check.

- `workspace_root_lookup` — BEFORE 0.08457 ms, AFTER 0.01084 ms (7.80×, FDR q 0.0024, clear win). This case includes SQL and the filesystem checks on both configurations.
- `architect_active_scan/watchdog_reconcile` — BEFORE 1.744 ms, AFTER 0.00369 ms (473×, FDR q 0.0024, clear win).
- `architect_active_scan/watchdog_stale_candidates` — BEFORE 1.782 ms, AFTER 0.01578 ms (113×, FDR q 0.0024, clear win).
- `architect_active_scan/load_active` — BEFORE 0.142 ms, AFTER 0.130 ms (1.10×, FDR q 0.0024, small win).

The two watchdog cases measure candidate selection. BEFORE uses uncached statement preparation and scans team JSON. AFTER uses prepared queries over `architect_team_meta`. The separate active-team load case measures loading the two full working snapshots.

### 6. Connection-settings ablation

B is BEFORE, P is BEFORE with only the four v38 connection settings, and A is AFTER. The 3×3 Latin square ran P A B / B P A / A B P. Each configuration occupied each block position once and its slots sum to 15. Ratios divide left by right, so > 1× is faster on the right. Separation means all three timings on one side beat all three on the other. The three runs per configuration support descriptive comparisons.

`Store::open` changes `cache_size=-1024` to `-8192`, sets `temp_store=MEMORY` and `journal_size_limit=67108864` (64 MiB), and calls `set_prepared_statement_cache_capacity(256)`. `Store::open_read_only` uses a 4 MiB page cache and memory-backed temporary storage for the Skills manager launch lookup. That lookup uses uncached queries and falls outside this benchmark.

The 1-minute load across ablation starts and ends was 4.3–5.1. BEFORE has 3 non-test `.prepare_cached(` call sites in 2 files. AFTER has 222 in 26 files. `--write-inventory` records each source location.

The three-cell ablation measures the four `Store::open` settings on version 37. A fourth cell with v38 and the old settings would be needed to isolate any interaction between the 256-entry statement cache or 8 MiB page cache and v38's 222 cached call sites. The combined P→A schema and queries step includes those interactions.

| Case | B median ms | P median ms | A median ms | Settings B/P | Schema + queries P/A | Total B/A | B→P | P→A | B→A |
|---|---:|---:|---:|---:|---:|---:|---|---|---|
| `startup_open_recovery` | 40.489 | 38.508 | 10.227 | 1.05× | 3.77× | 3.96× | overlap | faster | faster |
| `startup_open_reopen` | 7.913 | 7.890 | 1.116 | 1.00× | 7.07× | 7.09× | overlap | faster | faster |
| `sidebar_sessions` | 0.761 | 0.794 | 0.717 | 0.96× | 1.11× | 1.06× | slower | faster | faster |
| `sidebar_sessions_and_reconcile` | 3.094 | 2.982 | 0.717 | 1.04× | 4.16× | 4.32× | faster | faster | faster |
| `agents_dock_snapshot` | 3.218 | 3.248 | 0.798 | 0.99× | 4.07× | 4.03× | overlap | faster | faster |
| `single_session_lookup` | 0.07510 | 0.07383 | 0.00411 | 1.02× | 18.0× | 18.3× | overlap | faster | faster |
| `control_pk_lookup_500` | 0.508 | 0.505 | 0.507 | 1.01× | 1.00× | 1.00× | overlap | overlap | overlap |
| `control_write_50` | 0.452 | 0.442 | 0.426 | 1.02× | 1.04× | 1.06× | overlap | overlap | faster |
| `thread_open_message_page` | 0.370 | 0.370 | 0.196 | 1.00× | 1.89× | 1.89× | overlap | faster | faster |
| `thread_open_subagent_rows` | 0.648 | 0.677 | 0.331 | 0.96× | 2.04× | 1.96× | overlap | faster | faster |
| `prompt_activity_calendar` | 13.523 | 14.509 | 1.767 | 0.93× | 8.21× | 7.65× | overlap | faster | faster |
| `search_tasks_project` | 1.199 | 0.715 | 0.544 | 1.68× | 1.31× | 2.20× | faster | faster | faster |
| `search_tasks_project_miss` | 0.996 | 0.515 | 0.356 | 1.94× | 1.45× | 2.80× | faster | faster | faster |
| `workspace_root_lookup` | 0.08733 | 0.08731 | 0.01056 | 1.00× | 8.26× | 8.27× | overlap | faster | faster |
| `workspace_root_lock_hold` | 0.08877 | 0.08629 | 0.00213 | 1.03× | 40.5× | 41.7× | overlap | faster | faster |
| `user_turns_count` | 0.04504 | 0.04530 | 0.01016 | 0.99× | 4.46× | 4.43× | overlap | faster | faster |
| `imported_task_lookup` | 0.03284 | 0.03386 | 0.00107 | 0.97× | 31.7× | 30.7× | overlap | faster | faster |
| `due_limit_resumes` | 0.04783 | 0.04759 | 0.00564 | 1.01× | 8.43× | 8.48× | overlap | faster | faster |
| `schedules_list_session` | 0.03024 | 0.02940 | 0.00624 | 1.03× | 4.71× | 4.85× | overlap | faster | faster |
| `update_link_states_20` | 0.894 | 0.884 | 0.198 | 1.01× | 4.46× | 4.51× | overlap | faster | faster |
| `reorder_sessions_500` | 1.943 | 1.855 | 1.026 | 1.05× | 1.81× | 1.89× | overlap | faster | faster |
| `architect_active_scan/scheduler_query` | 2.075 | 2.037 | 0.215 | 1.02× | 9.49× | 9.67× | overlap | faster | faster |
| `architect_active_scan/watchdog_reconcile` | 1.817 | 1.824 | 0.00351 | 1.00× | 519× | 517× | overlap | faster | faster |
| `architect_active_scan/watchdog_stale_candidates` | 1.824 | 1.828 | 0.01558 | 1.00× | 117× | 117× | overlap | faster | faster |
| `architect_active_scan/is_active_500` | 2.310 | 2.293 | 0.464 | 1.01× | 4.94× | 4.98× | overlap | faster | faster |
| `architect_active_scan/load_active` | 0.145 | 0.146 | 0.131 | 0.99× | 1.12× | 1.11× | overlap | faster | faster |
| `remote_mirror_ops/of` | 0.00194 | 0.00192 | 0.00191 | 1.01× | 1.01× | 1.02× | overlap | overlap | overlap |
| `remote_mirror_ops/unfinished_cut_lookup` | 0.176 | 0.04173 | 0.00133 | 4.22× | 31.4× | 132× | faster | faster | faster |
| `remote_mirror_ops/message_page` | 0.331 | 0.338 | 0.176 | 0.98× | 1.92× | 1.88× | overlap | faster | faster |
| `bots_log_and_shared_channels/failover_switches` | 0.449 | 0.177 | 0.01085 | 2.53× | 16.4× | 41.4× | faster | faster | faster |
| `bots_log_and_shared_channels/log` | 0.09633 | 0.09633 | 0.02079 | 1.00× | 4.63× | 4.63× | overlap | faster | faster |
| `bots_log_and_shared_channels/log_interleaved` | 0.104 | 0.107 | 0.02154 | 0.98× | 4.97× | 4.84× | overlap | faster | faster |
| `bots_log_and_shared_channels/activity_page` | 0.02729 | 0.02804 | 0.02742 | 0.97× | 1.02× | 1.00× | overlap | overlap | overlap |
| `bots_log_and_shared_channels/list` | 0.05654 | 0.06908 | 0.00821 | 0.82× | 8.42× | 6.89× | slower | faster | faster |
| `bots_log_and_shared_channels/detail` | 0.08912 | 0.133 | 0.05229 | 0.67× | 2.55× | 1.70× | slower | faster | faster |
| `bots_log_and_shared_channels/delivery_lookups` | 0.05943 | 0.09978 | 0.01757 | 0.60× | 5.68× | 3.38× | slower | faster | faster |
| `streaming_tool_upserts_50` | 3.329 | 3.519 | 2.640 | 0.95× | 1.33× | 1.26× | overlap | faster | faster |
| `streaming_message_inserts_50` | 3.556 | 3.536 | 2.087 | 1.01× | 1.69× | 1.70× | overlap | faster | faster |
| `turn_end_finish_tools_and_subagents` | 2.810 | 2.449 | 0.284 | 1.15× | 8.64× | 9.91× | faster | faster | faster |
| `turn_changes_persist` | 0.457 | 0.466 | 0.259 | 0.98× | 1.80× | 1.76× | overlap | faster | faster |
| `turn_changes_persist_solo_history` | 0.483 | 0.483 | 0.264 | 1.00× | 1.83× | 1.83× | overlap | faster | faster |
| `turn_changes_persist_dense_team` | 16.635 | 16.826 | 1.324 | 0.99× | 12.7× | 12.6× | overlap | faster | faster |
| `turn_changes_persist_merged_team` | 28.444 | 29.161 | 1.282 | 0.98× | 22.7× | 22.2× | slower | faster | faster |
| `remote_mirror_ops/store_page_10` | 0.510 | 0.520 | 0.232 | 0.98× | 2.25× | 2.20× | overlap | faster | faster |
| `remote_mirror_ops/save_subagents_5` | 0.116 | 0.115 | 0.169 | 1.00× | 0.68× | 0.69× | overlap | slower | slower |
| `remote_mirror_ops/save_subagents_5_changing` | 0.151 | 0.152 | 0.221 | 0.99× | 0.69× | 0.68× | overlap | slower | slower |
| `message_queue_ops` | 0.125 | 0.126 | 0.04775 | 0.99× | 2.64× | 2.62× | overlap | faster | faster |
| `attachments_link_batch` | 2.742 | 2.668 | 0.942 | 1.03× | 2.83× | 2.91× | overlap | faster | faster |
| `subagent_state_flush` | 1.189 | 0.866 | 0.479 | 1.37× | 1.81× | 2.48× | faster | faster | faster |
| `conversation_fork_200` | 17.608 | 15.682 | 12.037 | 1.12× | 1.30× | 1.46× | faster | faster | faster |
| `delete_moodboard_64_images` | 13.959 | 14.560 | 16.859 | 0.96× | 0.86× | 0.83× | overlap | slower | slower |
| `delete_project_cascade` | 67.272 | 63.515 | 82.776 | 1.06× | 0.77× | 0.81× | faster | slower | slower |
| `architect_team_save` | 0.07929 | 0.07792 | 0.09454 | 1.02× | 0.82× | 0.84× | overlap | slower | slower |
| `architect_team_save_1mb` | 0.695 | 0.555 | 0.547 | 1.25× | 1.02× | 1.27× | faster | overlap | faster |

`ctrl_bp_band` is 1.0224× and `ctrl_pa_band` is 1.0365×. Each band is the largest of r and 1/r across the two control median ratios for that step. A shift in P moves B/P and P/A in opposite directions by the same factor because P sits in the denominator of B/P and the numerator of P/A. Report both steps against their own control shifts and use the independent 12-run A/B to assess the combined change.

| Control | B min..max ms (max/min) | P min..max ms (max/min) | A min..max ms (max/min) | B/P | P/A |
|---|---:|---:|---:|---:|---:|
| `control_pk_lookup_500` | 0.504..0.516 (1.0223×) | 0.501..0.523 (1.0441×) | 0.496..0.519 (1.0452×) | 1.0059× | 0.9975× |
| `control_write_50` | 0.449..0.458 (1.0208×) | 0.426..0.474 (1.1121×) | 0.414..0.429 (1.0382×) | 1.0224× | 1.0365× |

Across all 54 cases, including 52 non-control cases, the following counts describe the non-control cases.

- **B→P settings** separated faster for 10 of 52. 10 exceeded the control band (`sidebar_sessions_and_reconcile`, `search_tasks_project`, `search_tasks_project_miss`, `remote_mirror_ops/unfinished_cut_lookup`, `bots_log_and_shared_channels/failover_switches`, `turn_end_finish_tools_and_subagents`, `subagent_state_flush`, `conversation_fork_200`, `delete_project_cascade`, `architect_team_save_1mb`). 0 fell within the band (none).
- **B→P settings** separated slower for 5 of 52. 5 exceeded the control band (`sidebar_sessions`, `bots_log_and_shared_channels/list`, `bots_log_and_shared_channels/detail`, `bots_log_and_shared_channels/delivery_lookups`, `turn_changes_persist_merged_team`). 0 fell within the band (none).
- **P→A schema and queries** separated faster for 44 of 52. 44 exceeded the control band (`startup_open_recovery`, `startup_open_reopen`, `sidebar_sessions`, `sidebar_sessions_and_reconcile`, `agents_dock_snapshot`, `single_session_lookup`, `thread_open_message_page`, `thread_open_subagent_rows`, `prompt_activity_calendar`, `search_tasks_project`, `search_tasks_project_miss`, `workspace_root_lookup`, `workspace_root_lock_hold`, `user_turns_count`, `imported_task_lookup`, `due_limit_resumes`, `schedules_list_session`, `update_link_states_20`, `reorder_sessions_500`, `architect_active_scan/scheduler_query`, `architect_active_scan/watchdog_reconcile`, `architect_active_scan/watchdog_stale_candidates`, `architect_active_scan/is_active_500`, `architect_active_scan/load_active`, `remote_mirror_ops/unfinished_cut_lookup`, `remote_mirror_ops/message_page`, `bots_log_and_shared_channels/failover_switches`, `bots_log_and_shared_channels/log`, `bots_log_and_shared_channels/log_interleaved`, `bots_log_and_shared_channels/list`, `bots_log_and_shared_channels/detail`, `bots_log_and_shared_channels/delivery_lookups`, `streaming_tool_upserts_50`, `streaming_message_inserts_50`, `turn_end_finish_tools_and_subagents`, `turn_changes_persist`, `turn_changes_persist_solo_history`, `turn_changes_persist_dense_team`, `turn_changes_persist_merged_team`, `remote_mirror_ops/store_page_10`, `message_queue_ops`, `attachments_link_batch`, `subagent_state_flush`, `conversation_fork_200`). 0 fell within the band (none).
- **P→A schema and queries** separated slower for 5 of 52. 5 exceeded the control band (`remote_mirror_ops/save_subagents_5`, `remote_mirror_ops/save_subagents_5_changing`, `delete_moodboard_64_images`, `delete_project_cascade`, `architect_team_save`). 0 fell within the band (none).
- **B→A total** separated faster for 45 of 52. 44 also separated faster at P→A.
- **B→A total** separated slower for 5 of 52. `remote_mirror_ops/save_subagents_5`, `remote_mirror_ops/save_subagents_5_changing`, `delete_moodboard_64_images`, `delete_project_cascade`, `architect_team_save`.

**Ablation and A/B discrepancies.** P→A separated faster while B→A overlapped or separated slower for 0 of 52 cases. Ablation B→A separation and primary A/B classification disagreed for 2 of 52 cases (`bots_log_and_shared_channels/activity_page` (B→A overlap at 1.00×, A/B small slowdown at 0.98×, FDR q 0.0234), `delete_moodboard_64_images` (B→A slower at 0.83×, A/B neutral at 0.83×, FDR q 0.2113)).

### 7. Migration at two scales

Six AFTER processes alternated `1x_first` and `2x_first`. Each completed invocation times five opens per scale after one warm-up, using fresh copies of compacted version 37 files without the version 38 objects.

Completed 6 of 6 invocations. The 1-minute load across all six starts and ends was 4.3–5.5.

| Case | Version 37 file | Messages | Median p50 (s) | Min..max p50 (s) | Median per-run max (s) |
|---|---:|---:|---:|---:|---:|
| `migration_v37_to_v38` | 217.6 MiB | 24,717 | 0.527 | 0.520..0.530 | 0.534 |
| `migration_v37_to_v38_2x` | 405.7 MiB | 49,434 | 1.043 | 1.037..1.059 | 1.054 |

| Run | Order | 1× p50 (s) | 2× p50 (s) | 2×/1× |
|---|---|---:|---:|---:|
| M1 | `1x_first` | 0.528 | 1.037 | 1.963× |
| M2 | `2x_first` | 0.528 | 1.049 | 1.987× |
| M3 | `1x_first` | 0.527 | 1.043 | 1.980× |
| M4 | `2x_first` | 0.520 | 1.059 | 2.037× |
| M5 | `1x_first` | 0.530 | 1.040 | 1.965× |
| M6 | `2x_first` | 0.521 | 1.044 | 2.004× |

The median within-run ratio was 1.983× (range 1.963..2.037×).

- `1x_first` (3 completed) — median 0.528 s at 1×, 1.040 s at 2× and 1.965× within runs.
- `2x_first` (3 completed) — median 0.521 s at 1×, 1.049 s at 2× and 2.004× within runs.

The harness checks that a revert and upgrade restores the exact schema before timing. `upgrade_v38` runs synchronously during `Store::open` with a temporary 64 MiB page cache. The steady cache returns to 8 MiB after commit. These runs used a `VACUUM`ed layout. `db_bench_migration` uses `std::fs::copy` before each sample. On macOS APFS, Rust uses the `clonefile` family (`fclonefileat`) for copy-on-write clones, whose pages a fresh open may still read from disk (section 10 measures the difference on a first open). Timed writes to shared blocks allocate new extents. An in-place upgrade can overwrite materialized blocks. A cold or fragmented database can take longer.

### 8. Raw run log

All 27 attempts appear below in execution order. Binary IDs refer to the hashes in the results introduction. A dash marks a measurement the process did not print.

| Slot | Run | Binary | Workload | Exit | Start (UTC) | End (UTC) | Start load 1/5/15 | End load 1/5/15 | Bench total (s) | Fixture build (s) | File (MiB) |
|---:|---|---|---|---:|---|---|---|---|---:|---:|---:|
| 1 | B1 | B | A/B | 0 | 2026-12-01T12:05:35Z | 2026-12-01T12:05:50Z | 6.15 / 20.53 / 28.98 | 6.27 / 19.85 / 28.59 | 14.2 | 1.6 | 218.3 |
| 2 | A1 | A | A/B | 0 | 2026-12-01T12:05:50Z | 2026-12-01T12:05:57Z | 6.27 / 19.85 / 28.59 | 6.41 / 19.65 / 28.47 | 5.5 | 1.5 | 219.4 |
| 3 | B2 | B | A/B | 0 | 2026-12-01T12:05:57Z | 2026-12-01T12:06:11Z | 6.41 / 19.65 / 28.47 | 6.19 / 18.95 / 28.06 | 13.7 | 1.6 | 218.3 |
| 4 | A2 | A | A/B | 0 | 2026-12-01T12:06:11Z | 2026-12-01T12:06:16Z | 6.19 / 18.95 / 28.06 | 6.18 / 18.74 / 27.93 | 5.5 | 1.5 | 219.4 |
| 5 | B3 | B | A/B | 0 | 2026-12-01T12:06:16Z | 2026-12-01T12:06:30Z | 6.18 / 18.74 / 27.93 | 5.63 / 18.00 / 27.51 | 13.4 | 1.5 | 218.3 |
| 6 | A3 | A | A/B | 0 | 2026-12-01T12:06:30Z | 2026-12-01T12:06:35Z | 5.63 / 18.00 / 27.51 | 5.25 / 17.72 / 27.35 | 5.5 | 1.5 | 219.4 |
| 7 | B4 | B | A/B | 0 | 2026-12-01T12:06:35Z | 2026-12-01T12:06:49Z | 5.25 / 17.72 / 27.35 | 5.28 / 17.11 / 26.97 | 13.6 | 1.6 | 218.3 |
| 8 | A4 | A | A/B | 0 | 2026-12-01T12:06:49Z | 2026-12-01T12:06:54Z | 5.28 / 17.11 / 26.97 | 5.41 / 16.94 / 26.85 | 5.5 | 1.5 | 219.4 |
| 9 | B5 | B | A/B | 0 | 2026-12-01T12:06:54Z | 2026-12-01T12:07:08Z | 5.41 / 16.94 / 26.85 | 5.42 / 16.37 / 26.47 | 13.4 | 1.5 | 218.3 |
| 10 | A5 | A | A/B | 0 | 2026-12-01T12:07:08Z | 2026-12-01T12:07:13Z | 5.42 / 16.37 / 26.47 | 5.15 / 16.13 / 26.33 | 5.5 | 1.5 | 219.4 |
| 11 | B6 | B | A/B | 0 | 2026-12-01T12:07:13Z | 2026-12-01T12:07:28Z | 5.15 / 16.13 / 26.33 | 4.68 / 15.49 / 25.92 | 14.6 | 1.6 | 218.3 |
| 12 | A6 | A | A/B | 0 | 2026-12-01T12:07:28Z | 2026-12-01T12:07:34Z | 4.68 / 15.49 / 25.92 | 4.62 / 15.30 / 25.79 | 5.6 | 1.6 | 219.4 |
| 1 | AB_P1 | P | ablation | 0 | 2026-12-01T12:07:34Z | 2026-12-01T12:07:48Z | 4.62 / 15.30 / 25.79 | 4.96 / 14.86 / 25.45 | 13.0 | 1.1 | 218.3 |
| 2 | AB_A1 | A | ablation | 0 | 2026-12-01T12:07:48Z | 2026-12-01T12:07:53Z | 4.96 / 14.86 / 25.45 | 4.97 / 14.69 / 25.33 | 5.6 | 1.5 | 219.4 |
| 3 | AB_B1 | B | ablation | 0 | 2026-12-01T12:07:53Z | 2026-12-01T12:08:07Z | 4.97 / 14.69 / 25.33 | 4.74 / 14.17 / 24.96 | 13.9 | 1.6 | 218.3 |
| 4 | AB_B2 | B | ablation | 0 | 2026-12-01T12:08:07Z | 2026-12-01T12:08:21Z | 4.74 / 14.17 / 24.96 | 5.09 / 13.93 / 24.75 | 14.2 | 1.6 | 218.3 |
| 5 | AB_P2 | P | ablation | 0 | 2026-12-01T12:08:21Z | 2026-12-01T12:08:34Z | 5.09 / 13.93 / 24.75 | 4.79 / 13.43 / 24.38 | 12.8 | 1.1 | 218.3 |
| 6 | AB_A2 | A | ablation | 0 | 2026-12-01T12:08:34Z | 2026-12-01T12:08:40Z | 4.79 / 13.43 / 24.38 | 4.64 / 13.26 / 24.25 | 5.7 | 1.5 | 219.4 |
| 7 | AB_A3 | A | ablation | 0 | 2026-12-01T12:08:40Z | 2026-12-01T12:08:46Z | 4.64 / 13.26 / 24.25 | 4.51 / 13.09 / 24.13 | 5.5 | 1.5 | 219.4 |
| 8 | AB_B3 | B | ablation | 0 | 2026-12-01T12:08:46Z | 2026-12-01T12:09:00Z | 4.51 / 13.09 / 24.13 | 4.32 / 12.62 / 23.77 | 14.1 | 1.7 | 218.3 |
| 9 | AB_P3 | P | ablation | 0 | 2026-12-01T12:09:00Z | 2026-12-01T12:09:13Z | 4.32 / 12.62 / 23.77 | 4.35 / 12.22 / 23.43 | 12.8 | 1.1 | 218.3 |
| 1 | M1 | A | migration `1x_first` | 0 | 2026-12-01T12:09:13Z | 2026-12-01T12:09:28Z | 4.35 / 12.22 / 23.43 | 4.47 / 11.86 / 23.11 | 15.7 | 1.5 | 219.4 |
| 2 | M2 | A | migration `2x_first` | 0 | 2026-12-01T12:09:28Z | 2026-12-01T12:09:44Z | 4.47 / 11.86 / 23.11 | 4.66 / 11.54 / 22.79 | 15.5 | 1.5 | 219.4 |
| 3 | M3 | A | migration `1x_first` | 0 | 2026-12-01T12:09:44Z | 2026-12-01T12:10:00Z | 4.66 / 11.54 / 22.79 | 5.32 / 11.36 / 22.54 | 15.7 | 1.5 | 219.4 |
| 4 | M4 | A | migration `2x_first` | 0 | 2026-12-01T12:10:00Z | 2026-12-01T12:10:15Z | 5.32 / 11.36 / 22.54 | 5.16 / 11.04 / 22.22 | 15.5 | 1.5 | 219.4 |
| 5 | M5 | A | migration `1x_first` | 0 | 2026-12-01T12:10:15Z | 2026-12-01T12:10:31Z | 5.16 / 11.04 / 22.22 | 5.50 / 10.82 / 21.95 | 15.6 | 1.5 | 219.4 |
| 6 | M6 | A | migration `2x_first` | 0 | 2026-12-01T12:10:31Z | 2026-12-01T12:10:46Z | 5.50 / 10.82 / 21.95 | 5.03 / 10.45 / 21.62 | 15.7 | 1.5 | 219.4 |

### 9. Second baseline: v0.3.165 → AFTER

B is `v0.3.165` (`b8312712`). A is the AFTER binary from the primary comparison (`25e5c84db59a…`). Built from the tag's own tree, which ships the same harness and fixture as AFTER byte for byte, so no patch was applied.

| Binary | SHA-256 |
|---|---|
| B | `33242bcfa2b4e106ad1614ee565569c1383a9a0ae60538f3df0543ada3ab8f8c` |
| A | `25e5c84db59a2dc02f0e47b66f4587ebf8603991198fe98d39b0210ad1b124ba` |

The A/B order was B1 A1 B2 A2 B3 A3 A4 B4 B5 A5 B6 A6. The BEFORE slots sum to 37 and the AFTER slots to 41. The order of each adjacent pair was drawn at random (Python random.Random(secrets.randbits(64)): coin flip per adjacent A/B pair, seed `0xe3d13116da92d63e`), so the six-pair sign-flip test is a randomization test of the run order actually used. The 924-way permutation p- and q-values additionally assume exchangeability across all 12 slots, including drift between pairs.

The 16-core host was moderately loaded. The 1-minute load across these starts and ends was 4.3–5.4. Median start load was 4.8 on BEFORE and 4.7 on AFTER. All 12 processes exited 0 with identical case names, notes, order and n.

- `control_pk_lookup_500` p50 by run in ms. BEFORE 0.499, 0.520, 0.505, 0.500, 0.537, 0.497. AFTER 0.516, 0.502, 0.510, 0.514, 0.498, 0.510. Median ratio 0.98×, perm p 0.9026, FDR q 0.9557.
- `control_write_50` p50 by run in ms. BEFORE 0.439, 0.435, 0.437, 0.460, 0.429, 0.456. AFTER 0.429, 0.438, 0.432, 0.427, 0.415, 0.423. Median ratio 1.02×, perm p 0.0260, FDR q 0.1636.

- **Wins** — 0 (0 clear, 0 small).
- **Slowdowns** — 0 (0 trade-offs, 0 small). none.
- **Neutral** — 54.

Primary FDR-significant cases with pair q > 0.05 (0) — none.

| Case | B median ms | A median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `startup_open_recovery` | 9.387 | 9.474 | 0.99× | 1.06× | 0.3853 | 0.6974 | 0.8232 | neutral |
| `startup_open_reopen` | 1.218 | 1.161 | 1.05× | 0.96× | 0.3788 | 0.6974 | 0.7159 | neutral |
| `sidebar_sessions` | 0.744 | 0.728 | 1.02× | 1.07× | 0.0303 | 0.1636 | 0.2411 | neutral |
| `sidebar_sessions_and_reconcile` | 0.790 | 0.718 | 1.10× | 1.10× | 0.0022 | 0.1169 | 0.2411 | neutral |
| `agents_dock_snapshot` | 0.821 | 0.817 | 1.01× | 0.99× | 0.4437 | 0.6980 | 0.7969 | neutral |
| `single_session_lookup` | 0.00416 | 0.00412 | 1.01× | 0.98× | 0.4524 | 0.6980 | 0.7445 | neutral |
| `control_pk_lookup_500` | 0.502 | 0.510 | 0.98× | 1.00× | 0.9026 | 0.9557 | 0.9596 | neutral |
| `control_write_50` | 0.438 | 0.428 | 1.02× | 1.03× | 0.0260 | 0.1636 | 0.3068 | neutral |
| `thread_open_message_page` | 0.199 | 0.193 | 1.03× | 1.02× | 0.0130 | 0.1558 | 0.3068 | neutral |
| `thread_open_subagent_rows` | 0.330 | 0.334 | 0.99× | 0.99× | 0.1558 | 0.4208 | 0.2411 | neutral |
| `prompt_activity_calendar` | 1.783 | 1.766 | 1.01× | 1.01× | 0.2771 | 0.5934 | 0.7159 | neutral |
| `search_tasks_project` | 0.507 | 0.540 | 0.94× | 0.94× | 0.0108 | 0.1558 | 0.3068 | neutral |
| `search_tasks_project_miss` | 0.353 | 0.354 | 1.00× | 1.02× | 0.7857 | 0.8659 | 0.8954 | neutral |
| `workspace_root_lookup` | 0.01088 | 0.01081 | 1.01× | 1.00× | 0.2857 | 0.5934 | 0.6603 | neutral |
| `workspace_root_lock_hold` | 0.00212 | 0.00208 | 1.02× | 1.03× | 0.0152 | 0.1558 | 0.3068 | neutral |
| `user_turns_count` | 0.01030 | 0.01023 | 1.01× | 1.00× | 0.2597 | 0.5844 | 0.7031 | neutral |
| `imported_task_lookup` | 0.00106 | 0.00103 | 1.03× | 1.01× | 0.0931 | 0.2792 | 0.5625 | neutral |
| `due_limit_resumes` | 0.00573 | 0.00562 | 1.02× | 1.02× | 0.0065 | 0.1558 | 0.2411 | neutral |
| `schedules_list_session` | 0.00639 | 0.00622 | 1.03× | 1.03× | 0.0931 | 0.2792 | 0.4441 | neutral |
| `update_link_states_20` | 0.200 | 0.198 | 1.01× | 0.97× | 0.5844 | 0.7697 | 0.7159 | neutral |
| `reorder_sessions_500` | 1.037 | 1.007 | 1.03× | 1.02× | 0.1970 | 0.4835 | 0.7159 | neutral |
| `architect_active_scan/scheduler_query` | 0.219 | 0.216 | 1.01× | 1.01× | 0.3571 | 0.6974 | 0.7159 | neutral |
| `architect_active_scan/watchdog_reconcile` | 0.00374 | 0.00362 | 1.03× | 0.97× | 0.2446 | 0.5743 | 0.5062 | neutral |
| `architect_active_scan/watchdog_stale_candidates` | 0.01596 | 0.01595 | 1.00× | 0.98× | 0.5996 | 0.7709 | 0.7714 | neutral |
| `architect_active_scan/is_active_500` | 0.473 | 0.469 | 1.01× | 0.99× | 0.9892 | 0.9892 | 1.0000 | neutral |
| `architect_active_scan/load_active` | 0.135 | 0.131 | 1.03× | 1.02× | 0.0584 | 0.2338 | 0.2411 | neutral |
| `remote_mirror_ops/of` | 0.00200 | 0.00192 | 1.04× | 1.00× | 0.0931 | 0.2792 | 0.3750 | neutral |
| `remote_mirror_ops/unfinished_cut_lookup` | 0.00132 | 0.00129 | 1.02× | 1.00× | 0.1688 | 0.4341 | 0.6603 | neutral |
| `remote_mirror_ops/message_page` | 0.178 | 0.176 | 1.01× | 1.00× | 0.3874 | 0.6974 | 0.7159 | neutral |
| `bots_log_and_shared_channels/failover_switches` | 0.01081 | 0.01093 | 0.99× | 0.95× | 0.0584 | 0.2338 | 0.3750 | neutral |
| `bots_log_and_shared_channels/log` | 0.02162 | 0.02127 | 1.02× | 1.02× | 0.0801 | 0.2792 | 0.2411 | neutral |
| `bots_log_and_shared_channels/log_interleaved` | 0.02165 | 0.02150 | 1.01× | 1.00× | 0.7424 | 0.8659 | 0.8209 | neutral |
| `bots_log_and_shared_channels/activity_page` | 0.02867 | 0.02802 | 1.02× | 1.02× | 0.0606 | 0.2338 | 0.3750 | neutral |
| `bots_log_and_shared_channels/list` | 0.00854 | 0.00835 | 1.02× | 1.02× | 0.0173 | 0.1558 | 0.2411 | neutral |
| `bots_log_and_shared_channels/detail` | 0.05296 | 0.05212 | 1.02× | 1.01× | 0.0238 | 0.1636 | 0.3750 | neutral |
| `bots_log_and_shared_channels/delivery_lookups` | 0.01741 | 0.01765 | 0.99× | 0.99× | 0.0455 | 0.2231 | 0.3616 | neutral |
| `streaming_tool_upserts_50` | 2.627 | 2.628 | 1.00× | 1.02× | 0.5043 | 0.7163 | 0.7159 | neutral |
| `streaming_message_inserts_50` | 2.058 | 2.036 | 1.01× | 1.00× | 0.8571 | 0.9257 | 1.0000 | neutral |
| `turn_end_finish_tools_and_subagents` | 0.283 | 0.286 | 0.99× | 1.00× | 0.4069 | 0.6980 | 0.8232 | neutral |
| `turn_changes_persist` | 0.254 | 0.276 | 0.92× | 0.93× | 0.0303 | 0.1636 | 0.3616 | neutral |
| `turn_changes_persist_solo_history` | 0.278 | 0.287 | 0.97× | 1.02× | 0.4892 | 0.7139 | 0.8438 | neutral |
| `turn_changes_persist_dense_team` | 1.308 | 1.311 | 1.00× | 0.99× | 0.7792 | 0.8659 | 0.8954 | neutral |
| `turn_changes_persist_merged_team` | 1.294 | 1.287 | 1.01× | 0.97× | 0.7316 | 0.8659 | 0.8954 | neutral |
| `remote_mirror_ops/store_page_10` | 0.227 | 0.224 | 1.01× | 1.01× | 0.9502 | 0.9868 | 0.9596 | neutral |
| `remote_mirror_ops/save_subagents_5` | 0.168 | 0.166 | 1.01× | 1.01× | 0.1515 | 0.4208 | 0.3616 | neutral |
| `remote_mirror_ops/save_subagents_5_changing` | 0.222 | 0.224 | 0.99× | 0.99× | 0.4481 | 0.6980 | 0.8232 | neutral |
| `message_queue_ops` | 0.04773 | 0.04800 | 0.99× | 1.02× | 0.7619 | 0.8659 | 0.8954 | neutral |
| `attachments_link_batch` | 0.933 | 0.944 | 0.99× | 1.01× | 0.4827 | 0.7139 | 0.7159 | neutral |
| `subagent_state_flush` | 0.479 | 0.479 | 1.00× | 1.00× | 0.5173 | 0.7163 | 0.8954 | neutral |
| `conversation_fork_200` | 12.339 | 12.184 | 1.01× | 0.99× | 0.6991 | 0.8659 | 0.8954 | neutral |
| `delete_moodboard_64_images` | 15.882 | 16.086 | 0.99× | 1.02× | 0.9848 | 0.9892 | 1.0000 | neutral |
| `delete_project_cascade` | 81.540 | 82.671 | 0.99× | 0.99× | 0.7316 | 0.8659 | 0.8634 | neutral |
| `architect_team_save` | 0.09385 | 0.09527 | 0.99× | 1.00× | 0.4156 | 0.6980 | 0.8232 | neutral |
| `architect_team_save_1mb` | 0.557 | 0.572 | 0.97× | 0.99× | 0.5368 | 0.7247 | 0.7159 | neutral |

Raw run log for this comparison (12 attempts in execution order):

| Slot | Run | Binary | Workload | Exit | Start (UTC) | End (UTC) | Start load 1/5/15 | End load 1/5/15 | Bench total (s) | Fixture build (s) | File (MiB) |
|---:|---|---|---|---:|---|---|---|---|---:|---:|---:|
| 1 | B1 | B | A/B | 0 | 2026-12-01T12:10:47Z | 2026-12-01T12:10:54Z | 5.03 / 10.45 / 21.62 | 5.28 / 10.32 / 21.45 | 5.6 | 1.5 | 219.4 |
| 2 | A1 | A | A/B | 0 | 2026-12-01T12:10:54Z | 2026-12-01T12:11:00Z | 5.28 / 10.32 / 21.45 | 5.42 / 10.27 / 21.36 | 5.7 | 1.5 | 219.4 |
| 3 | B2 | B | A/B | 0 | 2026-12-01T12:11:00Z | 2026-12-01T12:11:06Z | 5.42 / 10.27 / 21.36 | 5.14 / 10.13 / 21.25 | 5.6 | 1.5 | 219.4 |
| 4 | A2 | A | A/B | 0 | 2026-12-01T12:11:06Z | 2026-12-01T12:11:12Z | 5.14 / 10.13 / 21.25 | 4.97 / 10.01 / 21.14 | 5.7 | 1.5 | 219.4 |
| 5 | B3 | B | A/B | 0 | 2026-12-01T12:11:12Z | 2026-12-01T12:11:18Z | 4.97 / 10.01 / 21.14 | 4.28 / 9.70 / 20.90 | 6.3 | 1.5 | 219.4 |
| 6 | A3 | A | A/B | 0 | 2026-12-01T12:11:18Z | 2026-12-01T12:11:24Z | 4.28 / 9.70 / 20.90 | 4.26 / 9.60 / 20.80 | 5.6 | 1.5 | 219.4 |
| 7 | A4 | A | A/B | 0 | 2026-12-01T12:11:24Z | 2026-12-01T12:11:29Z | 4.26 / 9.60 / 20.80 | 4.32 / 9.53 / 20.71 | 5.6 | 1.5 | 219.4 |
| 8 | B4 | B | A/B | 0 | 2026-12-01T12:11:29Z | 2026-12-01T12:11:35Z | 4.32 / 9.53 / 20.71 | 4.61 / 9.50 / 20.63 | 5.5 | 1.5 | 219.4 |
| 9 | B5 | B | A/B | 0 | 2026-12-01T12:11:35Z | 2026-12-01T12:11:41Z | 4.61 / 9.50 / 20.63 | 4.64 / 9.43 / 20.54 | 5.6 | 1.6 | 219.4 |
| 10 | A5 | A | A/B | 0 | 2026-12-01T12:11:41Z | 2026-12-01T12:11:46Z | 4.64 / 9.43 / 20.54 | 4.59 / 9.34 / 20.44 | 5.6 | 1.5 | 219.4 |
| 11 | B6 | B | A/B | 0 | 2026-12-01T12:11:46Z | 2026-12-01T12:11:52Z | 4.59 / 9.34 / 20.44 | 4.70 / 9.28 / 20.36 | 5.5 | 1.5 | 219.4 |
| 12 | A6 | A | A/B | 0 | 2026-12-01T12:11:52Z | 2026-12-01T12:11:57Z | 4.70 / 9.28 / 20.36 | 5.13 / 9.22 / 20.21 | 5.6 | 1.5 | 219.4 |

### 10. First open after upgrading a 0.3.164 database

**Measured on InstaBox macOS 26.6.2 arm64 (12 vCPU).** The source file is the benchmark fixture as exported by the real v0.3.164 (so its schema, its flag-6 tracker triggers and its `sessions_active_goal` predicate are that release's), with every message row duplicated (as in the 2× migration case) plus one BLOB and one text running tool row, `VACUUM`ed, then opened once more by v0.3.164's `Store::open`. It is 407.3 MiB with 49,436 messages (31,640 tool rows), 13 triggers (8 with `json_valid(NEW.content,6)`) and user_version 37. Each sample times one `Store::open` on a fresh copy: trigger repair, start-up recovery and the steady settings. v0.3.165 rebuilds the trackers with a full rescan of every tool message, subagent and team snapshot. So does published v0.3.171 (`20a00a40`), which also installs the PandaOS install-lock columns 0.3.169 added to `sessions`. AFTER also rebuilds the trackers from the source tables. The final tree also rebuilds `sessions_active_goal` once, because its predicate changed (section 13); that index covers the 665 `sessions` rows. AFTER is the probe build (`3551855e3051…`) of commit `51f07d617f13c28beca80da1d4cf9b6c55fe5de5` (Git tree `b99ddcf804526d77ffc239aeb2806145761dab36`, src-tauri subtree `64ccd3c43c0b4d48996f8fe108de2f65093e573e`), plus the throwaway rollback and write probes (probe source tree `dbc328437ad0fd12c249b7eee7cc83225d28ec69`).

| Cache | Build | SHA-256 | Opens | Median (s) | Min..max (s) | Per-process medians (s) | 1-min load |
|---|---|---|---:|---:|---:|---|---|
| cold | v0.3.165 | `71a80d98ddfa8d71…` | 18 | 0.924 | 0.859..0.978 | 0.884, 0.947, 0.975, 0.878, 0.863, 0.937 | 1.6–1.8 |
| cold | v0.3.171 | `54a548430f203480…` | 18 | 0.902 | 0.863..0.984 | 0.866, 0.929, 0.927, 0.900, 0.865, 0.951 | 1.6–1.8 |
| cold | AFTER | `3551855e3051e2ae…` | 18 | 0.981 | 0.884..1.106 | 0.994, 0.891, 0.998, 0.908, 0.983, 0.972 | 1.6–1.8 |
| warm | v0.3.165 | `71a80d98ddfa8d71…` | 8 | 0.724 | 0.670..0.810 | 0.682, 0.730, 0.739, 0.810, 0.671, 0.670, 0.772, 0.719 | 1.4–1.7 |
| warm | v0.3.171 | `54a548430f203480…` | 8 | 0.739 | 0.677..0.800 | 0.677, 0.800, 0.710, 0.709, 0.735, 0.762, 0.744, 0.751 | 1.4–1.7 |
| warm | AFTER | `3551855e3051e2ae…` | 8 | 0.750 | 0.690..0.808 | 0.807, 0.690, 0.808, 0.694, 0.781, 0.716, 0.736, 0.764 | 1.4–1.7 |

- **cold** (std::fs::copy (an APFS clone, so none of the copy's pages are cached) before each open; processes alternated in randomized rounds of one process per build, seed `0x05622417734b35f0`) — AFTER 0.981 s, v0.3.165 0.924 s (1.1× slower on AFTER), v0.3.171 0.902 s (1.1× slower on AFTER).
- **warm** (a byte-for-byte copy written through the OS cache (no clone) just before each open; processes alternated in randomized rounds of one process per build, seed `0xa12d9ce073401ed8`) — AFTER 0.750 s, v0.3.165 0.724 s (1.0× slower on AFTER), v0.3.171 0.739 s (1.0× slower on AFTER).

### 11. Rollback check with real older builds

**InstaBox macOS 26.6.2 arm64 (12 vCPU): 64 archived probe steps validated.** Expected open failures on damaged JSONB are part of the check. Elapsed times are informational.

The seed is the benchmark fixture exported by AFTER plus three running tool rows written with raw SQL under AFTER's triggers: one damaged JSONB (superficially valid, `json_valid(x,4)=1`, strictly invalid, `json_valid(x,8)=0`), one JSON text stored as a BLOB and one plain JSON text. AFTER opens the seed once. Each scenario then takes its own copy of that file and opens it in place with the real `Store::open` of the named release (a throwaway ignored test compiled into that release's own tree, including published tag v0.3.171 (`20a00a40`)) and of AFTER. After every step the probe reads the schema and row counts through a plain connection; its logs keep each trigger's full text and every tracker row. "Tracker triggers" counts the tracker triggers checking `json_valid(NEW.content,2)` (current, v0.3.165 and v0.3.171), `json_valid(NEW.content,6)` (0.3.161–0.3.164, and the tool and subagent triggers of 0.3.156–0.3.158) and the one-argument `json_valid(NEW.content)` (the team triggers of 0.3.156–0.3.158). "Goal index" is the `sessions_active_goal` predicate: current, or the earlier form created by 0.3.156–0.3.171. "Team meta" groups every `architect_team_meta` row as status:valid_json:needs_legacy_cutoff:skip_sync×count. "Legacy team status objects" counts the objects the final tree's legacy cleanup drops: v0.3.154's `architect_team_status` table and its three triggers, and the older `architect_teams_status` and `turn_changes_retained` indexes. AFTER is the probe build (`3551855e3051…`) of commit `51f07d617f13c28beca80da1d4cf9b6c55fe5de5` (Git tree `b99ddcf804526d77ffc239aeb2806145761dab36`, src-tauri subtree `64ccd3c43c0b4d48996f8fe108de2f65093e573e`), plus the throwaway rollback and write probes (probe source tree `dbc328437ad0fd12c249b7eee7cc83225d28ec69`).

| Step | Build | Store::open | Informational ms | Tracker triggers flag 2 / 6 / 1-arg | Goal index | running_tools | running_subagents | architect_team_meta | Team meta | Messages | Subagents | Teams | Seed damaged row kept / tracked | Damaged rows written past v0.3.164 kept / tracked | BLOB row tracked | JSONB tool / subagent tracked | JSONB team meta (status/valid_json) | Legacy team status objects | quick_check |
|---|---|---|---:|---|---|---:|---:|---:|---|---:|---:|---:|---|---|---|---|---|---:|---|
| Seed: AFTER fixture + damaged JSONB, BLOB and text running tool rows | AFTER | — (inspected) | — | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,running:1:0:0x1,stopped:1:0:0x19,waiting:1:0:0x1` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| AFTER opens the seed (the database the current build leaves) | AFTER | ok | 7.5 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.164: v0.3.164 opens a copy | v0.3.164 | expected refusal | 342.5 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.164: AFTER re-opens it | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.164: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.165: v0.3.165 opens a copy | v0.3.165 | ok | 1.5 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.165: AFTER re-opens it | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.165: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.164 without the damaged row: copy with only that row deleted | AFTER | — (inspected) | — | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.164 without the damaged row: v0.3.164 opens it | v0.3.164 | ok | 416.6 | 0 / 8 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.164 without the damaged row: AFTER re-opens it (tracker repair) | AFTER | ok | 358.0 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.164 without the damaged row: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Scenario JSONB trackers: v0.3.164 opens a copy without the damaged row | v0.3.164 | ok | 347.5 | 0 / 8 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Scenario JSONB trackers: JSONB running tool, subagent and team written under v0.3.164's triggers | v0.3.164 | — (inspected) | — | 0 / 8 / 0 | current | 3 | 1 | 41 | `completed:1:0:0x19,interrupted:1:0:0x2,running:1:1:0x1,stopped:1:0:0x19` | 24,720 | 301 | 41 | 0 / 0 | — | 1 | 1 / 1 | running/1 | 0 | ok |
| Scenario JSONB trackers: AFTER re-opens it (tracker repair) | AFTER | ok | 421.1 | 8 / 0 / 0 | current | 2 | 0 | 41 | `NULL:0:0:0x1,completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 301 | 41 | 0 / 0 | — | 1 | 0 / 0 | NULL/0 | 0 | ok |
| Scenario JSONB trackers: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 2 | 0 | 41 | `NULL:0:0:0x1,completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 301 | 41 | 0 / 0 | — | 1 | 0 / 0 | NULL/0 | 0 | ok |
| Forward from v0.3.164 with damaged JSONB: benchmark fixture exported by v0.3.164 | v0.3.164 | — (inspected) | — | 0 / 8 / 0 | earlier | 0 | 0 | 40 | `completed:1:0:0x19,running:1:0:0x1,stopped:1:0:0x19,waiting:1:0:0x1` | 24,717 | 300 | 40 | 0 / 0 | — | 0 | — | — | 0 | ok |
| Forward from v0.3.164 with damaged JSONB: v0.3.164 opens it | v0.3.164 | ok | 2.1 | 0 / 8 / 0 | earlier | 0 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,717 | 300 | 40 | 0 / 0 | — | 0 | — | — | 0 | ok |
| Forward from v0.3.164 with damaged JSONB: two damaged JSONB rows (one tracked) written past v0.3.164's triggers | v0.3.164 | — (inspected) | — | 0 / 8 / 0 | earlier | 1 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | 2 / 1 | 0 | — | — | 0 | ok |
| Forward from v0.3.164 with damaged JSONB: v0.3.164 reopens it | v0.3.164 | ok | 1.2 | 0 / 8 / 0 | earlier | 1 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | 2 / 1 | 0 | — | — | 0 | ok |
| Forward from v0.3.164 with damaged JSONB: AFTER opens it (tracker repair, goal index rebuilt) | AFTER | ok | 356.7 | 8 / 0 / 0 | current | 0 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | 2 / 0 | 0 | — | — | 0 | ok |
| Forward from v0.3.164 with damaged JSONB: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 0 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | 2 / 0 | 0 | — | — | 0 | ok |
| Scenario v0.3.158: v0.3.158 opens a copy | v0.3.158 | expected refusal | 334.0 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.158: AFTER re-opens it | AFTER | ok | 3.1 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.158: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.158 without the damaged row: v0.3.158 opens a copy with only that row deleted | v0.3.158 | ok | 401.8 | 0 / 6 / 2 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.158 without the damaged row: AFTER re-opens it | AFTER | ok | 378.5 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.158 without the damaged row: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.154: v0.3.154 opens a copy | v0.3.154 | ok | 7.1 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 4 | ok |
| Scenario v0.3.154: AFTER re-opens it | AFTER | ok | 3.8 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.154: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.154 without the damaged row: v0.3.154 opens a copy with only that row deleted | v0.3.154 | ok | 6.9 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | — | 1 | — | — | 4 | ok |
| Scenario v0.3.154 without the damaged row: AFTER re-opens it | AFTER | ok | 3.8 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.154 without the damaged row: AFTER opens it again (steady state) | AFTER | ok | 3.1 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.171: v0.3.171 opens a copy | v0.3.171 | ok | 1.5 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.171: AFTER re-opens it | AFTER | ok | 3.3 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Scenario v0.3.171: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Forward from v0.3.171: benchmark fixture exported by v0.3.171 | v0.3.171 | — (inspected) | — | 8 / 0 / 0 | earlier | 0 | 0 | 40 | `completed:1:0:0x19,running:1:0:0x1,stopped:1:0:0x19,waiting:1:0:0x1` | 24,717 | 300 | 40 | 0 / 0 | — | 0 | — | — | 0 | ok |
| Forward from v0.3.171: v0.3.171 opens it | v0.3.171 | ok | 2.4 | 8 / 0 / 0 | earlier | 0 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,717 | 300 | 40 | 0 / 0 | — | 0 | — | — | 0 | ok |
| Forward from v0.3.171: AFTER opens it (goal index rebuilt) | AFTER | ok | 4.0 | 8 / 0 / 0 | current | 0 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,717 | 300 | 40 | 0 / 0 | — | 0 | — | — | 0 | ok |
| Forward from v0.3.171: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 0 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,717 | 300 | 40 | 0 / 0 | — | 0 | — | — | 0 | ok |
| Chain v0.3.164 → v0.3.154 → AFTER: v0.3.164 opens the benchmark fixture it exported | v0.3.164 | ok | 2.2 | 0 / 8 / 0 | earlier | 0 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,717 | 300 | 40 | 0 / 0 | — | 0 | — | — | 0 | ok |
| Chain v0.3.164 → v0.3.154 → AFTER: v0.3.154 opens it and writes a goal, two tool rows and a message | v0.3.154 | ok | 6.8 | 0 / 8 / 0 | earlier | 1 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,720 | 300 | 40 | 0 / 0 | — | 0 | — | — | 4 | ok |
| Chain v0.3.164 → v0.3.154 → AFTER: stale tool, subagent and team tracker rows written past the triggers | v0.3.154 | — (inspected) | — | 0 / 8 / 0 | earlier | 2 | 1 | 40 | `completed:1:0:0x18,interrupted:1:0:0x2,running:1:0:0x1,stopped:1:0:0x19` | 24,721 | 300 | 40 | 0 / 0 | — | 0 | — | — | 4 | ok |
| Chain v0.3.164 → v0.3.154 → AFTER: AFTER opens it (tracker repair, legacy cleanup, goal index rebuilt) | AFTER | ok | 357.5 | 8 / 0 / 0 | current | 1 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,721 | 300 | 40 | 0 / 0 | — | 0 | — | — | 0 | ok |
| Chain v0.3.164 → v0.3.154 → AFTER: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 1 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,721 | 300 | 40 | 0 / 0 | — | 0 | — | — | 0 | ok |
| Writes after rollback to v0.3.165: v0.3.165 opens a copy and writes a goal, two tool rows and a message | v0.3.165 | ok | 1.4 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,723 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.165: AFTER re-opens it | AFTER | ok | 3.4 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,723 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.165: AFTER opens it again (steady state) | AFTER | ok | 3.2 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,723 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.164: v0.3.164 opens a copy and writes a goal, two tool rows and a message | v0.3.164 | ok | 370.7 | 0 / 8 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,722 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.164: AFTER re-opens it | AFTER | ok | 380.9 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,722 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.164: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,722 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.171: v0.3.171 opens a copy and writes a goal, two tool rows and a message | v0.3.171 | ok | 1.4 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,723 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.171: AFTER re-opens it | AFTER | ok | 3.3 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,723 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.171: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,723 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.158: v0.3.158 opens a copy and writes a goal, two tool rows and a message | v0.3.158 | ok | 360.4 | 0 / 6 / 2 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,722 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.158: AFTER re-opens it | AFTER | ok | 380.6 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,722 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.158: AFTER opens it again (steady state) | AFTER | ok | 3.5 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,722 | 300 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.154: v0.3.154 opens a copy and writes a goal, two tool rows and a message | v0.3.154 | ok | 7.0 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,723 | 300 | 40 | 1 / 0 | — | 1 | — | — | 4 | ok |
| Writes after rollback to v0.3.154: AFTER re-opens it | AFTER | ok | 4.3 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,723 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Writes after rollback to v0.3.154: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | 3 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,723 | 300 | 40 | 1 / 0 | — | 1 | — | — | 0 | ok |
| Damaged subagent: candidate opens the isolated subagent fixture | AFTER | ok | 3.4 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 301 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |
| Damaged subagent: v0.3.154 opens the isolated subagent fixture | v0.3.154 | expected refusal | 5.3 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 301 | 40 | 0 / 0 | — | 1 | — | — | 4 | ok |
| Damaged subagent: candidate reopens after the rollback attempt | AFTER | ok | 3.5 | 8 / 0 / 0 | current | 2 | 0 | 40 | `completed:1:0:0x19,interrupted:1:0:0x2,stopped:1:0:0x19` | 24,719 | 301 | 40 | 0 / 0 | — | 1 | — | — | 0 | ok |

Open errors, verbatim:

- Scenario v0.3.164: v0.3.164 opens a copy: `malformed JSON`
- Scenario v0.3.158: v0.3.158 opens a copy: `malformed JSON`
- Damaged subagent: v0.3.154 opens the isolated subagent fixture: `malformed JSON`

Across these steps, the 1-minute load ranged from 0.8–1.2.

**Damaged JSONB and older releases.** v0.3.164 cannot open the final tree's file while it holds the damaged row: its `Store::open` sees tracker triggers that are not its own, rebuilds the trackers with a rescan that evaluates `json_valid(content,6)` (true for superficially valid JSONB) and then `json_extract`, which raises `malformed JSON`. The repair transaction rolls back, so the file keeps the current triggers and every row, and the final tree reopens it normally. v0.3.165 opens the same file in milliseconds because its triggers already match. Without the damaged row v0.3.164 installs its flag-6 triggers and the final tree rebuilds the trackers in 358.0 ms. The same rebuild runs in 0.3.156–0.3.158 (next paragraphs), and v0.3.164's reopen of a file in its own form (the forward scenario) shows the failure needs that rebuild: it is not a failure to read a damaged row at all.

**JSONB trackers.** A copy of the seed without the damaged row is opened by v0.3.164, which installs its flag-6 triggers. With raw SQL under those triggers (`add_jsonb.py.txt`) it then gets a running tool message, a running subagent and a running team snapshot, each stored as a JSONB BLOB. v0.3.164's triggers track all three; the current flag-2 predicate tracks none. The full rebuild removes the JSONB tool and subagent entries and changes the team's meta from `running/1` to `NULL/0`.

**Forward from a database v0.3.164 wrote, with damaged JSONB.** The file is the benchmark fixture exported by the real v0.3.164 (`fixture_v0.3.164_export.txt`), so its schema, its eight flag-6 tracker triggers and its `sessions_active_goal` predicate are that release's. v0.3.164 opens it, then `add_damaged_0164.py.txt` writes two damaged JSONB running tool rows, `r11_damaged` untracked and `r11_damaged_tracked` with a `running_tools` row, as if a tracked row had been damaged on disk. A plain INSERT of such a row fails under v0.3.164's triggers with `malformed JSON` (flag 6 accepts it, then `json_extract` raises), so the script drops the three `running_tools` triggers, writes the rows and recreates the triggers from their stored SQL in one transaction (they are then newer than the subagent and team triggers; each stop/start pair keeps its order). v0.3.164 reopens the file without error: its triggers are its own, so it runs no tracker rebuild. The final tree then opens it in 356.7 ms: it rebuilds the trackers under flag 2, rebuilds `sessions_active_goal` with the current predicate, and drops the tracked damaged row from `running_tools` (a BLOB that fails the current predicate). Both damaged rows keep their exact bytes, the untracked one stays untracked, every row count is unchanged (24,719 messages) and `quick_check` is ok. The next open is steady.

**Rollback to v0.3.158 (the 0.3.156–0.3.158 trigger form).** With the seed's damaged row, v0.3.158 fails exactly like v0.3.164: `malformed JSON`, and the file keeps the current triggers and every row. Without it, v0.3.158 replaces the triggers with its own form (six flag-6 tool and subagent triggers, two one-argument team triggers). The final tree rebuilds the trackers (378 ms on this 1× fixture) and returns to the canonical triggers with the same tracker contents and row counts. The final tree reopens the failed copy in milliseconds.

**Rollback to v0.3.154 (before the v38 objects).** v0.3.154 opens the file with or without the damaged tool row: it knows nothing of the trackers, so it has nothing to rebuild, and they stay in place. It adds its own `architect_team_status` triggers (16 triggers instead of 13). The final tree removes those legacy objects on its next open in a few milliseconds, with the trackers and every row count unchanged.

**Damaged JSONB in a subagent row.** On a separate copy containing the same damaged bytes in a subagent alone, v0.3.154 failed its startup subagent query with `malformed JSON`. The candidate opened the file before and after the attempted rollback and preserved the subagent bytes. Rolling this database back to v0.3.154 requires a known-good backup.

**Rollback to v0.3.171 (`20a00a40`).** This build includes the PandaOS install-lock columns 0.3.169 added, which the final tree also adds. It opens the final tree's file, damaged row included, in 1.5 ms with the triggers untouched, and the final tree reopens it in 3.3 ms.

**Forward from a database v0.3.171 wrote.** The benchmark fixture exported by the real v0.3.171 (`fixture_v0.3.171_export.txt`) already has the current tracker triggers and the install-lock columns, but the earlier goal index. After v0.3.171 opens it, the final tree's first open rebuilds only that index, in 4.0 ms, with the triggers, tracker contents and every row count unchanged (24,717 messages); the next open took 3.0 ms.

**Chain: a database v0.3.164 wrote, opened by v0.3.154, then by the final tree.** v0.3.164 opens the benchmark fixture it exported (its eight flag-6 tracker triggers and the earlier goal index). v0.3.154 then opens it and writes through its own `Store` API (`r14_write.rs.txt`); it keeps v0.3.164's triggers, which SQLite still fires, so its running tool row is tracked, and adds its legacy team status objects (4: the `architect_team_status` table and its three triggers, so 16 triggers in all). `add_stale_0154.py.txt` then writes, past the triggers, the following stale entries: a `running_tools` row for a completed tool message, a `running_subagents` row for a subagent that does not exist, and a `running` status on the meta row of a completed team. The final tree's next open does everything at once, in 357.5 ms: it removes the legacy objects, rebuilds the trackers under flag 2, removes the stale tool and subagent entries, restores the completed team’s status, rebuilds `sessions_active_goal` with the current predicate and pauses the goal v0.3.154 wrote through it. Every row count is unchanged (24,721 messages), both tool rows keep their content with only the running one tracked, the team meta is back to its pre-stale digest, the tool tracker drift is 0, the goal index returns the same active goals as a scan and `quick_check` is ok. The next open is steady and prints nothing.

**Writes after a rollback.** Each older build opens its own copy of the file the final tree left (v0.3.164 and v0.3.158 without the seed's damaged row, which they cannot open) and then writes through its own `Store` API (`r14_write.rs.txt`): `resume` and `record_goal` give one Codex task a resume id and an active goal, `tool_message` inserts a running tool row and updates it to completed, inserts a second running tool row, and `message` adds an assistant message. The final tree then reopens the file twice. "Tracker drift" counts the tool rows the current tracker predicate selects that `running_tools` lacks, plus the tracker rows it does not select; "Active goals" compares a lookup forced through `sessions_active_goal` (`INDEXED BY`, which fails unless the index has the current predicate) with a scan.

| Step | Build | Store::open | Informational ms | Tracker triggers flag 2 / 6 / 1-arg | Goal index | R14 goal (thread:status) | R14 tool rows (id:status:tracked) | R14 messages | Tracker drift | Active goals index / scan | Messages | quick_check |
|---|---|---|---:|---|---|---|---|---:|---:|---|---:|---|
| Writes after rollback to v0.3.165: v0.3.165 opens a copy and writes a goal, two tool rows and a message | v0.3.165 | ok | 1.4 | 8 / 0 / 0 | current | `r14-v0.3.165:active` | `r14_v0.3.165_done:completed:0,r14_v0.3.165_running:running:1` | 1 | 0 | 1 / 1 | 24,723 | ok |
| Writes after rollback to v0.3.165: AFTER re-opens it | AFTER | ok | 3.4 | 8 / 0 / 0 | current | `r14-v0.3.165:paused` | `r14_v0.3.165_done:completed:0,r14_v0.3.165_running:running:1` | 1 | 0 | 0 / 0 | 24,723 | ok |
| Writes after rollback to v0.3.165: AFTER opens it again (steady state) | AFTER | ok | 3.2 | 8 / 0 / 0 | current | `r14-v0.3.165:paused` | `r14_v0.3.165_done:completed:0,r14_v0.3.165_running:running:1` | 1 | 0 | 0 / 0 | 24,723 | ok |
| Writes after rollback to v0.3.164: v0.3.164 opens a copy and writes a goal, two tool rows and a message | v0.3.164 | ok | 370.7 | 0 / 8 / 0 | current | `r14-v0.3.164:active` | `r14_v0.3.164_done:completed:0,r14_v0.3.164_running:running:1` | 1 | 0 | 1 / 1 | 24,722 | ok |
| Writes after rollback to v0.3.164: AFTER re-opens it | AFTER | ok | 380.9 | 8 / 0 / 0 | current | `r14-v0.3.164:paused` | `r14_v0.3.164_done:completed:0,r14_v0.3.164_running:running:1` | 1 | 0 | 0 / 0 | 24,722 | ok |
| Writes after rollback to v0.3.164: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | `r14-v0.3.164:paused` | `r14_v0.3.164_done:completed:0,r14_v0.3.164_running:running:1` | 1 | 0 | 0 / 0 | 24,722 | ok |
| Writes after rollback to v0.3.171: v0.3.171 opens a copy and writes a goal, two tool rows and a message | v0.3.171 | ok | 1.4 | 8 / 0 / 0 | current | `r14-v0.3.171:active` | `r14_v0.3.171_done:completed:0,r14_v0.3.171_running:running:1` | 1 | 0 | 1 / 1 | 24,723 | ok |
| Writes after rollback to v0.3.171: AFTER re-opens it | AFTER | ok | 3.3 | 8 / 0 / 0 | current | `r14-v0.3.171:paused` | `r14_v0.3.171_done:completed:0,r14_v0.3.171_running:running:1` | 1 | 0 | 0 / 0 | 24,723 | ok |
| Writes after rollback to v0.3.171: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | `r14-v0.3.171:paused` | `r14_v0.3.171_done:completed:0,r14_v0.3.171_running:running:1` | 1 | 0 | 0 / 0 | 24,723 | ok |
| Writes after rollback to v0.3.158: v0.3.158 opens a copy and writes a goal, two tool rows and a message | v0.3.158 | ok | 360.4 | 0 / 6 / 2 | current | `r14-v0.3.158:active` | `r14_v0.3.158_done:completed:0,r14_v0.3.158_running:running:1` | 1 | 0 | 1 / 1 | 24,722 | ok |
| Writes after rollback to v0.3.158: AFTER re-opens it | AFTER | ok | 380.6 | 8 / 0 / 0 | current | `r14-v0.3.158:paused` | `r14_v0.3.158_done:completed:0,r14_v0.3.158_running:running:1` | 1 | 0 | 0 / 0 | 24,722 | ok |
| Writes after rollback to v0.3.158: AFTER opens it again (steady state) | AFTER | ok | 3.5 | 8 / 0 / 0 | current | `r14-v0.3.158:paused` | `r14_v0.3.158_done:completed:0,r14_v0.3.158_running:running:1` | 1 | 0 | 0 / 0 | 24,722 | ok |
| Writes after rollback to v0.3.154: v0.3.154 opens a copy and writes a goal, two tool rows and a message | v0.3.154 | ok | 7.0 | 8 / 0 / 0 | current | `r14-v0.3.154:active` | `r14_v0.3.154_done:completed:0,r14_v0.3.154_running:running:1` | 1 | 0 | 1 / 1 | 24,723 | ok |
| Writes after rollback to v0.3.154: AFTER re-opens it | AFTER | ok | 4.3 | 8 / 0 / 0 | current | `r14-v0.3.154:paused` | `r14_v0.3.154_done:completed:0,r14_v0.3.154_running:running:1` | 1 | 0 | 0 / 0 | 24,723 | ok |
| Writes after rollback to v0.3.154: AFTER opens it again (steady state) | AFTER | ok | 3.0 | 8 / 0 / 0 | current | `r14-v0.3.154:paused` | `r14_v0.3.154_done:completed:0,r14_v0.3.154_running:running:1` | 1 | 0 | 0 / 0 | 24,723 | ok |

Every write succeeded through the older build's own API, under the triggers its open left (v0.3.164 and v0.3.158 first replace the final tree's with their own forms, as above; v0.3.154, which predates the trackers, writes under the final tree's triggers, which SQLite still fires, and adds its legacy team status triggers). On the final tree's reopen the triggers are current again, the goal index has the current predicate and returns the same active goals as a scan, the start-up step paused the goal the older build wrote (it reads that index), both tool rows keep their content, only the running one is tracked, and the tracker drift is 0, with every row count and `quick_check` unchanged.

**Goal index.** Older releases create `sessions_active_goal` with `IF NOT EXISTS`, so in every scenario that starts from the final tree's file they leave its current predicate in place. Only the files v0.3.164 and v0.3.171 created carry the earlier predicate, and the final tree rebuilt it.

**Tracker contents.** Every `running_tools` and `running_subagents` row with its source row's storage type, and the `architect_team_meta` row of each team stored as a BLOB, at the steps marked for it. (The R9/R10 probe's all-teams summary put `count(*)` inside its `GROUP BY` key, which SQLite rejects; this probe fixes it, and its result is the "Team meta" column.)

**Scenario JSONB trackers: JSONB running tool, subagent and team written under v0.3.164's triggers** (v0.3.164, `14_v0.3.164_report.txt`):

```text
running_tools message_id=24719 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_blob typeof=blob
running_tools message_id=24720 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_text_running typeof=text
running_tools message_id=24721 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r10_jsonb_tool typeof=blob
running_subagents session_id=008717a5-d75d-46c6-8e68-406f9f4e986d id=r10_jsonb_subagent typeof=blob
architect_team_meta session_id=008717a5-d75d-46c6-8e68-406f9f4e986d status=running valid_json=1 needs_legacy_cutoff=1 skip_sync=0 typeof=blob
```

**Scenario JSONB trackers: AFTER re-opens it (tracker repair)** (AFTER, `15_after_open.txt`):

```text
running_tools message_id=24719 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_blob typeof=blob
running_tools message_id=24720 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_text_running typeof=text
architect_team_meta session_id=008717a5-d75d-46c6-8e68-406f9f4e986d status=NULL valid_json=0 needs_legacy_cutoff=0 skip_sync=0 typeof=blob
```

**Scenario JSONB trackers: AFTER opens it again (steady state)** (AFTER, `16_after_open.txt`):

```text
running_tools message_id=24719 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_blob typeof=blob
running_tools message_id=24720 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_text_running typeof=text
architect_team_meta session_id=008717a5-d75d-46c6-8e68-406f9f4e986d status=NULL valid_json=0 needs_legacy_cutoff=0 skip_sync=0 typeof=blob
```

**Forward from v0.3.164 with damaged JSONB: two damaged JSONB rows (one tracked) written past v0.3.164's triggers** (v0.3.164, `19_v0.3.164_report.txt`):

```text
running_tools message_id=24719 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r11_damaged_tracked typeof=blob
```

**Forward from v0.3.164 with damaged JSONB: v0.3.164 reopens it** (v0.3.164, `20_v0.3.164_open.txt`):

```text
running_tools message_id=24719 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r11_damaged_tracked typeof=blob
```

**Forward from v0.3.164 with damaged JSONB: AFTER opens it (tracker repair, goal index rebuilt)** (AFTER, `21_after_open.txt`):

```text
```

**Forward from v0.3.164 with damaged JSONB: AFTER opens it again (steady state)** (AFTER, `22_after_open.txt`):

```text
```

**Chain v0.3.164 → v0.3.154 → AFTER: stale tool, subagent and team tracker rows written past the triggers** (v0.3.154, `44_v0.3.154_report.txt`):

```text
running_tools message_id=24720 session_id=037320b2-5e53-4166-a593-72af61a2a32c tool_id=r14_v0.3.154_running typeof=text
running_tools message_id=24722 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r17_stale_tool typeof=text
running_subagents session_id=008717a5-d75d-46c6-8e68-406f9f4e986d id=r17_gone_subagent typeof=null
```

**Chain v0.3.164 → v0.3.154 → AFTER: AFTER opens it (tracker repair, legacy cleanup, goal index rebuilt)** (AFTER, `45_after_open.txt`):

```text
running_tools message_id=24720 session_id=037320b2-5e53-4166-a593-72af61a2a32c tool_id=r14_v0.3.154_running typeof=text
```

**Writes after rollback to v0.3.165: AFTER re-opens it** (AFTER, `48_after_open.txt`):

```text
running_tools message_id=24719 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_blob typeof=blob
running_tools message_id=24720 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_text_running typeof=text
running_tools message_id=24723 session_id=037320b2-5e53-4166-a593-72af61a2a32c tool_id=r14_v0.3.165_running typeof=text
```

**Writes after rollback to v0.3.164: AFTER re-opens it** (AFTER, `51_after_open.txt`):

```text
running_tools message_id=24719 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_blob typeof=blob
running_tools message_id=24720 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_text_running typeof=text
running_tools message_id=24723 session_id=037320b2-5e53-4166-a593-72af61a2a32c tool_id=r14_v0.3.164_running typeof=text
```

**Writes after rollback to v0.3.171: AFTER re-opens it** (AFTER, `54_after_open.txt`):

```text
running_tools message_id=24719 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_blob typeof=blob
running_tools message_id=24720 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_text_running typeof=text
running_tools message_id=24723 session_id=037320b2-5e53-4166-a593-72af61a2a32c tool_id=r14_v0.3.171_running typeof=text
```

**Writes after rollback to v0.3.158: AFTER re-opens it** (AFTER, `57_after_open.txt`):

```text
running_tools message_id=24719 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_blob typeof=blob
running_tools message_id=24720 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_text_running typeof=text
running_tools message_id=24723 session_id=037320b2-5e53-4166-a593-72af61a2a32c tool_id=r14_v0.3.158_running typeof=text
```

**Writes after rollback to v0.3.154: AFTER re-opens it** (AFTER, `60_after_open.txt`):

```text
running_tools message_id=24719 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_blob typeof=blob
running_tools message_id=24720 session_id=008717a5-d75d-46c6-8e68-406f9f4e986d tool_id=r9_text_running typeof=text
running_tools message_id=24723 session_id=037320b2-5e53-4166-a593-72af61a2a32c tool_id=r14_v0.3.154_running typeof=text
```

### 12. Historical tree delta

The A/B, ablation and migration runs above measured Git tree `d15b6726b2ef835c586529eadd7fa0777755b0bf` (src-tauri subtree `3e7309b4454b430080c434b374094b967e811961`). This check's A tree, the release candidate when it ran, is `23057ee50a59977071d7f404b6fb91445e075d8a` (src-tauri subtree `9ed3273ecd1e723a9357a4d3b0b86f490d2631a1`). Both subtrees were computed from a temporary Git index of the exact source that was built. Between the two, only these src-tauri files changed:

- `src-tauri/src/storage/sql.rs` (startup guard): `PAUSE_GOALS_SQL` reads `$.status` only inside `CASE WHEN json_valid(goal_state) THEN … END` (the new `active_goal_pred!`), so one malformed `goal_state` no longer fails startup recovery
- `src-tauri/src/storage/schema_v38.rs` (index and repair): `sessions_active_goal` is created with that same predicate, and `repair_v38_objects` rebuilds an index left with the 0.3.156–0.3.168 predicate (`stale_goal_index`), reading its SQL in the same single `sqlite_master` pass
- `src-tauri/src/storage/subagents.rs` (hot path and guard): `subagent_rows` returns the task's row count as an uncorrelated subquery column of its list query instead of a second statement (still run alone when the list is empty); `finish_task_operation` guards `goal_state` the same way in its `task_stage` CASE
- `src-tauri/src/jev_decisions.rs` (guard): `saved_diff` reads a damaged `turn_change_files.detail` as unavailable instead of failing the assessment
- `src-tauri/src/message_queue/tests.rs` (tests): new tests only
- `src-tauri/src/storage/schema_v38/tests_goal_index.rs` (tests): new tests only
- `src-tauri/src/storage/schema_v38/tests_trigger_swap.rs` (tests): tests only
- `src-tauri/src/storage/tests_messages.rs` (tests): tests only
- `src-tauri/src/storage/tests_messages_tx.rs` (tests): new tests only
- `src-tauri/src/storage/tests_subagents.rs` (tests): new tests only

Sections 1–9 keep the A/B results of the earlier tree and were not re-run. The delta is not only guards and tests: `subagent_rows` (case `thread_open_subagent_rows`) and the startup goal pause (`startup_open_recovery` and every other case that opens a store) are on measured paths. So this section runs the same 54-case `db_bench_all` from both trees in randomized adjacent pairs: B is the earlier tree and A the candidate tree, each built with only the throwaway rollback probe added (it adds one ignored test and changes no storage code).

| Binary | Tree | SHA-256 |
|---|---|---|
| B | `d15b6726b2ef…` | `42b18fac4ae09bf5ebdd22cbd5a2395d605f7dc151fb2c5a14edb82290ecbe1b` |
| A | `23057ee50a59…` | `41cae975c43084730966bfe633f65ee86e562a6c5bf2ecf3fdcc1e6a5988431d` |

The A/B order was A1 B1 B2 A2 B3 A3 B4 A4 B5 A5 A6 B6. The BEFORE slots sum to 38 and the AFTER slots to 40. The order of each adjacent pair was drawn at random (Python random.Random(secrets.randbits(64)): coin flip per adjacent A/B pair, seed `0xfc0fb3bcf7f177c8`), so the six-pair sign-flip test is a randomization test of the run order actually used. The 924-way permutation p- and q-values additionally assume exchangeability across all 12 slots, including drift between pairs.

The shared 16-core host was under substantial load. The 1-minute load across these starts and ends was 5.9–52.8. All 12 processes exited 0 with identical case names, notes, order and n. A Rust build in another checkout was running at the start of 12 of the 12 processes (`benchmark_build_overlap.log`). At this load the check can only rule out large changes; it does not replace the quiet-host A/B.

- **Faster on the A tree** — 0. none.
- **Slower on the A tree** — 0. none.
- **No significant change** — 54.

Cases on a changed path:

| Case | Earlier tree median ms | A tree median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `startup_open_recovery` | 24.729 | 26.606 | 0.93× | 1.01× | 0.9654 | 0.9957 | 1.0000 | neutral |
| `startup_open_reopen` | 1.674 | 1.296 | 1.29× | 0.98× | 0.9481 | 0.9957 | 1.0000 | neutral |
| `thread_open_subagent_rows` | 0.460 | 0.360 | 1.28× | 1.02× | 0.7035 | 0.9957 | 1.0000 | neutral |

<details><summary>All 54 cases</summary>

| Case | B median ms | A median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `startup_open_recovery` | 24.729 | 26.606 | 0.93× | 1.01× | 0.9654 | 0.9957 | 1.0000 | neutral |
| `startup_open_reopen` | 1.674 | 1.296 | 1.29× | 0.98× | 0.9481 | 0.9957 | 1.0000 | neutral |
| `sidebar_sessions` | 0.871 | 0.811 | 1.07× | 1.00× | 0.8182 | 0.9957 | 1.0000 | neutral |
| `sidebar_sessions_and_reconcile` | 0.895 | 0.879 | 1.02× | 0.98× | 0.7078 | 0.9957 | 1.0000 | neutral |
| `agents_dock_snapshot` | 1.226 | 0.910 | 1.35× | 0.98× | 0.5931 | 0.9957 | 1.0000 | neutral |
| `single_session_lookup` | 0.00784 | 0.00448 | 1.75× | 1.03× | 0.3074 | 0.9957 | 1.0000 | neutral |
| `control_pk_lookup_500` | 0.749 | 0.551 | 1.36× | 1.00× | 0.8766 | 0.9957 | 1.0000 | neutral |
| `control_write_50` | 0.844 | 0.632 | 1.33× | 1.21× | 0.7035 | 0.9957 | 1.0000 | neutral |
| `thread_open_message_page` | 0.217 | 0.216 | 1.00× | 0.99× | 0.6494 | 0.9957 | 1.0000 | neutral |
| `thread_open_subagent_rows` | 0.460 | 0.360 | 1.28× | 1.02× | 0.7035 | 0.9957 | 1.0000 | neutral |
| `prompt_activity_calendar` | 2.872 | 1.965 | 1.46× | 1.04× | 0.9113 | 0.9957 | 1.0000 | neutral |
| `search_tasks_project` | 0.671 | 0.530 | 1.27× | 1.11× | 0.9459 | 0.9957 | 1.0000 | neutral |
| `search_tasks_project_miss` | 0.451 | 0.378 | 1.20× | 0.99× | 0.4004 | 0.9957 | 1.0000 | neutral |
| `workspace_root_lookup` | 0.01414 | 0.01239 | 1.14× | 0.94× | 0.7186 | 0.9957 | 1.0000 | neutral |
| `workspace_root_lock_hold` | 0.00243 | 0.00232 | 1.05× | 1.02× | 0.4394 | 0.9957 | 1.0000 | neutral |
| `user_turns_count` | 0.01431 | 0.01103 | 1.30× | 1.01× | 0.6905 | 0.9957 | 1.0000 | neutral |
| `imported_task_lookup` | 0.00121 | 0.00116 | 1.04× | 0.97× | 0.8896 | 0.9957 | 1.0000 | neutral |
| `due_limit_resumes` | 0.00764 | 0.00615 | 1.24× | 1.02× | 0.9113 | 0.9957 | 1.0000 | neutral |
| `schedules_list_session` | 0.00809 | 0.00698 | 1.16× | 1.02× | 0.9762 | 0.9957 | 1.0000 | neutral |
| `update_link_states_20` | 0.258 | 0.231 | 1.12× | 1.11× | 0.5195 | 0.9957 | 1.0000 | neutral |
| `reorder_sessions_500` | 1.479 | 1.222 | 1.21× | 1.18× | 0.7684 | 0.9957 | 1.0000 | neutral |
| `architect_active_scan/scheduler_query` | 0.254 | 0.222 | 1.14× | 1.02× | 0.9069 | 0.9957 | 1.0000 | neutral |
| `architect_active_scan/watchdog_reconcile` | 0.00418 | 0.00393 | 1.06× | 0.98× | 0.9762 | 0.9957 | 1.0000 | neutral |
| `architect_active_scan/watchdog_stale_candidates` | 0.01746 | 0.01653 | 1.06× | 0.97× | 0.4524 | 0.9957 | 1.0000 | neutral |
| `architect_active_scan/is_active_500` | 0.558 | 0.512 | 1.09× | 0.99× | 0.6818 | 0.9957 | 1.0000 | neutral |
| `architect_active_scan/load_active` | 0.160 | 0.152 | 1.06× | 1.03× | 0.4242 | 0.9957 | 1.0000 | neutral |
| `remote_mirror_ops/of` | 0.00235 | 0.00226 | 1.04× | 1.03× | 0.7511 | 0.9957 | 1.0000 | neutral |
| `remote_mirror_ops/unfinished_cut_lookup` | 0.00149 | 0.00132 | 1.13× | 1.01× | 0.9892 | 0.9957 | 1.0000 | neutral |
| `remote_mirror_ops/message_page` | 0.195 | 0.183 | 1.07× | 1.01× | 0.5195 | 0.9957 | 1.0000 | neutral |
| `bots_log_and_shared_channels/failover_switches` | 0.01224 | 0.01097 | 1.12× | 0.98× | 0.9913 | 0.9957 | 1.0000 | neutral |
| `bots_log_and_shared_channels/log` | 0.03431 | 0.03256 | 1.05× | 0.99× | 0.7316 | 0.9957 | 1.0000 | neutral |
| `bots_log_and_shared_channels/log_interleaved` | 0.03825 | 0.03265 | 1.17× | 1.42× | 0.7035 | 0.9957 | 1.0000 | neutral |
| `bots_log_and_shared_channels/activity_page` | 0.03281 | 0.02796 | 1.17× | 1.02× | 0.8009 | 0.9957 | 1.0000 | neutral |
| `bots_log_and_shared_channels/list` | 0.01437 | 0.00846 | 1.70× | 1.01× | 0.3074 | 0.9957 | 1.0000 | neutral |
| `bots_log_and_shared_channels/detail` | 0.05708 | 0.05369 | 1.06× | 1.03× | 0.6948 | 0.9957 | 1.0000 | neutral |
| `bots_log_and_shared_channels/delivery_lookups` | 0.02350 | 0.01787 | 1.32× | 1.13× | 0.9913 | 0.9957 | 1.0000 | neutral |
| `streaming_tool_upserts_50` | 5.056 | 2.848 | 1.78× | 0.99× | 0.9913 | 0.9957 | 1.0000 | neutral |
| `streaming_message_inserts_50` | 3.916 | 2.224 | 1.76× | 1.00× | 0.9740 | 0.9957 | 1.0000 | neutral |
| `turn_end_finish_tools_and_subagents` | 0.457 | 0.354 | 1.29× | 1.17× | 0.8701 | 0.9957 | 1.0000 | neutral |
| `turn_changes_persist` | 0.509 | 0.423 | 1.21× | 1.17× | 0.8247 | 0.9957 | 1.0000 | neutral |
| `turn_changes_persist_solo_history` | 0.526 | 0.498 | 1.06× | 1.47× | 0.8983 | 0.9957 | 1.0000 | neutral |
| `turn_changes_persist_dense_team` | 1.817 | 1.706 | 1.07× | 1.06× | 0.8788 | 0.9957 | 1.0000 | neutral |
| `turn_changes_persist_merged_team` | 1.823 | 2.553 | 0.71× | 1.08× | 0.7229 | 0.9957 | 1.0000 | neutral |
| `remote_mirror_ops/store_page_10` | 0.425 | 0.738 | 0.58× | 1.40× | 0.3658 | 0.9957 | 1.0000 | neutral |
| `remote_mirror_ops/save_subagents_5` | 0.191 | 0.241 | 0.79× | 1.03× | 0.8571 | 0.9957 | 1.0000 | neutral |
| `remote_mirror_ops/save_subagents_5_changing` | 0.312 | 0.278 | 1.12× | 1.17× | 0.9719 | 0.9957 | 1.0000 | neutral |
| `message_queue_ops` | 0.08498 | 0.07423 | 1.14× | 1.33× | 0.7511 | 0.9957 | 1.0000 | neutral |
| `attachments_link_batch` | 1.789 | 1.337 | 1.34× | 1.15× | 0.9416 | 0.9957 | 1.0000 | neutral |
| `subagent_state_flush` | 0.758 | 0.554 | 1.37× | 1.02× | 0.9957 | 0.9957 | 1.0000 | neutral |
| `conversation_fork_200` | 20.573 | 14.686 | 1.40× | 1.05× | 0.5216 | 0.9957 | 1.0000 | neutral |
| `delete_moodboard_64_images` | 47.652 | 53.628 | 0.89× | 1.46× | 0.6883 | 0.9957 | 1.0000 | neutral |
| `delete_project_cascade` | 201.960 | 220.891 | 0.91× | 1.83× | 0.7944 | 0.9957 | 1.0000 | neutral |
| `architect_team_save` | 0.113 | 0.118 | 0.96× | 1.00× | 0.2987 | 0.9957 | 1.0000 | neutral |
| `architect_team_save_1mb` | 0.644 | 0.829 | 0.78× | 1.05× | 0.2316 | 0.9957 | 1.0000 | neutral |

</details>

Raw run log for this comparison (12 attempts in execution order):

| Slot | Run | Binary | Workload | Exit | Start (UTC) | End (UTC) | Start load 1/5/15 | End load 1/5/15 | Bench total (s) | Fixture build (s) | File (MiB) |
|---:|---|---|---|---:|---|---|---|---|---:|---:|---:|
| 1 | A1 | A | A/B | 0 | 2026-12-01T13:22:23Z | 2026-12-01T13:22:43Z | 7.31 / 25.52 / 31.06 | 6.83 / 24.22 / 30.47 | 18.4 | 2.4 | 219.4 |
| 2 | B1 | B | A/B | 0 | 2026-12-01T13:22:43Z | 2026-12-01T13:23:00Z | 6.83 / 24.22 / 30.47 | 5.97 / 22.90 / 29.85 | 16.2 | 2.6 | 219.4 |
| 3 | B2 | B | A/B | 0 | 2026-12-01T13:23:00Z | 2026-12-01T13:23:15Z | 5.97 / 22.90 / 29.85 | 5.94 / 22.05 / 29.42 | 15.3 | 2.5 | 219.4 |
| 4 | A2 | A | A/B | 0 | 2026-12-01T13:23:15Z | 2026-12-01T13:23:30Z | 5.94 / 22.05 / 29.42 | 6.15 / 21.31 / 29.03 | 15.1 | 2.5 | 219.4 |
| 5 | B3 | B | A/B | 0 | 2026-12-01T13:23:30Z | 2026-12-01T13:23:50Z | 6.15 / 21.31 / 29.03 | 6.94 / 20.52 / 28.56 | 19.2 | 4.6 | 219.4 |
| 6 | A3 | A | A/B | 0 | 2026-12-01T13:23:50Z | 2026-12-01T13:24:07Z | 6.94 / 20.52 / 28.56 | 7.04 / 19.87 / 28.19 | 17.1 | 2.5 | 219.4 |
| 7 | B4 | B | A/B | 0 | 2026-12-01T13:24:07Z | 2026-12-01T13:24:35Z | 7.04 / 19.87 / 28.19 | 15.78 / 20.75 / 28.22 | 27.6 | 5.6 | 219.4 |
| 8 | A4 | A | A/B | 0 | 2026-12-01T13:26:35Z | 2026-12-01T13:27:22Z | 39.78 / 27.30 / 29.75 | 52.01 / 32.06 / 31.37 | 47.1 | 13.9 | 219.4 |
| 9 | B5 | B | A/B | 0 | 2026-12-01T13:29:22Z | 2026-12-01T13:30:03Z | 52.79 / 38.61 / 34.02 | 48.30 / 39.38 / 34.52 | 40.7 | 13.3 | 219.4 |
| 10 | A5 | A | A/B | 0 | 2026-12-01T13:32:03Z | 2026-12-01T13:32:55Z | 46.58 / 39.08 / 34.87 | 46.78 / 40.54 / 35.66 | 51.5 | 16.9 | 219.4 |
| 11 | A6 | A | A/B | 0 | 2026-12-01T13:34:55Z | 2026-12-01T13:35:01Z | 21.31 / 33.99 / 33.77 | 20.24 / 33.56 / 33.62 | 6.4 | 1.5 | 219.4 |
| 12 | B6 | B | A/B | 0 | 2026-12-01T13:37:01Z | 2026-12-01T13:37:14Z | 15.54 / 26.97 / 30.96 | 17.14 / 26.75 / 30.81 | 12.3 | 3.7 | 219.4 |

**Historical probe tree after this check.** Git tree `147cd98a06be3dd1c850748d354b56fcb11d61a4` has src-tauri subtree `b1940eb1ef07ac58dcef2821c5a01d126e7568ee`. Between this check's A tree `23057ee50a59…` (src-tauri `9ed3273ecd1e…`) and the historical probe tree, apart from the upstream commits below, only these src-tauri files changed (`historical-final.txt`):

- `src-tauri/src/agent_updates.rs` (install guard): the agent-update install guard's active-goal query becomes `ACTIVE_GOAL_SQL`, built from `active_goal_pred!`, so it reads the `sessions_active_goal` partial index instead of scanning `sessions` and skips a damaged `goal_state`; its test of the query plan and of damaged, paused and active goals is in `agent_updates/tests_active_goal.rs`
- `src-tauri/src/jev_decisions.rs` (guard): `saved_diff` reads a damaged `turn_changes.summary` as an incomplete diff with no files listed (`saved_summary_select!`, with the `json_each` source guarded the same way) instead of failing the assessment; its test fixture helpers and damaged-JSON tests, including a damaged-summary test, move out of `mod tests` into `jev_decisions/tests/`
- `src-tauri/src/storage.rs` (visibility and rebase): re-exports `active_goal_pred!` to the crate (`pub(crate) use sql::active_goal_pred;`); from upstream 0.3.169 it also declares `mod pandaos_lock` and calls `pandaos_lock::ensure_install_lock_columns` in `Store::open` after `repair_v38_objects`, which adds the three PandaOS install-lock columns to `sessions` when missing and applies any lock the legacy install-lock sidecar file lists (three `pragma_table_info` lookups and a sidecar read; no write lock when the columns are present and no lock is pending)
- `src-tauri/src/storage/sql.rs` (visibility): `active_goal_pred!` becomes `pub(crate)` and its doc comment names the new user; the macro text and every SQL constant are unchanged
- `src-tauri/src/storage/schema_v38.rs` (repair): the stale goal-index rebuild (`rebuild_goal_index`, now in the `goal_index` submodule) drops and recreates `sessions_active_goal` inside one savepoint before the repair plan, so a failed create (disk full, say) rolls the drop back and keeps the old index, logged and retried on the next open, instead of committing a database with no goal index; right after `TRACKER_TRIGGER_SWAP`, and only when the swap ran (a database last opened by 0.3.161–0.3.164), it calls `trigger_swap::prune_tracker_drift`; `V38Objects` and the schema reads behind it move to the `objects` submodule; the `stale_goal_index` doc comment names the 0.3.156–0.3.170 predicate
- `src-tauri/src/storage/schema_v38/goal_index.rs` (repair): new file holding `ACTIVE_GOAL_INDEX`, `active_goal_index_matches` and `rebuild_goal_index`, moved out of `schema_v38.rs`
- `src-tauri/src/storage/subagents.rs` (logging): `subagent_rows` logs its count of skipped unreadable child snapshots once per task and count (`first_skip_report`, a bounded in-process set) instead of on every list
- `src-tauri/src/turn_changes/team.rs` (guard): the team rollup's worker page queries (`WORKER_FIRST_PAGE_SQL`, `WORKER_NEXT_PAGE_SQL`) and `merged_sources` read `turn_changes.summary` only inside `CASE WHEN json_valid(summary,2) THEN … END`, so a damaged worker or parent summary is skipped instead of failing the parent's capture; when a team parent has workers but none finished, `team_snapshot_unreadable` reads the `architect_team_meta` tracker's `valid_json` (falling back to `json_valid(content,2)` on the snapshot without a usable tracker row) and logs that its rollup is skipped; its tests move out of `team.rs` into `turn_changes/team/tests.rs`, whose fixture helpers are `pub(super)` for `tests_damaged.rs`
- `src-tauri/src/storage/schema_v38/tests.rs` (tests): `hot_queries_use_their_indexes` also checks `agent_updates::ACTIVE_GOAL_SQL` against `sessions_active_goal`
- `src-tauri/src/storage/schema_v38/tests_goal_index.rs` (tests): a rebuild that fails for a real disk-full (`max_page_count`) reason keeps the old index, alone and beside a tracker repair; shares the released index text with the trigger-swap tests; comments name it 0.3.156–0.3.170's
- `src-tauri/src/storage/schema_v38/tests_trigger_swap.rs` (tests): tests only: a 0.3.164-shaped database swaps its triggers and rebuilds the goal index on open; released triggers and the legacy team status tracker are repaired together; the prune removes seeded stale tool, subagent and team tracker rows (a team that is gone loses its meta, a finished one has it recomputed) and logs them; a failed prune keeps the swap and the trackers while the open succeeds; and the prunes' query plans read only the trackers and primary keys
- `src-tauri/src/storage/tests_upgrade_safety.rs` (tests): the goal-pause oracle writes out the expected predicate instead of hand-writing the old one or splicing in `active_goal_pred!`
- `src-tauri/src/storage/tests_messages_tx.rs` (tests): tests only: dismissing errors waits for another writer under `BEGIN IMMEDIATE`
- `src-tauri/src/storage/tests_subagents.rs` (tests): tests only: claiming a team turn waits for another writer, and skipped snapshots are logged once per task and count
- `src-tauri/src/turn_changes/team/tests_damaged.rs` (tests): new tests only (damaged team snapshot, worker summaries on the first and a later page, parent summary, the tracker-based unreadable check and its snapshot fallback)
- `src-tauri/src/architect.rs` (tests and rebase): upstream 0.3.169's install-lock refusal for new teams (`refuse_install_team` in `save` at revision 0 and in admission); this release adds only tests: `a_team_save_never_parses_the_snapshot_in_sqlite` counts JSON parses with the `json_probe` module instead of timing saves, and the damaged-snapshot `ACTIVE_TEAMS_FALLBACK` test moves out of `team_meta_heal_tests` into its own file
- `src-tauri/src/architect/json_probe.rs` (tests): new test-only module: overrides SQLite's parsing JSON functions on a connection and counts calls that receive the snapshot
- `src-tauri/src/remote/host.rs` (guard and rebase): this release's `team_states` damaged-snapshot guard and its test, unchanged since this check's A tree except that its test fixture helpers and that test move out of `mod tests` into `remote/host/tests/`, beside upstream 0.3.169's PandaOS Connect changes
- `src-tauri/Cargo.toml` (version and test dependency): version 0.3.171 (upstream had 0.3.170) beside upstream's `sha1` dependency; dev-dependencies add rusqlite's `functions` feature for the JSON parse probe (test builds only, which include the benchmark binary)
- `src-tauri/Cargo.lock` (version): the `pandacode` package version 0.3.171 (upstream had 0.3.170) beside upstream's `sha1` entry
- `src-tauri/tauri.conf.json` (version): version 0.3.171 (upstream had 0.3.170)
- `src-tauri/src/storage/schema_v38/trigger_swap.rs` (repair): `TRACKER_PRUNES` and `prune_tracker_drift`: right after the trigger swap, in its own savepoint, delete the `running_tools` and `running_subagents` rows whose source row is gone or no longer running, delete the running or waiting `architect_team_meta` rows whose team is gone and recompute the rest of them from the snapshot as the triggers would, each from the tracker side by primary key (never a base-table scan); log one line of counts when a row changed, or that the prune failed (a failed prune rolls back alone and never fails the open; only an error after which SQLite rolled back the whole transaction is returned). A running row missing from its tracker is not restored. `TRACKER_DRIFT_SQL` and `tracker_drift` are test-only
- `src-tauri/src/storage/schema_v38/objects.rs` (move): new file holding `V38Objects`, `v38_objects_present` and the tracker trigger definitions and matching, moved out of `schema_v38.rs` with its doc comment now naming the 0.3.156–0.3.170 predicate; no SQL changes
- `src-tauri/src/agent_updates/tests_active_goal.rs` (test move): new file holding the active-goal query test, moved out of `agent_updates.rs` unchanged
- `src-tauri/src/turn_changes/team/tests.rs` (test move): new file holding `team.rs`'s tests and fixture helpers, moved out unchanged
- `src-tauri/src/architect/team_meta_heal_tests/damaged_snapshots.rs` (test move): new file holding the damaged-snapshot `ACTIVE_TEAMS_FALLBACK` test, unchanged
- `src-tauri/src/jev_decisions/tests/damaged_json.rs` (test move): new file holding the damaged-JSON tests, unchanged
- `src-tauri/src/jev_decisions/tests/support.rs` (test move): new file holding the fixture helpers, unchanged
- `src-tauri/src/overlay.rs` (test move): the test fixture helpers and the damaged-snapshot tests move out of `mod tests` into `overlay/tests/`; no other line changes
- `src-tauri/src/overlay/tests/damaged_snapshots.rs` (test move): new file holding the damaged-snapshot tests, unchanged
- `src-tauri/src/overlay/tests/support.rs` (test move): new file holding the fixture helpers, unchanged
- `src-tauri/src/remote/host/tests/damaged_snapshots.rs` (test move): new file holding the damaged-snapshot test, unchanged
- `src-tauri/src/remote/host/tests/support.rs` (test move): new file holding the fixture helpers, unchanged

**Rebase onto `6dd4e25e`.** Every other changed src-tauri path comes from the upstream commits `20e428f5..6dd4e25e`, taken verbatim: the file is unchanged from `20e428f5` in this check's A tree and identical to `6dd4e25e`'s in the historical probe tree (the script checks both when Git has the trees). Those commits are main's 0.3.169 release, prepared but never published (PandaOS Connect: the self-hosted relay, server setup, the root-only Control grant, install approval and fork safety, plus cloud, headless and secret-store changes), its PandaOS Windows and test fixes, and upstream's 0.3.170 release (`b7778c66`, recovery when Claude Code no longer has a task's saved session: a new `stale_resume` module and its use in `lib.rs`; untagged when measured). Their storage change is the install-lock columns above and two install-lock checks in `storage/sessions.rs`; `architect::save` also checks the lock when it saves a team at revision 0. 0.3.170's `stale_resume` runs only when the Claude CLI refuses a saved session ID, which no benchmark case or store path reaches.

The rebase onto 0.3.169 puts `ensure_install_lock_columns` on every store open, so every case that opens a store also runs its three `pragma_table_info` lookups and sidecar read, and the first open of a database without the columns adds them in one immediate transaction; The historical first-open and rollback probes exercised that open. The JSON parse probe and the `functions` feature compile only into test builds. No benchmark case reaches `agent_updates` or `jev_decisions`: `storage_bench.rs` and `storage_bench/fixture.rs` call neither module, and none of the production functions they call (the store, architect, turn changes, remote mirror, bots, schedules, moodboards, message queue, fork, attachments, agents dock, subagent state and `remove_project_with_team_check`) reaches the install guard or `saved_diff`. The storage visibility edits change only visibility and a comment, and the `goal_index` move changes no SQL: `PAUSE_GOALS_SQL`, the `sessions_active_goal` definition and every other statement `Store::open` runs are byte for byte the same. The goal-index rebuild runs only when `sessions_active_goal` has another predicate, which no benchmark fixture has (their opens skip the repair); section 10's historical first-open probe does rebuild it. `first_skip_report` runs only when `subagent_rows` skipped a snapshot, which no fixture row is. The team rollup change is on measured paths: `turn_changes_persist_dense_team` and `turn_changes_persist_merged_team` run the guarded worker page and `merged_sources` queries, which now also run `json_valid(summary,2)` on each `turn_changes` summary they read. `team_snapshot_unreadable` runs only when a team parent has workers but none finished, which no measured case does. An earlier Mac run measured RECHECK_TREE against v0.3.129 and v0.3.165. The test files compile only into tests; the benchmark is itself a test binary, so they still change its bytes and layout. The tracker prune runs only inside the trigger swap, which runs only on a database whose tracker triggers are 0.3.161–0.3.164's. Every benchmark fixture is built by the build under test with the current triggers, so no steady-state benchmark case takes it. The first-open and rollback probes take it, and the rollback chain exercises every prune statement. The test moves change no production line (`#[cfg(test)]` code only), but the benchmark is itself a test binary, so they change its bytes and layout.


### 13. InstaBox candidate comparisons

InstaBox macOS 26.6.2 arm64 (12 vCPU) ran the 54-case `db_bench_all` from the candidate at commit `51f07d617f13c28beca80da1d4cf9b6c55fe5de5` (Git tree `b99ddcf804526d77ffc239aeb2806145761dab36`, binary `2145cfc674c8970e29ba0afc4084ef1548660d915166df8d9e531e187c59b46d`) against each baseline in randomized adjacent pairs. Each round contained one pair per baseline, with six rounds and 12 processes per comparison.

The benchmark cases, order and sample counts matched across builds. The `architect_team_save` case serialized a 62.7 KiB snapshot on v0.3.129 and v0.3.165, and a 62.3 KiB snapshot on v0.3.171 and the candidate. Its timings include that difference in the amount serialized.

**Candidate pin for v0.3.172.** The local release commit must reproduce src-tauri subtree `64ccd3c43c0b4d48996f8fe108de2f65093e573e` (`git rev-parse HEAD:src-tauri`). The measured candidate was based on published v0.3.171 (`20a00a40a1ccb9a9de9806e709911d04f92cdddf`). The archived build records identify the pre-evidence Git tree and binaries. The evidence and release notes were added after that build.

**v0.3.129 → v0.3.172 candidate** (logs in [`db-benchmarks-data/recheck-v0.3.129/`](db-benchmarks-data/recheck-v0.3.129/)). The published tag with the candidate's storage harness and the checked-in baseline compatibility patch.

| Binary | SHA-256 |
|---|---|
| B | `fa893780b7d63de3ca773eabfdc5e9dda3cba21b990ffb943a738986bcd9eebe` |
| A | `2145cfc674c8970e29ba0afc4084ef1548660d915166df8d9e531e187c59b46d` |

The A/B order was B1 A1 B2 A2 B3 A3 B4 A4 A5 B5 A6 B6. The BEFORE slots sum to 38 and the AFTER slots to 40. The order of each adjacent pair was drawn at random (Python random.Random(secrets.randbits(64)): coin flip per adjacent A/B pair; pair i of each of 3 comparisons (recheck-v0.3.129, recheck-v0.3.165, recheck-v0.3.171) ran in round i, in random order, seed `0x234a85f9ca8e5a27`), so the six-pair sign-flip test is a randomization test of the run order actually used. The 924-way permutation p- and q-values additionally assume exchangeability across all 12 slots, including drift between pairs.

The 12-core host was moderately loaded. The 1-minute load across these starts and ends was 1.5–5.3. All 12 processes exited 0 with identical case names, order and sample counts.

- **Wins** — 44 (42 clear, 2 small).
- **Slowdowns** — 6. `thread_open_subagent_rows`, `remote_mirror_ops/save_subagents_5`, `remote_mirror_ops/save_subagents_5_changing`, `delete_project_cascade`, `architect_team_save`, `bots_log_and_shared_channels/activity_page`.
- **Neutral** — 4.

Cases on a changed path:

| Case | B median ms | A median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `turn_changes_persist_dense_team` | 14.273 | 1.023 | 14.0× | 14.1× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `turn_changes_persist_merged_team` | 25.195 | 1.232 | 20.4× | 20.6× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `bots_log_and_shared_channels/failover_switches` | 0.358 | 0.00856 | 41.9× | 41.9× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `thread_open_subagent_rows` | 0.548 | 0.727 | 0.75× | 0.77× | 0.0022 | 0.0024 | 0.0338 | trade-off |
| `startup_open_recovery` | 67.024 | 37.478 | 1.79× | 1.78× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `startup_open_reopen` | 6.451 | 2.509 | 2.57× | 2.57× | 0.0022 | 0.0024 | 0.0338 | clear win |

<details><summary>All 54 cases</summary>

| Case | B median ms | A median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `startup_open_recovery` | 67.024 | 37.478 | 1.79× | 1.78× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `startup_open_reopen` | 6.451 | 2.509 | 2.57× | 2.57× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `sidebar_sessions` | 0.633 | 0.585 | 1.08× | 1.08× | 0.0043 | 0.0047 | 0.0338 | small win |
| `sidebar_sessions_and_reconcile` | 2.614 | 0.601 | 4.35× | 4.43× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `agents_dock_snapshot` | 2.682 | 0.687 | 3.91× | 3.95× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `single_session_lookup` | 0.05694 | 0.00345 | 16.5× | 16.8× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `control_pk_lookup_500` | 0.422 | 0.420 | 1.01× | 1.01× | 0.1797 | 0.1902 | 0.0993 | neutral |
| `control_write_50` | 0.505 | 0.511 | 0.99× | 1.05× | 0.8333 | 0.8654 | 0.7464 | neutral |
| `thread_open_message_page` | 0.296 | 0.157 | 1.88× | 1.87× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `thread_open_subagent_rows` | 0.548 | 0.727 | 0.75× | 0.77× | 0.0022 | 0.0024 | 0.0338 | trade-off |
| `prompt_activity_calendar` | 10.365 | 1.441 | 7.20× | 7.09× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `search_tasks_project` | 1.120 | 0.414 | 2.71× | 2.66× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `search_tasks_project_miss` | 0.759 | 0.269 | 2.83× | 2.87× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `workspace_root_lookup` | 0.06581 | 0.00751 | 8.76× | 9.00× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `workspace_root_lock_hold` | 0.06545 | 0.00182 | 35.9× | 36.8× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `user_turns_count` | 0.03429 | 0.00831 | 4.13× | 4.11× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `imported_task_lookup` | 0.02469 | 0.00090 | 27.3× | 29.1× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `due_limit_resumes` | 0.03546 | 0.00475 | 7.46× | 7.44× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `schedules_list_session` | 0.02450 | 0.00510 | 4.80× | 4.86× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `update_link_states_20` | 0.731 | 0.173 | 4.22× | 4.31× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `reorder_sessions_500` | 1.475 | 0.877 | 1.68× | 1.70× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `architect_active_scan/scheduler_query` | 1.713 | 0.185 | 9.25× | 9.49× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `architect_active_scan/watchdog_reconcile` | 1.548 | 0.00291 | 531× | 541× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `architect_active_scan/watchdog_stale_candidates` | 1.551 | 0.01314 | 118× | 119× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `architect_active_scan/is_active_500` | 1.943 | 0.401 | 4.85× | 4.93× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `architect_active_scan/load_active` | 0.120 | 0.111 | 1.08× | 1.09× | 0.0022 | 0.0024 | 0.0338 | small win |
| `remote_mirror_ops/of` | 0.00159 | 0.00158 | 1.00× | 1.00× | 0.8961 | 0.8961 | 0.8597 | neutral |
| `remote_mirror_ops/unfinished_cut_lookup` | 0.140 | 0.00105 | 133× | 135× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `remote_mirror_ops/message_page` | 0.265 | 0.137 | 1.93× | 1.97× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `bots_log_and_shared_channels/failover_switches` | 0.358 | 0.00856 | 41.9× | 41.9× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `bots_log_and_shared_channels/log` | 0.100 | 0.02367 | 4.23× | 4.33× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `bots_log_and_shared_channels/log_interleaved` | 0.09315 | 0.02577 | 3.61× | 3.79× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `bots_log_and_shared_channels/activity_page` | 0.02079 | 0.02154 | 0.97× | 0.97× | 0.0022 | 0.0024 | 0.0338 | small slowdown |
| `bots_log_and_shared_channels/list` | 0.04517 | 0.00660 | 6.84× | 6.84× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `bots_log_and_shared_channels/detail` | 0.06840 | 0.04031 | 1.70× | 1.68× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `bots_log_and_shared_channels/delivery_lookups` | 0.04869 | 0.01412 | 3.45× | 3.41× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `streaming_tool_upserts_50` | 2.496 | 2.001 | 1.25× | 1.31× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `streaming_message_inserts_50` | 2.549 | 1.304 | 1.95× | 1.99× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `turn_end_finish_tools_and_subagents` | 2.222 | 0.274 | 8.10× | 8.25× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `turn_changes_persist` | 0.427 | 0.270 | 1.58× | 1.55× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `turn_changes_persist_solo_history` | 0.455 | 0.303 | 1.50× | 1.48× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `turn_changes_persist_dense_team` | 14.273 | 1.023 | 14.0× | 14.1× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `turn_changes_persist_merged_team` | 25.195 | 1.232 | 20.4× | 20.6× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `remote_mirror_ops/store_page_10` | 0.505 | 0.234 | 2.16× | 2.15× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `remote_mirror_ops/save_subagents_5` | 0.113 | 0.140 | 0.81× | 0.79× | 0.0022 | 0.0024 | 0.0338 | trade-off |
| `remote_mirror_ops/save_subagents_5_changing` | 0.180 | 0.205 | 0.88× | 0.85× | 0.0022 | 0.0024 | 0.0338 | trade-off |
| `message_queue_ops` | 0.121 | 0.04933 | 2.45× | 2.43× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `attachments_link_batch` | 1.669 | 0.771 | 2.16× | 2.17× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `subagent_state_flush` | 0.997 | 0.454 | 2.20× | 2.24× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `conversation_fork_200` | 12.536 | 8.407 | 1.49× | 1.55× | 0.0022 | 0.0024 | 0.0338 | clear win |
| `delete_moodboard_64_images` | 16.278 | 16.588 | 0.98× | 0.91× | 0.8788 | 0.8954 | 0.9062 | neutral |
| `delete_project_cascade` | 71.534 | 88.442 | 0.81× | 0.79× | 0.0022 | 0.0024 | 0.0338 | trade-off |
| `architect_team_save` | 0.06475 | 0.07810 | 0.83× | 0.83× | 0.0022 | 0.0024 | 0.0338 | trade-off |
| `architect_team_save_1mb` | 0.530 | 0.457 | 1.16× | 1.16× | 0.0022 | 0.0024 | 0.0338 | clear win |

</details>

Raw run log (12 attempts in execution order):

| Slot | Run | Binary | Workload | Exit | Start (UTC) | End (UTC) | Start load 1/5/15 | End load 1/5/15 | Bench total (s) | Fixture build (s) | File (MiB) |
|---:|---|---|---|---:|---|---|---|---|---:|---:|---:|
| 1 | B1 | B | A/B | 0 | 2026-12-03T21:00:54Z | 2026-12-03T21:01:10Z | 5.33 / 5.90 / 4.93 | 4.45 / 5.68 / 4.86 | 15.1 | 1.6 | 218.3 |
| 2 | A1 | A | A/B | 0 | 2026-12-03T21:01:10Z | 2026-12-03T21:01:18Z | 4.45 / 5.68 / 4.86 | 4.08 / 5.56 / 4.83 | 8.1 | 1.7 | 219.3 |
| 3 | B2 | B | A/B | 0 | 2026-12-03T21:01:31Z | 2026-12-03T21:01:46Z | 3.75 / 5.44 / 4.80 | 3.43 / 5.29 / 4.75 | 14.9 | 1.6 | 218.3 |
| 4 | A2 | A | A/B | 0 | 2026-12-03T21:01:46Z | 2026-12-03T21:01:53Z | 3.43 / 5.29 / 4.75 | 3.21 / 5.18 / 4.72 | 7.3 | 1.7 | 219.3 |
| 5 | B3 | B | A/B | 0 | 2026-12-03T21:02:20Z | 2026-12-03T21:02:36Z | 2.66 / 4.89 / 4.63 | 2.57 / 4.76 / 4.59 | 15.4 | 1.6 | 218.3 |
| 6 | A3 | A | A/B | 0 | 2026-12-03T21:02:36Z | 2026-12-03T21:02:43Z | 2.57 / 4.76 / 4.59 | 2.41 / 4.66 / 4.55 | 7.4 | 1.6 | 219.3 |
| 7 | B4 | B | A/B | 0 | 2026-12-03T21:03:10Z | 2026-12-03T21:03:25Z | 2.12 / 4.41 / 4.46 | 2.02 / 4.27 / 4.42 | 15.0 | 1.5 | 218.3 |
| 8 | A4 | A | A/B | 0 | 2026-12-03T21:03:25Z | 2026-12-03T21:03:33Z | 2.02 / 4.27 / 4.42 | 1.94 / 4.18 / 4.38 | 7.3 | 1.6 | 219.3 |
| 9 | A5 | A | A/B | 0 | 2026-12-03T21:03:47Z | 2026-12-03T21:03:55Z | 1.87 / 4.09 / 4.35 | 1.82 / 4.01 / 4.31 | 7.4 | 1.7 | 219.3 |
| 10 | B5 | B | A/B | 0 | 2026-12-03T21:03:55Z | 2026-12-03T21:04:10Z | 1.82 / 4.01 / 4.31 | 1.94 / 3.93 / 4.28 | 14.8 | 1.6 | 218.3 |
| 11 | A6 | A | A/B | 0 | 2026-12-03T21:05:05Z | 2026-12-03T21:05:12Z | 1.47 / 3.46 / 4.08 | 1.51 / 3.44 / 4.07 | 7.4 | 1.6 | 219.3 |
| 12 | B6 | B | A/B | 0 | 2026-12-03T21:05:12Z | 2026-12-03T21:05:27Z | 1.51 / 3.44 / 4.07 | 1.62 / 3.37 / 4.03 | 15.2 | 1.7 | 218.3 |

**v0.3.165 → v0.3.172 candidate** (logs in [`db-benchmarks-data/recheck-v0.3.165/`](db-benchmarks-data/recheck-v0.3.165/)). Unmodified published tag with its own byte-identical storage harness.

| Binary | SHA-256 |
|---|---|
| B | `d549c0c088f4f37d26334c0b0ad21e11c9d70fc061d573a24e497f74aa0bed90` |
| A | `2145cfc674c8970e29ba0afc4084ef1548660d915166df8d9e531e187c59b46d` |

The A/B order was B1 A1 B2 A2 A3 B3 A4 B4 B5 A5 A6 B6. The six BEFORE slots and six AFTER slots each sum to 39. The order of each adjacent pair was drawn at random (Python random.Random(secrets.randbits(64)): coin flip per adjacent A/B pair; pair i of each of 3 comparisons (recheck-v0.3.129, recheck-v0.3.165, recheck-v0.3.171) ran in round i, in random order, seed `0x234a85f9ca8e5a27`), so the six-pair sign-flip test is a randomization test of the run order actually used. The 924-way permutation p- and q-values additionally assume exchangeability across all 12 slots, including drift between pairs.

The 12-core host was moderately loaded. The 1-minute load across these starts and ends was 1.5–6.5. All 12 processes exited 0 with identical case names, order and sample counts.

- **Wins** — 2 (1 clear, 1 small).
- **Slowdowns** — 5. `startup_open_recovery`, `startup_open_reopen`, `thread_open_subagent_rows`, `sidebar_sessions`, `agents_dock_snapshot`.
- **Neutral** — 47.

Cases on a changed path:

| Case | B median ms | A median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `turn_changes_persist_dense_team` | 1.140 | 1.022 | 1.12× | 1.10× | 0.0022 | 0.0195 | 0.1688 | clear win |
| `turn_changes_persist_merged_team` | 1.164 | 1.243 | 0.94× | 0.92× | 0.0152 | 0.0818 | 0.2411 | neutral |
| `bots_log_and_shared_channels/failover_switches` | 0.00860 | 0.00857 | 1.00× | 0.99× | 0.7814 | 0.8791 | 1.0000 | neutral |
| `thread_open_subagent_rows` | 0.261 | 0.724 | 0.36× | 0.36× | 0.0022 | 0.0195 | 0.1688 | trade-off |
| `startup_open_recovery` | 10.530 | 39.548 | 0.27× | 0.28× | 0.0022 | 0.0195 | 0.1688 | trade-off |
| `startup_open_reopen` | 0.820 | 2.513 | 0.33× | 0.32× | 0.0022 | 0.0195 | 0.1688 | trade-off |

<details><summary>All 54 cases</summary>

| Case | B median ms | A median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `startup_open_recovery` | 10.530 | 39.548 | 0.27× | 0.28× | 0.0022 | 0.0195 | 0.1688 | trade-off |
| `startup_open_reopen` | 0.820 | 2.513 | 0.33× | 0.32× | 0.0022 | 0.0195 | 0.1688 | trade-off |
| `sidebar_sessions` | 0.564 | 0.578 | 0.98× | 0.98× | 0.0022 | 0.0195 | 0.1688 | small slowdown |
| `sidebar_sessions_and_reconcile` | 0.590 | 0.595 | 0.99× | 0.97× | 0.0909 | 0.2956 | 0.3971 | neutral |
| `agents_dock_snapshot` | 0.678 | 0.689 | 0.98× | 0.97× | 0.0022 | 0.0195 | 0.1688 | small slowdown |
| `single_session_lookup` | 0.00340 | 0.00338 | 1.00× | 1.00× | 0.9805 | 0.9978 | 1.0000 | neutral |
| `control_pk_lookup_500` | 0.425 | 0.416 | 1.02× | 1.02× | 0.0087 | 0.0519 | 0.1688 | neutral |
| `control_write_50` | 0.509 | 0.509 | 1.00× | 1.00× | 0.5736 | 0.7375 | 0.6750 | neutral |
| `thread_open_message_page` | 0.156 | 0.159 | 0.99× | 1.03× | 0.7013 | 0.8334 | 0.8438 | neutral |
| `thread_open_subagent_rows` | 0.261 | 0.724 | 0.36× | 0.36× | 0.0022 | 0.0195 | 0.1688 | trade-off |
| `prompt_activity_calendar` | 1.426 | 1.429 | 1.00× | 0.99× | 0.1667 | 0.3913 | 0.2411 | neutral |
| `search_tasks_project` | 0.408 | 0.416 | 0.98× | 0.99× | 0.0346 | 0.1558 | 0.3971 | neutral |
| `search_tasks_project_miss` | 0.268 | 0.268 | 1.00× | 1.00× | 0.3680 | 0.5844 | 0.5444 | neutral |
| `workspace_root_lookup` | 0.00741 | 0.00740 | 1.00× | 1.01× | 0.7013 | 0.8334 | 0.6750 | neutral |
| `workspace_root_lock_hold` | 0.00179 | 0.00180 | 1.00× | 1.01× | 0.7100 | 0.8334 | 0.8241 | neutral |
| `user_turns_count` | 0.00820 | 0.00828 | 0.99× | 1.00× | 0.1320 | 0.3560 | 0.4219 | neutral |
| `imported_task_lookup` | 0.00088 | 0.00088 | 0.99× | 1.00× | 0.9978 | 0.9978 | 1.0000 | neutral |
| `due_limit_resumes` | 0.00480 | 0.00478 | 1.01× | 1.00× | 0.5541 | 0.7375 | 0.8250 | neutral |
| `schedules_list_session` | 0.00517 | 0.00514 | 1.00× | 1.01× | 0.2251 | 0.4467 | 0.4219 | neutral |
| `update_link_states_20` | 0.173 | 0.175 | 0.99× | 0.98× | 0.4848 | 0.6890 | 0.8241 | neutral |
| `reorder_sessions_500` | 0.866 | 0.889 | 0.97× | 0.98× | 0.0584 | 0.2338 | 0.2411 | neutral |
| `architect_active_scan/scheduler_query` | 0.184 | 0.186 | 0.99× | 1.00× | 0.5671 | 0.7375 | 0.6385 | neutral |
| `architect_active_scan/watchdog_reconcile` | 0.00317 | 0.00292 | 1.09× | 1.08× | 0.0043 | 0.0334 | 0.1688 | small win |
| `architect_active_scan/watchdog_stale_candidates` | 0.01333 | 0.01322 | 1.01× | 1.01× | 0.4372 | 0.6508 | 0.6661 | neutral |
| `architect_active_scan/is_active_500` | 0.392 | 0.394 | 0.99× | 0.98× | 0.3377 | 0.5844 | 0.5444 | neutral |
| `architect_active_scan/load_active` | 0.112 | 0.110 | 1.02× | 1.03× | 0.1364 | 0.3560 | 0.5444 | neutral |
| `remote_mirror_ops/of` | 0.00154 | 0.00159 | 0.97× | 1.00× | 0.0281 | 0.1381 | 0.2411 | neutral |
| `remote_mirror_ops/unfinished_cut_lookup` | 0.00104 | 0.00104 | 1.00× | 1.00× | 0.3485 | 0.5844 | 0.5444 | neutral |
| `remote_mirror_ops/message_page` | 0.139 | 0.136 | 1.02× | 1.03× | 0.0931 | 0.2956 | 0.3971 | neutral |
| `bots_log_and_shared_channels/failover_switches` | 0.00860 | 0.00857 | 1.00× | 0.99× | 0.7814 | 0.8791 | 1.0000 | neutral |
| `bots_log_and_shared_channels/log` | 0.02321 | 0.02321 | 1.00× | 1.00× | 0.3636 | 0.5844 | 0.6385 | neutral |
| `bots_log_and_shared_channels/log_interleaved` | 0.02390 | 0.02329 | 1.03× | 1.06× | 0.4459 | 0.6508 | 0.6136 | neutral |
| `bots_log_and_shared_channels/activity_page` | 0.02108 | 0.02235 | 0.94× | 0.97× | 0.0606 | 0.2338 | 0.1688 | neutral |
| `bots_log_and_shared_channels/list` | 0.00673 | 0.00681 | 0.99× | 1.01× | 0.9069 | 0.9795 | 1.0000 | neutral |
| `bots_log_and_shared_channels/detail` | 0.04046 | 0.03988 | 1.01× | 1.01× | 0.1212 | 0.3560 | 0.4219 | neutral |
| `bots_log_and_shared_channels/delivery_lookups` | 0.01412 | 0.01417 | 1.00× | 1.00× | 0.6970 | 0.8334 | 0.8250 | neutral |
| `streaming_tool_upserts_50` | 1.930 | 1.954 | 0.99× | 1.01× | 0.9892 | 0.9978 | 1.0000 | neutral |
| `streaming_message_inserts_50` | 1.319 | 1.295 | 1.02× | 1.02× | 0.2554 | 0.4756 | 0.6385 | neutral |
| `turn_end_finish_tools_and_subagents` | 0.265 | 0.276 | 0.96× | 1.00× | 0.2078 | 0.4467 | 0.5444 | neutral |
| `turn_changes_persist` | 0.271 | 0.277 | 0.98× | 1.00× | 0.5065 | 0.7013 | 0.5801 | neutral |
| `turn_changes_persist_solo_history` | 0.299 | 0.319 | 0.94× | 1.02× | 0.1450 | 0.3560 | 0.4602 | neutral |
| `turn_changes_persist_dense_team` | 1.140 | 1.022 | 1.12× | 1.10× | 0.0022 | 0.0195 | 0.1688 | clear win |
| `turn_changes_persist_merged_team` | 1.164 | 1.243 | 0.94× | 0.92× | 0.0152 | 0.0818 | 0.2411 | neutral |
| `remote_mirror_ops/store_page_10` | 0.238 | 0.244 | 0.97× | 1.00× | 0.4394 | 0.6508 | 0.6997 | neutral |
| `remote_mirror_ops/save_subagents_5` | 0.138 | 0.139 | 0.99× | 0.98× | 0.0909 | 0.2956 | 0.4602 | neutral |
| `remote_mirror_ops/save_subagents_5_changing` | 0.207 | 0.211 | 0.99× | 0.98× | 0.2316 | 0.4467 | 0.5444 | neutral |
| `message_queue_ops` | 0.05019 | 0.04927 | 1.02× | 1.04× | 0.3485 | 0.5844 | 0.6385 | neutral |
| `attachments_link_batch` | 0.772 | 0.772 | 1.00× | 1.00× | 0.8333 | 0.9184 | 0.9844 | neutral |
| `subagent_state_flush` | 0.429 | 0.443 | 0.97× | 1.01× | 0.2229 | 0.4467 | 0.5444 | neutral |
| `conversation_fork_200` | 8.033 | 8.371 | 0.96× | 0.98× | 0.1385 | 0.3560 | 0.5444 | neutral |
| `delete_moodboard_64_images` | 17.153 | 17.075 | 1.00× | 0.99× | 0.7792 | 0.8791 | 0.8617 | neutral |
| `delete_project_cascade` | 88.987 | 92.491 | 0.96× | 0.95× | 0.1753 | 0.3945 | 0.5444 | neutral |
| `architect_team_save` | 0.07988 | 0.07646 | 1.04× | 1.03× | 0.0087 | 0.0519 | 0.1688 | neutral |
| `architect_team_save_1mb` | 0.464 | 0.461 | 1.01× | 1.01× | 0.9416 | 0.9969 | 1.0000 | neutral |

</details>

Raw run log (12 attempts in execution order):

| Slot | Run | Binary | Workload | Exit | Start (UTC) | End (UTC) | Start load 1/5/15 | End load 1/5/15 | Bench total (s) | Fixture build (s) | File (MiB) |
|---:|---|---|---|---:|---|---|---|---|---:|---:|---:|
| 1 | B1 | B | A/B | 0 | 2026-12-03T21:00:40Z | 2026-12-03T21:00:46Z | 6.47 / 6.14 / 4.99 | 5.62 / 5.97 / 4.95 | 5.9 | 1.7 | 219.4 |
| 2 | A1 | A | A/B | 0 | 2026-12-03T21:00:46Z | 2026-12-03T21:00:54Z | 5.62 / 5.97 / 4.95 | 5.33 / 5.90 / 4.93 | 8.1 | 1.7 | 219.3 |
| 3 | B2 | B | A/B | 0 | 2026-12-03T21:01:53Z | 2026-12-03T21:01:59Z | 3.21 / 5.18 / 4.72 | 3.03 / 5.11 / 4.70 | 5.9 | 1.6 | 219.4 |
| 4 | A2 | A | A/B | 0 | 2026-12-03T21:01:59Z | 2026-12-03T21:02:07Z | 3.03 / 5.11 / 4.70 | 2.87 / 5.01 / 4.67 | 8.1 | 1.7 | 219.3 |
| 5 | A3 | A | A/B | 0 | 2026-12-03T21:02:07Z | 2026-12-03T21:02:15Z | 2.87 / 5.01 / 4.67 | 2.80 / 4.96 / 4.65 | 7.4 | 1.6 | 219.3 |
| 6 | B3 | B | A/B | 0 | 2026-12-03T21:02:15Z | 2026-12-03T21:02:20Z | 2.80 / 4.96 / 4.65 | 2.66 / 4.89 / 4.63 | 5.7 | 1.6 | 219.4 |
| 7 | A4 | A | A/B | 0 | 2026-12-03T21:02:57Z | 2026-12-03T21:03:05Z | 2.35 / 4.57 / 4.52 | 2.22 / 4.47 / 4.49 | 8.1 | 1.7 | 219.3 |
| 8 | B4 | B | A/B | 0 | 2026-12-03T21:03:05Z | 2026-12-03T21:03:10Z | 2.22 / 4.47 / 4.49 | 2.12 / 4.41 / 4.46 | 5.7 | 1.6 | 219.4 |
| 9 | B5 | B | A/B | 0 | 2026-12-03T21:04:10Z | 2026-12-03T21:04:15Z | 1.94 / 3.93 / 4.28 | 1.94 / 3.89 / 4.26 | 5.7 | 1.6 | 219.4 |
| 10 | A5 | A | A/B | 0 | 2026-12-03T21:04:15Z | 2026-12-03T21:04:23Z | 1.94 / 3.89 / 4.26 | 1.80 / 3.80 / 4.23 | 7.9 | 1.6 | 219.3 |
| 11 | A6 | A | A/B | 0 | 2026-12-03T21:04:50Z | 2026-12-03T21:04:58Z | 1.58 / 3.59 / 4.14 | 1.46 / 3.53 / 4.11 | 7.4 | 1.6 | 219.3 |
| 12 | B6 | B | A/B | 0 | 2026-12-03T21:04:58Z | 2026-12-03T21:05:05Z | 1.46 / 3.53 / 4.11 | 1.47 / 3.46 / 4.08 | 6.8 | 1.7 | 219.4 |

**v0.3.171 → v0.3.172 candidate** (logs in [`db-benchmarks-data/recheck-v0.3.171/`](db-benchmarks-data/recheck-v0.3.171/)). Unmodified published tag with its own byte-identical storage harness.

| Binary | SHA-256 |
|---|---|
| B | `afe368e46eee47777bd4a6cbad0c331cd6f36a0206827b75902312b6ad41c88c` |
| A | `2145cfc674c8970e29ba0afc4084ef1548660d915166df8d9e531e187c59b46d` |

The A/B order was A1 B1 A2 B2 B3 A3 B4 A4 A5 B5 A6 B6. The BEFORE slots sum to 40 and the AFTER slots to 38. The order of each adjacent pair was drawn at random (Python random.Random(secrets.randbits(64)): coin flip per adjacent A/B pair; pair i of each of 3 comparisons (recheck-v0.3.129, recheck-v0.3.165, recheck-v0.3.171) ran in round i, in random order, seed `0x234a85f9ca8e5a27`), so the six-pair sign-flip test is a randomization test of the run order actually used. The 924-way permutation p- and q-values additionally assume exchangeability across all 12 slots, including drift between pairs.

The 12-core host was moderately loaded. The 1-minute load across these starts and ends was 1.6–7.3. All 12 processes exited 0 with identical case names, order and sample counts.

- **Wins** — 2 (0 clear, 2 small).
- **Slowdowns** — 9. `startup_open_recovery`, `startup_open_reopen`, `thread_open_subagent_rows`, `sidebar_sessions`, `sidebar_sessions_and_reconcile`, `agents_dock_snapshot`, `prompt_activity_calendar`, `reorder_sessions_500`, `turn_changes_persist_merged_team`.
- **Neutral** — 43.

Cases on a changed path:

| Case | B median ms | A median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `turn_changes_persist_dense_team` | 1.123 | 1.041 | 1.08× | 1.09× | 0.0065 | 0.0351 | 0.1298 | small win |
| `turn_changes_persist_merged_team` | 1.148 | 1.250 | 0.92× | 0.94× | 0.0022 | 0.0167 | 0.1298 | small slowdown |
| `bots_log_and_shared_channels/failover_switches` | 0.00852 | 0.00851 | 1.00× | 1.01× | 0.9069 | 0.9694 | 0.9870 | neutral |
| `thread_open_subagent_rows` | 0.262 | 0.722 | 0.36× | 0.36× | 0.0022 | 0.0167 | 0.1298 | trade-off |
| `startup_open_recovery` | 10.320 | 37.722 | 0.27× | 0.27× | 0.0022 | 0.0167 | 0.1298 | trade-off |
| `startup_open_reopen` | 0.854 | 2.516 | 0.34× | 0.34× | 0.0022 | 0.0167 | 0.1298 | trade-off |

<details><summary>All 54 cases</summary>

| Case | B median ms | A median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `startup_open_recovery` | 10.320 | 37.722 | 0.27× | 0.27× | 0.0022 | 0.0167 | 0.1298 | trade-off |
| `startup_open_reopen` | 0.854 | 2.516 | 0.34× | 0.34× | 0.0022 | 0.0167 | 0.1298 | trade-off |
| `sidebar_sessions` | 0.562 | 0.587 | 0.96× | 0.96× | 0.0022 | 0.0167 | 0.1298 | small slowdown |
| `sidebar_sessions_and_reconcile` | 0.577 | 0.611 | 0.95× | 0.96× | 0.0022 | 0.0167 | 0.1298 | small slowdown |
| `agents_dock_snapshot` | 0.664 | 0.695 | 0.95× | 0.97× | 0.0022 | 0.0167 | 0.1298 | small slowdown |
| `single_session_lookup` | 0.00345 | 0.00342 | 1.01× | 0.98× | 0.7944 | 0.9131 | 0.9870 | neutral |
| `control_pk_lookup_500` | 0.424 | 0.418 | 1.01× | 0.99× | 0.4762 | 0.8295 | 0.8209 | neutral |
| `control_write_50` | 0.505 | 0.501 | 1.01× | 0.98× | 0.5823 | 0.8366 | 0.6629 | neutral |
| `thread_open_message_page` | 0.156 | 0.154 | 1.02× | 1.01× | 0.1429 | 0.4032 | 0.1298 | neutral |
| `thread_open_subagent_rows` | 0.262 | 0.722 | 0.36× | 0.36× | 0.0022 | 0.0167 | 0.1298 | trade-off |
| `prompt_activity_calendar` | 1.410 | 1.439 | 0.98× | 0.98× | 0.0043 | 0.0292 | 0.1688 | small slowdown |
| `search_tasks_project` | 0.415 | 0.412 | 1.01× | 1.00× | 0.9697 | 0.9870 | 0.9870 | neutral |
| `search_tasks_project_miss` | 0.267 | 0.270 | 0.99× | 1.01× | 0.6840 | 0.8660 | 0.7031 | neutral |
| `workspace_root_lookup` | 0.00745 | 0.00743 | 1.00× | 1.01× | 0.6277 | 0.8660 | 0.9000 | neutral |
| `workspace_root_lock_hold` | 0.00179 | 0.00180 | 0.99× | 1.01× | 0.7403 | 0.8883 | 0.9870 | neutral |
| `user_turns_count` | 0.00829 | 0.00831 | 1.00× | 0.99× | 0.9870 | 0.9870 | 1.0000 | neutral |
| `imported_task_lookup` | 0.00090 | 0.00090 | 1.00× | 1.03× | 0.5433 | 0.8366 | 0.7031 | neutral |
| `due_limit_resumes` | 0.00478 | 0.00473 | 1.01× | 1.00× | 0.5173 | 0.8366 | 0.8438 | neutral |
| `schedules_list_session` | 0.00521 | 0.00515 | 1.01× | 1.01× | 0.2771 | 0.6234 | 0.6490 | neutral |
| `update_link_states_20` | 0.173 | 0.171 | 1.01× | 0.99× | 0.6667 | 0.8660 | 0.8643 | neutral |
| `reorder_sessions_500` | 0.859 | 0.884 | 0.97× | 0.95× | 0.0087 | 0.0425 | 0.1688 | small slowdown |
| `architect_active_scan/scheduler_query` | 0.187 | 0.184 | 1.02× | 1.00× | 0.2316 | 0.5685 | 0.4018 | neutral |
| `architect_active_scan/watchdog_reconcile` | 0.00310 | 0.00290 | 1.07× | 1.04× | 0.0065 | 0.0351 | 0.1688 | small win |
| `architect_active_scan/watchdog_stale_candidates` | 0.01338 | 0.01311 | 1.02× | 1.02× | 0.0325 | 0.1252 | 0.1688 | neutral |
| `architect_active_scan/is_active_500` | 0.401 | 0.397 | 1.01× | 1.01× | 0.5887 | 0.8366 | 0.6629 | neutral |
| `architect_active_scan/load_active` | 0.112 | 0.112 | 1.00× | 1.03× | 0.6818 | 0.8660 | 0.9000 | neutral |
| `remote_mirror_ops/of` | 0.00156 | 0.00153 | 1.02× | 1.02× | 0.3939 | 0.7879 | 0.7031 | neutral |
| `remote_mirror_ops/unfinished_cut_lookup` | 0.00104 | 0.00105 | 0.99× | 1.00× | 0.9827 | 0.9870 | 0.9870 | neutral |
| `remote_mirror_ops/message_page` | 0.140 | 0.136 | 1.03× | 1.03× | 0.0411 | 0.1481 | 0.1298 | neutral |
| `bots_log_and_shared_channels/failover_switches` | 0.00852 | 0.00851 | 1.00× | 1.01× | 0.9069 | 0.9694 | 0.9870 | neutral |
| `bots_log_and_shared_channels/log` | 0.02354 | 0.02296 | 1.03× | 1.01× | 0.3918 | 0.7879 | 0.6075 | neutral |
| `bots_log_and_shared_channels/log_interleaved` | 0.02404 | 0.02342 | 1.03× | 0.95× | 0.4372 | 0.8065 | 0.7031 | neutral |
| `bots_log_and_shared_channels/activity_page` | 0.02129 | 0.02179 | 0.98× | 0.98× | 0.1840 | 0.4731 | 0.4922 | neutral |
| `bots_log_and_shared_channels/list` | 0.00679 | 0.00706 | 0.96× | 1.02× | 0.4264 | 0.8065 | 0.7031 | neutral |
| `bots_log_and_shared_channels/detail` | 0.04065 | 0.04052 | 1.00× | 1.00× | 0.8117 | 0.9131 | 0.8839 | neutral |
| `bots_log_and_shared_channels/delivery_lookups` | 0.01435 | 0.01406 | 1.02× | 1.00× | 0.2987 | 0.6452 | 0.4922 | neutral |
| `streaming_tool_upserts_50` | 2.007 | 2.014 | 1.00× | 1.07× | 0.5671 | 0.8366 | 0.7031 | neutral |
| `streaming_message_inserts_50` | 1.299 | 1.295 | 1.00× | 1.01× | 0.6926 | 0.8660 | 0.8221 | neutral |
| `turn_end_finish_tools_and_subagents` | 0.272 | 0.275 | 0.99× | 1.03× | 0.4481 | 0.8065 | 0.7031 | neutral |
| `turn_changes_persist` | 0.267 | 0.277 | 0.96× | 0.94× | 0.1169 | 0.3506 | 0.4922 | neutral |
| `turn_changes_persist_solo_history` | 0.299 | 0.340 | 0.88× | 0.94× | 0.0325 | 0.1252 | 0.1688 | neutral |
| `turn_changes_persist_dense_team` | 1.123 | 1.041 | 1.08× | 1.09× | 0.0065 | 0.0351 | 0.1298 | small win |
| `turn_changes_persist_merged_team` | 1.148 | 1.250 | 0.92× | 0.94× | 0.0022 | 0.0167 | 0.1298 | small slowdown |
| `remote_mirror_ops/store_page_10` | 0.232 | 0.246 | 0.94× | 0.95× | 0.1082 | 0.3438 | 0.1298 | neutral |
| `remote_mirror_ops/save_subagents_5` | 0.138 | 0.139 | 0.99× | 1.00× | 0.5433 | 0.8366 | 0.7031 | neutral |
| `remote_mirror_ops/save_subagents_5_changing` | 0.203 | 0.212 | 0.96× | 0.99× | 0.1017 | 0.3433 | 0.1688 | neutral |
| `message_queue_ops` | 0.04881 | 0.05156 | 0.95× | 0.97× | 0.1494 | 0.4032 | 0.1298 | neutral |
| `attachments_link_batch` | 0.763 | 0.774 | 0.99× | 1.00× | 0.2554 | 0.5997 | 0.1298 | neutral |
| `subagent_state_flush` | 0.457 | 0.463 | 0.99× | 1.02× | 0.9156 | 0.9694 | 0.9870 | neutral |
| `conversation_fork_200` | 8.480 | 8.380 | 1.01× | 1.04× | 0.5844 | 0.8366 | 0.8221 | neutral |
| `delete_moodboard_64_images` | 19.881 | 16.581 | 1.20× | 1.02× | 0.0195 | 0.0877 | 0.1688 | neutral |
| `delete_project_cascade` | 90.825 | 91.160 | 1.00× | 0.98× | 0.7965 | 0.9131 | 0.9000 | neutral |
| `architect_team_save` | 0.07996 | 0.07827 | 1.02× | 0.99× | 0.8550 | 0.9422 | 0.9538 | neutral |
| `architect_team_save_1mb` | 0.461 | 0.461 | 1.00× | 0.99× | 0.7056 | 0.8660 | 0.9870 | neutral |

</details>

Raw run log (12 attempts in execution order):

| Slot | Run | Binary | Workload | Exit | Start (UTC) | End (UTC) | Start load 1/5/15 | End load 1/5/15 | Bench total (s) | Fixture build (s) | File (MiB) |
|---:|---|---|---|---:|---|---|---|---|---:|---:|---:|
| 1 | A1 | A | A/B | 0 | 2026-12-03T21:00:26Z | 2026-12-03T21:00:34Z | 7.28 / 6.28 / 5.03 | 6.85 / 6.21 / 5.01 | 8.0 | 1.7 | 219.3 |
| 2 | B1 | B | A/B | 0 | 2026-12-03T21:00:34Z | 2026-12-03T21:00:40Z | 6.85 / 6.21 / 5.01 | 6.47 / 6.14 / 4.99 | 6.2 | 1.7 | 219.3 |
| 3 | A2 | A | A/B | 0 | 2026-12-03T21:01:18Z | 2026-12-03T21:01:25Z | 4.08 / 5.56 / 4.83 | 3.99 / 5.52 / 4.82 | 7.4 | 1.6 | 219.3 |
| 4 | B2 | B | A/B | 0 | 2026-12-03T21:01:25Z | 2026-12-03T21:01:31Z | 3.99 / 5.52 / 4.82 | 3.75 / 5.44 / 4.80 | 5.7 | 1.6 | 219.3 |
| 5 | B3 | B | A/B | 0 | 2026-12-03T21:02:43Z | 2026-12-03T21:02:49Z | 2.41 / 4.66 / 4.55 | 2.38 / 4.61 / 4.54 | 5.9 | 1.7 | 219.3 |
| 6 | A3 | A | A/B | 0 | 2026-12-03T21:02:49Z | 2026-12-03T21:02:57Z | 2.38 / 4.61 / 4.54 | 2.35 / 4.57 / 4.52 | 7.4 | 1.7 | 219.3 |
| 7 | B4 | B | A/B | 0 | 2026-12-03T21:03:33Z | 2026-12-03T21:03:40Z | 1.94 / 4.18 / 4.38 | 1.95 / 4.15 / 4.37 | 7.1 | 1.7 | 219.3 |
| 8 | A4 | A | A/B | 0 | 2026-12-03T21:03:40Z | 2026-12-03T21:03:47Z | 1.95 / 4.15 / 4.37 | 1.87 / 4.09 / 4.35 | 7.5 | 1.6 | 219.3 |
| 9 | A5 | A | A/B | 0 | 2026-12-03T21:04:23Z | 2026-12-03T21:04:31Z | 1.80 / 3.80 / 4.23 | 1.82 / 3.77 / 4.21 | 7.5 | 1.6 | 219.3 |
| 10 | B5 | B | A/B | 0 | 2026-12-03T21:04:31Z | 2026-12-03T21:04:37Z | 1.82 / 3.77 / 4.21 | 1.75 / 3.72 / 4.19 | 6.0 | 1.8 | 219.3 |
| 11 | A6 | A | A/B | 0 | 2026-12-03T21:04:37Z | 2026-12-03T21:04:45Z | 1.75 / 3.72 / 4.19 | 1.64 / 3.63 / 4.16 | 7.8 | 1.6 | 219.3 |
| 12 | B6 | B | A/B | 0 | 2026-12-03T21:04:45Z | 2026-12-03T21:04:50Z | 1.64 / 3.63 / 4.16 | 1.58 / 3.59 / 4.14 | 5.6 | 1.6 | 219.3 |
