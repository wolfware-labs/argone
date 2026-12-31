"""Build and test the workspace without one WebAssembly module."""

import argparse
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile


modules = runpy.run_path(str(Path(__file__).with_name("package_modules.py")))["modules"]


def copy_without(root, workspace, module):
    files = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=root,
    )
    for name in os.fsdecode(files).split("\0"):
        path = Path(name)
        if path.is_relative_to(module) or not (root / path).is_file():
            continue
        destination = workspace / path
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(root / path, destination)

    manifest = workspace / "Cargo.toml"
    member = f'"{module.as_posix()}",'
    lines = manifest.read_text(encoding="utf-8").splitlines(keepends=True)
    manifest.write_text("".join(line for line in lines if line.strip() != member), encoding="utf-8")


def test_without(root, name):
    with tempfile.TemporaryDirectory(dir=root) as temporary:
        workspace = Path(temporary) / "workspace"
        target = str(Path(temporary) / "target")
        os.environ["CARGO_TARGET_DIR"] = target
        os.environ["CARGO_BUILD_BUILD_DIR"] = target
        packages = modules(root)
        if name not in packages:
            raise ValueError(f"unknown module {name!a}, expected one of {', '.join(sorted(packages))}")
        copy_without(root, workspace, packages[name].manifest.parent.relative_to(root))
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1"], cwd=workspace, check=True,
            stdout=subprocess.DEVNULL,
        )
        for command in ("build", "test"):
            subprocess.run(["cargo", command, "--locked", "--workspace"], cwd=workspace, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("list")
    commands.add_parser("test").add_argument("package")
    args = parser.parse_args()
    try:
        if args.command == "list":
            print(json.dumps(sorted(modules(Path.cwd()))))
        else:
            test_without(Path.cwd(), args.package)
    except subprocess.CalledProcessError:
        return 1
    except (OSError, ValueError) as error:
        print(f"absent_modules: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
