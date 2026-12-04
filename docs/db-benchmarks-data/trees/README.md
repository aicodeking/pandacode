# Historical source pins

The A/B, ablation and migration runs (sections 1–9 of `docs/db-benchmarks.md`) and the tree-delta check (section 12) built Git trees that were never committed: the candidate working tree for this release (then numbered 0.3.169) on top of `20e428f5` (v0.3.168). These patches rebuild their `src-tauri` subtrees. Use each patch's base checkout for files the Rust test binary embeds from outside the crate. The builds used a placeholder page for `../dist`.

These pins describe historical Mac runs. The former first-open and rollback probes used Git tree
`147cd98a06be3dd1c850748d354b56fcb11d61a4` on upstream 0.3.170 (`6dd4e25e`).
The 0.3.172 release evidence comes from InstaBox on the published v0.3.171 base. The historical
tree-delta report reads `delta-d15b6726/historical-final.txt`.

| Pinned tree | `src-tauri` subtree | Base | Patch |
|---|---|---|---|
| `d15b6726b2ef835c586529eadd7fa0777755b0bf` (A/B AFTER, section 12's B) | `3e7309b4454b430080c434b374094b967e811961` | `20e428f5` (v0.3.168) | `d15b6726-src-tauri.patch` |
| `23057ee50a59977071d7f404b6fb91445e075d8a` (section 12's A) | `9ed3273ecd1e723a9357a4d3b0b86f490d2631a1` | `20e428f5` (v0.3.168) | `23057ee5-src-tauri.patch` |
| `1679e99b71ab746dbdbab433a7ce2b636e0896ed` (historical recheck) | `ad3b299f711b2619e9596012d2f6435272c6080a` | `7a9d313a` (0.3.169) | `recheck-src-tauri.patch` |
| `147cd98a06be3dd1c850748d354b56fcb11d61a4` (historical probe base) | `b1940eb1ef07ac58dcef2821c5a01d126e7568ee` | `6dd4e25e` (upstream 0.3.170) | `final-src-tauri.patch` |

To rebuild and check one, in a throwaway clone, check out the patch's base and apply it:

```sh
git clone https://github.com/aicodeking/pandacode.git pin && cd pin
git checkout --detach 20e428f5151bd0617fa07d1fcf0fca0097ad8fb3   # 6dd4e25edbb643c2afa47899d304de5888270068 for final-src-tauri.patch
git apply /path/to/d15b6726-src-tauri.patch
git add -A src-tauri && git rev-parse "$(git write-tree):src-tauri"   # prints 3e7309b4454b430080c434b374094b967e811961
```

The patches apply to their own bases. The v0.3.129 baseline also needs the checked-in harness and compatibility patch described in the benchmark report's “How to run” section.

## Release ordering

The database series follows the published `v0.3.171` tag at `20a00a40` and ships as `v0.3.172`. The release workflow checks main-branch CI and release preflight for the exact commit being tagged.

In a full clone, run the gate against the published upstream tag:

```sh
git fetch --tags origin
python3 scripts/db-bench-compare.py --check-upstream-tag v0.3.171
```

The gate compares the tag with `MEASURED_BASE` and verifies that the tag is an ancestor of the
candidate. `delta-d15b6726/final.txt` records the commit, Git tree and `src-tauri` subtree built on
InstaBox. The release's docs and notes were completed after the build. The release commit carries
the measured `src-tauri` subtree `64ccd3c43c0b4d48996f8fe108de2f65093e573e`.

## Rebuilding the release measurements

On the 12-vCPU arm64 InstaBox Mac, start with a fresh scratch directory, Xcode command line tools,
CMake for the locked `transcribe-cpp-sys` build, a stable Rust toolchain installed with rustup,
and Python 3 with SQLite JSONB support. From the
release tag, set up the archived runner and its two probe sources:

```sh
work=$(mktemp -d)
cd "$work"
git clone --branch v0.3.172 https://github.com/aicodeking/pandacode.git repo
data=repo/docs/db-benchmarks-data
mkdir bins scripts logs
ln -s "${CARGO_HOME:-$HOME/.cargo}" cargo
ln -s "${RUSTUP_HOME:-$HOME/.rustup}" rustup
cp "$data"/instabox-runner/{build,run}.sh .
cp "$data"/instabox-runner/*.py "$data"/instabox-runner/make_source.sh scripts/
cp "$data"/rollback/r9_probe.rs.txt scripts/r9_probe.rs
cp "$data"/rollback/r14_write.rs.txt scripts/r14_write.rs
echo 0 > bootstrap.exit
echo 0 > rustup.exit
bash build.sh after 0171 0165 0164 0158 0154 && echo 0 > build.exit && bash run.sh
```

The build defaults to the checkout’s HEAD and the archived `TO_SUBTREE`. To measure a new
native tree on InstaBox, supply its full commit as `CANDIDATE_REV` and its expected native
tree as `CANDIDATE_SUBTREE` when invoking `build.sh`. The runner verifies the v0.3.171 base
and ancestry, then records the actual commit, tree, native subtree and tracker repair in
`logs/candidate-pin.txt`. It also derives the Git blob IDs of Rust's external `include_str!`
and `include_bytes!` targets from that same candidate tree in `logs/embedded-blobs.json`.

The run writes its samples under `results/` and validates the three interleaved comparisons,
both first-open modes and all 64 rollback steps before printing `COMPLETE`. To verify the
completed run again, run `python3 -I repo/scripts/db-bench-compare.py --validate-instabox-results results`.
Copy the result directories and runner logs into the archive, replace the scratch path in
logs with `$BENCH_DIR`, and transfer the fields from `results/final.txt` into
`delta-d15b6726/final.txt`, retaining the measured-path entries. Copy
`logs/embedded-blobs.json` to `instabox-runner/embedded-blobs.json` on every re-pin.
Regenerate the report with its documented replay command. Add `--check-src-tauri` to
that command to verify the native subtree and all embedded blob IDs in a fresh clone.
This check works without the measured candidate commit in the local object database.

## When main moves before tagging

Compare the new upstream commit to `MEASURED_BASE`. The tag gate rejects changes under
`src-tauri` on the recorded `MEASURED_PATH` prefixes or files listed by the tree-delta evidence.
If a new commit changes a path reached by a measured workload, re-run the affected checks on
InstaBox and update the pin with the actual build records. After a docs-only rebase, confirm that
`git rev-parse HEAD:src-tauri` still matches `TO_SUBTREE` and rerun the replay and pin checks.
The measured commit (the release commit) must be an ancestor of the tagged commit. Docs, CI and
test commits may follow it, but every later commit must leave `src-tauri` unchanged, so
`git rev-parse <tagged commit>:src-tauri` still matches `TO_SUBTREE`.
