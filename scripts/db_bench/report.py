"""Slowdown lists, measurement note, src-tauri pin check and the whole report."""

from pathlib import Path
from statistics import median
import os
import re
import subprocess
import sys
import tempfile

from .common import (
    CONTROLS, EFFECT, EXPECTED, LABELINGS, binary_hashes, build_fields, field, read_runs,
    read_schedule, require,
)
from .fmt import load_span, ms, ratio, schedule_words
from .embedded import check_embedded, embedded_blobs
from .source import archived_inventory, before_revision, inventory
from .stats import ab_results
from .ab_report import (
    ablation_report, build_label, build_notes, migration_report, primary_report, raw_report,
    secondary_report, writes_and_locks,
)
from .tree_report import delta_report, first_open_report, host_facts, recheck_report
from .rollback import rollback_report


def run_slowdowns(label, rows):
    """FDR-significant slowdowns as table rows, and the non-significant cases whose median was ≥10% slower."""
    significant = [[label, f"`{case}`", ms(median(r["before"])), ms(median(r["after"])), ratio(r["ratio"]),
                    f"{r['q']:.4f}", f"{r['pair_q']:.4f}", r["class"]]
                   for case, r in rows.items() if r["class"] in ("trade-off", "small slowdown")]
    slower = [f"`{case}` ({ratio(r['ratio'])}, q {r['q']:.4f})" for case, r in rows.items()
              if case not in CONTROLS and r["class"] == "neutral" and r["ratio"] <= 1 / EFFECT]
    return significant, slower


def run_label(directory, ab, current):
    dates = ", ".join(sorted({run["start"][:10] for run in ab}))
    tree = build_fields(directory, "after_build.txt", "AFTER_TREE")
    after = f"AFTER tree `{tree[0][:8]}`" if tree else f"AFTER {build_label(directory, 'after_build.txt')}"
    return (f"{dates} ({'this report' if current else 'earlier'}): {build_label(directory, 'before_build.txt')} → "
            f"{after}, 1-min load {load_span(ab)}")


def prior_results(directory):
    """A/B results of an earlier archived run (a full primary directory or an A/B-only one)."""
    full = (directory / "before_settings_build.txt").is_file()
    hashes = binary_hashes(directory, "BPA" if full else "BA")
    ab, _, _ = read_runs(directory, hashes, read_schedule(directory), ab_only=not full)
    return ab, ab_results(ab)


def earlier_slowdowns(path):
    """Slowdowns transcribed from a published report whose raw logs were not archived."""
    text = path.read_text(encoding="utf-8")
    body = [line.split("\t") for line in text.splitlines()[3:] if line.strip()]
    require(text.splitlines()[2].split("\t")[0] == "CASE" and all(len(row) == 7 for row in body),
            f"{path.name}: expected a CASE table with seven columns")
    run = field(text, "RUN")
    return field(text, "SOURCE"), run, [[run, f"`{case}`", *rest] for case, *rest in body]


def slowdown_report(runs, sources):
    lines = ["", "**Every slowdown in every recorded run.** The table lists each case that was FDR-significantly "
             "slower on AFTER (trade-off or small slowdown) in the run named on the left. Ratios are BEFORE/AFTER "
             "medians of per-process p50, so < 1× is slower on AFTER.", "",
             "| Run | Case | B median ms | A median ms | B/A | FDR q | pair q | Class |",
             "|---|---|---:|---:|---:|---:|---:|---|"]
    notes = []
    for label, (significant, slower) in runs:
        lines.extend("| " + " | ".join(row) + " |" for row in significant)
        if not significant:
            lines.append(f"| {label} | none | — | — | — | — | — | — |")
        if slower is None:
            notes.append(f"- {label}: only the significant slowdowns were transcribed.")
        else:
            notes.append(f"- {label}: medians at least 10% slower on AFTER without significance (neutral) — "
                         f"{', '.join(slower) or 'none'}.")
    return lines + ["", *notes, "", "Sources:", "", *sources]


def after_pin(directory):
    """AFTER's base commit and, when built from a dirty checkout, the Git tree of that working tree."""
    base = build_fields(directory, "after_build.txt", "AFTER_BASE")
    tree = build_fields(directory, "after_build.txt", "AFTER_TREE")
    label = build_label(directory, "after_build.txt")
    if not base:
        return f"`{label}`"
    notes = " ".join(build_notes(directory, "after_build.txt"))
    dirty = (f" plus its uncommitted working tree, pinned as Git tree `{tree[0]}`" + (f" ({notes.rstrip('.')})" if notes else "")
             if tree else "")
    return f"commit `{base[0][:8]}` ({label}){dirty}"


def measurement_note(directory, runs, extras, hashes):
    before_full = build_fields(directory, "before_build.txt", "BEFORE_FULL")
    host = host_facts(directory)
    dates = sorted({run["start"][:10] for run in runs})
    before = f"`{before_full[0][:8]}` ({build_label(directory, 'before_build.txt')})" if before_full else "the recorded baseline"
    sentences = [f"**Measurement note.** Measured on {', '.join(dates)}"
                 + (f" on {host['HOST']}" if host.get("HOST") else "") + ".",
                 f"AFTER is {after_pin(directory)}; its test binary is `{hashes['A'][:12]}…`.",
                 f"BEFORE is {before} with the checked-in baseline patches.",
                 *build_notes(directory, "before_build.txt"),
                 f"The 1-minute load across all {len(runs)} benchmark processes was {load_span(runs)}, so small "
                 "ratios are within noise; section 1 gives the controls and section 8 the load of every run.",
                 *extras,
                 "The raw logs, build records and binary hashes are in "
                 "[`db-benchmarks-data/`](db-benchmarks-data/)."]
    return "> " + " ".join(sentences)


def working_src_tauri(repo):
    """The working tree's src-tauri subtree, from a temporary index (the real index is untouched), or None when
    there is no Git or no checkout (as in the replay test, whose PATH holds only python3)."""
    try:
        with tempfile.TemporaryDirectory() as temp:
            env = {**os.environ, "GIT_INDEX_FILE": str(Path(temp) / "index")}
            run = lambda *args: subprocess.run(["git", "-C", str(repo), *args], env=env, check=True,
                                               capture_output=True, text=True).stdout.strip()
            run("read-tree", "HEAD")
            run("add", "-A", "--", "src-tauri")
            return run("rev-parse", f"{run('write-tree')}:src-tauri")
    except (OSError, subprocess.CalledProcessError):
        return None


def check_src_tauri(repo, final, strict):
    """Compares the pinned src-tauri subtree with the working tree's, when Git can tell."""
    if final["repin_pending"]:
        message = f"pending {final['repin_pending']} re-pin: current src-tauri has no measured release pin"
        require(not strict, message)
        return
    current = working_src_tauri(repo)
    if current is None:
        require(not strict, "--check-src-tauri needs Git and a checkout")
        return
    if current != final["release_subtree"]:
        message = (f"the working tree's src-tauri subtree {current} differs from the pinned {final['release_subtree']}: "
                   "the checkout differs from the candidate source")
        require(not strict, message)
        print(f"warning: {message}", file=sys.stderr)


def candidate_pin(directory, repo, section):
    text = (directory / "final.txt").read_text(encoding="utf-8")
    commit, tree, subtree, base = (field(text, name) for name in ("AFTER_COMMIT", "TO_TREE", "TO_SUBTREE", "MEASURED_BASE"))
    host = field(text, "HOST")
    # Pins predating this field measured the flag-6 trigger swap.
    repair = field(text, "TRACKER_REPAIR") if re.search(r"^TRACKER_REPAIR=", text, re.M) else "trigger-swap"
    require(repair in ("full-rebuild", "trigger-swap"), f"final.txt: unknown TRACKER_REPAIR={repair}")
    require(all(re.fullmatch(r"[0-9a-f]{40}", value) for value in (commit, tree, subtree, base))
            and re.fullmatch(r"InstaBox macOS .+ arm64 \(12 vCPU\)", host),
            "final.txt: expected exact candidate Git hashes and the InstaBox host")
    try:
        result = subprocess.run(["git", "-C", str(repo), "rev-parse", f"{commit}^{{tree}}", f"{commit}:src-tauri"],
                                capture_output=True, text=True)
    except OSError:
        result = None
    if result is not None and result.returncode == 0:
        require(result.stdout.splitlines() == [tree, subtree], "final.txt: candidate commit and tree pins differ")
    return dict(commit=commit, tree=tree, subtree=subtree, base=base, host=host, section=section, full_rebuild=repair == "full-rebuild",
                recheck_tree=tree, recheck_subtree=subtree, release_subtree=subtree, repin_pending=None)


def validate_instabox_results(results, pin_directory, repo):
    """Apply the same section validators as Markdown replay to this run's output."""
    pin = candidate_pin(pin_directory, repo, 13)
    first_open_report([results / "first-open-cold", results / "first-open-warm"], 10, final=pin)
    rollback_report(results / "rollback", 11, final=pin)
    recheck_report([results / f"recheck-v0.3.{version}" for version in (129, 165, 171)], pin, 13)


def report(directory, repo, inventory_path=None, before_rev=None, secondary=None, first_open=None, rollback=None,
           priors=(), earlier=(), delta=None, check_strict=False, recheck=()):
    require(not check_strict or delta is not None, "--check-src-tauri requires --delta with a measured source pin")
    hashes = binary_hashes(directory)
    schedule = read_schedule(directory)
    host = host_facts(directory)
    ab, ablation, migration = read_runs(directory, hashes, schedule)
    before_rev = before_revision(directory, repo, before_rev)
    archive = directory / "prepare_cached_sites.txt"
    if inventory_path is None and archive.exists():
        before_rev, before_sites, after_sites = archived_inventory(archive, repo, before_rev)
    else:
        before_sites, after_sites = inventory(repo, before_rev, inventory_path)
    rows = ab_results(ab)
    after_tree = (build_fields(directory, "after_build.txt", "AFTER_TREE") or [None])[0]
    slow_runs = [(run_label(directory, ab, True), run_slowdowns(run_label(directory, ab, True), rows))]
    extras, sections, number = [], [], 9
    final = delta_lines = None
    instabox = delta is not None and (delta / "historical-final.txt").is_file()
    if delta is not None:
        delta_number = number + (secondary is not None) + bool(first_open) + (rollback is not None)
        delta_lines, final = delta_report(delta, after_tree, hashes["A"], host, delta_number, repo)
        if instabox:
            require(first_open and rollback and recheck, "the InstaBox pin requires first-open, rollback and A/B evidence")
            final = candidate_pin(delta, repo, delta_number + 1)
        check_src_tauri(repo, final, check_strict)
        if instabox and check_strict:
            check_embedded(delta.parent / "instabox-runner/embedded-blobs.json", final["tree"], embedded_blobs(repo))
    if secondary is not None:
        lines, secondary_ab = secondary_report(secondary, hashes["A"], host, number)
        secondary_rows = ab_results(secondary_ab)
        label = run_label(secondary, secondary_ab, True)
        slow_runs.append((label, run_slowdowns(label, secondary_rows)))
        extras.append(f"Section {number} repeats the A/B against `{build_label(secondary, 'before_build.txt')}`.")
        sections.append(lines)
        number += 1
    if first_open:
        extras.append(f"Section {number} times the first open of a 0.3.164-shaped database.")
        sections.append(first_open_report(first_open, number, after_tree, final))
        number += 1
    if rollback is not None:
        extras.append(f"Section {number} records the rollback and upgrade check with real older builds.")
        sections.append(rollback_report(rollback, number, after_tree, final))
        number += 1
    if delta_lines:
        extras.append(f"Section {number} compares two earlier candidate trees."
                      if instabox else f"Section {number} compares two earlier candidate trees and records the current candidate pin.")
        sections.append(delta_lines)
        number += 1
    sources = [f"- {label}: this report's logs (section {3 if index == 0 else 9})." for index, (label, _) in enumerate(slow_runs)]
    if recheck:
        lines, rechecked = recheck_report(recheck, final, number)
        extras.append(f"Section {number} records the release candidate's A/B comparisons on InstaBox."
                      if instabox else f"Section {number} archives an earlier candidate's A/B recheck against the baselines.")
        sections.append(lines)
        for recheck_dir, recheck_ab, recheck_rows in rechecked:
            label = run_label(recheck_dir, recheck_ab, True)
            slow_runs.append((label, run_slowdowns(label, recheck_rows)))
            sources.append(f"- {label}: this report's logs (section {number}).")
    for prior in priors:
        prior_ab, prior_rows = prior_results(prior)
        label = run_label(prior, prior_ab, False)
        slow_runs.append((label, run_slowdowns(label, prior_rows)))
        sources.append(f"- {label}: logs in [`db-benchmarks-data/{prior.parent.name}/{prior.name}/`]"
                       f"(db-benchmarks-data/{prior.parent.name}/{prior.name}/).")
    for path in earlier:
        source, label, earlier_rows = earlier_slowdowns(path)
        slow_runs.append((label, (earlier_rows, None)))
        sources.append(f"- {path.stem}: {source} [`db-benchmarks-data/{path.parent.name}/{path.name}`]"
                       f"(db-benchmarks-data/{path.parent.name}/{path.name}).")
    slowdown_lines = slowdown_report(slow_runs, sources)
    replay = " ".join(["python3 scripts/db-bench-compare.py", f"docs/db-benchmarks-data/{directory.name}"]
                      + [f"--{flag} docs/db-benchmarks-data/{path.name}" for flag, path in
                         [("secondary", secondary), *[("first-open", d) for d in first_open or []], ("rollback", rollback),
                          ("delta", delta), *[("recheck", d) for d in recheck]] if path]
                      + [f"--{flag} docs/db-benchmarks-data/{path.parent.name}/{path.name}" for flag, path in
                         [*[("prior", d) for d in priors], *[("earlier", f) for f in earlier]]]
                      + ["--write-doc docs/db-benchmarks.md"])
    pending = final and final.get("benchmark_pending")
    pending_note = (f"**Release measurements pending on {pending}.** The A/B, ablation, migration and first-open "
                    "timings below were collected on a Mac from earlier working trees and probe builds. The final-tree "
                    f"{pending} run on the v0.3.171 base will replace those figures and the archived rollback matrix "
                    "as release evidence before tagging. Section 11 validates the historical rollback outcomes. "
                    "Its elapsed times are informational.\n\n" if pending else "")
    if instabox:
        pending_note = ("**Release evidence from InstaBox.** Sections 10, 11 and 13 cover the 0.3.172 candidate "
                        f"on {final['host']}. Sections 1–9 and 12 record earlier measurements from a shared Mac.\n\n")
    introduction = f"""# Database benchmarks

{pending_note}The SQLite fixture models a mature workspace with 20 projects, 665 sessions, about 25,000 messages, \
and teams, subagents, turn changes, bots, schedules, a moodboard and a Connect mirror. \
The [test-only harness](../src-tauri/src/storage_bench.rs) and its \
[seeded fixture](../src-tauri/src/storage_bench/fixture.rs) run against real file-backed databases.

{measurement_note(directory, ab + ablation + migration, extras, hashes)}

PandaCode keeps `PRAGMA user_version = 37`. Since 0.3.156 it installs the version 38 indexes and trackers \
additively on open (`schema_v38::upgrade_v38`, then `repair_v38_objects` on every writable open), with \
`PRAGMA temp_store = FILE` during DDL so index sorts can spill to disk. "Version 38" and "v38" below name \
those objects and settings, not a schema version bump.

## How to run

Run benchmarks on InstaBox, one process at a time to avoid overlapping disk I/O. Replaying the report below \
only reads archived logs.

```sh
# The {len(EXPECTED)} paired cases.
CARGO_INCREMENTAL=0 cargo test --manifest-path src-tauri/Cargo.toml --profile fast-release --lib storage_bench::db_bench_all -- --ignored --exact --nocapture --test-threads=1

# The one-time migration at two scales. Alternate 1x_first and 2x_first across invocations.
PANDACODE_BENCH_MIGRATION_ORDER=1x_first CARGO_INCREMENTAL=0 cargo test --manifest-path src-tauri/Cargo.toml --profile fast-release --lib storage_bench::db_bench_migration -- --ignored --exact --nocapture --test-threads=1
```

Each invocation prints a table and one JSON line per case. JSON timings are in milliseconds rounded \
to six fractional digits. Destructive workloads get a fresh copy per sample. Fast lookup workloads \
batch consecutive calls and report per-call time. Set `PANDACODE_STORAGE_BENCH_EXPORT=<file>` to retain \
the pristine fixture for `sqlite3` inspection.

Rebuild the v0.3.129 baseline using the checked-in harness, fixture and compatibility patch. \
Set `baseline_dir` to an absolute path for a detached worktree. [Baseline patch](../scripts/db-bench-baseline.patch) · \
[Connection settings patch](../scripts/db-bench-settings.patch)

```sh
git worktree add --detach "$baseline_dir" {before_rev}
mkdir -p "$baseline_dir/src-tauri/src/storage_bench"
cp src-tauri/src/storage_bench.rs "$baseline_dir/src-tauri/src/"
cp src-tauri/src/storage_bench/fixture.rs "$baseline_dir/src-tauri/src/storage_bench/"
git -C "$baseline_dir" apply "$PWD/scripts/db-bench-baseline.patch"

export CARGO_TARGET_DIR="$PWD/src-tauri/target" CARGO_INCREMENTAL=0
(cd "$baseline_dir" && cargo test --manifest-path src-tauri/Cargo.toml --profile fast-release --lib --no-run --message-format=json)
```

Copy the `pandacode_lib` test executable named in Cargo's JSON output to the artifact directory as `before_bin`. \
For the historical settings ablation, apply `git -C "$baseline_dir" apply "$PWD/scripts/db-bench-settings.patch"` and repeat the \
build in the detached worktree. Archive that executable as `before_settings_bin`. Build from the current \
checkout last and archive its executable as `after_bin`. Run `db_bench_all` from the archived executables in the \
schedules below and `db_bench_migration` from AFTER in alternating order. A tagged release that already ships \
the harness (v0.3.156 and later) builds as BEFORE without patches.

For the InstaBox release run, build the candidate, v0.3.165 and v0.3.171 without probe edits. The \
[run scripts](db-benchmarks-data/instabox-runner/) record the six randomized rounds and run the separate \
first-open and rollback probes. Each round runs an adjacent candidate/baseline pair for each baseline, \
for 12 invocations per comparison. Build every binary before starting the measurements.

To replay the comparison to stdout without writing files, run the analysis script:

```sh
python3 scripts/db-bench-compare.py <artifact-dir>
```

This file is generated. Regenerate it from the archived text logs with:

```sh
{replay}
```

Replay reads the pinned `BEFORE_REV` from `before_build.txt`. Use `--before-rev` to supply a missing revision or verify the recorded one. \
`prepare_cached_sites.txt` supplies the call-site counts when present, so replay produces the same \
stdout without a Git checkout even after `HEAD` advances. When the `*_bin` executables are not archived \
(as in `docs/db-benchmarks-data/`), `binaries.sha256` supplies their hashes, which must still match the build records. \
Because the binaries themselves are not archived, a replay (and `tests/db-benchmarks-doc.test.mjs`) proves that this \
file matches the archived logs, not that the logs came from the recorded builds.

Use `--write-doc docs/db-benchmarks.md` to save Markdown, `--write-inventory <path>` to save \
the call-site inventory, and `--repo <path>` to select the source checkout for the inventory. \
`--secondary <dir>` adds an A/B-only comparison against a second baseline (`before_bin`/`after_bin`, \
12 logs and `run_all.out`), `--first-open <dir>` the first-open timing, `--rollback <dir>` the rollback check and \
`--delta <dir>` the paired check of the A/B's tree against the final tree (with `delta.txt`, and `final.txt` when \
the release tree was pinned after that check), and `--recheck <dir>` (repeatable, with `--delta`) an A/B-only \
run against a baseline, whose `recheck.txt` names the cases on a changed path. `RECHECK_TREE=` and `RECHECK_SUBTREE=` \
pin the archived A/B recheck when its build and the candidate pin are different. \
With `--delta`, the script recomputes the working tree's src-tauri subtree when Git and a measured release pin are \
available. `--check-src-tauri` requires a pin and a matching subtree. `PANDACODE_CHECK_PINS=1 node --test \
tests/release-notes-pins.test.mjs` checks that match when the release pin is available. Checks that need older Git \
objects skip in a shallow clone. The pinned trees that were never committed can be rebuilt \
from the patches in [`db-benchmarks-data/trees/`](db-benchmarks-data/trees/README.md). \
The [analysis script](../scripts/db-bench-compare.py) \
expects the three archived `*_bin` files (or their hashes), their `*_build.txt` records, `binaries.sha256`, `run_all.out` \
and the 27 historical primary run logs with their metadata headers and exit footers. Runs are named `b1.txt` through \
`b6.txt` and `a1.txt` through `a6.txt` for A/B, `ablation_b1.txt` through `ablation_b3.txt` \
(and the corresponding `p` and `a` files) for ablation, and `m1.txt` through `m6.txt` for migration. \
An optional `schedule.txt` records a randomized `AB_ORDER` and `ABLATION_ORDER` with its `SEED` and `METHOD`, \
and an optional `host.txt` records the host.
Optional `benchmark_build_overlap.log` and `migration_build_overlap.log` files record observed overlap \
with a build from another checkout.

The first line of each log records `RUN`, `SLOT` and one of `SIDE`, `CONFIG` or `ORDER`. Additional \
lines record `BIN_SHA256`, `CMD`, `START_UTC`, `START_LOAD`, `EXIT`, `END_UTC` and `END_LOAD`. \
Use timestamps in `YYYY-MM-DDTHH:MM:SSZ` format and 1/5/15-minute load averages. The runner transcript \
records each run ID and `EXIT` in sequence.

## How the numbers were made

- B (BEFORE) uses commit `{before_rev}` ({build_label(directory, 'before_build.txt')}) and its version 37 storage. \
The detached harness exposes the equivalent entry points and shares AFTER's fixture, case order, notes, batching, \
warm-ups and sample counts.
- P (BEFORE with v38 settings) changes only the four settings in `Store::open` described in section 6.
- A (AFTER) uses {after_pin(directory)}. All test binaries use `fast-release` \
with `CARGO_INCREMENTAL=0`. The {len(ab + ablation + migration)} invocations ran sequentially on one shared host.

## Results

| Binary | SHA-256 |
|---|---|
| B | `{hashes['B']}` |
| P | `{hashes['P']}` |
| A | `{hashes['A']}` |

{schedule_words(schedule)} \
The unit of analysis is each process's p50 for the case. Ratios use BEFORE/AFTER, so > 1× means faster \
on AFTER. The ratio of minima shows the timing floor.

- `perm p` is the two-sided exact mean-log difference test over all {len(LABELINGS)} assignments. \
`FDR q` applies Benjamini–Hochberg to the {len(EXPECTED)} permutation p-values.
- `rank p` is the two-sided exact Mann–Whitney rank-sum test over those same assignments, using \
midranks for ties. The classification uses the primary FDR q.
- All {len(ab)} A/B and {len(ablation)} ablation processes exited 0 with identical case names, notes, \
order and n. All {len(ab + ablation + migration)} recorded hashes match the three distinct binaries. \
Sections 7 and 8 record the migration outcomes.
"""
    if (directory / "benchmark_build_overlap.log").is_file():
        introduction += "\nA Rust build in another checkout overlapped part of the A/B or ablation phase.\n"
    sections = [
        primary_report(ab, rows, schedule, host, slowdown_lines),
        writes_and_locks(ab, rows),
        ablation_report(ablation, rows, before_sites, after_sites, schedule),
        migration_report(migration, (directory / "migration_build_overlap.log").is_file()),
        raw_report(ab + ablation + migration),
        *sections,
    ]
    return "\n\n".join([introduction.rstrip(), *["\n".join(section) for section in sections]]) + "\n"
