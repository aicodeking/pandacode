"""rollback.py: the section 11 real-binary rollback, forward and post-rollback write scenarios (the InstaBox release tree on v0.3.171, with post-rollback writes through v0.3.165, v0.3.164, 0.3.171, v0.3.158 and v0.3.154, and the chain v0.3.164 ->
v0.3.154 -> the release tree), logs into $W/out-rollback."""
import os, shutil, sqlite3, subprocess, sys, time
from pathlib import Path
R = Path(os.environ["R19_ROOT"]); RB = R / "rb"; OUT = R / "out-rollback"
sys.dont_write_bytecode = True
sys.path.insert(0, str(R / "repo/scripts"))
from db_bench.rollback import rollback_step
BINS = {"after": R / "bins/probe_after", "v0.3.165": R / "bins/probe_0165", "v0.3.164": R / "bins/probe_0164",
        "v0.3.158": R / "bins/probe_0158", "v0.3.154": R / "bins/probe_0154",
        "v0.3.171": R / "bins/probe_0171"}
SHA = {k: subprocess.run(["shasum", "-a", "256", str(v)], capture_output=True, text=True, check=True).stdout.split()[0] for k, v in BINS.items()}
utc = lambda: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
load = lambda: subprocess.run(["sysctl", "-n", "vm.loadavg"], capture_output=True, text=True).stdout.strip()
OUT.mkdir(exist_ok=True)
steps = []
LOAD_GATE, WAIT_MAX = float(os.environ.get("LOAD_GATE", "8")), int(os.environ.get("WAIT_MAX", "300"))
def wait_for_load():
    """Waits (up to WAIT_MAX s) for the 1-minute load to drop below LOAD_GATE; returns the seconds waited."""
    waited = 0
    while float(subprocess.run(["sysctl", "-n", "vm.loadavg"], capture_output=True, text=True).stdout.strip("{} \n").split()[0]) >= LOAD_GATE and waited < WAIT_MAX:
        time.sleep(15); waited += 15
    return waited
def step(build, action, db, description, rows=False):
    n = len(steps) + 1
    name = f"{n:02d}_{build}_{action}.txt"
    test = "r14_write::r14_write" if action == "write" else "r9_probe::r9_probe"
    args = [str(BINS[build]), test, "--ignored", "--exact", "--nocapture", "--test-threads=1"]
    waited = wait_for_load()
    head = f"STEP={n} BUILD={build} ACTION={action} DB={db}\nBIN_SHA256={SHA[build]}\nLOAD_WAIT={waited}s\nSTART_UTC={utc()}\nSTART_LOAD={load()}\n"
    proc = subprocess.run(args, cwd=RB, env={**os.environ, "R9_DB": str(RB / db), "R9_MODE": action, "R14_TAG": build}, capture_output=True, text=True)
    (OUT / name).write_text(head + proc.stdout + proc.stderr + f"\nEXIT={proc.returncode}\nEND_UTC={utc()}\nEND_LOAD={load()}\n")
    rollback_step(OUT, name, build, action, description, n, db)
    steps.append("\t".join([name, build, action, description] + (["rows"] if rows else [])))
    print(name, [l for l in proc.stdout.splitlines() if "OPEN_" in l], flush=True)
def copy(src, dst):
    for s in ("", "-wal", "-shm"):
        (RB / f"{dst}{s}").unlink(missing_ok=True)
    shutil.copyfile(RB / src, RB / dst)
def sql(db, statement):
    c = sqlite3.connect(RB / db); c.execute(statement); c.commit(); c.execute("PRAGMA wal_checkpoint(TRUNCATE)"); c.close()
def script(name, db, out):
    done = subprocess.run([sys.executable, "-I", str(R / "scripts" / name), str(RB / db)], check=True, capture_output=True, text=True)
    (OUT / out).write_text(done.stdout); print(done.stdout, flush=True)
NODMG = "DELETE FROM messages WHERE tool_id='r9_damaged'"

copy("fixture.db", "seed.db")
subprocess.run([sys.executable, "-I", str(R / "scripts/add_rows.py"), str(RB / "seed.db")], check=True)
step("after", "report", "seed.db", "Seed: AFTER fixture + damaged JSONB, BLOB and text running tool rows")
step("after", "open", "seed.db", "AFTER opens the seed (the database the current build leaves)")
# (d) the R9/R10 scenarios, re-run with the final tree.
copy("seed.db", "s-v0.3.164.db")
step("v0.3.164", "open", "s-v0.3.164.db", "Scenario v0.3.164: v0.3.164 opens a copy")
step("after", "open", "s-v0.3.164.db", "Scenario v0.3.164: AFTER re-opens it")
step("after", "open", "s-v0.3.164.db", "Scenario v0.3.164: AFTER opens it again (steady state)")
copy("seed.db", "s-v0.3.165.db")
step("v0.3.165", "open", "s-v0.3.165.db", "Scenario v0.3.165: v0.3.165 opens a copy")
step("after", "open", "s-v0.3.165.db", "Scenario v0.3.165: AFTER re-opens it")
step("after", "open", "s-v0.3.165.db", "Scenario v0.3.165: AFTER opens it again (steady state)")
copy("seed.db", "s-nodmg.db"); sql("s-nodmg.db", NODMG)
step("after", "report", "s-nodmg.db", "Scenario v0.3.164 without the damaged row: copy with only that row deleted")
step("v0.3.164", "open", "s-nodmg.db", "Scenario v0.3.164 without the damaged row: v0.3.164 opens it")
step("after", "open", "s-nodmg.db", "Scenario v0.3.164 without the damaged row: AFTER re-opens it (tracker repair)")
step("after", "open", "s-nodmg.db", "Scenario v0.3.164 without the damaged row: AFTER opens it again (steady state)")
copy("seed.db", "s-jsonb.db"); sql("s-jsonb.db", NODMG)
step("v0.3.164", "open", "s-jsonb.db", "Scenario JSONB trackers: v0.3.164 opens a copy without the damaged row")
script("add_jsonb.py", "s-jsonb.db", "add_jsonb_out.txt")
step("v0.3.164", "report", "s-jsonb.db", "Scenario JSONB trackers: JSONB running tool, subagent and team written under v0.3.164's triggers", rows=True)
step("after", "open", "s-jsonb.db", "Scenario JSONB trackers: AFTER re-opens it (tracker repair)", rows=True)
step("after", "open", "s-jsonb.db", "Scenario JSONB trackers: AFTER opens it again (steady state)", rows=True)
# (a) forward: a database v0.3.164 wrote (its own exported benchmark fixture: its schema, flag-6 triggers and
# 0.3.156–0.3.171 goal index), holding damaged JSONB, opened by the final tree.
copy("fixture0164.db", "s-fwd.db")
step("v0.3.164", "report", "s-fwd.db", "Forward from v0.3.164 with damaged JSONB: benchmark fixture exported by v0.3.164")
step("v0.3.164", "open", "s-fwd.db", "Forward from v0.3.164 with damaged JSONB: v0.3.164 opens it")
script("add_damaged_0164.py", "s-fwd.db", "add_damaged_0164_out.txt")
step("v0.3.164", "report", "s-fwd.db", "Forward from v0.3.164 with damaged JSONB: two damaged JSONB rows (one tracked) written past v0.3.164's triggers", rows=True)
step("v0.3.164", "open", "s-fwd.db", "Forward from v0.3.164 with damaged JSONB: v0.3.164 reopens it", rows=True)
step("after", "open", "s-fwd.db", "Forward from v0.3.164 with damaged JSONB: AFTER opens it (tracker repair, goal index rebuilt)", rows=True)
step("after", "open", "s-fwd.db", "Forward from v0.3.164 with damaged JSONB: AFTER opens it again (steady state)", rows=True)
# (b) rollback to v0.3.158 (0.3.156–0.3.158 trigger form) and (c) to v0.3.154 (before the v38 objects).
for build in ("v0.3.158", "v0.3.154"):
    copy("seed.db", f"s-{build}.db")
    step(build, "open", f"s-{build}.db", f"Scenario {build}: {build} opens a copy")
    step("after", "open", f"s-{build}.db", f"Scenario {build}: AFTER re-opens it")
    step("after", "open", f"s-{build}.db", f"Scenario {build}: AFTER opens it again (steady state)")
    copy("seed.db", f"s-{build}-nodmg.db"); sql(f"s-{build}-nodmg.db", NODMG)
    step(build, "open", f"s-{build}-nodmg.db", f"Scenario {build} without the damaged row: {build} opens a copy with only that row deleted")
    step("after", "open", f"s-{build}-nodmg.db", f"Scenario {build} without the damaged row: AFTER re-opens it")
    step("after", "open", f"s-{build}-nodmg.db", f"Scenario {build} without the damaged row: AFTER opens it again (steady state)")
# (e) R14/R17: 0.3.171 (main, untagged when measured) against the final tree's file, and forward from a database 0.3.171 wrote.
copy("seed.db", "s-v0.3.171.db")
step("v0.3.171", "open", "s-v0.3.171.db", "Scenario v0.3.171: v0.3.171 opens a copy")
step("after", "open", "s-v0.3.171.db", "Scenario v0.3.171: AFTER re-opens it")
step("after", "open", "s-v0.3.171.db", "Scenario v0.3.171: AFTER opens it again (steady state)")
copy("fixture0171.db", "s-fwd170.db")
step("v0.3.171", "report", "s-fwd170.db", "Forward from v0.3.171: benchmark fixture exported by v0.3.171")
step("v0.3.171", "open", "s-fwd170.db", "Forward from v0.3.171: v0.3.171 opens it")
step("after", "open", "s-fwd170.db", "Forward from v0.3.171: AFTER opens it (goal index rebuilt)")
step("after", "open", "s-fwd170.db", "Forward from v0.3.171: AFTER opens it again (steady state)")
# (g) R17: a database v0.3.164 wrote, opened by v0.3.154 (which writes through its own Store API and adds its legacy
# team status objects, under v0.3.164's flag-6 triggers), with stale tracker rows written past the triggers, then
# opened by the release tree: tracker repair, legacy cleanup and goal-index rebuild in one open.
CHAIN = "Chain v0.3.164 → v0.3.154 → AFTER:"
copy("fixture0164.db", "c-chain.db")
step("v0.3.164", "open", "c-chain.db", f"{CHAIN} v0.3.164 opens the benchmark fixture it exported")
step("v0.3.154", "write", "c-chain.db", f"{CHAIN} v0.3.154 opens it and writes a goal, two tool rows and a message")
script("add_stale_0154.py", "c-chain.db", "add_stale_0154_out.txt")
step("v0.3.154", "report", "c-chain.db", f"{CHAIN} stale tool, subagent and team tracker rows written past the triggers", rows=True)
step("after", "open", "c-chain.db", f"{CHAIN} AFTER opens it (tracker repair, legacy cleanup, goal index rebuilt)", rows=True)
step("after", "open", "c-chain.db", f"{CHAIN} AFTER opens it again (steady state)")
# (f) R14/R16: writes after a rollback. Each older build opens a copy of the file the final tree left (v0.3.164 and
# v0.3.158 without the damaged row, which they cannot open), then writes through its own Store API (r14_write.rs);
# AFTER reopens it. R16 adds v0.3.158 and v0.3.154 with the same write set.
for build, source in (("v0.3.165", "seed.db"), ("v0.3.164", "s-nodmg-seed.db"), ("v0.3.171", "seed.db"),
                      ("v0.3.158", "s-nodmg-seed.db"), ("v0.3.154", "seed.db")):
    if source == "s-nodmg-seed.db":
        copy("seed.db", source); sql(source, NODMG)
    db = f"w-{build}.db"
    copy(source, db)
    step(build, "write", db, f"Writes after rollback to {build}: {build} opens a copy and writes a goal, two tool rows and a message")
    step("after", "open", db, f"Writes after rollback to {build}: AFTER re-opens it", rows=True)
    step("after", "open", db, f"Writes after rollback to {build}: AFTER opens it again (steady state)")
# Isolate subagent damage from the tool-message fixture. Compare the bytes after every open.
damaged_db = "damaged-subagent.db"
copy("seed.db", damaged_db)
sql(damaged_db, """INSERT INTO subagents(session_id,id,content,updated_at)
    SELECT session_id,'r20_damaged_subagent',content,1 FROM messages WHERE tool_id='r9_damaged'""")
sql(damaged_db, NODMG)
for build, description in (
    ("after", "candidate opens the isolated subagent fixture"),
    ("v0.3.154", "v0.3.154 opens the isolated subagent fixture"),
    ("after", "candidate reopens after the rollback attempt"),
):
    step(build, "open", damaged_db, f"Damaged subagent: {description}")
    with sqlite3.connect(RB / damaged_db) as db:
        payload, superficial, strict = db.execute(
            "SELECT hex(content),json_valid(content,4),json_valid(content,8) FROM subagents WHERE id='r20_damaged_subagent'"
        ).fetchone()
    assert payload and (superficial, strict) == (1, 0)
    with (OUT / steps[-1].split("\t")[0]).open("a") as log:
        print(f"R20 subagent_hex={payload} superficial={superficial} strict={strict}", file=log)
(OUT / "steps.txt").write_text("\n".join(steps) + "\n")
(OUT / "binaries.sha256").write_text("".join(f"{SHA[b]} {'AFTER' if b == 'after' else b}\n" for b in ("v0.3.154", "v0.3.158", "v0.3.164", "v0.3.165", "v0.3.171", "after")))
