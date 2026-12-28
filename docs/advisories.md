# Daily advisory check

If the [Advisories workflow](../.github/workflows/advisories.yml) fails,
run the same check locally to identify the crate and see whether a fix exists.

## Run the check

Use Python 3.11 or newer and put `cargo-audit` 0.23.0 on your `PATH`.
From the repository root, run the check and its tests.

```sh
python3 -I -B tools/check_advisories.py
python3 -I -B tools/test_check_advisories.py
```

The [script](../tools/check_advisories.py) checks the root
[`Cargo.lock`](../Cargo.lock) against [RustSec](https://rustsec.org/).
It skips the locks under `spikes/`. It can miss advisories published
only in a crate's own repository.

GitHub schedules the check for 05:17 UTC each day on `main`. The daily
run skips the tests. A manual run starts both the check and its tests.

Pull requests run the check when they change the root `Cargo.lock`,
the advisory settings, the **Advisories** workflow, the check script
or its tests. The tests run only if the workflow, script or tests
change, or if Git cannot compare the merge with its first parent.

## Read a failure

1. Open **Check the locked crates**. A vulnerable or unsound crate
   fails the check. Find the crate, locked version, advisory ID and
   suggested upgrade. If a fix exists, update the crate and rerun the
   check on the new lock. If the fix changes a `cranelift` crate but
   not Wasmtime, also follow [Compiled code](wasm-host.md#compiled-code).
   A release must raise Argone's version. For a development build,
   delete the cache.
2. If the check could not read the lock, exceptions or advisory database,
   fix the file or connection and rerun it. An empty lock also fails.
3. If **Test the check** fails, open that step. The tests rely on live
   data from crates.io and RustSec. One looks for a known yanked release.
   If it fails, check whether the crates.io index was reachable and
   whether that release's status changed. In **Check the locked crates**,
   unmaintained and yanked crates only produce warnings.

## Make a temporary exception

If an update has to wait, add one entry per RustSec ID to
[`advisory-exceptions.toml`](../.cargo/advisory-exceptions.toml).
Replace the example ID, reason and date. Explain why the fix must wait
and why the risk is acceptable until then.

```toml
[[exception]]
id = "RUSTSEC-2021-0003"
reason = "Why the fix must wait and why the risk is acceptable until then."
until = 2027-01-31
```

Use an unquoted date. The exception covers that entire day in UTC.
The next day the script reports that the exception ended. If the
advisory still applies, it fails the check again. Remove the entry
when you update the crate.

> The check refuses `.cargo/audit.toml` and `audit.toml` in the Cargo
> home (`CARGO_HOME` or `~/.cargo`). Either could hide an advisory
> without a reason or end date.

## Get notices and restart the schedule

GitHub sends [scheduled run notifications](https://docs.github.com/en/actions/concepts/workflows-and-actions/notifications-for-workflow-runs)
to the workflow creator. Editing the `cron` schedule or turning the
workflow back on transfers notifications to the person who did it.

1. In [notification settings](https://docs.github.com/en/subscriptions-and-notifications/how-tos/managing-github-actions-notifications),
   under **System**, choose **Actions** and select **Email** or **On GitHub**.
   You can limit notices to failed runs.
2. After 60 days without repository activity, GitHub disables the
   schedule. Open **Actions**, select **Advisories**, then select
   **Enable workflow**. You can also run
   [`gh workflow enable advisories.yml`](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/disable-and-enable-workflows)
   from this checkout.
3. To check immediately, select
   [**Run workflow**](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow)
   under **Advisories**, choose `main` and start the run.
