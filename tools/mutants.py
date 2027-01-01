"""Mutate the changed lines of packages with platform-specific code."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

# The IDE has tool windows, so match platform syntax instead of the bare word.
PLATFORM = re.compile(
    r"\btarget_(os|family|env|vendor|arch)\b"
    r"|\bcfg(_attr)?!?\s*\([^\];{]*\b(windows|unix)\b"
    r"|\bcfg_select!"
    r"|\bos::"
)


def git_names(*args):
    listed = subprocess.check_output(["git", *args])
    return [name for name in listed.decode().split("\0") if name]


def platform_packages():
    names = git_names("ls-files", "-z", "--", ":(glob)**/src/**/*.rs", ":!spikes")
    return sorted({
        name.split("/src/", 1)[0] for name in names
        if PLATFORM.search(Path(name).read_text(encoding="utf-8")) and not test_only(name)
    })


def lines(path):
    return path.read_text(encoding="utf-8").splitlines() if path.exists() else []


def test_only(name):
    """Whether `#[cfg(test)] mod name;` declares this file or a module above it."""
    module = Path(name)
    module = module.parent if module.name == "mod.rs" else module.with_suffix("")
    while module.name != "src":
        folder = module.parent
        parents = ("lib.rs", "main.rs") if folder.name == "src" else ("mod.rs", f"../{folder.name}.rs")
        pattern = rf"(?m)(^[ \t]*#\[cfg\(test\)\]\s*)?\bmod\s+{re.escape(module.name)}\s*;"
        declared = [
            guard for parent in parents
            for guard in re.findall(pattern, "\n".join(lines(folder / parent)))
        ]
        if declared and all(declared):
            return True
        module = folder
    return False


def compiled(target):
    """The files this platform built: rustc's dep-info has a `path:` line for each."""
    return {
        line[:-1].replace("\\", "/")
        for info in target.rglob("*.d") for line in lines(info) if line.endswith(":")
    }


def merge(verdicts, output, built):
    mutants = output / "mutants.json"
    if not mutants.exists():
        return
    outcomes = output / "outcomes.json"
    report = json.loads(outcomes.read_text(encoding="utf-8")) if outcomes.exists() else {}
    summaries = {
        item["scenario"]["Mutant"]["name"]: item.get("summary")
        for item in report.get("outcomes", []) if item["scenario"] != "Baseline"
    }
    strength = ("untested", "unviable", "survived", "caught")
    for mutant in json.loads(mutants.read_text(encoding="utf-8")):
        name = mutant["name"]
        summary = summaries.get(name)
        if mutant["file"] not in built:
            result = "untested"
        elif summary in ("CaughtMutant", "Timeout"):
            result = "caught"
        elif summary == "Unviable":
            result = "unviable"
        else:
            result = "survived"
        previous = verdicts.get(name, "untested")
        verdicts[name] = max(previous, result, key=strength.index)


def run(base, results, verdicts):
    results.mkdir(parents=True)
    output = results / "mutants.out"
    output.mkdir()
    caught = "".join(f"{name}\n" for name, result in verdicts.items() if result == "caught")
    (output / "caught.txt").write_text(caught, encoding="utf-8")
    selection = [f"{base}...HEAD", "--", *(platform_packages() or [":(exclude)**"])]
    changed = git_names("diff", "--name-only", "-z", "--diff-filter=d", *selection)
    sources = {name for name in changed if "/src/" in name and name.endswith(".rs")}
    if sources:
        reachable = subprocess.check_output(["cargo", "mutants", "--list-files", "--cargo-arg=--locked"])
        missing = sources.difference(reachable.decode().splitlines())
        if missing:
            raise ValueError(f"cargo mutants cannot reach {', '.join(sorted(missing))}")
    diff = results / "changes.diff"
    diff.write_bytes(subprocess.check_output([
        "git", "-c", "core.quotePath=false", "diff", "--no-color", "--no-ext-diff", "--unified=3",
        "--src-prefix=a/", "--dst-prefix=b/", *selection,
    ]))
    with tempfile.TemporaryDirectory(dir=results.parent, ignore_cleanup_errors=True) as target:
        # A mutant that leaves a parameter unused must still compile when warnings are denied.
        code = subprocess.run([
            "cargo", "mutants", "--in-diff", str(diff), "--iterate", "--annotations", "none",
            "--cargo-arg=--locked", "--cap-lints=true", "--output", str(results),
        ], env={**os.environ, "CARGO_TARGET_DIR": target, "CARGO_BUILD_WARNINGS": "allow"}).returncode
        built = compiled(Path(target))
    # Exit 2 means missed mutants. Exit 3 means a timeout that can hide misses, so read the outcomes.
    if code not in (0, 2, 3):
        raise ValueError(f"cargo mutants exited with {code}")
    merge(verdicts, output, built)
    (results / "verdicts.json").write_text(json.dumps(verdicts, indent=2) + "\n", encoding="utf-8")
    return [name for name, result in verdicts.items() if result not in ("caught", "unviable")]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base")
    parser.add_argument("results", type=Path)
    parser.add_argument("--verdicts", type=Path)
    parser.add_argument("--final", action="store_true")
    args = parser.parse_args()
    try:
        verdicts = json.loads(args.verdicts.read_text(encoding="utf-8")) if args.verdicts else {}
        left = run(args.base, args.results, verdicts)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"mutants: {error}", file=sys.stderr)
        return 1
    print(f"mutants: {len(left)} survived or untested")
    for name in left:
        print(f"  {name}")
    return int(args.final and bool(left))


if __name__ == "__main__":
    sys.exit(main())
