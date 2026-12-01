"""Probe pin, first-open, tree-delta and final-tree recheck sections."""

import json
import re
from statistics import median
import subprocess

from .common import (
    EXPECTED, RELEASE, binary_hashes, field, load_average, names, read_runs, read_schedule, require,
)
from .fmt import host_load_words, load_span, ms, randomization_words, ratio, schedule_words
from .stats import ab_results
from .ab_report import build_label, build_notes, raw_table
from .shipped import check_shipped, shipped_fields, shipped_lines


def probe_lines(text):
    """The `R9 key=value` facts a rollback probe printed (the trigger line holds several pairs)."""
    facts = {}
    for line in text.splitlines():
        if not line.startswith("R9 ") or "=" not in line or line.startswith(("R9 TRIGGER ", "R9 OPEN_", "R9 mode=", "R9 ROW ")):
            continue
        pairs = line[3:].split() if line.startswith("R9 triggers=") else [line[3:]]
        facts.update(pair.split("=", 1) for pair in pairs)
    return facts


def probe_rows(text):
    """The tracker rows a probe dumped (`R9 ROW <tracker> <fields>`), in order."""
    return [line[len("R9 ROW "):] for line in text.splitlines() if line.startswith("R9 ROW ")]


# What the tracker prune after the trigger swap prints: the rows it changed, or its own failure
# (`trigger_swap::prune_tracker_drift`). It prints nothing when it changed no row.
PRUNE_LOG = ("PandaCode: after the tracker trigger swap", "PandaCode: kept stale tracker rows after the trigger swap")


PROBE_BUILDS = {"AFTER": "probe_after_build.txt", "v0.3.154": "probe_0154_build.txt", "v0.3.158": "probe_0158_build.txt",
                "v0.3.164": "probe_0164_build.txt", "v0.3.165": "probe_0165_build.txt",
                "v0.3.170": "probe_0170_build.txt"}


def probe_pin(directory, after_tree, final=None):
    """Checks every probe build record against `binaries.sha256` and pins AFTER's probe.

    Without a tree delta (`final` None) the probe must be the A/B's tree. With one, it must be the delta's final
    tree and src-tauri subtree, each recomputed from a temporary index of the exact built source."""
    hashes = {line.split()[1]: line.split()[0]
              for line in (directory / "binaries.sha256").read_text().splitlines() if line.strip()}
    for build, sha in hashes.items():
        record = (directory / PROBE_BUILDS[build]).read_text(encoding="utf-8")
        require(field(record, "EXIT") == "0" and any(line.split()[:1] == [sha] for line in record.splitlines()),
                f"{directory.name}: {PROBE_BUILDS[build]} does not record the {build} probe hash")
        if build != "AFTER" and final is not None:
            require(field(record, "BASE_TREE") and field(record, "SRC_TAURI_TREE"),
                    f"{directory.name}: {PROBE_BUILDS[build]} must record its trees")
    record = (directory / PROBE_BUILDS["AFTER"]).read_text(encoding="utf-8")
    tree, base, probe = field(record, "AFTER_TREE"), field(record, "AFTER_BASE"), field(record, "PROBE_TREE")
    if final is None:
        require(after_tree is None or tree == after_tree,
                f"{directory.name}: the AFTER probe was built from tree {tree}, not the A/B's {after_tree}")
        return (f"AFTER is the probe build (`{hashes['AFTER'][:12]}…`) of Git tree `{tree}` on base `{base[:8]}`, the "
                f"same tree as the A/B's AFTER, plus only the throwaway probe (probe source tree `{probe}`).")
    subtree = field(record, "SRC_TAURI_TREE")
    if final.get("release_tree"):
        require(tree == final["release_tree"] and field(record, "BASE_TREE") == tree and base == final["release_base"],
                f"{directory.name}: the AFTER probe was built from tree {tree} on {base[:8]}, not the release tree "
                f"{final['release_tree']} on {final['release_base'][:8]}")
        require(subtree == final["release_subtree"],
                f"{directory.name}: the AFTER probe's src-tauri subtree {subtree} is not the release {final['release_subtree']}")
        return (f"AFTER is the probe build (`{hashes['AFTER'][:12]}…`) of the release Git tree `{tree}` (src-tauri "
                f"subtree `{subtree}`) on base `{base[:8]}`, plus only the throwaway rollback and write probes (probe "
                f"source tree `{probe}`, src-tauri `{field(record, 'PROBE_SRC_TAURI_TREE')[:12]}…`). Section "
                f"{final['section']} lists how it differs from the A/B's tree `{after_tree[:8]}` and from the tree "
                "section 13 measured.")
    require(tree == final["tree"] and field(record, "BASE_TREE") == tree,
            f"{directory.name}: the AFTER probe was built from tree {tree}, not the final tree {final['tree']}")
    require(subtree == final["subtree"],
            f"{directory.name}: the AFTER probe's src-tauri subtree {subtree} is not the final {final['subtree']}")
    return (f"AFTER is the probe build (`{hashes['AFTER'][:12]}…`) of the final Git tree `{tree}` (src-tauri subtree "
            f"`{subtree}`) on base `{base[:8]}`, plus only the throwaway rollback and write probes (probe source tree `{probe}`, src-tauri "
            f"`{field(record, 'PROBE_SRC_TAURI_TREE')[:12]}…`). Section {final['section']} lists how it differs from "
            f"the A/B's tree `{after_tree[:8]}`.")


def first_open_runs(directory):
    """Per-process first-open samples (seconds), from probe JSON lines or `R9 OPEN_OK` lines."""
    hashes = {line.split()[1]: line.split()[0]
              for line in (directory / "binaries.sha256").read_text().splitlines() if line.strip()}
    runs = []
    for path in sorted(directory.glob("fo*.txt"), key=lambda p: int(re.sub(r"\D", "", p.stem))):
        text = path.read_text(encoding="utf-8")
        header = dict(item.split("=", 1) for item in text.splitlines()[0].split())
        require(hashes.get(header["BUILD"]) == field(text, "BIN_SHA256"), f"{path.name}: binary hash differs from binaries.sha256")
        require(field(text, "EXIT") == "0", f"{path.name}: probe failed")
        samples = [json.loads(line) for line in text.splitlines() if line.startswith('{"r9":"first_open"')]
        require(all(sample["ok"] for sample in samples), f"{path.name}: an open failed")
        seconds = [sample["ms"] / 1000 for sample in samples] + [
            float(ms) / 1000 for ms in re.findall(r"^R9 OPEN_OK ms=([\d.]+)$", text, re.M)]
        require(seconds and "OPEN_ERR" not in text, f"{path.name}: no successful open")
        pruned = [line for line in text.splitlines() if line.startswith(PRUNE_LOG)]
        require(not pruned or header["BUILD"] == "AFTER", f"{path.name}: only AFTER runs the tracker prune")
        runs.append(dict(build=header["BUILD"], samples=seconds, pruned=pruned,
                         loads=[load_average(field(text, f"{w}_LOAD")) for w in ("START", "END")]))
    return hashes, runs


def base_commit(directory, build):
    """The short commit a probe build of a release untagged when measured was built from (`BASE_COMMIT=` in its record)."""
    return field((directory / PROBE_BUILDS[build]).read_text(encoding="utf-8"), "BASE_COMMIT")[:8]


def first_open_report(directories, number, after_tree=None, final=None):
    source = (directories[0] / "source.txt").read_text(encoding="utf-8")
    facts = probe_lines(source)
    pins = {probe_pin(directory, after_tree, final) for directory in directories}
    require(facts["flag6"] == "8" and goal_index_form(facts["goal_index"]) == "0.3.156–0.3.170",
            "source.txt: the source is not in v0.3.164's form")
    for directory in directories:  # Logs that report after the open must show the swapped triggers and rebuilt index.
        for path in directory.glob("fo*.txt"):
            after = probe_lines(path.read_text(encoding="utf-8"))
            if "goal_index" in after and "BUILD=AFTER" in path.read_text(encoding="utf-8").splitlines()[0]:
                require(after["flag2"] == "8" and goal_index_form(after["goal_index"]) == "current",
                        f"{path.name}: AFTER did not swap the triggers and rebuild the goal index")
    require(len(pins) == 1, "the first-open directories used different AFTER probes")
    lines = [f"### {number}. First open after upgrading a 0.3.164 database", "",
             "**Historical macOS timings.** The source file is the benchmark fixture as exported by the real v0.3.164 (so its schema, its flag-6 "
             "tracker triggers and its `sessions_active_goal` predicate are that release's), with every message row "
             "duplicated (as in the 2× migration case) plus one BLOB and one text running tool row, `VACUUM`ed, then "
             f"opened once more by v0.3.164's `Store::open`. It is {field(source, 'SOURCE_MIB')} MiB with "
             f"{int(facts['messages']):,} messages ({int(facts['tool_messages']):,} tool rows), "
             f"{facts['triggers']} triggers ({facts['flag6']} with `json_valid(NEW.content,6)`) and user_version "
             f"{facts['user_version']}. Each sample times one `Store::open` on a fresh copy: trigger repair, start-up "
             "recovery and the steady settings. v0.3.165 rebuilds the trackers with a full rescan of every tool "
             f"message, subagent and team snapshot, and so does upstream's 0.3.170 (`{base_commit(directories[0], 'v0.3.170')}`, untagged "
             "when measured, labelled v0.3.170), whose storage differs from v0.3.165's only by the PandaOS install-lock "
             "columns 0.3.169 added to `sessions`. AFTER swaps the triggers, then corrects only the tracker rows whose "
             "source content is a BLOB and prunes stale tracker rows, probing each source row by primary key from the "
             "tracker side, so it never scans `messages` or `subagents`. "
             + ("The final tree also rebuilds `sessions_active_goal` once, because its predicate changed (section "
                f"{final['section']}); that index covers the {facts['sessions']} `sessions` rows. " if final else "")
             + "Every build reopens the repaired file in a few milliseconds. " + pins.pop(), "",
             "| Cache | Build | SHA-256 | Opens | Median (s) | Min..max (s) | Per-process medians (s) | 1-min load |",
             "|---|---|---|---:|---:|---:|---|---|"]
    summaries = []
    for directory in directories:
        hashes, runs = first_open_runs(directory)
        schedule = dict(line.split("=", 1) for line in (directory / "schedule.txt").read_text().splitlines() if "=" in line)
        mode = schedule["MODE"].split(":")[0]
        medians = {}
        for build in sorted({run["build"] for run in runs}, key=lambda name: (name == "AFTER", name)):
            group = [run for run in runs if run["build"] == build]
            samples = [s for run in group for s in run["samples"]]
            medians[build] = median(samples)
            loads = [l[0] for run in group for l in run["loads"]]
            per_process = ", ".join(f"{median(run['samples']):.3f}" for run in group)
            lines.append(f"| {mode} | {build} | `{hashes[build][:16]}…` | {len(samples)} | {median(samples):.3f} | "
                         f"{min(samples):.3f}..{max(samples):.3f} | "
                         f"{per_process} | {min(loads):.1f}–{max(loads):.1f} |")
        require({"AFTER", "v0.3.165"} <= set(medians) <= {"AFTER", "v0.3.165", "v0.3.170"},
                f"{directory.name}: expected AFTER and v0.3.165 runs (and optionally v0.3.170)")
        older = [build for build in sorted(medians) if build != "AFTER"]
        verdicts = []
        for build in older:
            change = medians[build] / medians["AFTER"]
            verdict = f"{change:.1f}× faster on AFTER" if change >= 1 else f"{1 / change:.1f}× slower on AFTER"
            verdicts.append(f"{build} {medians[build]:.3f} s ({verdict})")
        grouping = "pairs" if len(older) == 1 else "rounds of one process per build"
        summaries.append(f"- **{mode}** ({schedule['MODE'].split(':', 1)[1].strip()}; processes alternated in "
                         f"randomized {grouping}, seed `{schedule['SEED']}`) — AFTER {medians['AFTER']:.3f} s, "
                         + ", ".join(verdicts) + ".")
    lines.extend(["", *summaries])
    after_runs = [run for directory in directories for run in first_open_runs(directory)[1] if run["build"] == "AFTER"]
    opens = sum(len(run["samples"]) for run in after_runs)
    printed = [line for run in after_runs for line in run["pruned"]]
    if after_runs:
        lines.extend(["", "**Tracker prune.** After each swap the final tree prunes tracker rows whose source row is "
                      "gone or no longer running (`trigger_swap::prune_tracker_drift`), which prints a line only when it "
                      "changed a row or failed. "
                      + (f"It printed nothing on any of the {opens} AFTER opens above: v0.3.164's triggers had kept this "
                         "file's trackers in step." if not printed else
                         f"It printed {len(printed)} lines over the {opens} AFTER opens: "
                         + "; ".join(f"`{line}`" for line in sorted(set(printed))) + ".")])
    diagnostic = directories[0] / "diag_typeof_scan.txt"
    if diagnostic.is_file():
        timings = re.findall(r"^([\d.]+) ms rows=.*sql=(.*)$", diagnostic.read_text(encoding="utf-8"), re.M)
        require(len(timings) == 3, "diag_typeof_scan.txt: expected three timed scans")
        lines.extend(["", "**Cold copies.** `diag_typeof_scan.txt` checks that a fresh APFS clone starts uncached: a "
                      "leaf-page scan of `messages` with `typeof(content)='blob'` took "
                      f"{float(timings[0][0]) / 1000:.2f} s on a cold clone and {float(timings[2][0]):.0f} ms once cached, "
                      "and a full-content scan right after it (leaf pages cached, overflow pages still cold) took "
                      f"{float(timings[1][0]) / 1000:.2f} s. That leaf-page scan is what an earlier BLOB-only resync "
                      "ran (`INSERT … WHERE typeof(content)='blob'`); its own first-open timings were not archived. "
                      "The swap runs no base-table scan: everything the current flag-2 triggers would track the "
                      "released flag-6 triggers already tracked (`json_valid(x,2)` implies `json_valid(x,6)`), so it "
                      "only drops or recomputes tracked BLOB rows, an O(tracker rows) primary-key probe each, and its "
                      "first open stays in milliseconds whether or not the file is cached."])
    return lines


def overlap_words(directory, runs):
    """How many of these processes `benchmark_build_overlap.log` saw a Rust build from another checkout overlap."""
    path = directory / "benchmark_build_overlap.log"
    if not path.is_file():
        return ""
    seen = {line.split()[0] for line in path.read_text(encoding="utf-8").splitlines() if line.strip()}
    count = sum(run["id"] in seen for run in runs)
    return (f"A Rust build in another checkout was running at the start of {count} of the {len(runs)} processes "
            "(`benchmark_build_overlap.log`). ")


def delta_fields(directory):
    """`delta.txt`: the A/B tree, the final tree, their src-tauri subtrees and the reviewed src-tauri changes."""
    text = (directory / "delta.txt").read_text(encoding="utf-8")
    changes = [line.split("=", 1)[1].split("\t") for line in text.splitlines() if line.startswith("CHANGED=")]
    may_differ = [line.split("=", 1)[1] for line in text.splitlines() if line.startswith("RELEASE_MAY_DIFFER=")]
    require(changes and all(len(change) == 3 for change in changes), "delta.txt: expected CHANGED=<path>\t<kind>\t<what>")
    return dict(text=text, changes=changes, may_differ=may_differ,
                **{key: field(text, key.upper()) for key in ("from_tree", "to_tree", "from_subtree", "to_subtree")})


def git_out(repo, *args):
    return subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True, text=True).stdout


def changed_src_tauri(repo, from_tree, to_tree, listed, name, upstream=None):
    """When Git has both trees, the listed paths must be exactly what changed under src-tauri. With `upstream`
    (`<from>..<to>`, the commits a rebase moved the work across), the unlisted changes must be exactly the
    upstream-only paths, each taken verbatim: unchanged from the upstream start in `from_tree` and identical to the
    upstream end in `to_tree`."""
    try:
        changed = set(git_out(repo, "diff", "--name-only", from_tree, to_tree, "--", "src-tauri").split())
        if upstream is None:
            require(changed == set(listed), f"{name} does not list exactly the changed src-tauri paths")
            return
        start, end = upstream.split("..")
        moved = set(git_out(repo, "diff", "--name-only", start, end, "--", "src-tauri").split())
        verbatim = moved - set(listed)
        require(changed == set(listed) | verbatim, f"{name} does not list exactly the changed src-tauri paths besides upstream's")
        blob = lambda tree, path: git_out(repo, "ls-tree", tree, "--", path).strip()
        for path in sorted(verbatim):
            require(blob(from_tree, path) == blob(start, path) and blob(to_tree, path) == blob(end, path),
                    f"{name}: {path} is not taken verbatim from {upstream}; list it")
    except (OSError, subprocess.CalledProcessError):
        pass


def final_fields(directory, delta, repo):
    """Optional `final.txt`: the release tree pinned after the delta's runs, when it moved past the delta's A tree,
    with the reviewed src-tauri changes since that tree and why they cannot reach a measured case."""
    path = directory / "final.txt"
    if not path.is_file():
        return None
    text = path.read_text(encoding="utf-8")
    final = {key: field(text, key.upper()) for key in ("from_tree", "to_tree", "from_subtree", "to_subtree")}
    require(final["from_tree"] == delta["to_tree"] and final["from_subtree"] == delta["to_subtree"],
            "final.txt: must start at the delta's A tree")
    final["changes"] = [line.split("=", 1)[1].split("\t") for line in text.splitlines() if line.startswith("CHANGED=")]
    final["why"] = [line.split("=", 1)[1] for line in text.splitlines() if line.startswith("WHY=")]
    final["may_differ"] = [line.split("=", 1)[1] for line in text.splitlines() if line.startswith("RELEASE_MAY_DIFFER=")]
    final["upstream"] = field(text, "UPSTREAM") if "\nUPSTREAM=" in text else None
    final["upstream_what"] = [line.split("=", 1)[1] for line in text.splitlines() if line.startswith("UPSTREAM_WHAT=")]
    # The upstream release the measured base was, when it was still untagged (`tag_gate.check_upstream_tag`).
    final["upstream_tag"] = field(text, "UPSTREAM_TAG") if "\nUPSTREAM_TAG=" in text else None
    final["benchmark_pending"] = field(text, "BENCHMARK_PENDING") if "\nBENCHMARK_PENDING=" in text else None
    final["recheck_tree"] = field(text, "RECHECK_TREE") if "\nRECHECK_TREE=" in text else final["to_tree"]
    final["recheck_subtree"] = field(text, "RECHECK_SUBTREE") if "\nRECHECK_SUBTREE=" in text else final["to_subtree"]
    require(re.fullmatch(r"[0-9a-f]{40}", final["recheck_tree"])
            and re.fullmatch(r"[0-9a-f]{40}", final["recheck_subtree"]),
            "final.txt: RECHECK_TREE= and RECHECK_SUBTREE= must be full hashes")
    require(final["upstream_tag"] is None or (final["upstream"] and re.fullmatch(r"v\d+\.\d+\.\d+", final["upstream_tag"])),
            "final.txt: UPSTREAM_TAG=vX.Y.Z needs UPSTREAM=")
    require(final["upstream"] is None or (re.fullmatch(r"[0-9a-f]{40}\.\.[0-9a-f]{40}", final["upstream"]) and final["upstream_what"]),
            "final.txt: UPSTREAM=<from>..<to> (full hashes) needs UPSTREAM_WHAT=")
    require(final["changes"] and all(len(change) == 3 for change in final["changes"]) and final["why"]
            and final["may_differ"], "final.txt: expected CHANGED=<path>\t<kind>\t<what>, WHY= and RELEASE_MAY_DIFFER=")
    listed = [path for path, _, _ in final["changes"]]
    final["shipped"] = shipped_fields(text, final["upstream"], listed + [path for path, _, _ in delta["changes"]])
    measured_upstream = final["upstream"]
    if final["shipped"]:
        measured_upstream = f"{final['shipped']['start']}..{final['shipped']['base']}"
        check_shipped(repo, final["to_subtree"], final["shipped"])
    changed_src_tauri(repo, final["from_tree"], final["to_tree"], listed, "final.txt", measured_upstream)
    return final


def delta_report(directory, after_tree, after_sha, host, number, repo):
    """The paired check of the A/B's AFTER tree against the final tree (both probe builds, A/B harness only)."""
    delta = delta_fields(directory)
    require(delta["from_tree"] == after_tree, f"{directory.name}: the delta starts at {delta['from_tree']}, not the A/B's {after_tree}")
    records = {config: (directory / f"{name}_build.txt").read_text(encoding="utf-8")
               for config, name in (("B", "before"), ("A", "after"))}
    require(field(records["B"], "AFTER_TREE") == delta["from_tree"] and field(records["B"], "SRC_TAURI_TREE") == delta["from_subtree"],
            f"{directory.name}: before_build.txt is not the A/B's tree")
    require(field(records["A"], "AFTER_TREE") == delta["to_tree"] and field(records["A"], "SRC_TAURI_TREE") == delta["to_subtree"],
            f"{directory.name}: after_build.txt is not the final tree")
    for record in records.values():
        require(field(record, "BASE_TREE") == field(record, "AFTER_TREE"), f"{directory.name}: a build record's trees disagree")
    changed_src_tauri(repo, delta["from_tree"], delta["to_tree"], [path for path, _, _ in delta["changes"]],
                      f"{directory.name}: delta.txt")
    final = final_fields(directory, delta, repo)
    pin = final or delta
    a_tree = "A tree" if final else "final tree"
    hashes = binary_hashes(directory, "BA")
    require(after_sha not in hashes.values(), f"{directory.name}: the delta must use its own probe builds")
    schedule = read_schedule(directory)
    ab, _, _ = read_runs(directory, hashes, schedule, ab_only=True)
    rows = ab_results(ab)
    kinds = {}
    for path, kind, _ in delta["changes"]:
        kinds.setdefault(kind, []).append(path)
    hot = [case for case in (line.split("=", 1)[1] for line in delta["text"].splitlines() if line.startswith("TOUCHED_CASE="))]
    require(all(case in rows for case in hot), f"{directory.name}: unknown TOUCHED_CASE")
    groups = {kind: [case for case, row in rows.items() if row["class"] == kind]
              for kind in ("clear win", "small win", "trade-off", "small slowdown", "neutral")}
    faster = groups["clear win"] + groups["small win"]
    slower = groups["trade-off"] + groups["small slowdown"]
    lines = [f"### {number}. Historical tree delta and candidate pin", "",
             f"The A/B, ablation and migration runs above measured Git tree `{delta['from_tree']}` (src-tauri subtree "
             f"`{delta['from_subtree']}`). " + ("This check's A tree, the release candidate when it ran, is " if final
             else f"The final {RELEASE} tree is ") + f"`{delta['to_tree']}` (src-tauri subtree "
             f"`{delta['to_subtree']}`). Both subtrees were computed from a temporary Git index of the exact source "
             "that was built. Between the two, only these src-tauri files changed:", ""]
    lines.extend(f"- `{path}` ({kind}): {what}" for path, kind, what in delta["changes"])
    lines.extend(["", "Sections 1–9 keep the A/B results of the earlier tree and were not re-run. The delta is "
                  "not only guards and tests: `subagent_rows` (case `thread_open_subagent_rows`) and the startup "
                  "goal pause (`startup_open_recovery` and every other case that opens a store) are on measured "
                  "paths. So this section runs the same 54-case `db_bench_all` from both trees in randomized "
                  f"adjacent pairs: B is the earlier tree and A the {'candidate' if final else 'final'} tree, each "
                  "built with only the throwaway "
                  "rollback probe added (it adds one ignored test and changes no storage code). Sections 10 and 11 "
                  "use the final tree's probe build.", "",
                  "| Binary | Tree | SHA-256 |", "|---|---|---|",
                  f"| B | `{delta['from_tree'][:12]}…` | `{hashes['B']}` |",
                  f"| A | `{delta['to_tree'][:12]}…` | `{hashes['A']}` |", "",
                  f"{schedule_words(schedule)} {randomization_words(schedule)}", "",
                  f"{host_load_words(ab, host)} The 1-minute load across these starts and ends was {load_span(ab)}. "
                  f"All {len(ab)} processes exited 0 with identical case names, notes, order and n. "
                  + overlap_words(directory, ab)
                  + "At this load the check can only rule out large changes; it does not replace the quiet-host A/B.", "",
                  f"- **Faster on the {a_tree}** — {len(faster)}. {names(faster)}.",
                  f"- **Slower on the {a_tree}** — {len(slower)}. {names(slower)}.",
                  f"- **No significant change** — {len(groups['neutral'])}.", "",
                  "Cases on a changed path:", "",
                  f"| Case | Earlier tree median ms | {a_tree.capitalize()} median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |",
                  "|---|---:|---:|---:|---:|---:|---:|---:|---|"])
    for case in hot:
        r = rows[case]
        lines.append(f"| `{case}` | {ms(median(r['before']))} | {ms(median(r['after']))} | {ratio(r['ratio'])} | "
                     f"{ratio(r['floor'])} | {r['perm']:.4f} | {r['q']:.4f} | {r['pair_q']:.4f} | {r['class']} |")
    lines.extend(["", "<details><summary>All 54 cases</summary>", "",
                  "| Case | B median ms | A median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |",
                  "|---|---:|---:|---:|---:|---:|---:|---:|---|"])
    for case, r in rows.items():
        lines.append(f"| `{case}` | {ms(median(r['before']))} | {ms(median(r['after']))} | {ratio(r['ratio'])} | "
                     f"{ratio(r['floor'])} | {r['perm']:.4f} | {r['q']:.4f} | {r['pair_q']:.4f} | {r['class']} |")
    lines.extend(["", "</details>", "", f"Raw run log for this comparison ({len(ab)} attempts in execution order):", "",
                  *raw_table(ab), ""])
    if final:
        lines.extend([("**Final tree after this check.** The final tree section 13 measured is "
                       if final["shipped"] and final["shipped"]["release"] else
                       f"**Final tree after this check.** The measured final tree for {RELEASE} is " if final["shipped"]
                       else f"**Final tree after this check.** The final {RELEASE} tree is ") + f"`{final['to_tree']}` (src-tauri "
                      f"subtree `{final['to_subtree']}`), computed the same way. "
                      + ("Section 13 ran with its probe build; sections 10 and 11 were re-run with the release tree's "
                         "(below), and this section's paired runs and sections 1–9 with neither. "
                         if final["shipped"] and final["shipped"]["release"] else
                         "Sections 10 and 11 use its probe build. Section 13 records a historical A/B "
                         "recheck against an earlier tree. ") + "Between this check's "
                      f"A tree `{final['from_tree'][:12]}…` (src-tauri `{final['from_subtree'][:12]}…`) and the final "
                      "tree, " + ("apart from the upstream commits below, " if final["upstream"] else "")
                      + "only these src-tauri files changed (`final.txt`):", ""])
        lines.extend(f"- `{path}` ({kind}): {what}" for path, kind, what in final["changes"])
        if final["upstream"]:
            start, end = final["upstream"].split("..")
            end = final["shipped"]["base"] if final["shipped"] else end
            lines.extend(["", f"**Rebase onto `{end[:8]}`.** Every other changed src-tauri path comes from the upstream "
                          f"commits `{start[:8]}..{end[:8]}`, taken verbatim: the file is unchanged from `{start[:8]}` "
                          f"in this check's A tree and identical to `{end[:8]}`'s in the final tree (the script checks "
                          "both when Git has the trees). " + " ".join(final["upstream_what"])])
        lines.extend(["", " ".join(final["why"]), ""])
        if final["shipped"]:
            lines.extend(shipped_lines(final))
    shipped = final and final["shipped"]
    release_subtree = shipped["subtree"] if shipped else pin["to_subtree"]
    if shipped and shipped["release"]:
        later = shipped["release"]["base"] != shipped["end"]
        pinned = (f": the subtree sections 10 and 11 measured, which is section 13's `{pin['to_subtree'][:12]}…` plus "
                  "only the upstream files and this release's files above. Outside src-tauri it differs from the "
                  f"release tree `{shipped['release']['tree'][:12]}…` those probes were built from only in "
                  + (f"the files `{shipped['release']['base'][:8]}..{shipped['end'][:8]}` changed and in " if later else ""))
    elif shipped:
        pinned = (f": the measured subtree `{pin['to_subtree'][:12]}…` plus only the upstream files above. "
                  f"Outside src-tauri it differs from the measured tree `{pin['to_tree'][:12]}…` only in the "
                  "upstream files above and in ")
    else:
        pinned = f". Outside src-tauri it differs from the pinned tree `{pin['to_tree'][:12]}…` only in "
    lines.extend([f"**Candidate pin for v{RELEASE}.** The local release commit must reproduce src-tauri subtree "
                  f"`{release_subtree}` (`git rev-parse HEAD:src-tauri`)" + pinned
                  + ", ".join(f"`{path}`" for path in pin["may_differ"])
                  + " (docs, this script, its test and the release notes), which were finished after the pin. "
                  "The benchmark and probe binaries are not archived, only their hashes and build records, so "
                  "`tests/db-benchmarks-doc.test.mjs` proves that this file matches the archived logs, not that "
                  "the logs came from those builds; rebuilding the pinned trees is the check for that. When Git "
                  "is available, the script also recomputes the working tree's src-tauri subtree and warns if it "
                  "differs from the pin (`--check-src-tauri` makes that an error)."
                  + (f" The upstream tag gate validates `{final['upstream_tag']}` against the base and ancestry. "
                     "See [release ordering](db-benchmarks-data/trees/README.md#release-ordering) for publication status."
                     if final and final["upstream_tag"] else "")
                  + (" If main moves again before tagging, follow [When main moves before tagging]"
                     "(db-benchmarks-data/trees/README.md#when-main-moves-before-tagging): a mechanical re-pin "
                     "when upstream stays off the measured paths, a re-measurement when it does not." if final else "")])
    release = shipped["release"] if shipped else None
    return lines, dict(tree=pin["to_tree"], subtree=pin["to_subtree"], release_subtree=release_subtree,
                       section=number, may_differ=pin["may_differ"], release_tree=release and release["tree"],
                       release_base=release and release["base"], upstream_end=shipped and shipped["end"],
                       benchmark_pending=pin.get("benchmark_pending"),
                       recheck_tree=pin.get("recheck_tree", pin["to_tree"]),
                       recheck_subtree=pin.get("recheck_subtree", pin["to_subtree"]))


def recheck_report(directories, final, number):
    """Replays the archive's separately pinned A/B recheck, interleaved by round."""
    require(final is not None, "--recheck needs --delta with a final tree")
    results, after_hashes = [], set()
    for directory in directories:
        record = (directory / "after_build.txt").read_text(encoding="utf-8")
        require(field(record, "AFTER_TREE") == final["recheck_tree"]
                and field(record, "BASE_TREE") == final["recheck_tree"]
                and field(record, "SRC_TAURI_TREE") == final["recheck_subtree"],
                f"{directory.name}: after_build.txt does not match the recheck pin")
        hashes = binary_hashes(directory, "BA")
        after_hashes.add(hashes["A"])
        schedule = read_schedule(directory)
        ab, _, _ = read_runs(directory, hashes, schedule, ab_only=True)
        touched = [line.split("=", 1)[1] for line in (directory / "recheck.txt").read_text(encoding="utf-8").splitlines()
                   if line.startswith("TOUCHED_CASE=")]
        rows = ab_results(ab)
        require(touched and all(case in rows for case in touched), f"{directory.name}: unknown or missing TOUCHED_CASE")
        results.append((directory, hashes, schedule, ab, rows, touched))
    require(len(after_hashes) == 1, "the --recheck directories used different AFTER builds")
    labels = [build_label(directory, "before_build.txt") for directory, *_ in results]
    lines = [f"### {number}. Historical recheck against {' and '.join(labels)}", "",
             f"This macOS archive ran the {len(EXPECTED)}-case `db_bench_all` from tree "
             f"`{final['recheck_tree'][:12]}…` (src-tauri `{final['recheck_subtree'][:12]}…`, "
             f"probe build `{after_hashes.pop()[:12]}…`) against each baseline in randomized adjacent pairs. "
             "Each round contained one pair per baseline so the comparisons shared the host's conditions.", ""]
    for directory, hashes, schedule, ab, rows, touched in results:
        label = build_label(directory, "before_build.txt")
        groups = {kind: [case for case, row in rows.items() if row["class"] == kind]
                  for kind in ("clear win", "small win", "trade-off", "small slowdown", "neutral")}
        wins, slow = groups["clear win"] + groups["small win"], groups["trade-off"] + groups["small slowdown"]
        lines.extend([f"**{label} → archived recheck tree** (logs in [`db-benchmarks-data/{directory.name}/`]"
                      f"(db-benchmarks-data/{directory.name}/)). " + " ".join(build_notes(directory, "before_build.txt")), "",
                      "| Binary | SHA-256 |", "|---|---|", f"| B | `{hashes['B']}` |", f"| A | `{hashes['A']}` |", "",
                      f"{schedule_words(schedule)} {randomization_words(schedule)}", "",
                      (f"{host_load_words(ab, host_facts(directory))} The 1-minute load across these starts and "
                       f"ends was {load_span(ab)}. All {len(ab)} processes exited 0 with identical case names, "
                       "notes, order and n. " + overlap_words(directory, ab)).rstrip(), "",
                      f"- **Wins** — {len(wins)} ({len(groups['clear win'])} clear, {len(groups['small win'])} small).",
                      f"- **Slowdowns** — {len(slow)}. {names(slow)}.",
                      f"- **Neutral** — {len(groups['neutral'])}.", "", "Cases on a changed path:", "",
                      "| Case | B median ms | A median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |",
                      "|---|---:|---:|---:|---:|---:|---:|---:|---|"])
        for case in touched:
            r = rows[case]
            lines.append(f"| `{case}` | {ms(median(r['before']))} | {ms(median(r['after']))} | {ratio(r['ratio'])} | "
                         f"{ratio(r['floor'])} | {r['perm']:.4f} | {r['q']:.4f} | {r['pair_q']:.4f} | {r['class']} |")
        lines.extend(["", f"<details><summary>All {len(rows)} cases</summary>", "",
                      "| Case | B median ms | A median ms | B/A median | B/A min | perm p | FDR q | pair q | Class |",
                      "|---|---:|---:|---:|---:|---:|---:|---:|---|"])
        for case, r in rows.items():
            lines.append(f"| `{case}` | {ms(median(r['before']))} | {ms(median(r['after']))} | {ratio(r['ratio'])} | "
                         f"{ratio(r['floor'])} | {r['perm']:.4f} | {r['q']:.4f} | {r['pair_q']:.4f} | {r['class']} |")
        lines.extend(["", "</details>", "", f"Raw run log ({len(ab)} attempts in execution order):", "",
                      *raw_table(ab), ""])
    return lines[:-1], [(directory, ab, rows) for directory, _, _, ab, rows, _ in results]

def goal_index_form(sql):
    if sql == "missing":
        return "missing"
    if "CASE WHEN json_valid(goal_state) THEN json_extract(goal_state,'$.status') END='active'" in sql:
        return "current"
    require("json_valid(goal_state) AND json_extract(goal_state,'$.status')='active'" in sql, f"unknown goal index {sql}")
    return "0.3.156–0.3.170"

def host_facts(directory):
    path = directory / "host.txt"
    return dict(line.split("=", 1) for line in path.read_text().splitlines() if "=" in line) if path.is_file() else {}
