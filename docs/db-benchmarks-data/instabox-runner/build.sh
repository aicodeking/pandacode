#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export R19_ROOT="$PWD" REPO="$PWD/repo"
export CARGO_HOME="$PWD/cargo" RUSTUP_HOME="$PWD/rustup" CARGO_TARGET_DIR="$PWD/target" CARGO_INCREMENTAL=0
export PATH="$CARGO_HOME/bin:$PATH"
while [ ! -f bootstrap.exit ] || [ ! -f rustup.exit ]; do sleep 2; done
test "$(cat bootstrap.exit)" = 0
test "$(cat rustup.exit)" = 0
for tool in cmake git cargo rustc python3 xcrun clang clang++ make tar shasum; do
    if ! command -v "$tool" >/dev/null; then
        echo "InstaBox build requires $tool on PATH." >&2
        exit 1
    fi
done
if ! xcrun --sdk macosx --show-sdk-path >/dev/null; then
    echo "InstaBox build requires the macOS SDK from the Xcode command line tools." >&2
    exit 1
fi
if ! python3 -I -c 'import sqlite3; sqlite3.connect(":memory:").execute("SELECT json_valid(jsonb(1), 8)")'; then
    echo "InstaBox probes require Python 3 linked with a JSONB-capable SQLite." >&2
    exit 1
fi
head="$(git -C repo rev-parse --verify "${CANDIDATE_REV:-HEAD}^{commit}")"
base="$(git -C repo rev-parse v0.3.171^{commit})"
pin=repo/docs/db-benchmarks-data/delta-d15b6726/final.txt
expected="${CANDIDATE_SUBTREE:-$(sed -n 's/^TO_SUBTREE=//p' "$pin")}"
actual="$(git -C repo rev-parse "$head:src-tauri")"
if [ "$actual" != "$expected" ]; then
    echo "Candidate $head has src-tauri subtree $actual, expected $expected" >&2
    exit 1
fi
test "$base" = 20a00a40a1ccb9a9de9806e709911d04f92cdddf
git -C repo merge-base --is-ancestor "$base" "$head"
candidate_tree="$(git -C repo rev-parse "$head^{tree}")"
embedded_pin() { python3 -I repo/scripts/db_bench/embedded.py repo "$candidate_tree" "$@" > logs/embedded-blobs.json; }
if [ -n "${CANDIDATE_SUBTREE:-}" ]; then
    embedded_pin
else
    embedded_pin repo/docs/db-benchmarks-data/instabox-runner/embedded-blobs.json "$(sed -n 's/^TO_TREE=//p' "$pin")"
fi
swap_source="$(git -C repo ls-tree --name-only "$head" -- src-tauri/src/storage/schema_v38/trigger_swap.rs)"
repair=full-rebuild
if [ -n "$swap_source" ]; then repair=trigger-swap; fi
printf 'AFTER_COMMIT=%s\nTO_TREE=%s\nTO_SUBTREE=%s\nMEASURED_BASE=%s\nTRACKER_REPAIR=%s\n' \
    "$head" "$candidate_tree" "$actual" "$base" "$repair" > logs/candidate-pin.txt
tree_hash() {
    local index="$R19_ROOT/extra.index"
    rm -f "$index"
    GIT_INDEX_FILE="$index" git --git-dir="$REPO/.git" --work-tree="$src" add -Af -- . ':!dist'
    GIT_INDEX_FILE="$index" git --git-dir="$REPO/.git" --work-tree="$src" write-tree
}
utc() { date -u +%Y-%m-%dT%H:%M:%SZ; }
build() {
    local name="$1" rev="$2" mode="$3" src="$R19_ROOT/src-$1" log="$R19_ROOT/logs/${1}_build.txt"
    local commit tree subtree exe probe
    commit="$(git -C repo rev-parse "$rev^{commit}")"
    tree="$(git -C repo rev-parse "$commit^{tree}")"
    subtree="$(git -C repo rev-parse "$tree:src-tauri")"
    echo "$(utc) build $name $commit $mode"
    if [ -f "$R19_ROOT/bins/$name" ] && grep -Fxq "BASE_COMMIT=$commit" "$log" &&
       grep -q '^EXIT=0$' "$log"; then
        echo "Already built $name"
        return 0
    fi
    rm -rf "$src"
    mkdir -p "$src"
    git -C repo archive "$commit" | tar -x -C "$src"
    mkdir -p "$src/dist"
    printf '<!doctype html><title>Benchmark</title>\n' > "$src/dist/index.html"
    if [ "$mode" = baseline ]; then
        mkdir -p "$src/src-tauri/src/storage_bench"
        git -C repo show "$head:src-tauri/src/storage_bench.rs" > "$src/src-tauri/src/storage_bench.rs"
        git -C repo show "$head:src-tauri/src/storage_bench/fixture.rs" > "$src/src-tauri/src/storage_bench/fixture.rs"
        (cd "$src" && git apply "$REPO/scripts/db-bench-baseline.patch")
    elif [ "$mode" = probe ]; then
        cp scripts/r9_probe.rs scripts/r14_write.rs "$src/src-tauri/src/"
        python3 - "$src/src-tauri/src/lib.rs" <<'PY'
import sys
from pathlib import Path
path = Path(sys.argv[1])
text = path.read_text()
needle = "\nmod storage;\n"
assert text.count(needle) == 1
path.write_text(text.replace(needle, needle + "#[cfg(test)]\nmod r9_probe;\n#[cfg(test)]\nmod r14_write;\n"))
PY
        (cd "$src" && tree_hash) > extra.tree
        probe="$(cat extra.tree)"
    fi
    {
        echo "REV=$rev"
        echo "BASE_COMMIT=$commit"
        echo "BASE_TREE=$tree"
        echo "SRC_TAURI_TREE=$subtree"
        if [ "$rev" = "$head" ]; then
            echo "AFTER_COMMIT=$head"
            echo "AFTER_TREE=$tree"
            echo "AFTER_BASE=$base"
        fi
        if [ "$mode" = probe ]; then
            echo "PROBE_TREE=$probe"
            echo "PROBE_SRC_TAURI_TREE=$(git -C repo rev-parse "$probe:src-tauri")"
        fi
        echo "BUILD_MODE=$mode"
        echo "RUSTC=$(rustc --version)"
        echo "CARGO=$(cargo --version)"
        echo "CMD=CARGO_INCREMENTAL=0 cargo test --locked --manifest-path src-tauri/Cargo.toml --profile fast-release --lib --no-run --message-format=json"
        echo "START_UTC=$(utc)"
        echo "START_LOAD=$(sysctl -n vm.loadavg)"
    } > "$log"
    (cd "$src"
     if [ -d "$CARGO_TARGET_DIR" ]; then
         cargo clean --locked --manifest-path src-tauri/Cargo.toml --profile fast-release -p pandacode
     fi
     cargo test --locked --manifest-path src-tauri/Cargo.toml --profile fast-release --lib --no-run --message-format=json
    ) > "logs/${name}_cargo.json" 2> "logs/${name}_cargo.err" || {
        echo "Build failed for $name"; tail -60 "logs/${name}_cargo.err"; return 1;
    }
    exe="$(python3 -c 'import json,sys
for line in open(sys.argv[1]):
    event = json.loads(line)
    if event.get("reason") == "compiler-artifact" and event.get("executable") and event["target"]["name"] == "pandacode_lib" and event["profile"]["test"]:
        print(event["executable"])' "logs/${name}_cargo.json")"
    test -f "$exe"
    cp "$exe" "bins/$name"
    {
        echo "EXIT=0"
        echo "END_UTC=$(utc)"
        echo "END_LOAD=$(sysctl -n vm.loadavg)"
        shasum -a 256 "bins/$name"
    } >> "$log"
    rm -rf "$src"
    du -sh "$CARGO_TARGET_DIR"
    df -h . | tail -1
}
build after_bin "$head" exact
build before_0171 v0.3.171 exact
build before_0165 v0.3.165 exact
build before_0129 v0.3.129 baseline
for item in "$@"; do
    if [ "$item" = after ]; then
        rev="$head"
    else
        rev="v0.3.${item#0}"
    fi
    build "probe_$item" "$rev" probe
done
echo "$(utc) builds complete"
