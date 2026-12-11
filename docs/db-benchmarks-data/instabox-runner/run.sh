#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export R19_ROOT="$PWD" TMPDIR="$PWD/tmp" LOAD_GATE=8 WAIT_MAX=300
while [ ! -f build.exit ]; do sleep 5; done
test "$(cat build.exit)" = 0
mkdir -p "$TMPDIR" rb results
host="results/host.txt"
printf 'HOST=InstaBox macOS %s arm64 (12 vCPU)\nNCPU=%s\n' "$(sw_vers -productVersion)" "$(sysctl -n hw.logicalcpu)" > "$host"
sw_vers >> "$host"
uname -m >> "$host"
sysctl -n hw.memsize >> "$host"
for version in 129 165 171; do
    dir="results/recheck-v0.3.$version"
    mkdir "$dir"
    cp "$host" "$dir/host.txt"
    cp logs/after_bin_build.txt "$dir/after_build.txt"
    sed "s@bins/before_0$version@before_bin@" "logs/before_0${version}_build.txt" > "$dir/before_build.txt"
    sha="$(shasum -a 256 "bins/before_0$version" | cut -d ' ' -f 1)"
    after="$(shasum -a 256 bins/after_bin | cut -d ' ' -f 1)"
    {
        printf '%s  before_bin\n' "$sha"
        printf '%s  after_bin\n' "$after"
    } > "$dir/binaries.sha256"
    label="v0.3.$version"
    commit="$(git -C repo rev-parse "$label^{commit}")"
    {
        echo "BEFORE_REV=$label"
        echo "BEFORE_FULL=$commit"
        echo "LABEL=$label"
        if [ "$version" = 129 ]; then
            echo "NOTE=The published tag with the candidate's storage harness and the checked-in baseline compatibility patch."
        else
            echo "NOTE=Unmodified published tag with its own byte-identical storage harness."
        fi
    } >> "$dir/before_build.txt"
    printf '%s\n' TOUCHED_CASE=turn_changes_persist_dense_team TOUCHED_CASE=turn_changes_persist_merged_team \
        TOUCHED_CASE=bots_log_and_shared_channels/failover_switches TOUCHED_CASE=thread_open_subagent_rows TOUCHED_CASE=startup_open_recovery TOUCHED_CASE=startup_open_reopen > "$dir/recheck.txt"
done
echo "STORAGE $(date -u +%Y-%m-%dT%H:%M:%SZ)"
python3 -I scripts/run_recheck.py results/recheck-v0.3.{129,165,171}
echo "FIXTURE $(date -u +%Y-%m-%dT%H:%M:%SZ)"
PANDACODE_STORAGE_BENCH_EXPORT="$R19_ROOT/rb/fixture0164.db" bins/probe_0164 storage_bench::db_bench_all \
    --ignored --exact --nocapture --test-threads=1 > logs/fixture_0164.log 2>&1
test -s rb/fixture0164.db
bash scripts/make_source.sh
for mode in cold warm; do
    echo "FIRST OPEN $mode $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    dir="results/first-open-$mode"
    mkdir "$dir"
    cp "$host" "$dir/host.txt"
    cp out-source.txt "$dir/source.txt"
    for build in after 0164 0165 0171; do cp "logs/probe_${build}_build.txt" "$dir/"; done
    seed="$(python3 -c 'import secrets; print(f"{secrets.randbits(64):016x}")')"
    rounds=6
    if [ "$mode" = warm ]; then rounds=8; fi
    python3 -I scripts/run_fo.py "$mode" "$dir" "$seed" "$rounds"
done
echo "ROLLBACK $(date -u +%Y-%m-%dT%H:%M:%SZ)"
python3 -I scripts/rollback.py
mv out-rollback results/rollback
cp "$host" results/rollback/host.txt
for build in after 0154 0158 0164 0165 0171; do
    cp "logs/probe_${build}_build.txt" results/rollback/
done
sed -n '/storage_bench fixture: built/p' logs/fixture_0164.log > results/rollback/fixture_v0.3.164_export.txt
for record in recheck-v0.3.129/a1 recheck-v0.3.171/b1; do
    label=after
    if [ "$record" = recheck-v0.3.171/b1 ]; then label=v0.3.171; fi
    sed -n '/storage_bench fixture: built/p' "results/$record.txt" > "results/rollback/fixture_${label}_export.txt"
done
cat logs/candidate-pin.txt > results/final.txt
sed -n '/^HOST=/p' "$host" >> results/final.txt
python3 -I repo/scripts/db-bench-compare.py --validate-instabox-results results
echo "COMPLETE $(date -u +%Y-%m-%dT%H:%M:%SZ)"
