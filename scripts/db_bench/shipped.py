"""The shipped tree: the measured final tree rebased again onto newer upstream commits, without re-measuring.

`final.txt` records the whole upstream range the work moved across (`UPSTREAM=<start>..<end>`) and, when main moved
after the measurements, the point of that range the measured tree was built on (`MEASURED_BASE=`). The commits
`MEASURED_BASE..end` were then rebased in without re-measuring, so the shipped src-tauri subtree
(`SHIPPED_SUBTREE=`) may differ from the measured one only by files those commits changed, each taken verbatim, and
none of them on a measured path (`MEASURED_PATH=` prefixes, plus every path `delta.txt` and `final.txt` list).

When the release tree also changed src-tauri files of its own after the measurements, those files are listed as
`RELEASE_CHANGED=<path>\t<kind>\t<what>` with `RELEASE_WHY=` (why the cases that were not re-run cannot see them),
and the release tree was itself re-measured where it had to be: `RELEASE_TREE=` is the Git tree its probe build was
built from, on `RELEASE_BASE=` (the end of `UPSTREAM`, or an earlier point of it when main moved again afterwards
without touching src-tauri), and the first-open and rollback sections must pin that build (`tree_report.probe_pin`).
"""

import re
import subprocess

from .common import field, require

FULL = r"[0-9a-f]{40}"


def _lines(text, name):
    return [line.split("=", 1)[1] for line in text.splitlines() if line.startswith(f"{name}=")]


def shipped_fields(text, upstream, listed):
    """Parses the optional shipped-tree fields. Returns None when the measured tree is the shipped one."""
    if "\nMEASURED_BASE=" not in text:
        require(not any(_lines(text, name) for name in ("SHIPPED_SUBTREE", "SHIPPED_WHAT", "SHIPPED_PATH")),
                "final.txt: SHIPPED_* fields need MEASURED_BASE=")
        return None
    require(upstream is not None, "final.txt: MEASURED_BASE= needs UPSTREAM=")
    base = field(text, "MEASURED_BASE")
    start, end = upstream.split("..")
    require(re.fullmatch(FULL, base) and base not in (start, end),
            "final.txt: MEASURED_BASE= must be a full hash strictly inside UPSTREAM")
    shipped = dict(base=base, start=start, end=end, subtree=field(text, "SHIPPED_SUBTREE"),
                   what=_lines(text, "SHIPPED_WHAT"), paths=_lines(text, "SHIPPED_PATH"),
                   measured_paths=_lines(text, "MEASURED_PATH"))
    require(re.fullmatch(FULL, shipped["subtree"]) and shipped["what"] and shipped["paths"] and shipped["measured_paths"],
            "final.txt: MEASURED_BASE= needs SHIPPED_SUBTREE= (full hash), SHIPPED_WHAT=, SHIPPED_PATH= and MEASURED_PATH=")
    shipped["release"] = release_fields(text, shipped["paths"])
    guarded = [*shipped["measured_paths"], *listed]
    for path in shipped["paths"]:
        hit = next((prefix for prefix in guarded if path.startswith(prefix)), None)
        require(hit is None, f"final.txt: upstream path {path} is on a measured path ({hit}): re-measure the shipped "
                "tree instead of re-pinning it")
    return shipped


def release_fields(text, upstream_paths):
    """The optional re-measured release tree: `RELEASE_TREE=`, its base, its own src-tauri changes and why section 13
    stands."""
    if "\nRELEASE_TREE=" not in text:
        require(not any(_lines(text, name) for name in ("RELEASE_BASE", "RELEASE_CHANGED", "RELEASE_WHY")),
                "final.txt: RELEASE_BASE=, RELEASE_CHANGED= and RELEASE_WHY= need RELEASE_TREE=")
        return None
    release = dict(tree=field(text, "RELEASE_TREE"), base=field(text, "RELEASE_BASE"), why=_lines(text, "RELEASE_WHY"),
                   changes=[line.split("\t") for line in _lines(text, "RELEASE_CHANGED")])
    require(re.fullmatch(FULL, release["tree"]) and re.fullmatch(FULL, release["base"]) and release["why"] and release["changes"]
            and all(len(change) == 3 and change[0].startswith("src-tauri/") for change in release["changes"]),
            "final.txt: RELEASE_TREE= (full hash) needs RELEASE_BASE= (full hash), "
            "RELEASE_CHANGED=<src-tauri path>\t<kind>\t<what> and RELEASE_WHY=")
    paths = [path for path, _, _ in release["changes"]]
    require(len(set(paths)) == len(paths) and not set(paths) & set(upstream_paths),
            "final.txt: RELEASE_CHANGED= must list each path once and none of the SHIPPED_PATH= ones")
    return release


def _git(repo, *args):
    return subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True, text=True).stdout


def _entry(repo, tree, path):
    """The mode, type and object of `path` in `tree` (empty when absent), without the path itself."""
    return _git(repo, "ls-tree", tree, "--", path).split("\t", 1)[0].strip()


def check_shipped(repo, measured_subtree, shipped):
    """When Git has the objects: `SHIPPED_PATH=` lists exactly what `MEASURED_BASE..end` changed, and every
    src-tauri file that differs from the measured subtree is one of them, unchanged from `MEASURED_BASE` in the
    measured subtree and identical to `end`'s in the shipped subtree."""
    base, end = shipped["base"], shipped["end"]
    try:
        release_base = shipped["release"]["base"] if shipped["release"] else end
        for older, newer in ((shipped["start"], base), (base, release_base), (release_base, end)):
            ancestor = subprocess.run(["git", "-C", str(repo), "merge-base", "--is-ancestor", older, newer],
                                      capture_output=True)
            if ancestor.returncode not in (0, 1):
                return  # Git lacks the objects (a shallow clone, say): nothing to check against
            require(ancestor.returncode == 0, f"final.txt: {older[:8]} is not an ancestor of {newer[:8]}")
        require(not _git(repo, "diff", "--name-only", release_base, end, "--", "src-tauri").split(),
                f"final.txt: {release_base[:8]}..{end[:8]} changes src-tauri after the release tree was measured; "
                "re-measure instead")
        moved = set(_git(repo, "diff", "--name-only", base, end).split())
        require(set(shipped["paths"]) == moved,
                f"final.txt: SHIPPED_PATH= must list exactly the paths {base[:8]}..{end[:8]} changes")
        upstream_src = {path for path in moved if path.startswith("src-tauri/")}
        own = {path for path, _, _ in shipped["release"]["changes"]} if shipped["release"] else set()
        changed = {f"src-tauri/{path}" for path in
                   _git(repo, "diff", "--name-only", measured_subtree, shipped["subtree"]).split()}
        require(changed == upstream_src | own, "final.txt: the shipped src-tauri subtree differs from the measured one "
                f"in paths besides {base[:8]}..{end[:8]}'s" + (" and RELEASE_CHANGED='s" if own else "")
                + ", or not in all of them")
        for path in sorted(changed - own):
            relative = path[len("src-tauri/"):]
            require(_entry(repo, measured_subtree, relative) == _entry(repo, base, path)
                    and _entry(repo, shipped["subtree"], relative) == _entry(repo, end, path),
                    f"final.txt: {path} is not taken verbatim from {base[:8]}..{end[:8]}; re-measure instead")
    except (OSError, subprocess.CalledProcessError):
        pass


def shipped_lines(final):
    """The doc paragraph naming the measured build and what the shipped tree adds."""
    shipped = final["shipped"]
    base, end = shipped["base"][:8], shipped["end"][:8]
    if shipped["release"]:
        return release_lines(final)
    lines = [f"**Shipped tree: rebased onto `{end}`, not re-measured.** The measured build was Git tree "
             f"`{final['to_tree']}` (src-tauri subtree `{final['to_subtree']}`) on `{base}`; sections 10, 11 and "
             f"13 measured it. Main then moved, and the shipped tree adds only the upstream commits "
             f"`{base}..{end}`, which were not re-measured. Its src-tauri subtree is `{shipped['subtree']}`. Compared "
             "with the measured tree, only these files changed, each taken verbatim from those commits:", ""]
    lines.extend(f"- `{path}`" for path in shipped["paths"])
    lines.extend(["", "When Git has the objects, the script checks that this list is exactly what "
                  f"`{base}..{end}` changes, that every src-tauri file that differs from the measured subtree is "
                  f"one of them, unchanged from `{base}` in the measured subtree and identical to `{end}`'s in the "
                  "shipped one, and, with or without Git, that none is on a measured path (the store, its "
                  "benchmark, the modules they call and every file listed above). " + " ".join(shipped["what"]), ""])
    return lines


def release_lines(final):
    """The doc paragraph for a release tree rebased past the section 13 tree and re-measured in sections 10 and 11."""
    shipped, release = final["shipped"], final["shipped"]["release"]
    base, end = shipped["base"][:8], shipped["end"][:8]
    lines = [f"**Release tree: rebased onto `{end}`, sections 10 and 11 re-measured.** Section 13 measured Git tree "
             f"`{final['to_tree']}` (src-tauri subtree `{final['to_subtree']}`) on `{base}`. Main then moved, and the "
             f"release adds the upstream commits `{base}..{end}` plus a few src-tauri changes of its own. Sections 10 "
             f"and 11 were re-run with the probe build of the release tree `{release['tree']}` (src-tauri subtree "
             f"`{shipped['subtree']}`) on `{release['base'][:8]}`; section 13 and this section's paired runs were not. "
             + (f"Main moved again afterwards, to `{end}`, whose commits since `{release['base'][:8]}` change nothing under "
                "src-tauri. " if release["base"] != shipped["end"] else "") + "Compared with "
             "the tree section 13 measured, only these src-tauri files changed. From upstream, each taken verbatim:", ""]
    lines.extend(f"- `{path}`" for path in shipped["paths"] if path.startswith("src-tauri/"))
    lines.extend(["", "This release's own (`RELEASE_CHANGED=`):", ""])
    lines.extend(f"- `{path}` ({kind}): {what}" for path, kind, what in release["changes"])
    lines.extend(["", "When Git has the objects, the script checks that `SHIPPED_PATH=` is exactly what "
                  f"`{base}..{end}` changes (the files above plus {', '.join(f'`{p}`' for p in shipped['paths'] if not p.startswith('src-tauri/'))}), "
                  "that the src-tauri files that differ from the tree section 13 measured are exactly those upstream "
                  f"files and this release's, each upstream one unchanged from `{base}` in the measured subtree and "
                  f"identical to `{end}`'s in the release subtree"
                  + (f", that `{release['base'][:8]}..{end}` changes nothing under src-tauri" if release["base"] != shipped["end"] else "")
                  + ", and, with or without Git, that no upstream file is "
                  "on a measured path and that sections 10 and 11 pin the release tree's probe build. "
                  + " ".join(shipped["what"]) + " " + " ".join(release["why"]), ""])
    return lines
