import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest


CHECKER = Path(__file__).resolve().with_name("check_modules.py")
EDITOR = "native/editor"
EXAMPLE = "features/example"
OTHER = "features/other"
ABI = "crates/argone-abi"
MESSAGE_SIZE = "crates/argone-message-size"
SDK = "sdk/argone-plugin"
SAMPLE = "sdk/sample"
CORE = "crates/argone-core"
GUESTS = "crates/argone-core/guests"
POLICY = "crates/argone-policy"
OS = "crates/argone-os"
LAUNCHER = "crates/argone"


class BoundaryTests(unittest.TestCase):
    def run_fixture(self, additions=None, *, omit=(), exclude=(), workspace="", prepare=None):
        additions = additions or {}
        root = Path(self.enterContext(tempfile.TemporaryDirectory(dir=Path.cwd()))) / "app"
        packages = {
            EDITOR, EXAMPLE, OTHER, ABI, MESSAGE_SIZE, SDK, SAMPLE, CORE, GUESTS, POLICY, OS, LAUNCHER, *additions
        } - set(omit)
        members = sorted(p for p in packages if p not in exclude and not p.startswith("../"))
        for directory in packages:
            package = root / directory
            (package / "src").mkdir(parents=True)
            source = "main.rs" if directory == LAUNCHER else "lib.rs"
            (package / "src" / source).write_text("")
            manifest = f'[package]\nname = "{package.name}"\nversion = "0.1.0"\nedition = "2024"\n'
            if directory in (EDITOR, EXAMPLE, OTHER, SAMPLE):
                manifest += '[lib]\ncrate-type = ["cdylib"]\n'
            if directory.startswith("../"):
                manifest += '[workspace]\nresolver = "3"\n'
            (package / "Cargo.toml").write_text(manifest + additions.get(directory, ""))
        (root / "Cargo.toml").write_text(
            '[workspace]\nresolver = "3"\n'
            f'members = {json.dumps(members)}\nexclude = {json.dumps(exclude)}\n'
            + workspace
        )
        if prepare is not None:
            prepare(root)
        self.assertTrue(CHECKER.is_file(), "missing module boundary checker")
        return subprocess.run(
            [sys.executable, "-I", "-B", str(CHECKER)],
            cwd=root,
            env={**os.environ, "CARGO_NET_OFFLINE": "true"},
            capture_output=True,
            text=True,
        )

    def test_allowed(self):
        result = self.run_fixture({
            EDITOR: (
                '[dependencies]\nabi = { package = "argone-abi", path = "../../crates/argone-abi" }\n'
                '[dev-dependencies]\neditor = { path = "." }\n'
            ),
            EXAMPLE: (
                '[dependencies]\nargone-plugin = { path = "../../sdk/argone-plugin" }\nserde = "1"\n'
                'outside = { git = "https://example.com/outside" }\n'
            ),
            SAMPLE: '[dependencies]\nargone-plugin = { path = "../argone-plugin" }\n',
            ABI: '[dependencies]\nargone-message-size = { path = "../argone-message-size" }\n',
            SDK: '[dependencies]\nargone-message-size = { path = "../../crates/argone-message-size" }\n',
            GUESTS: '[dependencies]\nargone-plugin = { path = "../../../sdk/argone-plugin" }\n',
            CORE: (
                '[dependencies]\nargone-abi = { path = "../argone-abi" }\n'
                'argone-policy = { path = "../argone-policy" }\n'
            ),
            POLICY: '[dependencies]\nargone-os = { path = "../argone-os" }\n',
            LAUNCHER: '[dependencies]\nargone-core = { path = "../argone-core" }\n',
        })
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("3 modules", result.stdout)

    def test_forbidden(self):
        for source, target in [
            (EDITOR, EXAMPLE), (EXAMPLE, EDITOR), (EXAMPLE, OTHER),
            (SDK, OTHER), (EDITOR, SDK), (EXAMPLE, ABI), (EDITOR, CORE),
            (EXAMPLE, LAUNCHER), (EDITOR, "helper"), (EXAMPLE, "../app-helper"),
            (ABI, SDK), (SDK, POLICY), (SDK, ABI), (MESSAGE_SIZE, ABI),
            (CORE, EDITOR), (CORE, EXAMPLE), (POLICY, CORE), (POLICY, ABI),
            (CORE, GUESTS), (GUESTS, CORE), (SAMPLE, POLICY),
        ]:
            with self.subTest(source=source, target=target):
                relative = Path(os.path.relpath(target, source)).as_posix()
                dependency = f'{Path(target).name} = {{ path = "{relative}" }}'
                result = self.run_fixture(
                    {source: f"[dependencies]\n{dependency}", target: ""},
                    exclude=["helper"] if target == "helper" else [],
                )
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn(f"{source} -> {target} (normal)", result.stderr)

        for source, target, dependency in [
            (EXAMPLE, OTHER, 'other = { git = "https://example.com/argone" }'),
            (EXAMPLE, OTHER, 'renamed = { package = "other", git = "ssh://git@example.com/argone" }'),
            (EDITOR, ABI, 'argone-abi = { git = "https://example.com/argone" }'),
        ]:
            with self.subTest(source=source, dependency=dependency):
                result = self.run_fixture({source: f"[dependencies]\n{dependency}"})
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn(f"{source} -> {target} (normal, git)", result.stderr)

        for section, kind, value in [
            ("dependencies", "normal", "workspace = true"),
            ("dependencies", "normal", 'path = "../../features/other", optional = true'),
            ("target.'cfg(windows)'.dependencies", "normal", 'path = "../../features/other"'),
            ("build-dependencies", "build", 'path = "../../features/other"'),
            ("dev-dependencies", "dev", 'path = "../../features/other"'),
        ]:
            with self.subTest(section=section, value=value):
                inherited = value == "workspace = true"
                name = "renamed" if inherited else "other"
                result = self.run_fixture(
                    {EDITOR: f"[{section}]\n{name} = {{ {value} }}"},
                    workspace='[workspace.dependencies]\nrenamed = { package = "other", path = "features/other" }\n',
                )
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn(f"{EDITOR} -> {OTHER} ({kind})", result.stderr)

        for source in (EDITOR, ABI):
            with self.subTest(source=source):
                additions = {
                    source: '[dependencies]\nargone-abi = { package = "helper", path = "../../helper" }\n',
                    "helper": "",
                }
                if source == ABI:
                    additions[EDITOR] = '[dependencies]\nargone-abi = { path = "../../crates/argone-abi" }\n'
                result = self.run_fixture(additions, exclude=["helper"])
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn(f"{source} -> helper (normal)", result.stderr)

    def test_overrides(self):
        for section, key, kind in [
            ("patch.crates-io", "other", "patch"),
            ("replace", '"other:0.1.0"', "replace"),
        ]:
            for target in ("features/../features/other", "../app-external/other"):
                with self.subTest(section=section, target=target):
                    additions = {EDITOR: '[dependencies]\nother = "0.1.0"\n'}
                    if target.startswith("../"):
                        additions[target] = ""
                    result = self.run_fixture(
                        additions, workspace=f'[{section}]\n{key} = {{ path = "{target}" }}\n'
                    )
                    if target.startswith("../"):
                        self.assertEqual(result.returncode, 0, result.stderr)
                    else:
                        self.assertEqual(result.returncode, 1, result.stderr)
                        self.assertIn(f"Cargo.toml -> {OTHER} ({kind})", result.stderr)

        for entry, expected in [
            ('[patch."https://example.com/o"]\nother = { path = "features/other" }', f"{OTHER} (patch)"),
            ('[patch.crates-io]\nother = { git = "https://example.com/argone" }', f"{OTHER} (patch, git)"),
            (
                '[patch.crates-io]\nrenamed = { package = "other", git = "https://example.com/argone" }',
                f"{OTHER} (patch, git)",
            ),
            (
                '[replace]\n"outside:0.1.0" = { git = "https://example.com/argone" }',
                "outside:0.1.0 (replace, git), use [patch]",
            ),
        ]:
            with self.subTest(entry=entry):
                result = self.run_fixture(workspace=entry)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn(f"Cargo.toml -> {expected}", result.stderr)

        result = self.run_fixture(workspace='[patch.crates-io]\noutside = { git = "https://example.com/argone" }')
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_incomplete(self):
        result = self.run_fixture({"native": ""}, omit=[EDITOR])
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("native", result.stderr)

        for missing in ("native/unlisted", "features/example/nested"):
            with self.subTest(missing=missing):
                result = self.run_fixture({missing: ""}, exclude=[missing])
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn(missing, result.stderr)
        for member in ("helper", "crates/argone-core/extra", "crates/argone/extra"):
            with self.subTest(member=member):
                result = self.run_fixture({member: ""})
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn(f"no rule for {member}", result.stderr)
        for missing in (EDITOR, ABI, MESSAGE_SIZE, SDK, SAMPLE, CORE, GUESTS, POLICY):
            with self.subTest(missing=missing):
                result = self.run_fixture(omit=[missing])
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn("incomplete", result.stderr)

        def link_member(root, member):
            directory = root / member
            moved = directory.rename(root / "moved")
            directory.symlink_to(moved, target_is_directory=True)

        for prepare, message in [
            (lambda root: link_member(root, OTHER), f"linked or duplicate member {OTHER}"),
            (lambda root: link_member(root, ABI), f"linked or duplicate member {ABI}"),
            (lambda root: (root / "native/loose").symlink_to(root / "crates"), "linked module directory at native"),
            (lambda root: (root / EDITOR / "Cargo.toml").write_text("[package"), "unclosed table"),
        ]:
            with self.subTest(message=message):
                result = self.run_fixture(prepare=prepare)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn(message, result.stderr)
                self.assertEqual(len(result.stderr.splitlines()), 1, result.stderr)

        with self.subTest(directory="native/locked"):
            if os.geteuid() == 0:
                self.skipTest("Root can read every folder")
            result = self.run_fixture(prepare=lambda root: (root / "native/locked").mkdir(mode=0))
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn("Permission denied", result.stderr)

        checker = runpy.run_path(str(CHECKER))
        metadata = json.loads(subprocess.run(
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
            capture_output=True, check=True,
        ).stdout)
        allowed = checker["ALLOWED"]
        root = Path.cwd()
        with self.assertRaisesRegex(ValueError, "metadata version"):
            checker["check_members"](root, {**metadata, "version": 2}, allowed)
        with self.assertRaisesRegex(ValueError, "unexpected Cargo workspace"):
            checker["check_members"](root / "crates", metadata, allowed)
        with self.assertRaisesRegex(ValueError, "inconsistent"):
            incomplete = {**metadata, "workspace_members": metadata["workspace_members"][1:]}
            checker["check_members"](root, incomplete, allowed)
        with self.assertRaisesRegex(ValueError, "missing rule for features"):
            checker["check_members"](root, metadata, {**allowed, "native": {"features"}})

        rules = {**allowed, "native": {ABI, LAUNCHER}}
        with self.assertRaisesRegex(ValueError, "missing rule"):
            checker["check_members"](Path.cwd(), metadata, rules)
        rules[LAUNCHER] = set()
        checker["check_members"](Path.cwd(), metadata, rules)


if __name__ == "__main__":
    unittest.main()
