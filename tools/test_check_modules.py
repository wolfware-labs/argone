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
SDK = "sdk/argone-plugin"
CORE = "crates/argone-core"
LAUNCHER = "crates/argone"


class BoundaryTests(unittest.TestCase):
    def run_fixture(self, additions=None, *, omit=(), exclude=(), workspace=""):
        additions = additions or {}
        root = Path(self.enterContext(tempfile.TemporaryDirectory(dir=Path.cwd()))) / "app"
        packages = {EDITOR, EXAMPLE, OTHER, ABI, SDK, CORE, LAUNCHER, *additions} - set(omit)
        members = sorted(p for p in packages if p not in exclude and not p.startswith("../"))
        for directory in packages:
            package = root / directory
            (package / "src").mkdir(parents=True)
            source = "main.rs" if directory == LAUNCHER else "lib.rs"
            (package / "src" / source).write_text("")
            manifest = f'[package]\nname = "{package.name}"\nversion = "0.1.0"\nedition = "2024"\n'
            if directory in (EDITOR, EXAMPLE, OTHER):
                manifest += '[lib]\ncrate-type = ["cdylib"]\n'
            if directory.startswith("../"):
                manifest += '[workspace]\nresolver = "3"\n'
            (package / "Cargo.toml").write_text(manifest + additions.get(directory, ""))
        (root / "Cargo.toml").write_text(
            '[workspace]\nresolver = "3"\n'
            f'members = {json.dumps(members)}\nexclude = {json.dumps(exclude)}\n'
            + workspace
        )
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
            EDITOR: '[dependencies]\nabi = { package = "argone-abi", path = "../../crates/argone-abi" }\n',
            EXAMPLE: '[dependencies]\nargone-plugin = { path = "../../sdk/argone-plugin" }\nserde = "1"\n',
            LAUNCHER: '[dependencies]\nargone-core = { path = "../argone-core" }\n',
        })
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("3 modules", result.stdout)

    def test_forbidden(self):
        for source, target in [
            (EDITOR, EXAMPLE), (EXAMPLE, EDITOR), (EXAMPLE, OTHER),
            (SDK, OTHER), (EDITOR, SDK), (EXAMPLE, ABI), (EDITOR, CORE),
            (EXAMPLE, LAUNCHER), (EDITOR, "helper"), (EXAMPLE, "../app-helper"),
        ]:
            with self.subTest(source=source, target=target):
                dependency = f'{Path(target).name} = {{ path = "../../{target}" }}'
                result = self.run_fixture({source: f"[dependencies]\n{dependency}", target: ""})
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn(f"{source} -> {target} (normal)", result.stderr)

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

    def test_incomplete(self):
        result = self.run_fixture({"native": ""}, omit=[EDITOR])
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("native", result.stderr)

        for missing in ("native/unlisted", "features/example/nested"):
            with self.subTest(missing=missing):
                result = self.run_fixture({missing: ""}, exclude=[missing])
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn(missing, result.stderr)
        for missing in (EDITOR, ABI, SDK):
            with self.subTest(missing=missing):
                result = self.run_fixture(omit=[missing])
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn("incomplete", result.stderr)

        checker = runpy.run_path(str(CHECKER))
        metadata = json.loads(subprocess.run(
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
            capture_output=True, check=True,
        ).stdout)
        rules = {**checker["ALLOWED"], "native": {ABI, CORE}}
        with self.assertRaisesRegex(ValueError, "missing rule"):
            checker["check_members"](Path.cwd(), metadata, rules)
        rules[CORE] = set()
        checker["check_members"](Path.cwd(), metadata, rules)


if __name__ == "__main__":
    unittest.main()
