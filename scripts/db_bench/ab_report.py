"""Primary A/B, tail, write-cost, ablation, migration, raw and second-baseline sections."""

import re
from statistics import median

from .common import (
    ALPHA, CONTROLS, EFFECT, EXPECTED, LABELINGS, MIGRATION_CASES, PAIR_SIGNS, binary_hashes,
    build_fields, names, read_runs, read_schedule, require,
)
from .fmt import (
    detail, host_load_words, load_span, ms, randomization_words, ratio, schedule_words, slot_sums,
    times,
)
from .stats import ab_results, measurements


def primary_report(ab, rows, schedule, host, slowdown_lines=()):
    lines = [f"""### 1. Host load and controls

{host_load_words(ab, host)} The 1-minute load across A/B starts and ends was {load_span(ab)}. Median start load was \
{median([r['loads'][0][0] for r in ab if r['config'] == 'B']):.1f} on BEFORE and \
{median([r['loads'][0][0] for r in ab if r['config'] == 'A']):.1f} on AFTER. {randomization_words(schedule)}

The controls bypass `Store::open` and use fixed settings. `control_pk_lookup_500` makes 500 primary-key \
lookups against each binary's fixture database, so the control still sees the schema. \
`control_write_50` makes 50 autocommit 2 KiB WAL writes to a separate database. \
The analysis uses the observed timings directly.
"""]
    for case in CONTROLS:
        row = rows[case]
        lines.append(f"- `{case}` p50 by run in ms. BEFORE {times(row['before'])}. "
                     f"AFTER {times(row['after'])}. Median ratio {ratio(row['ratio'])}, "
                     f"perm p {row['perm']:.4f}, rank p {row['rank']:.4f}, FDR q {row['q']:.4f}.")
    groups = {kind: [case for case, row in rows.items() if row["class"] == kind]
              for kind in ("clear win", "small win", "trade-off", "small slowdown", "neutral")}
    lost = [case for case, row in rows.items() if row["q"] <= ALPHA < row["pair_q"]]
    gained = [case for case, row in rows.items() if row["pair_q"] <= ALPHA < row["q"]]
    gained_details = ", ".join(
        f"`{case}` ({ratio(rows[case]['ratio'])}, primary q {rows[case]['q']:.4f}, "
        f"pair q {rows[case]['pair_q']:.4f})" for case in gained
    ) or "none"
    marginal = [case for case, row in rows.items() if row["perm"] <= ALPHA < row["q"]]
    wins = groups["clear win"] + groups["small win"]
    slow = groups["trade-off"] + groups["small slowdown"]
    lines.extend(["", "### 2. Summary", "",
                  f"- **Wins** — {len(wins)} ({len(groups['clear win'])} clear, {len(groups['small win'])} small).",
                  f"- **Slowdowns** — {len(slow)} ({len(groups['trade-off'])} trade-offs, "
                  f"{len(groups['small slowdown'])} small). {names(slow)}.",
                  f"- **Neutral** — {len(groups['neutral'])} "
                  f"({len(marginal)} met nominal p ≤ 0.05 with q > 0.05)."
                  + (f" {names(marginal)}." if marginal else "")])
    paired_slowdowns = []
    for case in gained:
        row = rows[case]
        if row["ratio"] < 1:
            paired_slowdowns.append(
                f"`{case}` ({ratio(row['ratio'])} B/A median, {row['pairs_slower']} of 6 pairs slower on AFTER, "
                f"primary q {row['q']:.4f}, pair q {row['pair_q']:.4f})"
            )
    if paired_slowdowns:
        lines.append("- **Order-sensitive trade-offs (adjacent pairs)** — " + ", ".join(paired_slowdowns) + ".")
    lines.extend(slowdown_lines)
    lines.extend([
        "",
        f"**Order sensitivity (6 adjacent pairs).** The sign-flip test enumerates all {len(PAIR_SIGNS)} "
        "sign assignments on the six adjacent log ratios and adjusts over the same cases. "
        f"Primary FDR-significant cases with pair q > 0.05 ({len(lost)}) — {names(lost)}. "
        f"Primary non-significant cases with pair q ≤ 0.05 ({len(gained)}) — {gained_details}. "
        "The paired analysis has fewer possible assignments and tests the effect within neighboring runs.", "",
        "At q ≤ 0.05, a ratio ≥ 1.10× is a clear win and a ratio ≤ 1/1.10× is a trade-off. "
        "Significant ratios between those bounds are small wins above 1× and small slowdowns below 1×. "
        "Equal medians or q > 0.05 are neutral.", "",
        f"### 3. Full {len(EXPECTED)}-case paired table", "",
        f"The {len(LABELINGS)}-way permutation p- and q-values assume exchangeability across the 12 slots "
        "of the schedule. The pair p- and q-values come from sign flips within the "
        "six adjacent pairs and show how results change when the comparison is restricted to neighboring runs.", "",
        "| Case | n | B median ms | B min..max ms | A median ms | A min..max ms | "
        "B/A median | B/A min | perm p | FDR q | rank p | pair p | pair q | Class |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|",
    ])
    for case, r in rows.items():
        def cells(values):
            return f"{ms(median(values))} | {ms(min(values))}..{ms(max(values))}"
        lines.append(f"| `{case}` | {EXPECTED[case]} | {cells(r['before'])} | {cells(r['after'])} | "
                     f"{ratio(r['ratio'])} | {ratio(r['floor'])} | {r['perm']:.4f} | {r['q']:.4f} | "
                     f"{r['rank']:.4f} | {r['pair']:.4f} | {r['pair_q']:.4f} | {r['class']} |")
    lines.extend(["", "<details>", "<summary>Workload notes</summary>", "",
                  *[f"- `{name}` — {row['note']}" for name, row in ab[0]["cases"].items()],
                  "", "</details>"])
    return lines


def tail_report(rows):
    faster = sum(row["p95_ratio"] > 1 for row in rows.values())
    slower = sum(row["p95_ratio"] < 1 for row in rows.values())
    batched = sum(row["batched"] for row in rows.values())
    lines = ["**Tail latency (descriptive median of per-run p95).** "
             f"AFTER was faster in {faster} cases, slower in {slower} and tied in {len(rows) - faster - slower} "
             f"across all {len(rows)} cases ({len(rows) - batched} single-call and {batched} batch-average). "
             "The table includes each non-control case with an AFTER p95 "
             "at least 10% higher (B/A ≤ 1/1.10×).", ""]
    slowdowns = [(row["p95_ratio"], case, row) for case, row in rows.items()
                 if case not in CONTROLS and row["p95_ratio"] <= 1 / EFFECT]
    if not slowdowns:
        return lines + ["No non-control case met that threshold.", ""]
    lines.extend(["| Case | BEFORE p95 ms | AFTER p95 ms | B/A p95 | Adjacent pairs slower on AFTER |",
                  "|---|---:|---:|---:|---:|"])
    for value, case, row in sorted(slowdowns):
        unit = "batch-average" if row["batched"] else "single-call"
        lines.append(f"| `{case}` ({unit} p95) | {ms(row['p95_before'])} | {ms(row['p95_after'])} | "
                     f"{ratio(value)} | {row['p95_pairs_slower']} of 6 |")
    return lines + [""]


WRITE_COSTS = {
    "delete_project_cascade": "Both paths check the `architect_teams` base table directly and run the full cascade. "
    "Inside an immediate transaction, AFTER first checks `json_valid(t.content, 2)`, reads the status only "
    "from valid snapshots and refuses a project with a malformed one. "
    "The cascade also maintains the v38 indexes "
    "and removes tracker rows through foreign keys.",
    "architect_team_save": "AFTER's savepoint sets `skip_sync=1` in `architect_team_meta` before upserting "
    "the team. That fixed work keeps scheduler, watchdog and listing queries off the snapshot JSON.",
    "architect_team_save_1mb": "Serialization and the snapshot write account for more of the total at 1 MiB.",
    "remote_mirror_ops/save_subagents_5": "Each timed sample replays the same five child snapshots. BEFORE "
    "upserts each row through `Store::save_subagent`. AFTER uses one batch transaction with per-row "
    "savepoints and checks the `running_subagents` trigger predicates.",
    "remote_mirror_ops/save_subagents_5_changing": "Each sample advances all five timestamps and changes "
    "tool output, so the upserts write WAL frames. AFTER commits the changing snapshots through the batch "
    "path. BEFORE saves each row individually.",
    "conversation_fork_200": "Forking inserts a session and copies 200 messages. "
    "The v38 writes update the applicable indexes and check the running-tool trigger predicate.",
    "delete_moodboard_64_images": "Both paths look up the targeted board, then delete it. "
    "The cascade removes 64 images and 144 attachments and maintains the two new attachment indexes on AFTER.",
}


def writes_and_locks(ab, rows):
    lines = ["### 4. Trade-offs and write/delete costs", "", *tail_report(rows),
             "The timings include each workload's application-level database work. "
             "Section 3 gives the primary A/B status for each case.", ""]
    for case, description in WRITE_COSTS.items():
        lines.append(f"- `{case}` — {detail(rows[case])}. {description}")
    lines.extend(["", "**Other writes:**", ""])
    writes = (
        "update_link_states_20", "reorder_sessions_500", "bots_log_and_shared_channels/log",
        "bots_log_and_shared_channels/log_interleaved",
        "streaming_tool_upserts_50", "streaming_message_inserts_50", "turn_end_finish_tools_and_subagents",
        "turn_changes_persist", "turn_changes_persist_solo_history", "turn_changes_persist_dense_team",
        "turn_changes_persist_merged_team", "remote_mirror_ops/store_page_10", "message_queue_ops",
        "attachments_link_batch", "subagent_state_flush",
    )
    for case in writes:
        lines.append(f"- `{case}` — {detail(rows[case])}.")
    lines.extend(["", "The 160-insert windows capture consecutive inserts on one bot (`log`) and "
                  "alternating inserts on two bots near their 5,000-row caps (`log_interleaved`).", "",
                  "| Case | Window statistic | BEFORE median ms | AFTER median ms | B/A | Adjacent pairs slower on AFTER |",
                  "|---|---|---:|---:|---:|---:|"])
    for case in ("bots_log_and_shared_channels/log", "bots_log_and_shared_channels/log_interleaved"):
        for key, label in (("mean_ms", "Per-run mean"), ("max_ms", "Per-run maximum")):
            before, after = [measurements(ab, side, case, key) for side in "BA"]
            slower = sum(b < a for b, a in zip(before, after))
            b, a = median(before), median(after)
            lines.append(f"| `{case}` | {label} (`{key}`) | {ms(b)} | {ms(a)} | "
                         f"{ratio(b / a)} | {slower} of 6 |")
    lines.extend(["", "`max_ms` is the unattributed window maximum. The benchmark does not identify "
                  "which calls hit the trim boundary. `bots::log` trims "
                  "once per 128 consecutive single-bot inserts, so activity can briefly exceed the cap. "
                  "With interleaved bots, a quiet bot that logs once per global row-ID block can hit "
                  "a trim boundary on each insert and scan 5,000 index entries on that insert.", "",
                  "Each team case seeds four finished workers with 250 interleaved attributed captures per worker. "
                  "`turn_changes_persist_dense_team` starts with the newest 250 pre-merged. "
                  "`turn_changes_persist_merged_team` starts with all 1,000 pre-merged and zero new sources. "
                  "The fixture stops at 1,000 captures. Above that, a fully merged team still revisits eligible "
                  "worker history in adaptive 32→2,048-row index pages over `turn_changes_session` and "
                  "materializes the parent `teamSources` in linear time under the Store mutex. "
                  "BEFORE's quadratic `NOT EXISTS` repeatedly re-parses the parent's JSON rollups. "
                  "`prune_retained` runs `RETAINED_BYTES_SQL` over only the compact covering partial index "
                  "`turn_changes_retained_bytes WHERE diff_bytes > 0`, whose size is bounded by the "
                  "`RETAINED_BYTES` retention cap.", "", "### 5. Lock hold and watchdog", "",
                  f"- `workspace_root_lock_hold` — {detail(rows['workspace_root_lock_hold'])}. "
                  "Each call measures uncontended `Mutex::lock`, the SQL critical section and guard release. "
                  "AFTER calls `workspace_paths` under the guard and ends the timed call at release. "
                  "In production, the AFTER path performs the disk checks after releasing the guard. "
                  "BEFORE calls `workspace_root` under the guard, so the same section also includes "
                  "`canonicalize`, `is_dir` and the `.git` check.", "",
                  f"- `workspace_root_lookup` — {detail(rows['workspace_root_lookup'])}. "
                  "This case includes SQL and the filesystem checks on both configurations."])
    for case in ("watchdog_reconcile", "watchdog_stale_candidates", "load_active"):
        name = f"architect_active_scan/{case}"
        lines.append(f"- `{name}` — {detail(rows[name])}.")
    lines.extend(["", "The two watchdog cases measure candidate selection. BEFORE uses uncached statement "
                  "preparation and scans team JSON. AFTER uses prepared queries over `architect_team_meta`. "
                  "The separate active-team load case measures loading the two full working snapshots."])
    return lines


def separated(left, right):
    if max(right) < min(left):
        return "faster"
    if min(right) > max(left):
        return "slower"
    return "overlap"


def magnitude(value):
    return max(value, 1 / value)


def ablation_report(runs, primary, before_sites, after_sites, schedule):
    before_calls, before_files = before_sites
    after_calls, after_files = after_sites
    values = {case: {c: measurements(runs, c, case) for c in "BPA"} for case in EXPECTED}
    steps = ("BP", "PA", "BA")
    ratios, separation = {}, {}
    order = schedule["ablation"]
    square = " / ".join(" ".join(label[0] for label in order[i:i + 3]) for i in range(0, 9, 3))
    sums = slot_sums(order)
    balance = ("its slots sum to 15" if len(set(sums.values())) == 1
               else "the slot sums were " + ", ".join(f"{config} {sums[config]}" for config in "BPA"))
    lines = [f"""### 6. Connection-settings ablation

B is BEFORE, P is BEFORE with only the four v38 connection settings, and A is AFTER. \
The 3×3 Latin square ran {square}. Each configuration occupied each block position once \
and {balance}. Ratios divide left by right, so > 1× is faster on the right. \
Separation means all three timings on one side beat all three on the other. The three runs \
per configuration support descriptive comparisons.

`Store::open` changes `cache_size=-1024` to `-8192`, sets `temp_store=MEMORY` and \
`journal_size_limit=67108864` (64 MiB), and calls `set_prepared_statement_cache_capacity(256)`. \
`Store::open_read_only` uses a 4 MiB page cache and memory-backed temporary storage for the Skills manager \
launch lookup. That lookup uses uncached queries and falls outside this benchmark.
"""]
    lines.extend([
        f"The 1-minute load across ablation starts and ends was {load_span(runs)}. "
        f"BEFORE has {before_calls} non-test `.prepare_cached(` call sites in {before_files} files. "
        f"AFTER has {after_calls} in {after_files} files. `--write-inventory` records each source location.", "",
        "The three-cell ablation measures the four `Store::open` settings on version 37. "
        "A fourth cell with v38 and the old settings would be needed to isolate any interaction "
        f"between the 256-entry statement cache or 8 MiB page cache and v38's {after_calls} cached call sites. "
        "The combined P→A schema and queries step includes those interactions.", "",
        "| Case | B median ms | P median ms | A median ms | Settings B/P | Schema + queries P/A | "
        "Total B/A | B→P | P→A | B→A |",
        "|---|---:|---:|---:|---:|---:|---:|---|---|---|",
    ])
    for case, config in values.items():
        medians = {c: median(numbers) for c, numbers in config.items()}
        ratios[case] = {step: medians[step[0]] / medians[step[1]] for step in steps}
        separation[case] = {step: separated(config[step[0]], config[step[1]]) for step in steps}
        cells = [ms(medians[c]) for c in "BPA"] + [ratio(ratios[case][step]) for step in steps]
        cells.extend(separation[case].values())
        lines.append(f"| `{case}` | " + " | ".join(cells) + " |")

    bands = {step: max(magnitude(ratios[case][step]) for case in CONTROLS) for step in steps[:2]}
    lines.extend(["", f"`ctrl_bp_band` is {bands['BP']:.4f}× and `ctrl_pa_band` is {bands['PA']:.4f}×. "
                  "Each band is the largest of r and 1/r across the two control median ratios for that step. "
                  "A shift in P moves B/P and P/A in opposite directions by the same factor because P sits "
                  "in the denominator of B/P and the numerator of P/A. Report both steps against their own "
                  "control shifts and use the independent 12-run A/B to assess the combined change.", "",
                  "| Control | B min..max ms (max/min) | P min..max ms (max/min) | "
                  "A min..max ms (max/min) | B/P | P/A |", "|---|---:|---:|---:|---:|---:|"])
    for case in CONTROLS:
        cells = [f"{ms(min(v))}..{ms(max(v))} ({max(v) / min(v):.4f}×)" for v in values[case].values()]
        lines.append(f"| `{case}` | " + " | ".join(cells) +
                     f" | {ratios[case]['BP']:.4f}× | {ratios[case]['PA']:.4f}× |")

    cases = [case for case in EXPECTED if case not in CONTROLS]
    lines.extend(["", f"Across all {len(values)} cases, including {len(cases)} non-control cases, "
                  "the following counts describe the non-control cases.", ""])
    for step, label in zip(steps, ("B→P settings", "P→A schema and queries", "B→A total")):
        for direction in ("faster", "slower"):
            matching = [case for case in cases if separation[case][step] == direction]
            if step in bands:
                beyond = [case for case in matching if magnitude(ratios[case][step]) > bands[step]]
                within = [case for case in matching if case not in beyond]
                lines.append(f"- **{label}** separated {direction} for {len(matching)} of {len(cases)}. "
                             f"{len(beyond)} exceeded the control band ({names(beyond)}). "
                             f"{len(within)} fell within the band ({names(within)}).")
            else:
                lines.append(f"- **{label}** separated {direction} for {len(matching)} of {len(cases)}. "
                             + (f"{names(matching)}." if direction == "slower" else
                                f"{sum(separation[c]['PA'] == 'faster' for c in matching)} also separated faster at P→A."))

    middle = [case for case in cases if separation[case]["PA"] == "faster" and separation[case]["BA"] != "faster"]
    discrepancies = []
    for case in cases:
        row = primary[case]
        direction = "overlap" if row["class"] == "neutral" else ("faster" if row["ratio"] > 1 else "slower")
        total = separation[case]["BA"]
        if total != direction:
            discrepancies.append(
                f"`{case}` (B→A {total} at {ratio(ratios[case]['BA'])}, "
                f"A/B {row['class']} at {ratio(row['ratio'])}, FDR q {row['q']:.4f})"
            )

    middle_names = f" ({names(middle)})" if middle else ""
    lines.extend(["", f"**Ablation and A/B discrepancies.** P→A separated faster while B→A "
                  f"overlapped or separated slower for {len(middle)} of {len(cases)} cases{middle_names}. "
                  f"Ablation B→A separation and primary A/B classification disagreed for {len(discrepancies)} "
                  f"of {len(cases)} cases ({', '.join(discrepancies) or 'none'})."])
    return lines


def migration_report(runs, build_overlap):
    complete = [run for run in runs if run["exit"] == 0]
    failed = [f"{run['id']} (`{run['order']}`, exit {run['exit']})" for run in runs if run["exit"] != 0]
    lines = ["### 7. Migration at two scales", "",
             "Six AFTER processes alternated `1x_first` and `2x_first`. Each completed invocation times "
             "five opens per scale after one warm-up, using fresh copies of compacted version 37 files "
             "without the version 38 objects.", "",
             f"Completed {len(complete)} of {len(runs)} invocations. The 1-minute load across all six starts "
             f"and ends was {load_span(runs)}."]
    if build_overlap:
        lines.extend(["", "A Rust build in another checkout overlapped part of the migration phase."])
    if failed:
        lines.extend([f"Failed invocations were {', '.join(failed)}. The raw log lists every attempt. "
                      "Timing summaries use the completed two-case invocations."])
    if not complete:
        return lines + ["", "No invocation produced a complete timing pair."]

    lines.extend(["", "| Case | Version 37 file | Messages | Median p50 (s) | "
                  "Min..max p50 (s) | Median per-run max (s) |", "|---|---:|---:|---:|---:|---:|"])
    p50s = []
    for case in MIGRATION_CASES:
        records = [run["cases"][case] for run in complete]
        notes = {record["note"] for record in records}
        require(len(notes) == 1, f"{case}: migration notes differ")
        size = re.search(r"\(([\d.]+) MiB, (\d+) messages", next(iter(notes)))
        require(size, f"{case}: note lacks file size or message count")
        p50 = [row["p50_ms"] / 1000 for row in records]
        p50s.append(p50)
        lines.append(f"| `{case}` | {size[1]} MiB | {int(size[2]):,} | {median(p50):.3f} | "
                     f"{min(p50):.3f}..{max(p50):.3f} | {median([r['max_ms'] for r in records]) / 1000:.3f} |")
    one, two = p50s
    ratios = [larger / smaller for smaller, larger in zip(one, two)]
    lines.extend(["", "| Run | Order | 1× p50 (s) | 2× p50 (s) | 2×/1× |",
                  "|---|---|---:|---:|---:|"])
    for run, small, large, value in zip(complete, one, two, ratios):
        lines.append(f"| {run['id']} | `{run['order']}` | {small:.3f} | {large:.3f} | {value:.3f}× |")
    lines.extend(["", f"The median within-run ratio was {median(ratios):.3f}× "
                  f"(range {min(ratios):.3f}..{max(ratios):.3f}×).", ""])
    for order in ("1x_first", "2x_first"):
        group = [i for i, run in enumerate(complete) if run["order"] == order]
        if group:
            small, large, value = [median([data[i] for i in group]) for data in (one, two, ratios)]
            lines.append(f"- `{order}` ({len(group)} completed) — median {small:.3f} s at 1×, "
                         f"{large:.3f} s at 2× and {value:.3f}× within runs.")
        else:
            lines.append(f"- `{order}` had no completed invocation.")
    lines.extend(["", "The harness checks that a revert and upgrade restores the exact schema before timing. "
                  "`upgrade_v38` runs synchronously during `Store::open` with a temporary 64 MiB page cache. "
                  "The steady cache returns to 8 MiB after commit. These runs used a `VACUUM`ed layout. "
                  "`db_bench_migration` uses `std::fs::copy` before each sample. On macOS APFS, "
                  "Rust uses the `clonefile` family (`fclonefileat`) for copy-on-write clones, whose pages a fresh "
                  "open may still read from disk (section 10 measures the difference on a first open). Timed writes "
                  "to shared blocks allocate new extents. An in-place upgrade can overwrite materialized "
                  "blocks. A cold or fragmented database can take longer."])
    return lines


def raw_table(runs):
    lines = ["| Slot | Run | Binary | Workload | Exit | Start (UTC) | End (UTC) | "
             "Start load 1/5/15 | End load 1/5/15 | Bench total (s) | Fixture build (s) | File (MiB) |",
             "|---:|---|---|---|---:|---|---|---|---|---:|---:|---:|"]
    for run in runs:
        loads = [" / ".join(f"{load:.2f}" for load in group) for group in run["loads"]]
        workload = run["phase"] + (f" `{run['order']}`" if run["order"] else "")
        lines.append(f"| {run['slot']} | {run['id']} | {run['config']} | {workload} | {run['exit']} | "
                     f"{run['start']} | {run['end']} | {loads[0]} | {loads[1]} | {run['total']} | "
                     f"{run['fixture']} | {run['mib']} |")
    return lines


def raw_report(runs):
    return ["### 8. Raw run log", "",
            f"All {len(runs)} attempts appear below in execution order. Binary IDs refer to the hashes "
            "in the results introduction. A dash marks a measurement the process did not print.", "",
            *raw_table(runs)]


def build_label(directory, name):
    labels = build_fields(directory, name, "LABEL")
    return labels[0] if labels else build_fields(directory, name, "REV")[0]


def build_notes(directory, name):
    return build_fields(directory, name, "NOTE")


def secondary_report(directory, after_sha, host, number):
    hashes = binary_hashes(directory, "BA")
    require(hashes["A"] == after_sha, f"{directory.name}: AFTER binary differs from the primary comparison")
    schedule = read_schedule(directory)
    ab, _, _ = read_runs(directory, hashes, schedule, ab_only=True)
    rows = ab_results(ab)
    label = build_label(directory, "before_build.txt")
    full = build_fields(directory, "before_build.txt", "BEFORE_FULL")[0]
    groups = {kind: [case for case, row in rows.items() if row["class"] == kind]
              for kind in ("clear win", "small win", "trade-off", "small slowdown", "neutral")}
    wins = groups["clear win"] + groups["small win"]
    slow = groups["trade-off"] + groups["small slowdown"]
    lines = [f"### {number}. Second baseline: {label} → AFTER", "",
             f"B is `{label}` (`{full[:8]}`). A is the AFTER binary from the primary comparison "
             f"(`{after_sha[:12]}…`). " + " ".join(build_notes(directory, "before_build.txt")), "",
             "| Binary | SHA-256 |", "|---|---|", f"| B | `{hashes['B']}` |", f"| A | `{hashes['A']}` |", "",
             f"{schedule_words(schedule)} {randomization_words(schedule)}", "",
             f"{host_load_words(ab, host)} The 1-minute load across these starts and ends was {load_span(ab)}. "
             f"Median start load was {median([r['loads'][0][0] for r in ab if r['config'] == 'B']):.1f} on BEFORE and "
             f"{median([r['loads'][0][0] for r in ab if r['config'] == 'A']):.1f} on AFTER. All {len(ab)} processes "
             "exited 0 with identical case names, notes, order and n.", ""]
    for case in CONTROLS:
        row = rows[case]
        lines.append(f"- `{case}` p50 by run in ms. BEFORE {times(row['before'])}. AFTER {times(row['after'])}. "
                     f"Median ratio {ratio(row['ratio'])}, perm p {row['perm']:.4f}, FDR q {row['q']:.4f}.")
    lines.extend(["",
                  f"- **Wins** — {len(wins)} ({len(groups['clear win'])} clear, {len(groups['small win'])} small).",
                  f"- **Slowdowns** — {len(slow)} ({len(groups['trade-off'])} trade-offs, "
                  f"{len(groups['small slowdown'])} small). {names(slow)}.",
                  f"- **Neutral** — {len(groups['neutral'])}."])
    for case in slow:
        lines.append(f"  - `{case}` — {detail(rows[case])}.")
    lost = [case for case, row in rows.items() if row["q"] <= ALPHA < row["pair_q"]]
    lines.extend(["", f"Primary FDR-significant cases with pair q > 0.05 ({len(lost)}) — {names(lost)}.", "",
                  "| Case | B median ms | A median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |",
                  "|---|---:|---:|---:|---:|---:|---:|---:|---|"])
    for case, r in rows.items():
        lines.append(f"| `{case}` | {ms(median(r['before']))} | {ms(median(r['after']))} | {ratio(r['ratio'])} | "
                     f"{ratio(r['floor'])} | {r['perm']:.4f} | {r['q']:.4f} | {r['pair_q']:.4f} | {r['class']} |")
    lines.extend(["", f"Raw run log for this comparison ({len(ab)} attempts in execution order):", "", *raw_table(ab)])
    return lines, ab
