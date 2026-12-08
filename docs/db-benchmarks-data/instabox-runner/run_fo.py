"""run_fo.py <cold|warm> <outdir> <seed-hex> <rounds>: runs AFTER, v0.3.165 and v0.3.171 probe processes, one of each per
round in random order."""
import os, random, shutil, subprocess, sys, time
from pathlib import Path

mode, out, seed, rounds = sys.argv[1], Path(sys.argv[2]), int(sys.argv[3], 16), int(sys.argv[4])
R = Path(os.environ["R19_ROOT"]); FO = R / "fo"
sys.dont_write_bytecode = True
sys.path.insert(0, str(R / "repo/scripts"))
from db_bench.tree_report import first_open_samples
BINS = {"AFTER": R / "bins/probe_after", "v0.3.165": R / "bins/probe_0165", "v0.3.171": R / "bins/probe_0171"}
SHA = {name: subprocess.run(["shasum", "-a", "256", str(path)], capture_output=True, text=True, check=True).stdout.split()[0]
       for name, path in BINS.items()}
rng = random.Random(seed)
order = []
for _ in range(rounds):
    group = ["AFTER", "v0.3.165", "v0.3.171"]
    rng.shuffle(group)
    order += group
out.mkdir(parents=True, exist_ok=True)
MODES = {"cold": "cold: std::fs::copy (an APFS clone, so none of the copy's pages are cached) before each open",
         "warm": "warm: a byte-for-byte copy written through the OS cache (no clone) just before each open"}
samples = 3 if mode == "cold" else 1
(out / "schedule.txt").write_text(f"ORDER={' '.join(order)}\nSEED={seed:#018x}\nSAMPLES={samples}\nMODE={MODES[mode]}\n")
(out / "binaries.sha256").write_text("".join(f"{SHA[b]} {b}\n" for b in ("v0.3.165", "v0.3.171", "AFTER")))
utc = lambda: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
load = lambda: subprocess.run(["sysctl", "-n", "vm.loadavg"], capture_output=True, text=True).stdout.strip()
LOAD_GATE, WAIT_MAX = float(os.environ.get("LOAD_GATE", "8")), int(os.environ.get("WAIT_MAX", "300"))
def wait_for_load():
    """Waits (up to WAIT_MAX s) for the 1-minute load to drop below LOAD_GATE; returns the seconds waited."""
    waited = 0
    while float(subprocess.run(["sysctl", "-n", "vm.loadavg"], capture_output=True, text=True).stdout.strip("{} \n").split()[0]) >= LOAD_GATE and waited < WAIT_MAX:
        time.sleep(15); waited += 15
    return waited
for slot, build in enumerate(order, 1):
    waited = wait_for_load()
    if mode == "cold":
        db, env = "big.db", {"R9_DB": "big.db", "R9_MODE": "time", "R9_SAMPLES": "3", "R9_LABEL": build}
    else:
        db = "warm.db"
        for suffix in ("", "-wal", "-shm"):
            (FO / f"warm.db{suffix}").unlink(missing_ok=True)
        with open(FO / "big.db", "rb") as src, open(FO / "warm.db", "wb") as dst:
            shutil.copyfileobj(src, dst, 8 << 20)
        env = {"R9_DB": "warm.db", "R9_MODE": "open"}
    args = [str(BINS[build]), "r9_probe::r9_probe", "--ignored", "--exact", "--nocapture", "--test-threads=1"]
    cmd = " ".join(f"{k}={v}" for k, v in env.items()) + " " + " ".join(args)
    head = f"RUN=FO{slot} SLOT={slot} BUILD={build}\nBIN_SHA256={SHA[build]}\nCMD={cmd}\nLOAD_WAIT={waited}s\nSTART_UTC={utc()}\nSTART_LOAD={load()}\n"
    env["R9_DB"] = str(FO / env["R9_DB"])
    proc = subprocess.run(args, cwd=FO, env={**os.environ, **env}, capture_output=True, text=True)
    body = proc.stdout + proc.stderr
    log = head + body + f"\nEXIT={proc.returncode}\nEND_UTC={utc()}\nEND_LOAD={load()}\n"
    name = f"fo{slot}.txt"
    (out / name).write_text(log)
    print(slot, build, proc.returncode, flush=True)
    first_open_samples(log, name, build, mode, samples)
if mode == "warm":
    for suffix in ("", "-wal", "-shm"):
        (FO / f"warm.db{suffix}").unlink(missing_ok=True)
