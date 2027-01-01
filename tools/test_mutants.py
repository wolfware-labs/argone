import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest


TOOL = Path(__file__).resolve().with_name("mutants.py")
READY = "pub fn ready() -> bool { true }\n"
GATED = "#[cfg(windows)]\n" + READY
MUTANT = "sample/src/lib.rs:3:26: replace ready -> bool with false"
TOKEN = """#[cfg_attr(PLATFORM, derive(Default))]
pub struct Token;
pub fn token() -> Token { Token }
"""
TOKEN_MUTANT = "sample/src/lib.rs:4:27: replace token -> Token with Default::default()"
HERE, ELSEWHERE = ("windows", "unix") if os.name == "nt" else ("unix", "windows")


class MutantTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        folder = Path(cls.enterClassContext(tempfile.TemporaryDirectory(dir=Path.cwd())))
        key = folder / "key"
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key], check=True)
        config = folder / "gitconfig"
        cls.env = dict(
            os.environ, GIT_CONFIG_GLOBAL=str(config), GIT_CONFIG_NOSYSTEM="1",
            CARGO_HOME=str(folder / "cargo"),
        )
        for name, value in {
            "user.name": "Test", "user.email": "test@example.org", "user.signingkey": str(key),
            "gpg.format": "ssh", "commit.gpgsign": "true",
        }.items():
            subprocess.run(["git", "config", "--file", config, name, value], env=cls.env, check=True)

    def setUp(self):
        self.assertTrue(TOOL.is_file(), "missing mutation testing tool")
        folder = Path(self.enterContext(tempfile.TemporaryDirectory(dir=Path.cwd())))
        self.root = folder / "workspace"
        self.results = folder / "results"
        self.src = self.root / "sample/src"
        self.src.mkdir(parents=True)
        (self.root / "Cargo.toml").write_text('[workspace]\nmembers = ["sample"]\nresolver = "3"\n')
        (self.root / "sample/Cargo.toml").write_text(
            '[package]\nname = "sample"\nversion = "0.1.0"\nedition = "2024"\n'
        )
        (self.root / ".cargo").mkdir()
        # Allow for busy runners because a survivor that times out counts as caught.
        (self.root / ".cargo/mutants.toml").write_text("minimum_test_timeout = 10\n")
        self.lib = self.src / "lib.rs"
        self.lib.write_text("pub fn unchanged() -> bool { true }\n")
        self.command("git", "init", "-q")
        self.command("cargo", "generate-lockfile")
        self.command("git", "add", "Cargo.toml", "Cargo.lock", ".cargo/mutants.toml", "sample")
        self.command("git", "commit", "-qm", "test: create a workspace")

    def command(self, *args):
        subprocess.run(args, cwd=self.root, env=self.env, check=True)

    def change(self, source):
        with self.lib.open("a") as file:
            file.write(source)
        self.command("git", "add", "sample/src")
        self.command("git", "commit", "-qm", "test: add a function")

    def tool(self, *args, code=0, base="HEAD^", env=None, verdicts=None):
        if verdicts is not None:
            earlier = self.root.parent / "earlier.json"
            earlier.write_text(json.dumps(verdicts))
            args = (*args, "--verdicts", earlier)
        result = subprocess.run(
            [sys.executable, "-I", "-B", TOOL, base, self.results, *args],
            cwd=self.root, env={**self.env, **(env or {})}, capture_output=True, text=True, timeout=120,
        )
        self.assertEqual(result.returncode, code, result.stdout + result.stderr)
        return result

    def verdicts(self):
        return json.loads((self.results / "verdicts.json").read_text())

    def outcomes(self, name):
        return (self.results / "mutants.out" / name).read_text().splitlines()

    def test_reports_only_changed_survivors_on_the_last_platform(self):
        self.change(GATED)
        result = self.tool("--final", code=1)
        self.assertIn(f"  {MUTANT}", result.stdout.splitlines())
        self.assertEqual(self.outcomes("missed.txt"), [MUTANT])

    def test_hands_survivors_to_the_next_platform(self):
        self.change(GATED)
        self.tool()
        self.assertEqual(self.outcomes("missed.txt"), [MUTANT])
        self.assertEqual(self.verdicts(), {MUTANT: "survived"})

    def test_a_later_platform_can_catch_an_earlier_survivor(self):
        self.change("#[cfg(any(unix, windows))]\n" + READY + """
#[test]
fn is_ready() {
    assert!(ready());
}
""")
        self.tool("--final", verdicts={MUTANT: "survived"})
        self.assertEqual(self.outcomes("caught.txt"), [MUTANT])
        self.assertEqual(self.verdicts(), {MUTANT: "caught"})

    def test_skips_a_caught_mutant_and_keeps_its_verdict(self):
        self.change(GATED)
        self.tool("--final", verdicts={MUTANT: "caught"})
        self.assertEqual(self.verdicts(), {MUTANT: "caught"})
        self.assertFalse((self.results / "mutants.out/mutants.json").exists())

    def test_keeps_earlier_results_when_testing_the_remaining_mutants(self):
        self.change(GATED + "pub fn shown() -> bool { true }\n")
        self.tool("--final", verdicts={MUTANT: "caught"}, code=1)
        shown = "sample/src/lib.rs:4:26: replace shown -> bool with false"
        self.assertEqual(self.verdicts(), {MUTANT: "caught", shown: "survived"})
        self.assertEqual(self.outcomes("missed.txt"), [shown])

    def test_a_timeout_does_not_hide_a_survivor(self):
        self.change(GATED + """
pub fn done() -> bool { true }
#[test]
fn waits() {
    if !done() {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}
""")
        result = self.tool("--final", code=1)
        self.assertIn(f"  {MUTANT}", result.stdout.splitlines())
        self.assertEqual(self.outcomes("missed.txt"), [MUTANT])
        done = "sample/src/lib.rs:5:25: replace done -> bool with false"
        self.assertEqual(self.outcomes("timeout.txt"), [done])
        self.assertEqual(self.verdicts(), {MUTANT: "survived", done: "caught"})

    def test_accepts_a_mutant_that_cannot_compile(self):
        self.change("#[cfg(any(unix, windows))]\npub struct Token;\npub fn token() -> Token { Token }\n")
        self.tool("--final")
        self.assertEqual(self.verdicts(), {TOKEN_MUTANT: "unviable"})
        self.assertEqual(self.outcomes("unviable.txt"), [TOKEN_MUTANT])

    def test_retries_an_earlier_unviable_mutant(self):
        self.change(TOKEN.replace("PLATFORM", HERE))
        self.tool("--final", verdicts={TOKEN_MUTANT: "unviable"}, code=1)
        self.assertEqual(self.outcomes("missed.txt"), [TOKEN_MUTANT])
        self.assertEqual(self.verdicts(), {TOKEN_MUTANT: "survived"})

    def test_keeps_an_earlier_survivor_that_cannot_compile_here(self):
        self.change(TOKEN.replace("PLATFORM", ELSEWHERE))
        self.tool("--final", verdicts={TOKEN_MUTANT: "survived"}, code=1)
        self.assertEqual(self.outcomes("unviable.txt"), [TOKEN_MUTANT])
        self.assertEqual(self.verdicts(), {TOKEN_MUTANT: "survived"})

    @unittest.skipIf(os.name == "nt", "requires Unix process groups and signals")
    def test_a_killed_cargo_process_cannot_hide_a_survivor(self):
        self.change("""#[cfg(any(unix, windows))]
pub fn stop() -> bool { true }
unsafe extern "C" {
    fn getppid() -> i32;
    fn getpgrp() -> i32;
    fn kill(pid: i32, signal: i32) -> i32;
}
#[test]
fn interrupts_cargo() {
    if !stop() {
        let cargo = unsafe { getppid() };
        assert!(cargo > 1);
        assert_eq!(cargo, unsafe { getpgrp() });
        assert_eq!(unsafe { kill(cargo, 9) }, 0);
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
}
""")
        self.tool("--final", code=1)
        report = json.loads((self.results / "mutants.out/outcomes.json").read_text())
        self.assertEqual(report["outcomes"][-1]["summary"], "Failure")
        self.assertEqual(self.verdicts(), {"sample/src/lib.rs:3:25: replace stop -> bool with false": "survived"})

    def caught(self, platform, code):
        (self.src / "gate.rs").write_text(READY)
        self.change(f"#[cfg({platform})]\npub mod gate;\n" + """
#[test]
fn fails_on_any_mutation() {
    let source = std::fs::read_to_string("src/gate.rs").unwrap();
    assert!(source.contains("{ true }"));
}
""")
        result = self.tool("--final", code=code)
        caught = self.outcomes("caught.txt")
        self.assertEqual(len(caught), 1)
        self.assertIn("sample/src/gate.rs:", caught[0])
        return caught[0], result

    def test_a_failure_cannot_settle_a_file_the_platform_skipped(self):
        name, result = self.caught(ELSEWHERE, 1)
        self.assertEqual(self.verdicts(), {name: "untested"})
        self.assertIn(f"  {name}", result.stdout.splitlines())

    def test_a_failure_settles_a_file_the_platform_compiled(self):
        name, _ = self.caught("any(unix, windows)", 0)
        self.assertEqual(self.verdicts(), {name: "caught"})

    def test_ignores_a_package_that_only_mentions_tool_windows(self):
        self.change("// The tool windows share a menu.\n" + READY)
        self.tool("--final")
        self.assertEqual((self.results / "changes.diff").read_bytes(), b"")
        self.assertEqual(self.verdicts(), {})

    def split_tests(self, declaration):
        tests = self.src / "tests"
        tests.mkdir()
        (tests / "mod.rs").write_text("mod gate;\n")
        (tests / "gate.rs").write_text(GATED)
        self.change(f"{READY}{declaration}\n")

    def test_ignores_platform_syntax_in_a_test_module(self):
        self.split_tests("#[cfg(test)]\nmod tests;")
        self.tool("--final")
        self.assertEqual((self.results / "changes.diff").read_bytes(), b"")
        self.assertEqual(self.verdicts(), {})

    def test_checks_a_product_module_named_tests(self):
        self.split_tests("mod tests;")
        result = self.tool("--final", code=1)
        self.assertIn("sample/src/tests/gate.rs:", result.stdout)

    def test_selects_a_package_with_a_multiline_platform_condition(self):
        self.change("#[cfg(any(\n    windows,\n))]\n" + READY)
        result = self.tool("--final", code=1)
        self.assertIn("replace ready -> bool with false", result.stdout)

    def test_recognizes_platform_syntax(self):
        pattern = runpy.run_path(str(TOOL))["PLATFORM"]
        for source in (
            '#[cfg(any(\n    all(windows, feature = "x"),\n))]',
            '#[cfg(any(\n    all(feature = "y", unix),\n))]',
            "#[cfg(all(\n    any(unix, windows),\n))]",
            '#[cfg(any(\n    feature = "x", windows\n))]',
            "cfg_select! {\n    all(windows, test) => {}\n}",
            "use std::os::linux::fs::MetadataExt;",
            "use std::os::macos::fs::MetadataExt;",
            "use std::os::fd::AsFd;",
            "use std::os::{unix::ffi::OsStrExt};",
            '#[cfg(target_os = "macos")]',
            '#[cfg_attr(windows, path = "gate.rs")]',
            "#[cfg(windows)]",
            "cfg!(unix)",
            "#[cfg(any(\n    windows,\n))]",
        ):
            with self.subTest(source=source):
                self.assertRegex(source, pattern)
        for source in (
            "    windows,\n",
            "use argone_os::folder;",
            '#[cfg(feature = "x")]\nfn windows() {}',
            "// A list of tool windows.",
            "fn windows() {}",
        ):
            with self.subTest(source=source):
                self.assertNotRegex(source, pattern)

    def test_rejects_changed_sources_that_cargo_mutants_cannot_reach(self):
        (self.src / "gate.rs").write_text(READY)
        self.change('#[cfg(windows)]\n#[cfg_attr(windows, path = "gate.rs")]\nmod imp;\n')
        result = self.tool(code=1)
        self.assertIn("cargo mutants cannot reach sample/src/gate.rs", result.stderr)

    def test_ignores_deleted_sources(self):
        gate = self.src / "gate.rs"
        gate.write_text(READY)
        self.change(GATED)
        gate.unlink()
        self.change("")
        self.tool("--final")
        self.assertIn("deleted file", (self.results / "changes.diff").read_text())

    def test_warnings_cannot_make_a_survivor_unviable(self):
        self.change("#[cfg(windows)]\npub const X: u8 = 1;\npub fn grow(size: u32) -> u32 { size + 1 }\n")
        for key, value in (("CARGO_BUILD_WARNINGS", "deny"), ("RUSTFLAGS", "-Dwarnings")):
            with self.subTest(setting=key):
                self.results = self.root.parent / key
                self.tool("--final", code=1, env={key: value})
                self.assertEqual(len(self.outcomes("missed.txt")), 4)
                self.assertEqual(self.outcomes("unviable.txt"), [])

    def test_local_diff_settings_cannot_hide_a_deletion(self):
        self.change("""#[cfg(windows)]
pub fn sum(a: u32) -> u32 {
    let b = a;
    drop(b);
    a + b
}
""")
        self.lib.write_text(self.lib.read_text().replace("    drop(b);\n", ""))
        self.change("")
        self.tool("--final", code=1, env={
            "GIT_CONFIG_COUNT": "1", "GIT_CONFIG_KEY_0": "diff.context", "GIT_CONFIG_VALUE_0": "0",
        })
        self.assertEqual(len(self.outcomes("missed.txt")), 4)

    def test_rejects_a_failed_baseline(self):
        self.change(GATED + '#[test]\nfn fails() { panic!() }\n')
        self.assertIn("cargo mutants exited with 4", self.tool(code=1).stderr)

    def test_rejects_an_unknown_base(self):
        self.change(GATED)
        self.assertIn("unknown-base", self.tool(base="unknown-base", code=1).stderr)

    def test_checks_the_base_even_without_platform_code(self):
        self.change(READY)
        self.assertIn("unknown-base", self.tool(base="unknown-base", code=1).stderr)

    def test_refuses_to_reuse_results(self):
        self.change(GATED)
        self.results.mkdir()
        self.assertIn(str(self.results), self.tool(code=1).stderr)
        self.assertEqual(list(self.results.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
