from datetime import UTC, date, datetime
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib


def active_exceptions(text, today):
    config = tomllib.loads(text)
    entries = config.get("exception", [])
    if config.keys() - {"exception"} or not isinstance(entries, list):
        raise ValueError("expected only [[exception]] tables")

    seen = set()
    active = []
    for entry in entries:
        if not isinstance(entry, dict) or entry.keys() != {"id", "reason", "until"}:
            raise ValueError("each exception needs exactly id, reason and until")
        advisory, reason, until = entry["id"], entry["reason"], entry["until"]
        if not isinstance(advisory, str) or not re.fullmatch(r"RUSTSEC-[0-9]{4}-[0-9]{4}", advisory):
            raise ValueError("expected an advisory ID like RUSTSEC-2021-0003")
        if advisory in seen:
            raise ValueError(f"duplicate exception for {advisory}")
        seen.add(advisory)
        if not isinstance(reason, str) or not reason.strip():
            raise ValueError(f"{advisory} needs a nonblank reason")
        if type(until) is not date:
            raise ValueError(f"{advisory} needs a TOML date for until")
        if today <= until:
            active.append(advisory)
        else:
            print(f"Exception {advisory} ended on {until}: {reason!a}", flush=True)
    return active


def check_advisories(extra=()):
    try:
        home = Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")
        for config in (Path(".cargo/audit.toml"), home / "audit.toml"):
            try:
                config.lstat()
            except FileNotFoundError:
                continue
            raise ValueError(f"{config} could override the advisory check")

        with Path("Cargo.lock").open("rb") as lock:
            packages = tomllib.load(lock).get("package")
        if not isinstance(packages, list) or not packages:
            raise ValueError("Cargo.lock has no packages")

        text = Path(".cargo/advisory-exceptions.toml").read_text(encoding="utf-8")
        command = ["cargo-audit", "audit", "--color", "never", "--deny", "unsound", "--file", "Cargo.lock"]
        for advisory in active_exceptions(text, datetime.now(UTC).date()):
            command.extend(["--ignore", advisory])
        return subprocess.run([*command, *extra]).returncode
    except (OSError, ValueError, TypeError, RecursionError) as error:
        print(f"Advisory check incomplete: {str(error)[:240]!a}", file=sys.stderr)
        return 2


def main():
    return check_advisories()


if __name__ == "__main__":
    sys.exit(main())
