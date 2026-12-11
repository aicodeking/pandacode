"""run_recheck.py <artdir>...: 12 A/B runs per artifact directory (B=before_bin, A=after_bin), interleaved.

Round i runs pair i of every directory; the directory order of each round and the order within each adjacent
A/B pair are drawn at random. Logs use the analysis script's format, one run_all.out per directory.
Before every process it waits (up to WAIT_MAX s) for the 1-minute load to drop below LOAD_GATE."""
import os, random, secrets, subprocess, sys, time
from pathlib import Path

arts = [Path(a) for a in sys.argv[1:]]
ROOT = Path(os.environ["R19_ROOT"])
LOAD_GATE, WAIT_MAX = float(os.environ.get("LOAD_GATE", "8")), int(os.environ.get("WAIT_MAX", "300"))
BIN = {art: {"B": ROOT / "bins" / f"before_0{art.name[-3:]}", "A": ROOT / "bins/after_bin"} for art in arts}
SIDE = {"B": "BEFORE", "A": "AFTER"}
sha = lambda p: subprocess.run(["shasum", "-a", "256", str(p)], capture_output=True, text=True, check=True).stdout.split()[0]
utc = lambda: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
loadavg = lambda: subprocess.run(["sysctl", "-n", "vm.loadavg"], capture_output=True, text=True).stdout.strip()
one_min = lambda: float(loadavg().strip("{} ").split()[0])

seed = secrets.randbits(64)
rng = random.Random(seed)
orders = {art: [] for art in arts}
plan = []
for i in range(1, 7):
    round_arts = arts[:]
    rng.shuffle(round_arts)
    for art in round_arts:
        pair = [f"B{i}", f"A{i}"]
        rng.shuffle(pair)
        orders[art] += pair
        plan += [(art, label) for label in pair]
method = ("Python random.Random(secrets.randbits(64)): coin flip per adjacent A/B pair; pair i of each of "
          f"{len(arts)} comparisons ({', '.join(a.name for a in arts)}) ran in round i, in random order")
state = {}
for art in arts:
    (art / "schedule.txt").write_text(f"AB_ORDER={' '.join(orders[art])}\nSEED={seed:#018x}\nMETHOD={method}\n")
    runner = open(art / "run_all.out", "w")
    runner.write(f"RUN_ALL START {utc()} mode=ab\n"); runner.flush()
    state[art] = dict(hashes={k: sha(v) for k, v in BIN[art].items()}, runner=runner, slot=0,
                      overlap=open(art / "benchmark_build_overlap.log", "a"), waits=open(art / "load_waits.log", "a"))


def other_builds():
    out = subprocess.run(["pgrep", "-fl", "rustc"], capture_output=True, text=True).stdout
    return sorted({l.split("--crate-name ")[1].split()[0] for l in out.splitlines() if "--crate-name " in l})


for art, label in plan:
    s = state[art]; s["slot"] += 1; config = label[0]
    waited = 0
    while one_min() >= LOAD_GATE and waited < WAIT_MAX:
        time.sleep(15); waited += 15
    s["waits"].write(f"{label} {utc()} waited={waited}s load={loadavg()}\n"); s["waits"].flush()
    crates = other_builds()
    if crates:
        s["overlap"].write(f"{label} {utc()} other rustc processes running: {', '.join(crates)}\n"); s["overlap"].flush()
    args = [str(BIN[art][config]), "storage_bench::db_bench_all", "--ignored", "--exact", "--nocapture", "--test-threads=1"]
    head = (f"RUN={label} SLOT={s['slot']} SIDE={SIDE[config]}\nBIN_SHA256={s['hashes'][config]}\nCMD={' '.join(args)}\n"
            f"START_UTC={utc()}\nSTART_LOAD={loadavg()}\n")
    build = art.name[-3:]
    export = {"129": "fixture.db", "171": "fixture0171.db"}.get(build) if label == "A1" and build == "129" or label == "B1" and build == "171" else None
    env = {**os.environ}
    if export:
        env["PANDACODE_STORAGE_BENCH_EXPORT"] = str(ROOT / "rb" / export)
    proc = subprocess.run(args, capture_output=True, text=True, env=env)
    if export and proc.returncode == 0:
        assert (ROOT / "rb" / export).is_file(), export
    (art / f"{label.lower()}.txt").write_text(head + proc.stdout + proc.stderr + f"\nEXIT={proc.returncode}\nEND_UTC={utc()}\nEND_LOAD={loadavg()}\n")
    s["runner"].write(f"{label} EXIT={proc.returncode}\n"); s["runner"].flush()
    print(art.name, label, proc.returncode, loadavg(), flush=True)
    if proc.returncode:
        raise SystemExit(proc.returncode)
for art in arts:
    s = state[art]
    for f in (s["runner"], s["overlap"], s["waits"]):
        f.close()
    if (art / "benchmark_build_overlap.log").stat().st_size == 0:
        (art / "benchmark_build_overlap.log").unlink()
