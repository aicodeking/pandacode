"""Upstream tag gate: the release must not ship on an upstream release that was never published as measured.

The candidate source is based on an upstream commit (`MEASURED_BASE=` in `final.txt`, or the end of
`UPSTREAM=` when the measured tree is the shipped one). When that upstream release was still untagged, its tag may
later land on a different commit. `check_upstream_tag` runs once the tag exists and checks that:

- the tag exists locally (fetch tags first) and Git has the measured base (a full clone);
- the tag's src-tauri equals the measured base's, or differs only in paths off the measured paths
  (`MEASURED_PATH=` prefixes, plus every path `delta.txt` and `final.txt` list);
- the tag's commit is an ancestor of the release (`HEAD`), so the release really contains that upstream release.

Any failure raises ValueError with what to do next (see `docs/db-benchmarks-data/trees/README.md`).
"""

import subprocess

from .common import field, require


def _git(repo, *args):
    return subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True)


def _lines(text, name):
    return [line.split("=", 1)[1] for line in text.splitlines() if line.startswith(f"{name}=")]


def measured_base(final_text):
    """The upstream commit the measured final tree was built on."""
    if "\nMEASURED_BASE=" in final_text:
        return field(final_text, "MEASURED_BASE")
    return field(final_text, "UPSTREAM").split("..")[1]


def guarded_paths(delta_dir):
    """The measured-path prefixes and the listed paths a new upstream src-tauri change may not touch."""
    final_text = (delta_dir / "final.txt").read_text(encoding="utf-8")
    delta_text = (delta_dir / "delta.txt").read_text(encoding="utf-8")
    listed = [line.split("\t")[0] for text in (final_text, delta_text) for line in _lines(text, "CHANGED")]
    measured = _lines(final_text, "MEASURED_PATH")
    require(measured, f"{delta_dir.name}/final.txt: the tag gate needs MEASURED_PATH= lines")
    return final_text, measured + listed


def check_upstream_tag(repo, delta_dir, tag):
    """Returns the report lines for a tag that passes; raises ValueError otherwise."""
    final_text, guarded = guarded_paths(delta_dir)
    base = measured_base(final_text)
    resolved = _git(repo, "rev-parse", "--verify", "-q", f"refs/tags/{tag}^{{commit}}")
    require(resolved.returncode == 0,
            f"tag gate: tag {tag} does not exist here. Fetch tags (git fetch --tags origin); if upstream has not "
            f"published {tag} yet, do not push this release (docs/db-benchmarks-data/trees/README.md)")
    commit = resolved.stdout.strip()
    require(_git(repo, "cat-file", "-e", f"{base}^{{commit}}").returncode == 0,
            f"tag gate: Git lacks the measured base {base[:8]}; run the gate in a full clone")
    diff = _git(repo, "diff", "--name-only", base, commit, "--", "src-tauri")
    require(diff.returncode == 0, f"tag gate: git diff {base[:8]} {tag} failed: {diff.stderr.strip()}")
    changed = diff.stdout.split()
    hits = [(path, next(prefix for prefix in guarded if path.startswith(prefix)))
            for path in changed if any(path.startswith(prefix) for prefix in guarded)]
    require(not hits, f"tag gate: {tag} ({commit[:8]}) changes src-tauri on a measured path since the measured base "
            f"{base[:8]}: " + ", ".join(f"{path} ({prefix})" for path, prefix in hits[:10])
            + (f" and {len(hits) - 10} more" if len(hits) > 10 else "") + ". Re-measure on the tagged commit instead (docs/db-benchmarks-data/trees/README.md)")
    words = (f"tag gate: {tag} ({commit[:8]}) has the same src-tauri as the measured base {base[:8]}" if not changed else
             f"tag gate: {tag} ({commit[:8]}) differs from the measured base {base[:8]} under src-tauri only off the "
             "measured paths: " + ", ".join(changed))
    ancestor = _git(repo, "merge-base", "--is-ancestor", commit, "HEAD")
    require(ancestor.returncode == 0,
            f"{words}; but {tag} is not an ancestor of HEAD. Rebase the release onto it, then re-pin or re-measure "
            "(docs/db-benchmarks-data/trees/README.md)")
    return [f"{words}, and it is an ancestor of HEAD."]
