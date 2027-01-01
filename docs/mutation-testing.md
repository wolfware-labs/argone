# Mutation testing on Linux, macOS and Windows

Mutation testing changes one thing at a time, such as replacing `==`
with `!=`. A test that fails after the change catches the mutant. If the
tests pass, the mutant survives.

The [Mutants workflow](../.github/workflows/mutants.yml) checks changed
lines in packages with platform-specific Rust code. The
[script](../tools/mutants.py) looks for platform syntax such as
`cfg(windows)`, `target_os` or `std::os::` in tracked source files.
Once a package qualifies, the check includes changes to shared code in
that package too.
Platform syntax in a module declared with `#[cfg(test)] mod name;`
does not select a package, even when it appears in a submodule.

## Run the check locally

Start with a clean checkout and an up-to-date base branch. Use Bash
from the workspace root with Git, Python 3.11 or newer, the repository's
Rust toolchain and `cargo-mutants` 27.1.0.

The script checks committed changes from the merge base through `HEAD`.
Replace `origin/main` if your pull request targets another branch.

```bash
build_dir="${CARGO_TARGET_DIR:-$PWD/target}"
mkdir -p "$build_dir" &&
  results="$(mktemp -d "$build_dir/mutation.XXXXXXXX")" &&
  python3 -I -B tools/mutants.py origin/main "$results/local" --final
```

This keeps the temporary build under `CARGO_TARGET_DIR` or the
workspace's `target` directory. The script creates `$results/local` for
`changes.diff`, `verdicts.json` and `mutants.out`. It refuses an
existing output directory.

With `--final`, the command exits with 1 if any mutant survived or went
untested. Linux alone can report both Windows and macOS mutants here.
Check the results on the platform that builds the file.

## Read a failure

Linux tries every selected mutant. macOS retries all uncaught mutants,
then Windows retries the rest and prints the final list. Each
[job](../.github/workflows/mutants-platform.yml) saves the strongest
result for each mutant in `verdicts.json`. The next job reads that file
with `--verdicts`.

| Result, strongest first | What happened |
|---|---|
| `caught` | A test failed or timed out with the change. |
| `survived` | The tests passed, or the tool gave no clear result for the mutant. |
| `unviable` | The mutant did not compile. |
| `untested` | No runner so far built the file. |

Only `caught` and `unviable` pass. A catch on one platform is enough.
For `unviable` to win, at least one runner must build the file and every
runner that builds it must reject the mutant at compile time. A compile
error on Windows cannot clear an earlier survivor.

Check the first failed job. For a survivor, find the file, line and
replacement under **Mutate the changed lines**. The `mutants-Windows`
artifact holds the final verdicts. Check each platform's
`mutants.out/outcomes.json` for an interrupted run.

- For a real survivor, add a test to the package that owns the code.
  A test in another package does not run for that mutant.
- For `untested`, check which target builds the file and whether rustc
  listed it in its dependency files (`*.d`).
- If the original code fails before mutation, fix that build or test
  failure first. A failed job can prevent later jobs from running.
- If a job reaches 60 minutes, check where it spent the time. Fix a
  hanging test or split a large change into smaller pull requests.
  This limit applies to the whole job. A single mutant timing out
  counts as caught.

Exclude a mutant only if one of these conditions holds.

- It has no effect. Two flag operations can always give the same value.
- It affects only memory use that the package's tests do not measure.
  Skipping cleanup can leak memory on repeated folder checks without
  changing their results.
- It empties the `main` of a test program that another package's tests
  run. For example, the host tests run the Rust guests.
- It changes one of the SDK functions that need a WebAssembly caller
  to run. The host tests exercise `send`, `Writer::write`, `Reader::from`,
  `Reader::next` and `Reader::read_to_end`. Run the contract tests by hand
  with the writer's final result reversed, a stored error treated as
  success and an exact fit rejected by the reader, one change at a time.

Add a narrow pattern and a reason in [mutants.toml](../.cargo/mutants.toml).
Compare `cargo mutants --list` with `cargo mutants --list --no-config`
to check which names the patterns remove.

## What the check can miss

**Results are settled per file.** The script uses rustc's dependency
files to decide whether a runner built a source file. A flaky test on
Linux cannot settle a mutant in a Windows file Linux never read. But
Linux may build a shared file while skipping a line behind `cfg(windows)`.
A flaky failure could then mark that mutant as caught. A passing test
could leave it marked as a survivor even if the mutant cannot compile
on Windows. Keep platform-specific code in separate files where possible.

A file read through `include_str!` also appears in rustc's dependency
files. The script counts that target as compiled even if the compiler
only read its text. A verdict alone cannot prove that a line ran.

If the script reports `cargo mutants cannot reach` a changed source
file, check `cargo mutants --list-files`. For tests in a separate file,
write `mod tests;` in the parent and put `#![cfg(test)]` at the top of
`tests.rs`. Putting `#[cfg(test)]` on the declaration hides the file
from the tool. An inline test module can keep `#[cfg(test)]`.

`cargo-mutants` 27.1.0 skips `unsafe fn` bodies. Test those paths
directly even when the check reports no survivors.

## CI times

Each time is a single observation, including setup and excluding queue
time. Counts show how many mutants each job tried.

| Date (UTC) | Commit | Runner | Mutants | Job time |
|---|---|---|---:|---:|
| 2026-12-26 | [`6dbb6ad`](https://github.com/wolfware-labs/argone/actions/runs/51895600054) | `ubuntu-latest` | 68 | 1m 32s |
| 2026-12-26 | `6dbb6ad` | `macos-latest` | 35 | 5m 51s |
| 2026-12-26 | `6dbb6ad` | `windows-latest` | 28 | 1m 30s |
| 2026-12-26 | [`c553346`](https://github.com/wolfware-labs/argone/actions/runs/51897381676) | `ubuntu-latest` | 64 | 1m 21s |
| 2026-12-26 | `c553346` | `macos-latest` | 31 | 6m 43s |
| 2026-12-26 | `c553346` | `windows-latest` | 16 | 1m 20s |
| 2026-12-26 | [`33d3ea1`](https://github.com/wolfware-labs/argone/actions/runs/51898852313) | `ubuntu-latest` | 240 | 8m 18s |
| 2026-12-26 | `33d3ea1` | `macos-latest` | 56 | 6m 18s |
| 2026-12-26 | `33d3ea1` | `windows-latest` | 41 | 1m 36s |

The first two runs used `5853170` as the base. At `6dbb6ad`, Windows
reported 23 survivors and failed the check. At `c553346`, after the
access list tests and four exclusions, all three jobs passed. One
mutant timed out on macOS and counted as caught.

The third run used `a540bfd` as the base to test a larger change.
Linux and Windows each reported four logical CPUs and macOS reported
three. Two mutants timed out on Linux and one on macOS. All three jobs
passed with no survivors left at the end.
