"""prepare_cached call-site inventory from the Rust sources and Git helpers."""

from itertools import combinations
from pathlib import Path
import re
import subprocess

from .common import field, require


# Mask comments and literals while retaining offsets and line numbers. Rust test-only
# modules and items then follow the same delimiter rules as normal source items.
RUST_TEXT = re.compile(
    r'//[^\n]*|/\*|\br(?P<hashes>\#*)"[\s\S]*?"(?P=hashes)'
    r'|"(?:\\[\s\S]|[^"\\])*"|\'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|.)|[^\'\\\n])\''
)
TEST_ATTRIBUTE = re.compile(r"(?m)^[ \t]*#\s*\[\s*(?:cfg\(\s*test\s*\)|test)\s*\]")
DELIMITER = re.compile(r"[{};]")
CALL = ".prepare_cached("


def blank(text):
    return re.sub(r"[^\n]", " ", text)


def source_calls(source):
    parts = []
    end = 0
    while match := RUST_TEXT.search(source, end):
        parts.append(source[end:match.start()])
        end = match.end()
        if match[0] == "/*":
            depth = 1
            for marker in re.finditer(r"/\*|\*/", source[end:]):
                depth += 1 if marker[0] == "/*" else -1
                if not depth:
                    end += marker.end()
                    break
        parts.append(blank(source[match.start():end]))
    parts.append(source[end:])
    code = "".join(parts)
    parts.clear()
    end = 0
    for match in TEST_ATTRIBUTE.finditer(code):
        if match.start() < end:
            continue
        parts.append(code[end:match.start()])
        end = match.end()
        depth = 0
        for marker in DELIMITER.finditer(code, end):
            if marker[0] == ";" and depth == 0:
                end = marker.end()
                break
            depth += (marker[0] == "{") - (marker[0] == "}")
            if marker[0] == "}" and depth == 0:
                end = marker.end()
                break
        parts.append(blank(code[match.start():end]))
    parts.append(code[end:])
    return [number for number, line in enumerate("".join(parts).splitlines(), 1)
            for _ in range(line.count(CALL))]


def git(repo, *args):
    return subprocess.check_output(["git", "-C", str(repo), *args], text=True, encoding="utf-8")


def same_revision(repo, left, right):
    """Whether two revision names denote one commit.

    Names Git can resolve are compared by commit. A name whose object is absent (an offline
    replay, or a shallow clone without the baseline history) falls back to comparing the names
    as hex prefixes; a name that exists but is not a commit never matches.
    """
    def run(*args):
        return subprocess.run(["git", "-C", str(repo), *args], text=True, encoding="utf-8",
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)

    def resolve(rev):
        found = run("rev-parse", "--verify", "--quiet", "--end-of-options", f"{rev}^{{commit}}")
        if found.returncode == 0:
            return found.stdout.strip()
        # The object exists but is not a commit (or the name is ambiguous): no match. Only a missing
        # object (or no repository at all) falls through to the textual comparison.
        if run("cat-file", "-e", "--end-of-options", rev).returncode == 0:
            raise ValueError(rev)
        return None

    try:
        resolved = [resolve(left), resolve(right)]
    except ValueError:
        return False
    except OSError:
        resolved = [None, None]
    if None not in resolved:
        return resolved[0] == resolved[1]

    if left == right:
        return True
    if all(re.fullmatch(r"[0-9a-fA-F]{7,40}", rev) for rev in (left, right)):
        short, long = sorted((left.lower(), right.lower()), key=len)
        return long.startswith(short)
    return False


def before_revision(directory, repo, override):
    def revisions(name):
        build = (directory / name).read_text(encoding="utf-8")
        return [field(build, key) for key in ("BEFORE_REV", "BEFORE_FULL")
                if re.search(rf"^{key}=", build, re.M)]

    baseline = revisions("before_build.txt")
    settings = revisions("before_settings_build.txt")
    require(baseline or override, "before_build.txt must record a baseline revision or supply --before-rev")
    require(settings, "before_settings_build.txt must record a baseline revision")

    recorded = baseline[0] if baseline else override
    if override is not None:
        require(same_revision(repo, recorded, override),
                f"--before-rev {override} does not match build revision {recorded}")
    # Compare all pairs so full OIDs cannot disagree even in an offline replay.
    for left, right in combinations((baseline or [recorded]) + settings, 2):
        require(same_revision(repo, left, right),
                f"baseline revision mismatch between build records: {left} vs {right}")
    return recorded


def archived_inventory(path, repo, before_rev):
    text = path.read_text(encoding="utf-8")
    counts = rf": (\d+) `{re.escape(CALL)}` calls in (\d+) files$"
    before = re.findall(r"^BEFORE (\S+)" + counts, text, re.M)
    after = re.findall(r"^AFTER working tree" + counts, text, re.M)
    require(len(before) == len(after) == 1, f"{path.name}: expected one BEFORE and one AFTER inventory header")
    revision, calls, files = before[0]
    require(same_revision(repo, revision, before_rev),
            f"{path.name}: BEFORE revision {revision} does not match {before_rev}")
    return revision, (int(calls), int(files)), tuple(map(int, after[0]))


def inventory(repo, before_rev, output_path):
    def production(path):
        return path.suffix == ".rs" and not any(
            part in {"test", "tests", "storage_bench"} for part in path.with_suffix("").parts
        ) and not re.search(r"(?:^|_)tests?(?:_|$)", path.stem)

    prefix = Path("src-tauri/src")
    commit = git(repo, "rev-parse", "--verify", "--end-of-options", f"{before_rev}^{{commit}}").strip()
    tracked = [Path(path) for path in git(repo, "ls-tree", "-r", "--name-only", commit, "--",
                                        str(prefix)).splitlines()]
    groups = []
    for label, paths, read in (
        (f"BEFORE {before_rev}", tracked, lambda path: git(repo, "show", f"{commit}:{path}")),
        ("AFTER working tree", (path.relative_to(repo) for path in (repo / prefix).rglob("*.rs")),
         lambda path: (repo / path).read_text(encoding="utf-8")),
    ):
        hits = {}
        for path in sorted(paths):
            if production(path):
                source = read(path)
                if CALL in source:
                    lines = source_calls(source)
                    if lines:
                        hits[path] = lines
        groups.append((label, hits))
    counts = [(sum(map(len, hits.values())), len(hits)) for _, hits in groups]
    if output_path is not None:
        lines = []
        for (label, hits), (calls, files) in zip(groups, counts):
            lines.append(f"{label}: {calls} `{CALL}` calls in {files} files")
            lines.extend(f"  {path}:{line}" for path, matches in hits.items() for line in matches)
        output_path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return counts
