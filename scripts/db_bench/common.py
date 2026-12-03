"""Benchmark constants and readers for the archived run logs."""

from datetime import datetime
import hashlib
from itertools import combinations, product
import json
from math import isfinite
from pathlib import Path
import re
import shlex


# Default schedules. An artifact directory can record its own (randomized) schedule in
# `schedule.txt` (`AB_ORDER=...`, `ABLATION_ORDER=...`, `SEED=...`, `METHOD=...`).
AB_ORDER = "B1 A1 A2 B2 A3 B3 B4 A4 B5 A5 A6 B6".split()
ABLATION_ORDER = "B1 P1 A1 P2 A2 B2 A3 B3 P3".split()
MIGRATION_CASES = ["migration_v37_to_v38", "migration_v37_to_v38_2x"]
CONFIGS = {"B": "BEFORE", "P": "BEFORE+SETTINGS", "A": "AFTER"}
BINARIES = {"B": "before_bin", "P": "before_settings_bin", "A": "after_bin"}
CONTROLS = ("control_pk_lookup_500", "control_write_50")
TIMINGS = ("p50_ms", "p95_ms", "max_ms", "mean_ms")
LABELINGS = tuple(combinations(range(12), 6))
PAIR_SIGNS = tuple(product((-1, 1), repeat=6))
ALPHA = 0.05
EFFECT = 1.10
# The release candidate covered by the report.
RELEASE = "0.3.172"

# Keep workload identity and timed sample counts independent of the observed logs.
EXPECTED = {name: int(n) for name, n in (line.split() for line in """
startup_open_recovery 15
startup_open_reopen 15
sidebar_sessions 30
sidebar_sessions_and_reconcile 30
agents_dock_snapshot 30
single_session_lookup 25
control_pk_lookup_500 30
control_write_50 20
thread_open_message_page 50
thread_open_subagent_rows 50
prompt_activity_calendar 20
search_tasks_project 20
search_tasks_project_miss 20
workspace_root_lookup 25
workspace_root_lock_hold 25
user_turns_count 25
imported_task_lookup 25
due_limit_resumes 25
schedules_list_session 25
update_link_states_20 30
reorder_sessions_500 20
architect_active_scan/scheduler_query 30
architect_active_scan/watchdog_reconcile 15
architect_active_scan/watchdog_stale_candidates 15
architect_active_scan/is_active_500 30
architect_active_scan/load_active 30
remote_mirror_ops/of 25
remote_mirror_ops/unfinished_cut_lookup 20
remote_mirror_ops/message_page 30
bots_log_and_shared_channels/failover_switches 20
bots_log_and_shared_channels/log 160
bots_log_and_shared_channels/log_interleaved 160
bots_log_and_shared_channels/activity_page 50
bots_log_and_shared_channels/list 50
bots_log_and_shared_channels/detail 50
bots_log_and_shared_channels/delivery_lookups 25
streaming_tool_upserts_50 30
streaming_message_inserts_50 30
turn_end_finish_tools_and_subagents 20
turn_changes_persist 20
turn_changes_persist_solo_history 20
turn_changes_persist_dense_team 10
turn_changes_persist_merged_team 10
remote_mirror_ops/store_page_10 20
remote_mirror_ops/save_subagents_5 30
remote_mirror_ops/save_subagents_5_changing 30
message_queue_ops 30
attachments_link_batch 20
subagent_state_flush 20
conversation_fork_200 20
delete_moodboard_64_images 15
delete_project_cascade 15
architect_team_save 30
architect_team_save_1mb 30
""".strip().splitlines())}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def field(text, name):
    matches = re.findall(rf"^{name}=(.+)$", text, re.M)
    require(len(matches) == 1, f"expected exactly one {name} field")
    return matches[0]


def binary_hashes(directory, configs="BPA"):
    """Hash each archived `*_bin`, or trust `binaries.sha256` when the binaries were not kept.

    Either way every hash must match its successful build record and the manifest."""
    expected = (directory / "binaries.sha256").read_text().splitlines()
    manifest = {line.split()[1]: line.split()[0] for line in expected if line.strip()}
    hashes = {}
    for config in configs:
        name = BINARIES[config]
        if (directory / name).is_file():
            digest = hashlib.sha256()
            with (directory / name).open("rb") as binary:
                for block in iter(lambda: binary.read(1024 * 1024), b""):
                    digest.update(block)
            sha = digest.hexdigest()
        else:
            require(name in manifest, f"{name}: neither the binary nor its manifest hash is present")
            sha = manifest[name]
        hashes[config] = sha
        build = (directory / f"{name.removesuffix('_bin')}_build.txt").read_text()
        require(field(build, "EXIT") == "0" and any(
            line.split()[:1] == [sha] and Path(line.split(maxsplit=1)[-1]).name == name
            for line in build.splitlines()
        ), f"{name}: archived binary hash differs from the successful build record")
    require(len(set(hashes.values())) == len(configs), f"expected {len(configs)} distinct binary hashes")
    require(sorted(line.split() for line in expected if line.strip()) == sorted(
        [hashes[config], BINARIES[config]] for config in configs
    ), "binary hash manifest differs from the archives")
    return hashes


def build_fields(directory, name, key):
    """Every `key=` line of a build record, in order."""
    return re.findall(rf"^{key}=(.+)$", (directory / name).read_text(encoding="utf-8"), re.M)


def read_schedule(directory):
    """The A/B and ablation orders this artifact directory ran, validated."""
    path = directory / "schedule.txt"
    recorded = dict(line.split("=", 1) for line in path.read_text().splitlines() if "=" in line) if path.is_file() else {}
    ab = recorded.get("AB_ORDER", " ".join(AB_ORDER)).split()
    ablation = recorded.get("ABLATION_ORDER", " ".join(ABLATION_ORDER)).split()
    for order, configs, count in ((ab, "BA", 6), (ablation, "BPA", 3)):
        require(len(order) == len(configs) * count, f"schedule {order} has the wrong length")
        for config in configs:
            labels = [label for label in order if label[0] == config]
            require(labels == [f"{config}{i}" for i in range(1, count + 1)], f"schedule {order}: {config} labels out of order")
    require(all({a[0], b[0]} == {"A", "B"} for a, b in zip(ab[::2], ab[1::2])),
            "each adjacent A/B pair must hold one BEFORE and one AFTER run")
    blocks = [ablation[i:i + 3] for i in range(0, 9, 3)]
    require(all(sorted(label[0] for label in block) == sorted("ABP") for block in blocks)
            and all(len({block[i][0] for block in blocks}) == 3 for i in range(3)),
            "the ablation schedule must be a 3×3 Latin square")
    return dict(ab=ab, ablation=ablation, seed=recorded.get("SEED"), method=recorded.get("METHOD"))


def load_average(raw):
    # macOS sysctl prints braces. Also accept a plain three-number record.
    parts = tuple(map(float, raw.strip("{} ").split()))
    require(len(parts) == 3 and all(isfinite(v) and v >= 0 for v in parts), "invalid load averages")
    return parts


def read_run(path, run_id, phase, slot, config, sha, order=None, binary_name=None):
    try:
        text = path.read_text(encoding="utf-8")
        header = dict(item.split("=", 1) for item in text.splitlines()[0].split())
        phase_key = {"A/B": "SIDE", "ablation": "CONFIG", "migration": "ORDER"}[phase]
        expected = {"RUN": run_id, "SLOT": str(slot), phase_key: order or CONFIGS[config]}
        require(header == expected, f"expected header {expected}, got {header}")
        require(field(text, "BIN_SHA256") == sha, "binary hash differs from build")
        command = shlex.split(field(text, "CMD"))
        if order:
            require(command.pop(0) == f"PANDACODE_BENCH_MIGRATION_ORDER={order}", "wrong migration order in command")
        bench = "db_bench_migration" if order else "db_bench_all"
        require(command and Path(command[0]).name == (binary_name or BINARIES[config]) and command[1:] == [
            f"storage_bench::{bench}", "--ignored", "--exact", "--nocapture", "--test-threads=1"
        ], "incorrect benchmark invocation")
        exit_code = int(field(text, "EXIT"))
        require(exit_code == 0 or bool(order), f"benchmark exited {exit_code}")
        start, end = [field(text, f"{when}_UTC") for when in ("START", "END")]
        for stamp in (start, end):
            datetime.strptime(stamp, "%Y-%m-%dT%H:%M:%SZ")
        fixture = re.search(r"fixture: built in ([\d.]+) s.*file ([\d.]+) MiB", text)
        total = re.search(r"storage_bench (?:migration )?total ([\d.]+) s", text)
        printed = re.search(r"^storage_bench migration order: (\S+)$", text, re.M)
        cases = {}
        if exit_code == 0:
            require(fixture and total, "missing fixture or total time")
            if order:
                require(printed and printed[1] == order, "benchmark printed a different migration order")
            for line in text.splitlines():
                if not line.startswith("{"):
                    continue
                row = json.loads(line)
                if row.get("suite") != "storage_bench":
                    continue
                case = row["case"]
                require(case not in cases, f"duplicate case {case}")
                require(isinstance(row["note"], str) and row["note"], f"{case}: missing note")
                require(type(row["n"]) is int and row["n"] > 0, f"{case}: invalid sample count")
                for key in TIMINGS:
                    value = row[key]
                    require(type(value) in (int, float) and isfinite(value) and value > 0
                            and round(value, 6) == value, f"{case}: invalid {key}")
                require(row["p50_ms"] <= row["p95_ms"] <= row["max_ms"]
                        and row["mean_ms"] <= row["max_ms"], f"{case}: inconsistent timing percentiles")
                cases[case] = row
            if order:
                names = MIGRATION_CASES if order == "1x_first" else MIGRATION_CASES[::-1]
                require(list(cases) == names and all(row["n"] == 5 for row in cases.values()),
                        "unexpected migration cases, order or sample counts")
            else:
                require(list(cases) == list(EXPECTED) and all(
                    row["n"] == EXPECTED[name] for name, row in cases.items()
                ), f"unexpected case names, order or sample counts (expected {len(EXPECTED)} cases)")
        return dict(id=run_id, phase=phase, slot=slot, config=config, order=order, exit=exit_code,
                    start=start, end=end, loads=[load_average(field(text, f"{when}_LOAD"))
                                                for when in ("START", "END")],
                    fixture=fixture[1] if fixture else "—", mib=fixture[2] if fixture else "—",
                    total=total[1] if total else "—", cases=cases)
    except (ValueError, KeyError, IndexError, TypeError) as error:
        raise ValueError(f"{path.name}: {error}") from error


def read_runs(directory, hashes, schedule, ab_only=False, before_binary=None, team_snapshot_sizes=None):
    ab, ablation, migration = [], [], []
    files = set()
    phases = [(ab, "A/B", schedule["ab"], "")]
    if not ab_only:
        phases += [(ablation, "ablation", schedule["ablation"], "ablation_"),
                   (migration, "migration", [f"M{i}" for i in range(1, 7)], "")]
    for runs, phase, order, prefix in phases:
        for slot, label in enumerate(order, 1):
            config = "A" if phase == "migration" else label[0]
            migration_order = (f"{1 if slot % 2 else 2}x_first" if phase == "migration" else None)
            name = f"{prefix}{label.lower()}.txt"
            files.add(name)
            run_id = f"AB_{label}" if phase == "ablation" else label
            runs.append(read_run(directory / name, run_id, phase, slot, config, hashes[config], migration_order,
                                 before_binary if config == "B" else None))
    present = {p.name for p in directory.iterdir() if re.fullmatch(r"(?:[abm]\d+|ablation_[bpa]\d+)\.txt", p.name)}
    require(present == files, f"unexpected logs: {', '.join(sorted(present - files))}")
    driver = [line for line in (directory / "run_all.out").read_text().splitlines()
              if "EXIT=" in line and not line.startswith("RUN_ALL")]
    all_runs = ab + ablation + migration
    require(driver == [f"{run['id']} EXIT={run['exit']}" for run in all_runs],
            f"runner did not record exactly the expected {len(all_runs)} attempts and exits in order")
    notes = {name: row["note"] for name, row in ab[0]["cases"].items()}
    if team_snapshot_sizes:
        # This note records the size of the real release's serialized snapshot.
        case = "architect_team_save"
        snapshots = {config: next(run["cases"][case]["note"] for run in ab if run["config"] == config)
                     for config in team_snapshot_sizes}
        template = re.sub(r"\d+\.\d+ KiB snapshot", "{size} KiB snapshot", notes.pop(case))
        require("{size}" in template and all(snapshots[config] == template.replace("{size}", size)
                                             for config, size in team_snapshot_sizes.items()),
                "team snapshot cases differ beyond the recorded serialized size")
    previous_end = ""
    for run in all_runs:
        require(previous_end <= run["start"] <= run["end"], f"{run['id']}: timestamps are out of sequence")
        previous_end = run["end"]
        if run["phase"] != "migration":
            expected = {**notes, case: snapshots[run["config"]]} if team_snapshot_sizes else notes
            require(all(row["note"] == expected[name] for name, row in run["cases"].items()),
                    f"{run['id']}: case notes differ")
    return ab, ablation, migration

def names(cases):
    return ", ".join(f"`{case}`" for case in cases) or "none"
