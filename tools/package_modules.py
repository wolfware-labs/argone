"""Build each WebAssembly module, then package it with its external signature."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
from typing import NamedTuple


TARGET = "wasm32-wasip2"


class Module(NamedTuple):
    artifact: Path
    manifest: Path
    version: str


def modules(root):
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=root,
    ))
    if Path(metadata["workspace_root"]) != root:
        raise ValueError("run from the workspace root")
    release = Path(metadata["target_directory"]) / TARGET / "release"
    result = {}
    for package in metadata["packages"]:
        directory = Path(package["manifest_path"]).parent
        if not directory.is_relative_to(root / "features"):
            continue
        name = package["name"]
        libraries = [target["name"] for target in package["targets"] if "cdylib" in target["kind"]]
        if len(libraries) != 1:
            raise ValueError(f"{name} must have exactly one cdylib target")
        with (directory / "Cargo.toml").open("rb") as file:
            version = tomllib.load(file).get("package", {}).get("version")
        if not isinstance(version, str):
            raise ValueError(f"{name} must set its own version")
        result[name] = Module(release / f"{libraries[0]}.wasm", directory / "manifest.toml", package["version"])
    if not result:
        raise ValueError("no modules under features/")
    return result


def argone_sign(*args):
    subprocess.run([
        "cargo", "run", "--quiet", "--locked", "-p", "argone-policy", "--bin", "argone-sign", "--", *args,
    ], check=True)


def prepare(packages, output):
    declared = {}
    for package in packages.values():
        with package.manifest.open("rb") as file:
            try:
                manifest = tomllib.load(file)
            except ValueError as error:
                raise ValueError(f"{package.manifest}: {error}") from error
        if manifest.get("version") != package.version:
            raise ValueError(f"{package.manifest}: expected version {package.version}")
        module_id = manifest.get("id")
        if not isinstance(module_id, str):
            raise ValueError(f"{package.manifest}: expected a module ID string")
        if module_id in declared:
            raise ValueError(f"{package.manifest} and {declared[module_id]} use the same module ID {module_id!a}")
        declared[module_id] = package.manifest

    for name, package in packages.items():
        subprocess.run(["cargo", "build", "--locked", "--release", "--target", TARGET, "-p", name], check=True)
        module = output / f"{name}.wasm"
        argone_sign("embed", package.artifact, package.manifest, module)
        argone_sign("message", module, module.with_suffix(".message"))


def finish(packages, unsigned, key, output):
    expected = {f"{name}.wasm" for name in packages}
    actual = {file.name for file in unsigned.iterdir() if file.name.endswith(".wasm")}
    missing = sorted(expected - actual)
    extra = sorted(actual - expected)
    if missing or extra:
        raise ValueError(f"{unsigned}: missing {missing!a}, extra {extra!a}")
    for name in sorted(expected):
        module = unsigned / name
        signed = output / name
        argone_sign("attach", module, key, module.with_suffix(".sig"), signed)
        argone_sign("check", signed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("prepare").add_argument("output", type=Path)
    complete = commands.add_parser("finish")
    complete.add_argument("unsigned", type=Path)
    complete.add_argument("key", type=Path)
    complete.add_argument("output", type=Path)
    args = parser.parse_args()
    try:
        if os.path.lexists(args.output):
            raise ValueError(f"{args.output} already exists")
        packages = modules(Path.cwd())
        with tempfile.TemporaryDirectory(dir=args.output.parent) as temporary:
            output = Path(temporary) / "modules"
            output.mkdir()
            if args.command == "prepare":
                prepare(packages, output)
            else:
                finish(packages, args.unsigned, args.key, output)
            output.rename(args.output)
    except subprocess.CalledProcessError:
        return 1
    except (OSError, ValueError) as error:
        print(f"package_modules: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
