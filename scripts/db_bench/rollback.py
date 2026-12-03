"""Rollback and upgrade check with real older builds."""

import re

from .common import field, load_average, require
from .tree_report import PRUNE_LOG, base_commit, goal_index_form, probe_lines, probe_pin, probe_rows

# The chain scenario: a database v0.3.164 wrote, opened by v0.3.154, then by the final tree.
CHAIN = "Chain v0.3.164 → v0.3.154 → AFTER:"
# What the final tree's prune prints for the stale rows `add_stale_0154.py` writes (one of each kind).
CHAIN_PRUNE = "PandaCode: reconciled 1 tools, 1 subagents and 1 teams during the tracker trigger swap"


# steps.txt identifies the fixture by scenario. These are the database names passed
# to the probes by the rollback runner, including its historical s-fwd170.db name.
def rollback_fixtures(recent):
    releases = ("v0.3.154", "v0.3.158", "v0.3.164", "v0.3.165", recent)
    return {
        "Seed": "seed.db",
        "AFTER opens the seed (the database the current build leaves)": "seed.db",
        **{f"Scenario {build}": f"s-{build}.db" for build in releases},
        "Scenario v0.3.164 without the damaged row": "s-nodmg.db",
        **{f"Scenario {build} without the damaged row": f"s-{build}-nodmg.db" for build in ("v0.3.154", "v0.3.158")},
        "Scenario JSONB trackers": "s-jsonb.db",
        "Forward from v0.3.164 with damaged JSONB": "s-fwd.db",
        f"Forward from {recent}": "s-fwd170.db",
        CHAIN.rstrip(":"): "c-chain.db",
        **{f"Writes after rollback to {build}": f"w-{build}.db" for build in releases},
        "Damaged subagent": "damaged-subagent.db",
    }


def rollback_step(directory, file, build, action, description, ordinal, fixture):
    """One probe log as a table row, plus its verbatim open error (if any)."""
    require(file == f"{ordinal:02d}_{build}_{action}.txt", f"rollback step {ordinal}: unexpected filename {file}")
    text = (directory / file).read_text(encoding="utf-8")
    expected = f"STEP={ordinal} BUILD={build} ACTION={action} DB={fixture}"
    header = text.partition("\n")[0]
    require(header == expected, f"{file}: expected {expected}, found {header}")
    require(field(text, "EXIT") == "0", f"{file}: probe failed")
    facts = probe_lines(text)
    versions = re.findall(r"^R9 user_version=(.*)$", text, re.M)
    require(versions == ["37"], f"{file}: expected user_version=37, recorded {versions}")
    markers = [line for line in text.splitlines() if line.startswith("R9 OPEN_")]
    error = None
    if action in ("open", "write"):
        require(len(markers) == 1, f"{file}: expected one Store::open result, found {len(markers)}")
        opened = re.fullmatch(r"R9 OPEN_(OK|ERR) ms=([\d.]+)(?: error=(.*))?", markers[0])
        require(opened, f"{file}: invalid Store::open result: {markers[0]}")
        expected_refusal = action == "open" and (build, description) in {
            ("v0.3.164", "Scenario v0.3.164: v0.3.164 opens a copy"),
            ("v0.3.158", "Scenario v0.3.158: v0.3.158 opens a copy"),
            ("v0.3.154", "Damaged subagent: v0.3.154 opens the isolated subagent fixture"),
        }
        expected = ("ERR", "malformed JSON") if expected_refusal else ("OK", None)
        require((opened[1], opened[3]) == expected,
                f"{file}: unexpected Store::open result: {opened[0]}")
        result, elapsed = ("expected refusal" if expected_refusal else "ok"), opened[2]
        error = opened[3]
    else:
        require(action == "report" and not markers, f"{file}: unexpected open result or action: {action} {markers}")
        result, elapsed = "— (inspected)", "—"
    jsonb = (f"{facts['r10_jsonb_tool_tracked']} / {facts['r10_jsonb_subagent_tracked']}"
             if facts.get("r10_jsonb_tool_present", "0") != "0" else "—")
    team = facts.get("r10_jsonb_team_meta", "none")
    damaged = (f"{facts['r11_damaged_present']} / {facts['r11_damaged_tracked']}"
               if facts.get("r11_damaged_present", "0") != "0" else "—")
    digest = facts["meta_digest"]
    require(not digest.startswith("ERR("), f"{file}: meta_digest failed: {digest}")
    require(facts["quick_check"] == "ok", f"{file}: quick_check failed: {facts['quick_check']}")
    row = (f"| {description} | {'AFTER' if build == 'after' else build} | {result} | {elapsed} | "
           f"{facts['flag2']} / {facts['flag6']} / {facts['other_json_valid']} | {goal_index_form(facts['goal_index'])} | "
           f"{facts['running_tools']} | {facts['running_subagents']} | {facts['architect_team_meta']} | `{digest}` | "
           f"{int(facts['messages']):,} | {facts['subagents']} | {facts['architect_teams']} | "
           f"{facts['r9_damaged_present']} / {facts['r9_damaged_tracked']} | {damaged} | {facts['r9_blob_tracked']} | "
           f"{jsonb} | {'—' if team == 'none' else team} | {facts['legacy_team_status']} | {facts['quick_check']} |")
    return row, error, facts, text


def rollback_report(directory, number, after_tree=None, final=None):
    host = final.get("host") if final else None
    full_rebuild = bool(final and final.get("full_rebuild"))
    steps = [line.split("\t") for line in (directory / "steps.txt").read_text(encoding="utf-8").splitlines() if line.strip()]
    recent = max((step[1] for step in steps if step[1].startswith("v")),
                 key=lambda build: tuple(map(int, build[1:].split("."))))
    recent_source = (f"published tag {recent} (`{base_commit(directory, recent)}`)" if host else
                     f"commit `{base_commit(directory, recent)}` for upstream's 0.3.170, untagged when measured")
    lines = [f"### {number}. Rollback check with real older builds", "",
             f"**{host or 'Historical macOS correctness check'}: {len(steps)} archived probe steps validated.** "
             "Expected open failures on damaged JSONB are part of the check. Elapsed times are informational.", "",
             "The seed is the benchmark fixture exported by AFTER plus three running tool rows written with raw "
             "SQL under AFTER's triggers: one damaged JSONB (superficially valid, `json_valid(x,4)=1`, strictly "
             "invalid, `json_valid(x,8)=0`), one JSON text stored as a BLOB and one plain JSON text. AFTER opens "
             "the seed once. Each scenario then takes its own copy of that file and opens it in place with the real "
             "`Store::open` of the named release (a throwaway ignored test compiled into that release's own tree, "
             f"including {recent_source}) and of AFTER. After every step the probe reads the schema and row counts "
             "through a plain connection; its logs keep each trigger's full text and every tracker row. \"Tracker "
             f"triggers\" counts the tracker triggers checking `json_valid(NEW.content,2)` (current, v0.3.165 and {recent}), "
             "`json_valid(NEW.content,6)` (0.3.161–0.3.164, and the tool and subagent triggers of 0.3.156–0.3.158) "
             "and the one-argument `json_valid(NEW.content)` (the team triggers of 0.3.156–0.3.158). \"Goal index\" "
             f"is the `sessions_active_goal` predicate: current, or the earlier form created by 0.3.156–{recent[1:]}. \"Team meta\" "
             "groups every `architect_team_meta` row as status:valid_json:needs_legacy_cutoff:skip_sync×count. "
             "\"Legacy team status objects\" counts the objects the final tree's legacy cleanup drops: v0.3.154's "
             "`architect_team_status` table and its three triggers, and the older `architect_teams_status` and "
             "`turn_changes_retained` indexes. "
             + probe_pin(directory, after_tree, final), "",
             "| Step | Build | Store::open | Informational ms | Tracker triggers flag 2 / 6 / 1-arg | Goal index | running_tools | "
             "running_subagents | architect_team_meta | Team meta | Messages | Subagents | Teams | "
             "Seed damaged row kept / tracked | Damaged rows written past v0.3.164 kept / tracked | BLOB row tracked | "
             "JSONB tool / subagent tracked | JSONB team meta (status/valid_json) | Legacy team status objects | quick_check |",
             "|---|---|---|---:|---|---|---:|---:|---:|---|---:|---:|---:|---|---|---|---|---|---:|---|"]
    errors, dumps, logs, loads = [], [], {}, []
    hashes = {name: sha for sha, name in (line.split() for line in (directory / "binaries.sha256").read_text().splitlines())}
    fixtures = rollback_fixtures(recent)
    observations = set()
    for ordinal, (file, build, action, description, *flags) in enumerate(steps, 1):
        scenario = description.partition(":")[0]
        require(scenario in fixtures, f"{file}: no scheduled fixture for {scenario}")
        row, error, facts, text = rollback_step(directory, file, build, action, description, ordinal, fixtures[scenario])
        observation = text.partition("\n")[2]
        require(observation not in observations, f"{file}: duplicate rollback observation")
        observations.add(observation)
        if full_rebuild:
            require(not any(line.startswith(PRUNE_LOG) for line in text.splitlines()),
                    f"{file}: unexpected trigger swap log on a full rebuild")
        require(field(text, "BIN_SHA256") == hashes[build if build != "after" else "AFTER"],
                f"{file}: probe hash differs from binaries.sha256")
        if host:
            loads.extend(load_average(field(text, f"{edge}_LOAD"))[0] for edge in ("START", "END"))
        lines.append(row)
        logs[description] = facts
        if error:
            errors.append(f"- {description}: `{error}`")
        if "rows" in flags:
            dumps.extend([f"**{description}** ({'AFTER' if build == 'after' else build}, `{file}`):", "",
                          "```text", *probe_rows(text), "```", ""])
    if host:
        required = {"after", "v0.3.154", "v0.3.158", "v0.3.164", "v0.3.165", "v0.3.171"}
        writes = {build for _, build, action, description, *_ in steps
                  if action == "write" and description.startswith("Writes after rollback to ")}
        require(len(steps) == len(logs) == 64 and len(errors) == 3 and writes == required - {"after"}
                and {step[1] for step in steps} == required and any(d.startswith(CHAIN) for d in logs),
                "rollback: expected the full 64-step InstaBox matrix with its three expected refusals")
    if errors:
        lines.extend(["", "Open errors, verbatim:", "", *errors])
    if loads:
        lines.extend(["", f"Across these steps, the 1-minute load ranged from {min(loads):.1f}–{max(loads):.1f}."])
    lines.extend(["", *rollback_findings(directory, logs, recent, full_rebuild=full_rebuild)])
    if dumps:
        lines.extend(["", "**Tracker contents.** Every `running_tools` and `running_subagents` row with its source "
                      "row's storage type, and the `architect_team_meta` row of each team stored as a BLOB, at the "
                      "steps marked for it. (The R9/R10 probe's all-teams summary put `count(*)` inside its `GROUP BY` "
                      "key, which SQLite rejects; this probe fixes it, and its result is the \"Team meta\" column.)",
                      "", *dumps[:-1]])
    return lines


def rollback_findings(directory, logs, recent="v0.3.170", full_rebuild=False):
    """The prose findings, each asserted against the logs it describes."""
    def at(prefix):
        matches = [facts for description, facts in logs.items() if description.startswith(prefix)]
        require(len(matches) == 1, f"rollback: expected one step starting {prefix!r}")
        return matches[0]

    def opened(prefix):
        description = next(d for d in logs if d.startswith(prefix))
        file = next(f for f, _, _, d, *_ in (line.split("\t") for line in
                    (directory / "steps.txt").read_text(encoding="utf-8").splitlines() if line.strip()) if d == description)
        found = re.search(r"^R9 OPEN_(OK|ERR) ms=([\d.]+)", (directory / file).read_text(encoding="utf-8"), re.M)
        return found[1] == "OK", float(found[2])

    def same(before, after, keys=("messages", "subagents", "architect_teams", "messages_bytes", "quick_check")):
        return all(before[key] == after[key] for key in keys)

    def triggers(facts):
        return facts["flag2"], facts["flag6"], facts["other_json_valid"]

    lines = []
    if any(d.startswith("Scenario v0.3.164:") for d in logs):
        seed = at("AFTER opens the seed")
        failed = at("Scenario v0.3.164: v0.3.164 opens a copy")
        newer = at("Scenario v0.3.165: v0.3.165 opens a copy")
        clean = at("Scenario v0.3.164 without the damaged row: v0.3.164 opens")
        swapped = at("Scenario v0.3.164 without the damaged row: AFTER re-opens")
        ok, ms_ = opened("Scenario v0.3.164 without the damaged row: AFTER re-opens")
        require(not opened("Scenario v0.3.164: v0.3.164 opens a copy")[0] and same(seed, failed)
                and triggers(failed) == ("8", "0", "0") and failed["r9_damaged_present"] == "1",
                "v0.3.164: expected a failed open that left the file unchanged")
        require(opened("Scenario v0.3.165: v0.3.165 opens a copy")[0] and same(seed, newer) and triggers(newer) == ("8", "0", "0"),
                "v0.3.165: expected a clean open")
        require(triggers(clean) == ("0", "8", "0") and ok and triggers(swapped) == ("8", "0", "0") and same(clean, swapped),
                "v0.3.164 without the damaged row: expected its triggers, then the candidate's repaired triggers")
        lines.extend(["**Damaged JSONB and older releases.** v0.3.164 cannot open the final tree's file while it holds "
                      "the damaged row: its `Store::open` sees tracker triggers that are not its own, rebuilds the "
                      "trackers with a rescan that evaluates `json_valid(content,6)` (true for superficially valid JSONB) "
                      "and then `json_extract`, which raises `malformed JSON`. The repair transaction rolls back, so the "
                      "file keeps the current triggers and every row, and the final tree reopens it normally. v0.3.165 "
                      "opens the same file in milliseconds because its triggers already match. Without the damaged row "
                      "v0.3.164 installs its flag-6 triggers and the final tree "
                      + ("rebuilds the trackers in " if full_rebuild else "swaps them back in ")
                      + f"{ms_:.1f} ms. The same rebuild runs in 0.3.156–0.3.158 (next paragraphs), and v0.3.164's reopen "
                      "of a file in its own form (the forward scenario) shows the failure needs that rebuild: it is not "
                      "a failure to read a damaged row at all.", ""])
    if any(d.startswith("Scenario JSONB trackers") for d in logs):
        written = at("Scenario JSONB trackers: JSONB running tool")
        swapped = at("Scenario JSONB trackers: AFTER re-opens")
        require((written["r10_jsonb_tool_tracked"], written["r10_jsonb_subagent_tracked"], written["r10_jsonb_team_meta"]) == ("1", "1", "running/1")
                and (swapped["r10_jsonb_tool_tracked"], swapped["r10_jsonb_subagent_tracked"], swapped["r10_jsonb_team_meta"]) == ("0", "0", "NULL/0")
                and opened("Scenario JSONB trackers: AFTER re-opens")[0] and same(written, swapped),
                "JSONB trackers: expected the repair to drop both rows and recompute the team meta")
        lines.extend(["**JSONB trackers.** A copy of the seed without the damaged row is opened by v0.3.164, which "
                      "installs its flag-6 triggers. With raw SQL under those triggers (`add_jsonb.py.txt`) it then gets a "
                      "running tool message, a running subagent and a running team snapshot, each stored as a JSONB BLOB. "
                      "v0.3.164's triggers track all three; the current flag-2 predicate tracks none. "
                      + ("The full rebuild removes the JSONB tool and subagent entries and changes the team's meta "
                         "from `running/1` to `NULL/0`." if full_rebuild else
                         "The final tree's swap drops the JSONB tool and subagent tracker rows and recomputes the JSONB team's meta from "
                         "`running/1` to `NULL/0`, without rescanning `messages` or `subagents`. The swap itself corrects only "
                         "tracked BLOB rows; the prune that follows removes tracker rows whose source row is gone or no "
                         "longer running (the chain below exercises it). A running row missing from a tracker is still not "
                         "restored, because finding one needs the base-table scan the swap avoids: only a full rebuild heals "
                         "that, and only a write that bypassed the triggers can cause it."), ""])
    if any(d.startswith("Forward from v0.3.164") for d in logs):
        fixture = at("Forward from v0.3.164 with damaged JSONB: benchmark fixture")
        written = at("Forward from v0.3.164 with damaged JSONB: two damaged")
        reopened = at("Forward from v0.3.164 with damaged JSONB: v0.3.164 reopens")
        swapped = at("Forward from v0.3.164 with damaged JSONB: AFTER opens it (")
        steady = at("Forward from v0.3.164 with damaged JSONB: AFTER opens it again")
        out = (directory / "add_damaged_0164_out.txt").read_text(encoding="utf-8")
        require(triggers(fixture) == ("0", "8", "0") and goal_index_form(fixture["goal_index"]) == "earlier",
                "forward: the v0.3.164 fixture is not in v0.3.164's form")
        require("plain INSERT under v0.3.164's triggers: malformed JSON" in out, "forward: the plain INSERT did not fail")
        require((written["r11_damaged_present"], written["r11_damaged_tracked"]) == ("2", "1"), "forward: damaged rows not written")
        require(opened("Forward from v0.3.164 with damaged JSONB: v0.3.164 reopens")[0] and same(written, reopened)
                and reopened["r11_damaged_tracked"] == "1", "forward: v0.3.164 did not reopen its own file unchanged")
        ok, ms_ = opened("Forward from v0.3.164 with damaged JSONB: AFTER opens it (")
        require(ok and triggers(swapped) == ("8", "0", "0") and goal_index_form(swapped["goal_index"]) == "current"
                and same(written, swapped) and swapped["r11_damaged_hex"] == written["r11_damaged_hex"]
                and (swapped["r11_damaged_present"], swapped["r11_damaged_tracked"]) == ("2", "0")
                and int(swapped["running_tools"]) == int(written["running_tools"]) - 1
                and same(swapped, steady) and steady["r11_damaged_tracked"] == "0",
                "forward: the final tree did not repair trackers, rebuild the goal index and keep the data")
        lines.append(
            "**Forward from a database v0.3.164 wrote, with damaged JSONB.** The file is the benchmark fixture exported "
            "by the real v0.3.164 (`fixture_v0.3.164_export.txt`), so its schema, its eight flag-6 tracker triggers and "
            "its `sessions_active_goal` predicate are that release's. v0.3.164 opens it, then `add_damaged_0164.py.txt` "
            "writes two damaged JSONB running tool rows, `r11_damaged` untracked and `r11_damaged_tracked` with a "
            "`running_tools` row, as if a tracked row had been damaged on disk. A plain INSERT of such a row fails "
            "under v0.3.164's triggers with `malformed JSON` (flag 6 accepts it, then `json_extract` raises), so the "
            "script drops the three `running_tools` triggers, writes the rows and recreates the triggers from their "
            "stored SQL in one transaction (they are then newer than the subagent and team triggers; each stop/start "
            "pair keeps its order). v0.3.164 reopens the file without error: its triggers are its own, so it runs no "
            "tracker rebuild. The final tree then opens it in "
            f"{ms_:.1f} ms: it " + ("rebuilds the trackers under flag 2" if full_rebuild else "swaps the triggers to flag 2")
            + ", rebuilds `sessions_active_goal` with the current "
            "predicate, and drops the tracked damaged row from `running_tools` (a BLOB that fails the current "
            "predicate). Both damaged rows keep their exact bytes, the untracked one stays untracked, every row count "
            f"is unchanged ({int(swapped['messages']):,} messages) and `quick_check` is ok. The next open is steady.")
    if any(d.startswith("Scenario v0.3.158") for d in logs):
        failed = at("Scenario v0.3.158: v0.3.158 opens a copy")
        clean = at("Scenario v0.3.158 without the damaged row: v0.3.158 opens")
        rebuilt = at("Scenario v0.3.158 without the damaged row: AFTER re-opens")
        ok_old, _ = opened("Scenario v0.3.158: v0.3.158 opens a copy")
        ok, ms_ = opened("Scenario v0.3.158 without the damaged row: AFTER re-opens")
        require(not ok_old and triggers(failed) == ("8", "0", "0") and same(at("AFTER opens the seed"), failed),
                "v0.3.158: expected a failed open that left the file unchanged")
        require(opened("Scenario v0.3.158 without the damaged row: v0.3.158 opens")[0]
                and triggers(clean) == ("0", "6", "2") and ok and triggers(rebuilt) == ("8", "0", "0")
                and same(clean, rebuilt) and clean["meta_digest"] == rebuilt["meta_digest"],
                "v0.3.158: expected its own trigger form, then the full rebuild back to canonical")
        lines.extend(["", "**Rollback to v0.3.158 (the 0.3.156–0.3.158 trigger form).** With the seed's damaged row, "
                      "v0.3.158 fails exactly like v0.3.164: `malformed JSON`, and the file keeps the current triggers "
                      "and every row. Without it, v0.3.158 replaces the triggers with its own form (six flag-6 tool and "
                      "subagent triggers, two one-argument team triggers). "
                      + ("The final tree rebuilds the trackers " if full_rebuild else
                         "That form is not the 0.3.161–0.3.164 one the trigger swap recognizes, so the final tree takes the full tracker rebuild ")
                      + f"({ms_:.0f} ms on this 1× fixture) and returns to the canonical triggers with the same tracker "
                      "contents and row counts. The final tree reopens the failed copy in milliseconds."])
    if any(d.startswith("Scenario v0.3.154") for d in logs):
        old = at("Scenario v0.3.154: v0.3.154 opens a copy")
        back = at("Scenario v0.3.154: AFTER re-opens")
        require(opened("Scenario v0.3.154: v0.3.154 opens a copy")[0] and old["triggers"] == "16"
                and triggers(old) == ("8", "0", "0") and old["r9_damaged_present"] == "1" and same(at("AFTER opens the seed"), old),
                "v0.3.154: expected an open that adds its three legacy triggers and keeps the trackers")
        require(opened("Scenario v0.3.154: AFTER re-opens")[0] and back["triggers"] == "13" and same(old, back)
                and old["running_tools"] == back["running_tools"], "v0.3.154: the final tree did not clean up")
        lines.extend(["", "**Rollback to v0.3.154 (before the v38 objects).** v0.3.154 opens the file with or without the "
                      "damaged tool row: it knows nothing of the trackers, so it has nothing to rebuild, and they stay in "
                      "place. It adds its own `architect_team_status` triggers "
                      "(16 triggers instead of 13). The final tree removes those legacy objects on its next open in a "
                      "few milliseconds, with the trackers and every row count unchanged."])
    if recent == "v0.3.171":
        prefixes = ("Damaged subagent: candidate opens", "Damaged subagent: v0.3.154 opens",
                    "Damaged subagent: candidate reopens")
        expected = at("AFTER opens the seed")["r9_damaged_hex"]
        require(bool(re.fullmatch(r"(?:[A-F0-9]{2})+", expected)), "subagent scenario needs the seeded damaged bytes")
        first = at(prefixes[0])
        for prefix in prefixes:
            raw = (directory / step_file(directory, prefix)).read_text(encoding="utf-8")
            require(f"R20 subagent_hex={expected} superficial=1 strict=0" in raw.splitlines()
                    and at(prefix)["r9_damaged_present"] == "0" and same(first, at(prefix)),
                    "subagent rollback did not preserve the isolated damaged payload")
        lines.extend(["", "**Damaged JSONB in a subagent row.** On a separate copy containing the same damaged bytes "
                      "in a subagent alone, v0.3.154 failed its startup subagent query with `malformed JSON`. The "
                      "candidate opened the file before and after the attempted rollback and preserved the subagent bytes. "
                      "Rolling this database back to v0.3.154 requires a known-good backup."])
    if any(d.startswith(f"Scenario {recent}") for d in logs):
        old = at(f"Scenario {recent}: {recent} opens a copy")
        back = at(f"Scenario {recent}: AFTER re-opens")
        ok_old, ms_old = opened(f"Scenario {recent}: {recent} opens a copy")
        ok, ms_ = opened(f"Scenario {recent}: AFTER re-opens")
        require(ok_old and triggers(old) == ("8", "0", "0") and old["r9_damaged_present"] == "1" and same(at("AFTER opens the seed"), old)
                and ok and triggers(back) == ("8", "0", "0") and same(old, back),
                f"{recent}: expected a clean open of the final tree's file and a clean reopen")
        lines.extend(["", f"**Rollback to {recent} (`{base_commit(directory, recent)}`).** This build includes the "
                      "PandaOS install-lock columns 0.3.169 added, which the final tree also adds. It opens the final tree's file, damaged "
                      f"row included, in {ms_old:.1f} ms with the triggers untouched, and the final tree reopens it in {ms_:.1f} ms."])
    if any(d.startswith(f"Forward from {recent}") for d in logs):
        fixture = at(f"Forward from {recent}: benchmark fixture")
        swapped = at(f"Forward from {recent}: AFTER opens it (")
        steady = at(f"Forward from {recent}: AFTER opens it again")
        ok, ms_ = opened(f"Forward from {recent}: AFTER opens it (")
        ok_steady, ms_steady = opened(f"Forward from {recent}: AFTER opens it again")
        require(triggers(fixture) == ("8", "0", "0") and goal_index_form(fixture["goal_index"]) == "earlier",
                f"forward {recent}: the fixture is not in {recent}'s form")
        require(opened(f"Forward from {recent}: {recent} opens it")[0] and ok and ok_steady
                and goal_index_form(swapped["goal_index"]) == "current" and triggers(swapped) == ("8", "0", "0")
                and same(fixture, swapped) and same(swapped, steady)
                and at(f"Forward from {recent}: {recent} opens it")["meta_digest"] == swapped["meta_digest"],
                f"forward {recent}: the final tree did not rebuild only the goal index and keep the data")
        lines.extend(["", f"**Forward from a database {recent} wrote.** The benchmark fixture exported by the real {recent} "
                      f"(`fixture_{recent}_export.txt`) already has the current tracker triggers and the install-lock columns, "
                      f"but the earlier goal index. After {recent} opens it, the final tree's first open rebuilds only "
                      f"that index, in {ms_:.1f} ms, with the triggers, tracker contents and every row count unchanged "
                      f"({int(swapped['messages']):,} messages); the next open took {ms_steady:.1f} ms."])
    if any(d.startswith(CHAIN) for d in logs):
        fixture, written = at(f"{CHAIN} v0.3.164 opens"), at(f"{CHAIN} v0.3.154 opens")
        stale, swapped, steady = at(f"{CHAIN} stale"), at(f"{CHAIN} AFTER opens it ("), at(f"{CHAIN} AFTER opens it again")
        ok, ms_ = opened(f"{CHAIN} AFTER opens it (")
        out = (directory / "add_stale_0154_out.txt").read_text(encoding="utf-8")
        tools = "r14_v0.3.154_done:completed:0,r14_v0.3.154_running:running:1"
        printed = lambda prefix: [line for line in (directory / step_file(directory, prefix)).read_text(encoding="utf-8").splitlines()
                                  if line.startswith(PRUNE_LOG)]
        require(opened(f"{CHAIN} v0.3.164 opens")[0] and triggers(fixture) == ("0", "8", "0")
                and goal_index_form(fixture["goal_index"]) == "earlier" and fixture["legacy_team_status"] == "0",
                "chain: the v0.3.164 fixture is not in v0.3.164's form")
        require(opened(f"{CHAIN} v0.3.154 opens")[0] and triggers(written) == ("0", "8", "0") and written["triggers"] == "16"
                and int(written["legacy_team_status"]) > 0 and goal_index_form(written["goal_index"]) == "earlier"
                and written["r14_goals"] == "r14-v0.3.154:active" and written["r14_tools"] == tools and written["r14_notes"] == "1",
                "chain: v0.3.154 did not keep v0.3.164's triggers, add its legacy objects and write through its own API")
        require("[(1,)]" in out and stale["r17_stale"] == "1/1/running" and written["r17_stale"] == "0/0/none"
                and int(stale["messages"]) == int(written["messages"]) + 1 and triggers(stale) == ("0", "8", "0"),
                "chain: the stale tracker rows were not written")
        require(ok and triggers(swapped) == ("8", "0", "0") and swapped["triggers"] == "13" and swapped["legacy_team_status"] == "0"
                and goal_index_form(swapped["goal_index"]) == "current" and swapped["r14_goals"] == "r14-v0.3.154:paused"
                and swapped["r14_tools"] == tools and swapped["r14_notes"] == "1" and swapped["r17_stale"] == "0/0/completed"
                and swapped["tool_tracker_drift"] == "0" and swapped["active_goals_indexed"] == swapped["active_goals_scan"]
                and swapped["meta_digest"] == written["meta_digest"] and same(stale, swapped)
                and printed(f"{CHAIN} AFTER opens it (") == ([] if full_rebuild else [CHAIN_PRUNE]),
                "chain: the final tree did not repair the trackers, clean up legacy objects and rebuild the goal index in one open")
        require(opened(f"{CHAIN} AFTER opens it again")[0] and same(swapped, steady) and not printed(f"{CHAIN} AFTER opens it again")
                and (steady["triggers"], steady["legacy_team_status"], steady["r17_stale"], steady["meta_digest"])
                == (swapped["triggers"], swapped["legacy_team_status"], swapped["r17_stale"], swapped["meta_digest"]),
                "chain: the steady open changed something")
        lines.extend(["", "**Chain: a database v0.3.164 wrote, opened by v0.3.154, then by the final tree.** v0.3.164 opens "
                      "the benchmark fixture it exported (its eight flag-6 tracker triggers and the earlier goal "
                      "index). v0.3.154 then opens it and writes through its own `Store` API (`r14_write.rs.txt`); it keeps "
                      "v0.3.164's triggers, which SQLite still fires, so its running tool row is tracked, and adds its legacy "
                      f"team status objects ({written['legacy_team_status']}: the `architect_team_status` table and its three "
                      "triggers, so 16 triggers in all). `add_stale_0154.py.txt` then writes, past the triggers, the "
                      + ("following stale entries: " if full_rebuild else "three kinds of stale tracker row the prune handles: ")
                      + "a `running_tools` row for a completed tool message, "
                      "a `running_subagents` row for a subagent that does not exist, and a `running` status on the meta row of "
                      "a completed team. The final tree's next open does everything at once, in "
                      f"{ms_:.1f} ms: it removes the legacy objects, "
                      + ("rebuilds the trackers under flag 2, removes the stale tool and subagent entries, restores the completed team’s status, " if full_rebuild else
                         f"swaps the triggers to flag 2, prunes the three stale rows (it logged `{CHAIN_PRUNE}`), ")
                      + "rebuilds `sessions_active_goal` with the current predicate and pauses the "
                      "goal v0.3.154 wrote through it. Every row count is unchanged "
                      f"({int(swapped['messages']):,} messages), both tool rows keep their content with only the running one "
                      "tracked, the team meta is back to its pre-stale digest, the tool tracker drift is 0, the goal index "
                      "returns the same active goals as a scan and `quick_check` is ok. The next open is steady and prints "
                      "nothing."])
    writes = [d for d in logs if d.startswith("Writes after rollback to ") and ": AFTER" not in d]
    # The trigger form each older build writes under: its own (v0.3.164 and v0.3.158 replace the final tree's), or the
    # final tree's (v0.3.154 predates the trackers; v0.3.165 and 0.3.170 already match).
    own_form = {"v0.3.164": ("0", "8", "0"), "v0.3.158": ("0", "6", "2")}
    built = [d.removeprefix("Writes after rollback to ").split(":")[0] for d in writes]
    cannot = [build for build in built if build in own_form]
    if writes:
        lines.extend(["", "**Writes after a rollback.** Each older build opens its own copy of the file the final tree left "
                      f"({' and '.join(cannot)} without the seed's damaged row, which {'it cannot' if len(cannot) == 1 else 'they cannot'} open) and then writes through its own `Store` "
                      "API (`r14_write.rs.txt`): `resume` and `record_goal` give one Codex task a resume id and an active goal, "
                      "`tool_message` inserts a running tool row and updates it to completed, inserts a second running tool row, "
                      "and `message` adds an assistant message. The final tree then reopens the file twice. \"Tracker drift\" "
                      "counts the tool rows the current tracker predicate selects that `running_tools` lacks, plus the tracker "
                      "rows it does not select; \"Active goals\" compares a lookup forced through `sessions_active_goal` "
                      "(`INDEXED BY`, which fails unless the index has the current predicate) with a scan.", "",
                      "| Step | Build | Store::open | Informational ms | Tracker triggers flag 2 / 6 / 1-arg | Goal index | R14 goal (thread:status) | "
                      "R14 tool rows (id:status:tracked) | R14 messages | Tracker drift | Active goals index / scan | Messages | quick_check |",
                      "|---|---|---|---:|---|---|---|---|---:|---:|---|---:|---|"])
        for written in writes:
            build = written.removeprefix("Writes after rollback to ").split(":")[0]
            prefix = f"Writes after rollback to {build}:"
            w, back, steady = at(f"{prefix} {build} opens"), at(f"{prefix} AFTER re-opens"), at(f"{prefix} AFTER opens it again")
            tools = f"r14_{build}_done:completed:0,r14_{build}_running:running:1"
            require(opened(f"{prefix} {build} opens")[0] and w["r14_goals"] == f"r14-{build}:active" and w["r14_tools"] == tools
                    and w["r14_notes"] == "1" and triggers(w) == own_form.get(build, ("8", "0", "0"))
                    and (w["triggers"] == "16") == (build == "v0.3.154"),
                    f"{build}: the write step did not write through its own Store API")
            for facts, step in ((back, "AFTER re-opens"), (steady, "AFTER opens it again")):
                require(opened(f"{prefix} {step}")[0] and triggers(facts) == ("8", "0", "0")
                        and goal_index_form(facts["goal_index"]) == "current" and facts["r14_goals"] == f"r14-{build}:paused"
                        and facts["r14_tools"] == tools and facts["r14_notes"] == "1" and facts["tool_tracker_drift"] == "0"
                        and facts["active_goals_indexed"] == facts["active_goals_scan"] and facts["active_goals_indexed"].isdigit()
                        and same(w, facts), f"{build}: the final tree's reopen lost data or left a tracker or the goal index stale")
            for description in (written, f"{prefix} AFTER re-opens it", f"{prefix} AFTER opens it again (steady state)"):
                facts = logs[description]
                result, elapsed = opened(description)
                lines.append(f"| {description} | {build if description == written else 'AFTER'} | {'ok' if result else '**failed**'} | "
                             f"{elapsed:.1f} | {facts['flag2']} / {facts['flag6']} / {facts['other_json_valid']} | "
                             f"{goal_index_form(facts['goal_index'])} | `{facts['r14_goals']}` | `{facts['r14_tools']}` | "
                             f"{facts['r14_notes']} | {facts['tool_tracker_drift']} | {facts['active_goals_indexed']} / "
                             f"{facts['active_goals_scan']} | {int(facts['messages']):,} | {facts['quick_check']} |")
        legacy = ("; v0.3.154, which predates the trackers, writes under the final tree's triggers, which SQLite "
                  "still fires, and adds its legacy team status triggers" if "v0.3.154" in built else "")
        lines.extend(["", "Every write succeeded through the older build's own API, under the triggers its open left "
                      f"({' and '.join(cannot)} first {'replaces' if len(cannot) == 1 else 'replace'} the final tree's with "
                      f"{'its own form' if len(cannot) == 1 else 'their own forms'}, as above{legacy}). On the final tree's reopen the triggers are "
                      "current again, the goal index has the current predicate and returns the same active goals as a scan, "
                      "the start-up step paused the goal the older build wrote (it reads that index), both tool rows keep their "
                      "content, only the running one is tracked, and the tracker drift is 0, with every row count and "
                      "`quick_check` unchanged."])
    if not full_rebuild:
        lines.extend(prune_lines(directory))
    if logs:
        seed = at("AFTER opens the seed")
        require(all(goal_index_form(facts["goal_index"]) == "current" for d, facts in logs.items()
                    if not d.startswith("Forward from v0.3.164 with damaged JSONB: benchmark fixture")
                    and not d.startswith(("Forward from v0.3.164 with damaged JSONB: v0.3.164", "Forward from v0.3.164 with damaged JSONB: two",
                                          f"Forward from {recent}: benchmark fixture", f"Forward from {recent}: {recent}",
                                          f"{CHAIN} v0.3.1", f"{CHAIN} stale"))),
                "goal index: expected the current predicate outside the v0.3.164-written file")
        require(goal_index_form(seed["goal_index"]) == "current", "goal index: seed")
        files = (f"files v0.3.164 and {recent} created carry" if any(d.startswith(f"Forward from {recent}") for d in logs)
                 else "file v0.3.164 created carries")
        lines.extend(["", "**Goal index.** Older releases create `sessions_active_goal` with `IF NOT EXISTS`, so in every "
                      "scenario that starts from the final tree's file they leave its current predicate in place. Only the "
                      f"{files} the earlier predicate, and the final tree rebuilt it."])
    return lines



def step_file(directory, prefix):
    """The log file of the one step whose description starts with `prefix`."""
    steps = [line.split("\t") for line in (directory / "steps.txt").read_text(encoding="utf-8").splitlines() if line.strip()]
    files = [file for file, _, _, description, *_ in steps if description.startswith(prefix)]
    require(len(files) == 1, f"rollback: expected one step starting {prefix!r}")
    return files[0]


def prune_lines(directory):
    """What the tracker prune after the trigger swap printed on each step that took the swap: an AFTER open of a file
    whose previous step left the released flag-6 tracker triggers. The prune prints only when it changed a row or
    failed, so a swap step that printed nothing found nothing stale."""
    steps = [line.split("\t") for line in (directory / "steps.txt").read_text(encoding="utf-8").splitlines() if line.strip()]
    last, swaps = {}, []
    for file, build, action, description, *_ in steps:
        text = (directory / file).read_text(encoding="utf-8")
        db = dict(item.split("=", 1) for item in text.splitlines()[0].split())["DB"]
        facts = probe_lines(text)
        printed = [line for line in text.splitlines() if line.startswith(PRUNE_LOG)]
        require(not printed or build == "after", f"{file}: only the final tree runs the tracker prune")
        if build == "after" and action == "open" and last.get(db, ("8", "0"))[:2] == ("0", "8"):
            swaps.append((description, file, printed))
        else:
            require(not printed, f"{file}: a prune line on a step that did not take the swap")
        last[db] = (facts["flag2"], facts["flag6"])
    if not swaps:
        return []
    require(all(len(printed) <= 1 for _, _, printed in swaps), "tracker prune: more than one line on one open")
    quiet = [f"{description} (`{file}`)" for description, file, printed in swaps if not printed]
    loud = [f"- {description} (`{file}`): `{printed[0]}`" for description, file, printed in swaps if printed]
    return ["", "**Tracker prune on the swap.** After the swap, the final tree deletes the tracker rows whose source row "
            "is gone or no longer running, probing each source row by primary key from the tracker side (a stale team "
            "row is recomputed or deleted if its team is gone). It also refreshes surviving tools’ session IDs and "
            "all four derived team fields. Reconciliation shares a savepoint with the trigger replacement. If it "
            f"fails, rolling back the savepoint leaves the old triggers for the next writable open. {len(swaps)} steps took the swap"
            + (f"; {len(quiet)} printed nothing, so they found nothing stale: " + "; ".join(quiet) + "." if quiet else ".")
            + (" These printed a prune line:" if loud else ""), *([""] + loud if loud else [])]
