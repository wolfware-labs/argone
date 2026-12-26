from contextlib import redirect_stdout
from datetime import UTC, date, datetime, timedelta
from io import StringIO
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest


CHECKER = Path(__file__).resolve().with_name("check_advisories.py")
SMALLVEC = "RUSTSEC-2021-0003"
PASTE = "RUSTSEC-2024-0436"
RAND = "RUSTSEC-2026-0097"
EXCEPTION = f'[[exception]]\nid = "{SMALLVEC}"\nreason = "Waiting for the next release"\n'
AUDIT_CONFIG = f'[advisories]\nignore = ["{SMALLVEC}"]\n'


class AdvisoryTests(unittest.TestCase):
    def setUp(self):
        self.assertTrue(CHECKER.is_file(), "missing advisory check")
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory(dir=Path.cwd())))
        (self.root / ".cargo").mkdir()
        self.lock = self.root / "Cargo.lock"
        self.exceptions = self.root / ".cargo/advisory-exceptions.toml"
        self.today = datetime.now(UTC).date()

    def package(self, name, version):
        self.lock.write_text(
            f'version = 4\n\n[[package]]\nname = "{name}"\nversion = "{version}"\n'
            'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
        )

    def advisory(self, name, advisory, kind, patched):
        folder = self.root / "db/crates" / name
        folder.mkdir(parents=True, exist_ok=True)
        info = f'informational = "{kind}"\n' if kind else ""
        (folder / f"{advisory}.md").write_text(
            f'```toml\n[advisory]\nid = "{advisory}"\npackage = "{name}"\n'
            f'date = "2021-01-08"\n{info}\n[versions]\npatched = {patched}\n```\n\n'
            '# Test advisory\n\nWritten for a test.\n'
        )

    def database(self):
        for name, advisory, kind, patched in [
            ("smallvec", SMALLVEC, "", '[">= 1.6.1"]'),
            ("paste", PASTE, "unmaintained", "[]"),
            ("rand", RAND, "unsound", '[">= 0.8.6"]'),
        ]:
            self.advisory(name, advisory, kind, patched)

    def check(self, *, live=False, env=None, exceptions=""):
        if exceptions is not None:
            self.exceptions.write_text(exceptions, encoding="utf-8")
        command = [sys.executable, "-I", "-B"]
        if not live:
            if not (self.root / "db").exists():
                self.database()
            command.extend(["-c", (
                'import runpy, sys\n'
                'check = runpy.run_path(sys.argv[1])["check_advisories"]\n'
                'sys.exit(check(("--db", "db", "--no-fetch")))'
            )])
        return subprocess.run(
            [*command, str(CHECKER)], cwd=self.root, env={**os.environ, **(env or {})},
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=120,
        )

    def test_exception_holds(self):
        self.package("smallvec", "1.6.0")
        result = self.check(exceptions=EXCEPTION + f"until = {self.today + timedelta(days=1)}\n")
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn("Scanning Cargo.lock", result.stdout)
        self.assertNotIn("ended", result.stdout)

    def test_exception_ended(self):
        self.package("smallvec", "1.6.0")
        yesterday = self.today - timedelta(days=1)
        result = self.check(exceptions=EXCEPTION + f"until = {yesterday}\n")
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn(f"Exception {SMALLVEC} ended on {yesterday}", result.stdout)
        self.assertIn("Waiting for the next release", result.stdout)
        self.assertIn(">=1.6.1", result.stdout)

    def test_several_exceptions(self):
        self.package("smallvec", "1.6.0")
        self.database()
        second = "RUSTSEC-2021-9999"
        self.advisory("smallvec", second, "", '[">= 1.6.1"]')
        first = EXCEPTION + f"until = {self.today + timedelta(days=1)}\n"
        result = self.check(exceptions=first + first.replace(SMALLVEC, second))
        self.assertEqual(result.returncode, 0, result.stdout)

        result = self.check(exceptions=first)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn(second, result.stdout)
        self.assertNotIn(SMALLVEC, result.stdout)

    def test_exception_ended_after_update(self):
        self.package("smallvec", "1.6.1")
        yesterday = self.today - timedelta(days=1)
        result = self.check(exceptions=EXCEPTION + f"until = {yesterday}\n")
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn(f"Exception {SMALLVEC} ended on {yesterday}", result.stdout)

    def test_last_day(self):
        active = runpy.run_path(str(CHECKER))["active_exceptions"]
        text = EXCEPTION + "until = 2027-01-31\n"
        self.assertEqual(active(text, date(2027, 1, 31)), [SMALLVEC])
        with redirect_stdout(StringIO()) as output:
            self.assertEqual(active(text, date(2027, 2, 1)), [])
        self.assertIn(f"Exception {SMALLVEC} ended on 2027-01-31", output.getvalue())

    def test_bad_exceptions(self):
        self.package("smallvec", "1.6.0")
        valid = EXCEPTION + "until = 2027-01-31\n"
        for text in [
            None, "[", "exception = 3", "[exception]", "exception = [1]", "other = []",
            EXCEPTION, valid.replace("2027-01-31", '"2027-01-31"'),
            valid.replace("2027-01-31", "2027-01-31T00:00:00Z"),
            valid.replace('reason = "Waiting for the next release"\n', ""),
            valid.replace("Waiting for the next release", "  "),
            valid.replace('"Waiting for the next release"', "1"),
            valid.replace(f'"{SMALLVEC}"', "1"),
            valid.replace(SMALLVEC, "GHSA-aaaa-bbbb-cccc"),
            valid.replace(SMALLVEC, "CVE-2021-0003"),
            valid.replace(SMALLVEC, SMALLVEC + "\\n"),
            valid.replace(SMALLVEC, "RUSTSEC-2021-000\u0663"),
            valid + "extra = 1\n",
        ]:
            with self.subTest(text=text):
                result = self.check(exceptions=text)
                self.assertEqual(result.returncode, 2, result.stdout)
                self.assertIn("Advisory check incomplete:", result.stdout)
                self.assertNotIn("Scanning Cargo.lock", result.stdout)

    def test_repeated_id(self):
        self.package("smallvec", "1.6.0")
        tomorrow = self.today + timedelta(days=1)
        for first in [self.today - timedelta(days=1), tomorrow]:
            with self.subTest(first=first):
                text = EXCEPTION + f"until = {first}\n" + EXCEPTION + f"until = {tomorrow}\n"
                result = self.check(exceptions=text)
                self.assertEqual(result.returncode, 2, result.stdout)
                self.assertIn(SMALLVEC, result.stdout)

    def test_audit_config(self):
        self.package("smallvec", "1.6.0")
        home = self.root / "home"
        home.mkdir()
        for folder, cargo_home in [(home, home), (self.root / ".cargo", self.root)]:
            with self.subTest(folder=folder):
                config = folder / "audit.toml"
                config.write_text(AUDIT_CONFIG)
                result = self.check(env={"CARGO_HOME": str(cargo_home)})
                self.assertEqual(result.returncode, 2, result.stdout)
                self.assertIn(f"{folder.name}/audit.toml", result.stdout)
                self.assertNotIn("Scanning Cargo.lock", result.stdout)

    def test_default_cargo_home(self):
        self.package("smallvec", "1.6.0")
        home = self.root / "home"
        (home / ".cargo").mkdir(parents=True)
        (home / ".cargo/audit.toml").write_text(AUDIT_CONFIG)
        result = self.check(env={"CARGO_HOME": "", "HOME": str(home)})
        self.assertEqual(result.returncode, 2, result.stdout)
        self.assertIn("home/.cargo/audit.toml", result.stdout)
        self.assertNotIn("Scanning Cargo.lock", result.stdout)

    def test_unmaintained(self):
        self.package("paste", "1.0.15")
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn(PASTE, result.stdout)

    def test_unsound(self):
        self.package("rand", "0.8.5")
        result = self.check()
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn(RAND, result.stdout)

    def test_unreadable_lock(self):
        for text in [None, "[", "", "version = 4", "package = []"]:
            with self.subTest(text=text):
                if text is not None:
                    self.lock.write_text(text)
                result = self.check()
                self.assertEqual(result.returncode, 2, result.stdout)
                self.assertIn("Advisory check incomplete:", result.stdout)
                self.assertNotIn("Scanning Cargo.lock", result.stdout)

    def test_live_advisory(self):
        self.package("smallvec", "1.6.0")
        result = self.check(live=True)
        self.assertEqual(result.returncode, 1, result.stdout)
        for field in ["smallvec", "1.6.0", SMALLVEC, ">=1.6.1"]:
            self.assertIn(field, result.stdout)

    def test_live_yanked(self):
        self.package("futures-util", "0.3.30")
        result = self.check(live=True)
        message = (
            "The live data may have changed, or the crates.io index could not be read.\n"
            + result.stdout
        )
        self.assertEqual(result.returncode, 0, message)
        self.assertIn("futures-util", result.stdout, message)
        self.assertIn("0.3.30", result.stdout, message)
        self.assertRegex(result.stdout, r"(?m)^Warning: +yanked$", message)

    def test_unreadable_database(self):
        self.package("smallvec", "1.6.0")
        home = self.root / "home"
        home.mkdir()
        proxy = "http://127.0.0.1:9"
        result = self.check(live=True, env={
            "CARGO_HOME": str(home), "HTTPS_PROXY": proxy, "https_proxy": proxy,
        })
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("couldn't fetch advisory database", result.stdout)
        self.assertNotIn(SMALLVEC, result.stdout)


if __name__ == "__main__":
    unittest.main()
