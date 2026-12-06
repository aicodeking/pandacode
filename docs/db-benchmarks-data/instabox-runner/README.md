# InstaBox run scripts

Run this procedure on InstaBox macOS with 12 vCPU. The recorded build uses the Git commit in
[`final.txt`](../delta-d15b6726/final.txt) and the published v0.3.129, v0.3.154, v0.3.158,
v0.3.164, v0.3.165 and v0.3.171 tags.

1. Install the Xcode command line tools, CMake and Python 3 with SQLite JSONB support.
   Create a scratch directory with the source checkout at `repo/`, Rust stable available
   under `cargo/` and `rustup/`, and empty `bins/`, `scripts/` and `logs/` directories.
   Check out the release tag as described in [Rebuilding the release measurements](../trees/README.md#rebuilding-the-release-measurements) and write `0` to `bootstrap.exit` and `rustup.exit`.
2. Copy `build.sh` and `run.sh` into the scratch directory. Copy the Python scripts and
   `make_source.sh` into `scripts/`. Copy the archived
   [rollback and write probe sources](../rollback/) into `scripts/` as `r9_probe.rs`
   and `r14_write.rs`.
3. Run `bash build.sh after 0171 0165 0164 0158 0154`. After it succeeds, write `0` to
   `build.exit` and run `bash run.sh`. The artifact directories are under `results/`.

For a new candidate whose native source differs from the archived pin, pass its commit as
`CANDIDATE_REV` and its expected full `src-tauri` subtree hash as `CANDIDATE_SUBTREE` to
`build.sh`. By default the build checks the archived subtree. The run records the selected
commit, trees, base, tracker repair and host in `results/final.txt`. Keep these fields when
updating the archive pin. Copy `logs/embedded-blobs.json` beside this README with the build
and run logs. It records the Git blob IDs of files the candidate embeds from outside
`src-tauri` through Rust's `include_str!` and `include_bytes!` macros. Before printing
`COMPLETE`, the runner validates both first-open
modes, all 64 rollback steps and all three A/B comparisons. To repeat that check in scratch,
run `python3 -I repo/scripts/db-bench-compare.py --validate-instabox-results results`.

The A/B comparisons run one at a time in six rounds. Each round shuffles the three comparisons
and flips the order within each adjacent pair. The first recorded candidate process against
v0.3.129 and the first v0.3.171 process export pristine fixtures before starting their timed
cases. The v0.3.164 fixture comes from a separate export invocation outside the A/B schedule.
The first-open and rollback probes compile into disposable copies of each release and call
that release's own `Store::open`. The probes leave the storage implementation untouched.
