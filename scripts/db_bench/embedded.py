"""Git blob pins for repository files embedded by Rust from outside src-tauri."""

import json
import posixpath
import re
import subprocess
import sys
from pathlib import Path


def embedded_blobs(repo, tree=None):
    def git(*args):
        return subprocess.check_output(["git", "-C", repo, *args], text=True).strip()

    # Search test sources too: the measurements build the library's test executable.
    result = subprocess.run(["git", "-C", repo, "grep", "--full-name", "-lz", "-E", "include_(str|bytes)",
                             *([tree] if tree else []), "--", ":(glob)src-tauri/**/*.rs"],
                            capture_output=True, text=True)
    if result.returncode not in (0, 1):
        raise ValueError(f"cannot enumerate Rust include paths: {result.stderr.strip()}")
    targets = set()
    for name in result.stdout.split("\0"):
        if not name:
            continue
        path = name.removeprefix(f"{tree}:") if tree else name
        source = git("show", name) if tree else (repo / path).read_text(encoding="utf-8")
        for include in re.finditer(r"\binclude_(?:str|bytes)\s*!", source):
            literal = re.match(r'\s*[(]\s*"([^"\\]+)"\s*,?\s*[)]', source[include.end():])
            if not literal:
                raise ValueError(f"{path}: expected a literal Rust include path when pinning embedded files")
            target = posixpath.normpath(posixpath.join(posixpath.dirname(path), literal[1]))
            if target.startswith(("/", "../")):
                raise ValueError(f"{path}: Rust include outside the repository")
            if not target.startswith("src-tauri/"):
                targets.add(target)
    return {path: (git("rev-parse", "--verify", f"{tree}:{path}") if tree else git("hash-object", "--", path))
            for path in sorted(targets)}


def check_embedded(manifest, measured_tree, actual):
    saved = json.loads(manifest.read_text(encoding="utf-8"))
    if saved["tree"] != measured_tree:
        raise ValueError(f"{manifest.name}: embedded files were recorded for a different candidate tree")
    expected = saved["blobs"]
    changes = [path for path in sorted(actual.keys() | expected.keys()) if actual.get(path) != expected.get(path)]
    if changes:
        raise ValueError(f"Rust-embedded files differ from the measured pin: {', '.join(changes)}")


if __name__ == "__main__":
    repo, tree = Path(sys.argv[1]), sys.argv[2]
    blobs = embedded_blobs(repo, tree)
    if len(sys.argv) == 5:
        check_embedded(Path(sys.argv[3]), sys.argv[4], blobs)
    print(json.dumps({"tree": tree, "blobs": blobs}, indent=2))
