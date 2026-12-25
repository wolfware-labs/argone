import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest import mock


TOOL = Path(__file__).resolve().with_name("package_modules.py")


def key_pair(directory, name):
    private = directory / f"{name}.pem"
    public = directory / f"{name}.hex"
    subprocess.run(["openssl", "genpkey", "-algorithm", "ed25519", "-out", private], check=True)
    der = subprocess.check_output(["openssl", "pkey", "-in", private, "-pubout", "-outform", "DER"])
    public.write_text(der[-32:].hex())
    return private, public


class PackagingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        keys = Path(cls.enterClassContext(tempfile.TemporaryDirectory(dir=Path.cwd())))
        cls.private, cls.key = key_pair(keys, "test")

    def setUp(self):
        self.assertTrue(TOOL.is_file(), "missing module packaging tool")
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory(dir=Path.cwd())))
        self.unsigned = self.root / "unsigned"
        self.signed = self.root / "signed"

    def tool(self, *args, code=0, cwd=None, trusted=None, rustflags=None):
        env = os.environ.copy()
        if trusted is not None:
            env["ARGONE_TEST_PUBLIC_KEY"] = trusted.read_text()
        if rustflags is not None:
            env["CARGO_TARGET_WASM32_WASIP2_RUSTFLAGS"] = rustflags
        result = subprocess.run(
            [sys.executable, "-I", "-B", TOOL, *args],
            cwd=cwd, env=env, capture_output=True, text=True,
        )
        self.assertEqual(result.returncode, code, result.stderr)
        return result.stderr

    def prepare(self):
        self.tool("prepare", self.unsigned, trusted=self.key)
        for message in self.unsigned.glob("*.message"):
            subprocess.run([
                "openssl", "pkeyutl", "-sign", "-rawin", "-inkey", self.private,
                "-in", message, "-out", message.with_suffix(".sig"),
            ], check=True)

    def refuse(self, *reasons, trusted=None):
        error = self.tool(
            "finish", self.unsigned, self.key, self.signed, code=1, trusted=trusted or self.key,
        )
        for reason in reasons:
            self.assertIn(reason, error)
        self.assertFalse(self.signed.exists())

    def test_signs_every_module(self):
        self.prepare()
        metadata = json.loads(subprocess.check_output([
            "cargo", "metadata", "--locked", "--no-deps", "--format-version", "1",
        ]))
        names = {
            package["name"] for package in metadata["packages"]
            if Path(package["manifest_path"]).is_relative_to(Path.cwd() / "features")
        }
        self.assertTrue(names)
        self.tool("finish", self.unsigned, self.key, self.signed, trusted=self.key)
        self.assertEqual(set(self.signed.iterdir()), {self.signed / f"{name}.wasm" for name in names})
        reference = self.root / "reference"
        reference.mkdir()
        self.assertEqual(self.signed.stat().st_mode, reference.stat().st_mode)
        self.assertEqual(self.unsigned.stat().st_mode, reference.stat().st_mode)
        for module in self.signed.iterdir():
            component = self.unsigned / module.name
            unsigned = component.read_bytes()
            self.assertEqual(len(component.with_suffix(".message").read_bytes()), 56)
            signed = module.read_bytes()
            self.assertEqual(len(signed), len(unsigned) + 116)
            self.assertTrue(signed.startswith(unsigned))

    def module(self, tool, name):
        directory = self.root / name
        directory.mkdir()
        manifest = directory / "manifest.toml"
        manifest.write_text(
            f"id='{name}'\nname='Example'\nversion='1.2.3'\ninterface='0.1.0'\n", encoding="utf-8",
        )
        return tool["Module"](directory / "artifact.wasm", manifest, "1.2.3")

    def test_refuses_another_version(self):
        tool = runpy.run_path(str(TOOL))
        packages = {name: self.module(tool, name) for name in ("first", "second")}
        manifest = packages["second"].manifest
        for version in (b"version='1.2.4'", b"version='1.2'", b"version=123", b"", b"version=[", b"\xff"):
            with self.subTest(version=version), mock.patch("subprocess.run") as run:
                manifest.write_bytes(b"id='second'\n" + version)
                with self.assertRaises(ValueError) as raised:
                    tool["prepare"](packages, self.unsigned)
                self.assertIn(str(manifest), str(raised.exception))
                run.assert_not_called()
        manifest.unlink()
        with mock.patch("subprocess.run") as run:
            with self.assertRaises(FileNotFoundError):
                tool["prepare"](packages, self.unsigned)
            run.assert_not_called()

    def test_refuses_an_inherited_version(self):
        root = self.workspace([("features/a", "first", "first")])
        with (root / "Cargo.toml").open("a", encoding="utf-8") as file:
            file.write('[workspace.package]\nversion = "0.1.0"\n')
        package = root / "features/a/Cargo.toml"
        text = package.read_text(encoding="utf-8").replace('version = "0.1.0"', "version.workspace = true")
        package.write_text(text, encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "first must set its own version"):
            runpy.run_path(str(TOOL))["modules"](root)

    def test_refuses_a_missing_or_non_text_id(self):
        tool = runpy.run_path(str(TOOL))
        package = self.module(tool, "first")
        for entry in ("", "id=[]"):
            with self.subTest(entry=entry), mock.patch("subprocess.run") as run:
                package.manifest.write_text(f"version='1.2.3'\n{entry}", encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "module ID"):
                    tool["prepare"]({"first": package}, self.unsigned)
                run.assert_not_called()

    def test_refuses_a_repeated_id(self):
        tool = runpy.run_path(str(TOOL))
        packages = {name: self.module(tool, name) for name in ("first", "second")}
        first = packages["first"].manifest
        second = packages["second"].manifest
        second.write_bytes(first.read_bytes())
        with mock.patch("subprocess.run") as run:
            with self.assertRaises(ValueError) as raised:
                tool["prepare"](packages, self.unsigned)
            run.assert_not_called()
        self.assertIn(str(first), str(raised.exception))
        self.assertIn(str(second), str(raised.exception))

    def test_packages_every_module(self):
        tool = runpy.run_path(str(TOOL))
        packages = {name: self.module(tool, name) for name in ("first", "second")}
        self.unsigned.mkdir()
        with mock.patch("subprocess.run") as run:
            tool["prepare"](packages, self.unsigned)
            for name in packages:
                (self.unsigned / f"{name}.wasm").touch()
            tool["finish"](packages, self.unsigned, self.key, self.signed)

        commands = [call.args[0] for call in run.call_args_list]
        builds = [command[-1] for command in commands if command[1] == "build"]
        signing = [tuple(command[command.index("--") + 1:]) for command in commands if command[1] == "run"]
        self.assertEqual(builds, ["first", "second"])
        expected = []
        for name in packages:
            module = self.unsigned / f"{name}.wasm"
            expected.append(("embed", packages[name].artifact, packages[name].manifest, module))
            expected.append(("message", module, module.with_suffix(".message")))
        for name in packages:
            module = self.unsigned / f"{name}.wasm"
            signed = self.signed / f"{name}.wasm"
            expected.append(("attach", module, self.key, module.with_suffix(".sig"), signed))
            expected.append(("check", signed))
        self.assertEqual(signing, expected)

    def test_refuses_a_failed_build(self):
        self.tool("prepare", self.unsigned)
        output = self.root / "second"
        error = self.tool("prepare", output, code=1, rustflags="--no-such-flag")
        self.assertIn("no-such-flag", error)
        self.assertFalse(output.exists())

    def test_refuses_a_key_argone_does_not_trust(self):
        self.prepare()
        _, other = key_pair(self.root, "other")
        self.refuse("signed by a key this build does not trust", trusted=other)

    def test_refuses_a_missing_or_wrong_signature(self):
        self.prepare()
        signature = next(self.unsigned.glob("*.sig"))
        signature.unlink()
        self.refuse(signature.name)
        signature.write_bytes(bytes(63))
        self.refuse(signature.name, "expected a 64-byte signature")

    def test_refuses_an_existing_output(self):
        self.prepare()
        for args in [("prepare",), ("finish", self.unsigned, self.key)]:
            for kind in ("empty", "file"):
                with self.subTest(command=args[0], output=kind):
                    output = self.root / f"{args[0]}-{kind}"
                    if kind == "empty":
                        output.mkdir()
                    else:
                        output.write_bytes(b"existing")
                    before = output.stat()
                    error = self.tool(*args, output, code=1, trusted=self.key)
                    self.assertIn(output.name, error)
                    self.assertIn("already exists", error)
                    self.assertEqual(output.stat().st_ino, before.st_ino)
                    if kind == "empty":
                        self.assertEqual(list(output.iterdir()), [])
                    else:
                        self.assertEqual(output.read_bytes(), b"existing")

    def test_refuses_missing_and_extra_modules(self):
        self.prepare()
        module = next(self.unsigned.glob("*.wasm"))
        moved = module.rename(self.root / module.name)
        self.refuse("missing", module.name)
        extra = self.unsigned / "extra.wasm"
        extra.write_bytes(moved.read_bytes())
        self.refuse("missing", module.name, "extra", extra.name)
        moved.rename(module)
        self.refuse("extra", extra.name)

    def workspace(self, packages):
        root = self.root / "workspace"
        for directory, name, target in packages:
            package = root / directory
            (package / "src").mkdir(parents=True)
            (package / "src/lib.rs").write_text("")
            manifest = f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2024"\n'
            if target:
                manifest += f'[lib]\nname = "{target}"\ncrate-type = ["cdylib"]\n'
            (package / "Cargo.toml").write_text(manifest)
        members = [directory for directory, _, _ in packages]
        (root / "Cargo.toml").write_text(f'[workspace]\nresolver = "3"\nmembers = {json.dumps(members)}\n')
        return root

    def test_refuses_a_workspace_it_cannot_package(self):
        root = self.workspace([("native/editor", "editor", "editor")])
        error = self.tool("prepare", self.unsigned, cwd=root / "native/editor", code=1)
        self.assertIn("run from the workspace root", error)
        self.assertFalse(self.unsigned.exists())
        error = self.tool("prepare", self.unsigned, cwd=root, code=1)
        self.assertIn("no modules", error)
        self.assertFalse(self.unsigned.exists())
        root = self.workspace([("features/invalid", "invalid", None)])
        error = self.tool("prepare", self.unsigned, cwd=root, code=1)
        self.assertIn("invalid", error)
        self.assertIn("cdylib", error)
        self.assertFalse(self.unsigned.exists())

    def test_finds_every_module(self):
        root = self.workspace([
            ("features/a", "first-module", "first"),
            ("features/b", "second-module", "second"),
            ("native/editor", "editor", "editor"),
        ])
        modules = runpy.run_path(str(TOOL))["modules"](root)
        self.assertEqual(
            {name: module.artifact.name for name, module in modules.items()},
            {"first-module": "first.wasm", "second-module": "second.wasm"},
        )

    def test_usage(self):
        for args in [(), ("unknown",), ("prepare",), ("finish", self.unsigned)]:
            with self.subTest(args=args):
                self.assertIn("usage", self.tool(*args, code=2))


if __name__ == "__main__":
    unittest.main()
