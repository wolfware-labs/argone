import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


TOOL = Path(__file__).resolve().with_name("absent_modules.py")


class AbsentModuleTests(unittest.TestCase):
    def setUp(self):
        self.assertTrue(TOOL.is_file(), "missing absent module tool")
        folder = Path(self.enterContext(tempfile.TemporaryDirectory(dir=Path.cwd())))
        self.root = folder / "workspace"
        self.env = os.environ.copy()
        self.env.pop("CARGO_TARGET_DIR", None)
        self.env.pop("CARGO_BUILD_BUILD_DIR", None)
        self.app = self.root / "crates/app/src/lib.rs"
        self.workspace()

    def workspace(self):
        members = ["features/first", "features/second", "crates/app"]
        for member in members:
            package = self.root / member
            (package / "src").mkdir(parents=True)
            (package / "src/lib.rs").write_text("")
            manifest = f'[package]\nname = "{package.name}"\nversion = "0.1.0"\nedition = "2024"\n'
            if member.startswith("features/"):
                manifest += '[lib]\ncrate-type = ["cdylib"]\n'
            (package / "Cargo.toml").write_text(manifest)
        entries = "".join(f'    "{member}",\n' for member in members)
        (self.root / "Cargo.toml").write_text(f'[workspace]\nresolver = "3"\nmembers = [\n{entries}]\n')
        (self.root / ".gitignore").write_text("target/\n")
        subprocess.run(["git", "init", "-q"], cwd=self.root, env=self.env, check=True)
        subprocess.run(["cargo", "generate-lockfile"], cwd=self.root, env=self.env, check=True)

    def files(self):
        return {file: file.read_bytes() for file in self.root.rglob("*") if file.is_file()}

    def tool(self, *args, code=0):
        before = self.files()
        result = subprocess.run(
            [sys.executable, "-I", "-B", TOOL, *args],
            cwd=self.root, env=self.env, capture_output=True, text=True,
        )
        self.assertEqual(self.files(), before)
        self.assertEqual(result.returncode, code, result.stdout + result.stderr)
        return result

    def expect_modules(self, *names):
        self.app.write_text(f"""
#[test]
fn installed_modules() {{
    let features = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../features");
    let mut names: Vec<_> = std::fs::read_dir(features).unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, {json.dumps(names)});
}}
""")

    def test_lists_every_module(self):
        self.assertEqual(json.loads(self.tool("list").stdout), ["first", "second"])

    def test_leaves_out_only_the_named_module(self):
        self.expect_modules("second")
        self.assertIn("1 passed", self.tool("test", "first").stdout)
        self.assertIn("installed_modules", self.tool("test", "second", code=1).stdout)

    def test_copies_tracked_files(self):
        self.expect_modules("second")
        subprocess.run(["git", "add", "."], cwd=self.root, env=self.env, check=True)
        self.assertIn("1 passed", self.tool("test", "first").stdout)

    def test_finds_a_file_taken_from_a_module(self):
        (self.root / "features/first/message.txt").write_text("hello")
        self.app.write_text('pub const MESSAGE: &str = include_str!("../../../features/first/message.txt");\n')
        self.assertIn("message.txt", self.tool("test", "first", code=1).stderr)
        self.tool("test", "second")

    def test_finds_a_file_only_the_normal_build_takes(self):
        (self.root / "features/first/message.txt").write_text("hello")
        self.app.with_name("main.rs").write_text("""
#[cfg(not(test))]
const _: &str = include_str!("../../../features/first/message.txt");
fn main() {}
""")
        self.assertIn("message.txt", self.tool("test", "first", code=1).stderr)
        self.tool("test", "second")

    def test_ignores_a_shared_target(self):
        self.expect_modules("first", "second")
        for variable in ("CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"):
            with self.subTest(variable=variable):
                shared = self.root.parent / variable
                self.env[variable] = str(shared)
                subprocess.run(
                    ["cargo", "test", "--locked", "--workspace"], cwd=self.root, env=self.env, check=True,
                    stdout=subprocess.DEVNULL,
                )
                before = {file: file.stat().st_mtime_ns for file in shared.rglob("*")}
                self.assertIn("installed_modules", self.tool("test", "first", code=1).stdout)
                self.assertEqual({file: file.stat().st_mtime_ns for file in shared.rglob("*")}, before)
            del self.env[variable]

    def test_finds_a_dependency_on_a_module(self):
        with (self.root / "crates/app/Cargo.toml").open("a") as file:
            file.write('[dependencies]\nfirst = { path = "../../features/first" }\n')
        subprocess.run(["cargo", "generate-lockfile"], cwd=self.root, env=self.env, check=True)
        self.assertIn("features/first", self.tool("test", "first", code=1).stderr)

    def test_refuses_an_unknown_module(self):
        error = self.tool("test", "third", code=1).stderr
        for name in ("third", "first", "second"):
            self.assertIn(name, error)

    def test_usage(self):
        for args in [(), ("unknown",), ("test",)]:
            with self.subTest(args=args):
                self.assertIn("usage", self.tool(*args, code=2).stderr)


if __name__ == "__main__":
    unittest.main()
