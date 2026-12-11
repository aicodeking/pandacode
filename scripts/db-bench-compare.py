#!/usr/bin/env python3
"""Validate storage benchmark artifacts and reproduce the Markdown report."""

import argparse
from pathlib import Path
import subprocess
import sys

# The report lives in the db_bench package beside this script. `python3 -I` does not put the
# script's directory on sys.path, so add it explicitly (and leave no __pycache__ behind).
sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from db_bench.report import report, validate_instabox_results  # noqa: E402
from db_bench.tag_gate import UPSTREAM_TAG, check_upstream_tag  # noqa: E402

DEFAULT_DELTA = Path(__file__).resolve().parents[1] / "docs/db-benchmarks-data/delta-d15b6726"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifact_dir", type=Path, nargs="?")
    parser.add_argument("--write-doc", type=Path, help="write Markdown to a file instead of stdout")
    parser.add_argument("--write-inventory", type=Path, help="write the call-site inventory to this file")
    parser.add_argument("--before-rev", help="supply or verify the BEFORE revision")
    parser.add_argument("--repo", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--secondary", type=Path, help="A/B-only artifacts against a second baseline")
    parser.add_argument("--first-open", type=Path, action="append", help="first-open timing logs (repeatable: one per cache mode)")
    parser.add_argument("--rollback", type=Path, help="rollback check logs")
    parser.add_argument("--delta", type=Path, help="historical tree-delta artifacts and candidate pin")
    parser.add_argument("--recheck", type=Path, action="append", default=[],
                        help="A/B-only artifacts of the pinned recheck against a baseline (repeatable; needs --delta)")
    parser.add_argument("--validate-instabox-results", type=Path, metavar="DIR",
                        help="validate both first-open modes, the rollback matrix and all A/B rounds in DIR "
                             "against its final.txt (or the pin in --delta)")
    parser.add_argument("--check-src-tauri", action="store_true",
                        help="require the working src-tauri subtree and its externally embedded files to match "
                             "the release pin (report mode, requires --delta)")
    parser.add_argument("--prior", type=Path, action="append", default=[],
                        help="an earlier archived A/B run whose slowdowns are listed (repeatable)")
    parser.add_argument("--earlier", type=Path, action="append", default=[],
                        help="slowdowns transcribed from an earlier report without archived logs (repeatable)")
    parser.add_argument("--check-upstream-tag", metavar="TAG", nargs="?", const=UPSTREAM_TAG,
                        help="only check that upstream's TAG exists, is an ancestor of HEAD and changes src-tauri since "
                        f"the measured base only off the measured paths (default tag: {UPSTREAM_TAG}; "
                        "uses --delta, default the archived delta)")
    args = parser.parse_args()
    if args.check_src_tauri and (args.check_upstream_tag or args.validate_instabox_results):
        parser.error("--check-src-tauri requires a report with --delta")
    if args.check_upstream_tag:
        try:
            print("\n".join(check_upstream_tag(args.repo.resolve(), args.delta or DEFAULT_DELTA, args.check_upstream_tag)))
        except (OSError, ValueError) as error:
            parser.exit(1, f"{parser.prog}: {error}\n")
        return
    try:
        if args.validate_instabox_results:
            results = args.validate_instabox_results
            validate_instabox_results(results, args.delta or results, args.repo.resolve())
            return
        if args.artifact_dir is None:
            parser.error("artifact_dir is required for a report")
        markdown = report(args.artifact_dir, args.repo.resolve(), args.write_inventory, args.before_rev,
                          args.secondary, args.first_open, args.rollback, args.prior, args.earlier, args.delta,
                          args.check_src_tauri, args.recheck)
        if args.write_doc:
            args.write_doc.write_bytes(markdown.encode("utf-8"))
        else:
            sys.stdout.buffer.write(markdown.encode("utf-8"))
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
