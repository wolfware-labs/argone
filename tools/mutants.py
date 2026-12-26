"""Mutate the changed lines of packages with platform-specific code."""

import argparse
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
        if PLATFORM.search(Path(name).read_text(encoding="utf-8"))
    })


def lines(path):
    return path.read_text(encoding="utf-8").splitlines() if path.exists() else []


def compiled(target):
    """The files this platform built: rustc's dep-info has a `path:` line for each."""
    return {
        line[:-1].replace("\\", "/")
        for info in target.rglob("*.d") for line in lines(info) if line.endswith(":")
    }


def run(base, results, settled):
    results.mkdir(parents=True)
    output = results / "mutants.out"
    output.mkdir()
    (output / "caught.txt").write_text("".join(f"{name}\n" for name in settled), encoding="utf-8")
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
    if code not in (0, 2, 3):
        raise ValueError(f"cargo mutants exited with {code}")
    left = lines(output / "missed.txt")
    known = set(settled)
    for file in ("caught.txt", "timeout.txt", "unviable.txt"):
        for name in lines(output / file):
            if name in known:
                continue
            # A failure here says nothing about code this platform did not build.
            (settled if name.split(":", 1)[0] in built else left).append(name)
    (results / "settled.txt").write_text("".join(f"{name}\n" for name in settled), encoding="utf-8")
    return left


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base")
    parser.add_argument("results", type=Path)
    parser.add_argument("--settled", type=Path)
    parser.add_argument("--final", action="store_true")
    args = parser.parse_args()
    try:
        settled = args.settled.read_text(encoding="utf-8").splitlines() if args.settled else []
        left = run(args.base, args.results, settled)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"mutants: {error}", file=sys.stderr)
        return 1
    print(f"mutants: {len(left)} not settled on this platform")
    for name in left:
        print(f"  {name}")
    return int(args.final and bool(left))


if __name__ == "__main__":
    sys.exit(main())
