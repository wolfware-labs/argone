"""Check declared local dependencies. Patches in Cargo config files are outside this check.

Git sources are matched by package name against the current workspace members,
so a Git dependency on any other crate of this repository, such as a spike or a
crate renamed or removed since the pinned revision, is not caught.
"""

import json
import os
from pathlib import Path
import subprocess
import sys
import tomllib


ALLOWED = {
    "native": {"crates/argone-abi"},
    "features": {"sdk/argone-plugin"},
    "crates/argone-core": {"crates/argone-abi", "crates/argone-policy"},
    "crates/argone-core/guests": {"sdk/argone-plugin"},
    "crates/argone-policy": {"crates/argone-os"},
    "crates/argone-os": set(),
    "crates/argone-abi": {"crates/argone-message-size"},
    "crates/argone-message-size": set(),
    "sdk/argone-plugin": {"crates/argone-message-size"},
    "sdk/sample": {"sdk/argone-plugin"},
}
MODULE_ROOTS = ("native", "features")
# The launcher links the core and will also link the editor (#42).
LAUNCHER = "crates/argone"


def check_members(root, metadata, rules):
    if metadata["version"] != 1 or Path(metadata["workspace_root"]) != root:
        raise ValueError("unexpected Cargo workspace or metadata version")
    packages = metadata["packages"]
    ids = {package["id"] for package in packages}
    members = metadata["workspace_members"]
    if ids != set(members) or len(ids) != len(packages) or len(ids) != len(members):
        raise ValueError("inconsistent workspace membership")
    for destinations in rules.values():
        for directory in destinations:
            if directory not in rules or directory in MODULE_ROOTS:
                raise ValueError(f"missing rule for {directory}")

    checked = {}
    matched = set()
    for package in packages:
        manifest = Path(package["manifest_path"])
        name = manifest.parent.relative_to(root).as_posix()
        if name in MODULE_ROOTS:
            raise ValueError(f"expected a module subdirectory under {name}")
        prefix = name.partition("/")[0]
        row = prefix if prefix in MODULE_ROOTS else name
        if row not in rules:
            if name == LAUNCHER:
                continue
            raise ValueError(f"no rule for {name}")
        if manifest.resolve(strict=True) != manifest or name in checked:
            raise ValueError(f"linked or duplicate member {name}")
        checked[name] = (row, package)
        matched.add(row)
    if missing := rules.keys() - matched:
        raise ValueError(f"no member for {sorted(missing)}")

    def unreadable(error):
        raise error

    for folder in MODULE_ROOTS:
        for base, dirs, files in os.walk(root / folder, onerror=unreadable):
            directory = Path(base)
            if directory.is_symlink() or any((directory / d).is_symlink() for d in dirs):
                raise ValueError(f"linked module directory at {directory.relative_to(root)}")
            name = directory.relative_to(root).as_posix()
            if "Cargo.toml" in files and name not in checked:
                raise ValueError(f"unregistered module {name}")
    return checked


def check_paths(root, checked, rules, members):
    for source, (row, package) in checked.items():
        for dependency in package["dependencies"]:
            kind = dependency["kind"] or "normal"
            if "path" in dependency:
                target = Path(dependency["path"]).resolve(strict=True)
                destination = Path(os.path.relpath(target, root)).as_posix()
                if destination != source and destination not in rules[row]:
                    return f"{source} -> {destination} ({kind})"
            elif dependency["source"].startswith("git+") and dependency["name"] in members:
                return f"{source} -> {members[dependency['name']]} ({kind}, git)"


def check_overrides(root, manifest, members):
    for kind, tables in [
        ("patch", manifest.get("patch", {}).values()),
        ("replace", [manifest.get("replace", {})]),
    ]:
        for table in tables:
            for key, spec in table.items():
                if not isinstance(spec, dict):
                    continue
                if "path" in spec:
                    target = (root / spec["path"]).resolve(strict=True)
                    if target.is_relative_to(root):
                        return f"Cargo.toml -> {target.relative_to(root)} ({kind})"
                if "git" in spec:
                    if kind == "replace":
                        return f"Cargo.toml -> {key} (replace, git), use [patch]"
                    name = spec.get("package", key)
                    if name in members:
                        return f"Cargo.toml -> {members[name]} (patch, git)"


def main():
    root = Path.cwd()
    try:
        result = subprocess.run(
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
            capture_output=True, check=True,
        )
        metadata = json.loads(result.stdout)
        checked = check_members(root, metadata, ALLOWED)
        members = {
            package["name"]: Path(package["manifest_path"]).parent.relative_to(root).as_posix()
            for package in metadata["packages"]
        }
        with (root / "Cargo.toml").open("rb") as file:
            manifest = tomllib.load(file)
        violation = check_paths(root, checked, ALLOWED, members) or check_overrides(root, manifest, members)
    except subprocess.CalledProcessError as error:
        reason = error.stderr.decode(errors="replace")[-2000:]
        print(f"Module check incomplete, Cargo failed: {reason!a}", file=sys.stderr)
        return 2
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"Module check incomplete: {str(error)[:240]!a}", file=sys.stderr)
        return 2
    if violation:
        print(f"Forbidden dependency: {violation!a}", file=sys.stderr)
        return 1
    count = sum(row in MODULE_ROOTS for row, _ in checked.values())
    print(f"Checked {count} modules.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
