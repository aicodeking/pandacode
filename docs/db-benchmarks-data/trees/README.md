# Pinned source trees

The A/B, ablation and migration runs (sections 1–9 of `docs/db-benchmarks.md`) and the tree-delta check (section 12) built Git trees that were never committed: the candidate working tree for this release (then numbered 0.3.169) on top of `20e428f5` (v0.3.168). These patches rebuild their `src-tauri` subtrees, which hold everything those builds compiled (`cargo test` runs inside `src-tauri`, and its `../dist` was a placeholder page outside every tree hash). Outside `src-tauri`, the pinned trees held the version bump, docs and benchmark logs, which no build reads.

Sections 1–10, 12 and 13 retain historical Mac timing evidence. Section 13 used an earlier tree on `7a9d313a`. Sections 10 and 11 used a probe built from Git tree `147cd98a06be3dd1c850748d354b56fcb11d61a4` on upstream's 0.3.170 (`6dd4e25e`), with the same native source as the local 0.3.171 candidate. Section 11 checks rollback outcomes independently of elapsed time. A final-tree benchmark on InstaBox is pending.

| Pinned tree | `src-tauri` subtree | Base | Patch |
|---|---|---|---|
| `d15b6726b2ef835c586529eadd7fa0777755b0bf` (A/B AFTER, section 12's B) | `3e7309b4454b430080c434b374094b967e811961` | `20e428f5` (v0.3.168) | `d15b6726-src-tauri.patch` |
| `23057ee50a59977071d7f404b6fb91445e075d8a` (section 12's A) | `9ed3273ecd1e723a9357a4d3b0b86f490d2631a1` | `20e428f5` (v0.3.168) | `23057ee5-src-tauri.patch` |
| `1679e99b71ab746dbdbab433a7ce2b636e0896ed` (section 13 recheck) | `ad3b299f711b2619e9596012d2f6435272c6080a` | `7a9d313a` (0.3.169) | `recheck-src-tauri.patch` |
| `147cd98a06be3dd1c850748d354b56fcb11d61a4` (candidate and probe base, sections 10 and 11) | `b1940eb1ef07ac58dcef2821c5a01d126e7568ee` | `6dd4e25e` (upstream 0.3.170) | `final-src-tauri.patch` |

To rebuild and check one, in a throwaway clone, check out the patch's base and apply it:

```sh
git clone https://github.com/aicodeking/pandacode.git pin && cd pin
git checkout --detach 20e428f5151bd0617fa07d1fcf0fca0097ad8fb3   # 6dd4e25edbb643c2afa47899d304de5888270068 for final-src-tauri.patch
git apply /path/to/d15b6726-src-tauri.patch
git add -A src-tauri && git rev-parse "$(git write-tree):src-tauri"   # prints 3e7309b4454b430080c434b374094b967e811961
```

The patches apply to their own bases. The v0.3.129 baseline also needs the checked-in harness and compatibility patch described in the benchmark report's “How to run” section.

## Release ordering

The release workflow checks the main-branch CI and release preflight for the exact commit being tagged. The database candidate was held locally so upstream could publish `v0.3.170` from its own preflighted commit. That tag now resolves to `6dd4e25e`. Upstream has also tagged its own `v0.3.171` at `20a00a40`. The database series requires a new release version before it can ship.

For this archived candidate, verify its upstream tag and ancestry in a full clone:

```sh
python3 scripts/db-bench-compare.py --check-upstream-tag v0.3.170
```

The gate checks that the tag exists, that it is an ancestor of `HEAD`, and that any changes since the candidate's upstream base avoid the guarded source paths. The base is the end of `UPSTREAM=` in `delta-d15b6726/final.txt` or, for a re-pinned candidate, `MEASURED_BASE=`. A guarded-path change requires another benchmark. `tests/db-bench-tag-gate.test.mjs` checks the missing, divergent, and non-ancestor cases with throwaway repositories and skips when the historical base is unavailable.

## When main moves before tagging

If `origin/main` moves after the final tree was measured, the last rebase before tagging is mechanical as long as the new upstream commits stay off the measured paths. The measured tree, its build records and the archived logs never change; only the shipped pin moves.

1. Look at what upstream changed since the measured base (the end of `UPSTREAM=` in `delta-d15b6726/final.txt`, `6dd4e25e` for 0.3.171; `MEASURED_BASE=` once a re-pin has added it):

   ```sh
   git fetch origin
   git branch "$(git branch --show-current)-backup" HEAD
   final=docs/db-benchmarks-data/delta-d15b6726/final.txt
   base=$(sed -n 's/^MEASURED_BASE=//p' $final); base=${base:-$(sed -n 's/^UPSTREAM=.*\.\.//p' $final)}
   git diff --stat "$base" origin/main
   ```

   **Validate again** (first-open and 54-case timings, plus the rollback correctness matrix, with new builds on InstaBox) if any of those commits touches `src-tauri/src/storage*` (the store, `Store::open`, the schema and repair paths, the benchmark itself), `src-tauri/Cargo.toml`, `Cargo.lock` or `build.rs`, a module a benchmark case or the store calls, or any path `delta.txt` or `final.txt` lists. The `MEASURED_PATH=` prefixes in `final.txt` encode that list, and the report script refuses to render a shipped pin whose upstream paths hit one of them or a listed path. Treat the list as a floor: a change elsewhere that a measured case still reaches also needs re-measuring.  (0.3.170 changed `Cargo.toml`, `Cargo.lock` and `lib.rs`. The local candidate has archived first-open and rollback probes on that base. Its final A/B measurement is pending.)

2. Rebase, keeping `chore: release X.Y.Z` last, and read the new shipped subtree:

   ```sh
   git rebase origin/main
   end=$(git rev-parse origin/main)
   git rev-parse HEAD:src-tauri          # the new SHIPPED_SUBTREE
   git diff --name-only "$base" "$end"   # the new SHIPPED_PATH= lines, sorted as Git prints them
   ```

3. In `final.txt`, add `MEASURED_BASE=$base` (if absent), set the end of `UPSTREAM=` to `$end`, set `SHIPPED_SUBTREE=` to the new subtree, replace the `SHIPPED_PATH=` lines with that list, and add `SHIPPED_WHAT=` with what the new commits do. Leave `TO_TREE`, `TO_SUBTREE` and every build record alone: they describe what was measured. If the release tree also changes `src-tauri` files of its own, list them as `RELEASE_CHANGED=<path>\t<kind>\t<what>`; when any of them is on a measured path, re-run the affected sections with a probe build of the release tree, set `RELEASE_TREE=` to the tree it was built from and give `RELEASE_WHY=` for each section that was not re-run.

4. Regenerate the doc with its documented replay command (`docs/db-benchmarks.md`, "Regenerate it from the archived text logs with:") plus `--check-src-tauri`, update the shipped `src-tauri` subtree the release notes cite, and fold both into the existing docs and release commits (for example `git commit --fixup=<commit>` and `GIT_SEQUENCE_EDITOR=: git rebase -i --autosquash origin/main`).

5. Check, on the final commit:

   ```sh
   node --test tests/db-benchmarks-doc.test.mjs tests/db-bench-tag-gate.test.mjs
   PANDACODE_CHECK_PINS=1 node --test tests/release-notes-pins.test.mjs
   pin=$(sed -n 's/^SHIPPED_SUBTREE=//p' $final); pin=${pin:-$(sed -n 's/^TO_SUBTREE=//p' $final)}
   test "$(git rev-parse HEAD:src-tauri)" = "$pin"
   git log --oneline HEAD..origin/main   # must print nothing
   ```

   Then run the usual release gates (`docs/releasing.md`) before pushing.
