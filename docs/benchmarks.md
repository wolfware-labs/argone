# Benchmarks

To check the benchmark harness on Linux, macOS or Windows, run this
command from the workspace root.

```sh
cargo bench --locked -p argone --bench budgets --profile release
```

The harness checks a fixed sample against known byte counts, then
times 10,000 parses of that sample. On Linux it also samples its own
memory once before the check. It never launches Argone.

Standard output has one tab-separated timing record on every system
and a second record for memory on Linux.

| First three fields | Remaining fields, in order |
|---|---|
| `v1`, `timing`, `harness.parse_rollup` | Operation count and total elapsed nanoseconds |
| `v1`, `memory`, `harness` | RSS, PSS, anonymous PSS, file PSS and shared-memory PSS, all in bytes |

Discard the output if the command fails or the output is incomplete.
On Linux the probe needs a readable `/proc/self/smaps_rollup` with all
five fields. Resident set size (RSS) counts resident pages in full.
Proportional set size (PSS) divides the cost of shared pages among the
processes using them.

## What CI runs

On each pull request and each push to `main`, [CI](../.github/workflows/ci.yml)
runs every workspace benchmark once in a debug build on Linux, macOS
and Windows. To run the same checks locally, use this command.

```sh
cargo test --locked --workspace --bench '*' --no-fail-fast
```

If a check fails, Cargo runs the remaining targets and the job fails.
CI neither compares nor publishes the times.

## Settings and shared stores

Run the [store](../crates/argone-policy/benches/store.rs),
[access](../crates/argone-policy/benches/access.rs) and
[settings](../crates/argone-policy/benches/settings.rs) benchmarks in
release mode. Measurements are pending a quiet machine.

```sh
cargo bench --locked -p argone-policy --bench store --profile release
cargo bench --locked -p argone-policy --bench access --profile release
cargo bench --locked -p argone-policy --bench settings --profile release
```

| Timing record | One operation |
|---|---|
| `store.refresh.first` | Create a store and read 200 keys for the first time |
| `store.refresh.same` | Read and compare the text of an unchanged store with 200 keys |
| `store.refresh.same.1mib` | Read and compare the text of an unchanged 1 MiB store with 65,536 keys |
| `store.refresh.replaced` | Refresh one of 500 copies after a single replacement |
| `store.update` | Lock and reread a 200-key store, check the changed text and replace the file |
| `store.update.new-folder` | Create a private folder and write the first key in a new store |
| `store.read.1mib` | Parse 1 MiB of TOML with 65,536 keys from memory |
| `store.watch.wake` | Time both the update of a 200-key store and the wait for the other window to wake |
| `folder.settings` | Look up the path to your settings folder |
| `folder.access` | Look up the path to your grants folder |
| `access.add_built_in` | Register a module with declarations, then try built-ins with a new ID and the registered ID |
| `access.check.argone` | Check a declared read in a chain of two Argone modules |
| `access.check.refused` | Refuse a write the second module did not declare |
| `access.check.unknown` | Refuse an unknown second caller before reading a malformed grants file |
| `access.check.plugin` | Check a plugin against an unchanged file with 200 identities |
| `access.check.changed` | Refresh one of 20 windows and check a plugin after another window replaces the file |
| `access.grant` | Grant a plugin two capabilities and save the file |
| `access.withdraw` | Withdraw one of the two grants and save the file |
| `access.remove_grants` | Remove the remaining grant for a module ID and save the file |
| `settings.resolve.built_in` | Build the declarations and resolve the undo limit from an untrusted project |
| `settings.construct.limit` | Create one limit after checking its name, bounds and default |
| `settings.construct.text` | Check the name and effect and create one text setting |
| `settings.construct.switch` | Check the name and create a switch with a boolean default |
| `settings.construct.choice` | Check the name, two choices and the default, then create the setting |
| `settings.can_read` | Check the owner's key, a shared key, another module's private key and an unknown key |
| `settings.construct.rejected` | Reject a dotted name, reversed bounds, an invalid default, inert text and three invalid choice lists, then format all seven errors |
| `settings.declare.1000` | Add 250 settings of each kind in one batch for the editor |
| `settings.declare.plugin.1000` | Add the same batch for a plugin, raising the effects of limits and free text |
| `settings.resolve.1000` | Resolve all four kinds for the editor with trusted project values and workbench values that pass or fail approval or choice checks |

The wake benchmark prepares a separate watch for each sample so a late
event from one update cannot satisfy the next wait.

## WASM host

Run the [host benchmark](../crates/argone-core/benches/host.rs) from
the workspace root. It uses WebAssembly text components and Rust guests
and checks the result of each operation. Every module start includes
linking the caller interface.

```sh
cargo bench --locked -p argone-core --bench host --profile release
```

| Row | Operation |
|---|---|
| `host.start.small` | Open a workbench, compile a small component without a cache and read its first answer |
| `host.start.cached` | Start the same component from saved code, renew the entry and read the answer |
| `host.start.contract` | Start a provider whose service exports a type, a resource and a function that uses every allowed contract type, then read its first answer |
| `host.start.import` | Start a module whose contract imports define and reuse resources, then read its first ping answer |
| `host.start.event` | Start a module that publishes and subscribes to the same event, then read its first ping answer |
| `host.start.plugin` | Start a Rust plugin from saved code and run its first command |
| `host.start.lifecycle` | Start a plugin from saved code, check its lifecycle exports and run its first command |
| `host.start.rust` | Start a Rust program from saved code, read the clocks, fill a hash map, print and return |
| `host.start.stored` | Start with an empty cache, compile and save the component and read the answer |
| `host.start.stored.8` | Start eight modules at once, save all eight in one empty cache and read all eight answers |
| `host.start.locked` | Compile a component while another writer holds the lock, skip the save and read the answer |
| `host.start.trim` | Start with 512 other entries, save the component, remove 256 old entries and one more to meet the size limit, then read the answer |
| `host.open.8` | Read, check and hash eight files that each export a service and index their declarations without starting the modules |
| `host.open.refused` | Open a workbench with one file above its size limit |
| `host.manifests.8` | Copy the verified identities and manifests of eight enabled modules |
| `host.providers.8` | Look up eight available providers by short contract name before any of them runs |
| `host.conflicts.8` | List the one service that all eight enabled modules provide without a chosen provider |
| `host.subscriptions.8` | Match a short event name and build the initial caller chains for eight subscribers |
| `host.load.changed` | Try to load a changed file and wait for the failure report |
| `host.load.contract` | Refuse eight modules and wait for their reports. They repeat a short name, export a bare function, nest an interface, provide a synchronous command, import a function that takes `list<u8>`, import 65 distinct resources, give `prepare` the wrong type or publish an event that takes a byte stream |
| `host.request.first` | Send a background request to an unloaded module in an open workbench and read the answer |
| `host.request.running` | Send a user request to a running module and read the answer |
| `host.request.shared` | Charge a request and its answer above the core's guaranteed part |
| `host.request.between` | Have one module ask another and wait for both answers |
| `host.request.down` | Refuse a background request to a failed module |
| `host.request.stale` | Refuse a request from a stopped run |
| `host.request.busy` | Refuse a request when the shared bytes are in use |
| `host.request.large` | Refuse a request that could never fit |
| `host.answer.dropped` | Complete a request and discard its answer when the shared bytes are in use |
| `host.caller.begin` | Create a caller handle in the guest and drop it |
| `host.caller.copy` | Copy the handle in the guest, drop the original and consume the copy in the host |
| `host.caller.full` | Answer a request with `Busy` when the caller table has no room |
| `host.command.run` | Run a command that copies its caller handle and drops the copy |
| `host.command.error` | Run a command that returns a long error, replace a line break and cut the text to 1,024 bytes |
| `host.command.undeclared` | Refuse a command ID missing from the manifest |
| `host.tab.update` | Open a tab with a 61-character title, rename it, mark it and close it in one command. Open a second tab and close it from the host. |
| `host.tabs.8` | List the 256 open tabs of each of eight modules |
| `host.lifecycle.prepare` | Ask about one tab, read 102 names of 61 characters each, shorten the first 100 and count the rest |
| `host.lifecycle.finish` | Tell a module the user canceled a stop |
| `host.lifecycle.absent` | Ask a running module without a lifecycle hook |
| `host.lifecycle.finish.absent` | Tell a running module without a lifecycle hook how a change ended |
| `host.lifecycle.down` | Skip a module that has no run |
| `host.lifecycle.finish.down` | Try to finish a change after the run that was asked has ended |
| `host.contract.size` | Check 10,000 records with text, count the run in module state and send one number |
| `host.contract.write` | Send 1 MiB from the guest and collect the bytes and final result in the host |
| `host.contract.read` | Read 1 MiB plus a final 100 bytes from the host with the SDK's `read_to_end` and check the final result |
| `host.route.call` | Run a command that sends one number to another module and checks the reply |
| `host.route.values` | Send 10,000 records with text and receive them back, counting and copying both messages |
| `host.route.granted` | Send a number between two plugins and read their grants before the request and before returning the answer |
| `host.route.refused` | Refuse three calls for a missing grant, a missing provider and a parameter type mismatch |
| `host.route.stream` | Send and verify 1 MiB as an argument and another 1 MiB as an answer without required capabilities |
| `host.route.stream.passed` | Pass 1 MiB as an argument and another 1 MiB as an answer through a second module and verify both transfers |
| `host.route.stream.granted` | Repeat the two transfers with grant checks for both plugins |
| `host.route.stream.tiny.plain` | Write 64 KiB one byte at a time while the reader keeps reading, without required capabilities |
| `host.route.stream.tiny` | Repeat the one-byte writes with a grants file just under 1 MiB |
| `host.native.open` | Open a workbench with a linked provider, refuse a file under its ID and look up the provider |
| `host.native.call` | Send one number to a linked provider and check the reply |
| `host.native.values` | Send 10,000 records with text to a linked provider and verify the returned records |
| `host.native.stream` | Send and verify 1 MiB in each direction between a WebAssembly module and a linked provider |
| `host.publish.8` | Publish one event and wait for eight subscribers to receive it |
| `host.publish.guest.8` | Publish one edit from a module and read it back from eight subscribers |
| `host.publish.guest.values` | Publish a list of 10,000 edits and read the count and last edit from each of eight subscribers |
| `host.publish.guest.skipped` | Publish with no subscribers, then publish to a subscriber with a different type and read its ping answer |
| `host.publish.guest.refused` | Publish without a grant and read the refusal in the module |
| `host.publish.inbox` | Skip a subscriber with a full inbox |
| `host.publish.receiver` | Skip a subscriber with no free places for work |
| `host.publish.caller` | Queue an event and wait for the full caller table to refuse it |
| `host.publish.large` | Refuse an oversized event before delivery |
| `host.publish.stale` | Refuse an event from a stopped run |
| `host.publish.refused` | Refuse an undeclared event, then a declared event whose publisher lacks a grant |
| `host.publish.ungranted.8` | Skip eight subscribers without grants and leave only the publisher running |
| `host.publish.granted.8` | Read a small grants file nine times and wait for eight subscribers to receive the event |
| `host.publish.granted.8.1mib` | Repeat the same delivery with a grants file one byte under 1 MiB |
| `host.activity.8` | Read activity for eight modules with 64 unanswered requests each |
| `host.activity.canceled` | Read the same activity after all callers give up while the work continues |
| `host.activity.native` | Read activity for one module with 64 unanswered calls to one linked provider |
| `host.call.panic` | Wait for a failure report after a panic whose payload also panics on drop |
| `host.call.text.1mib` | Copy 1 MiB of UTF-8 into a module and read it back |
| `host.memory.grow` | Grow linear memory by one page within the module's memory budget |
| `host.disable` | Turn off an idle module and wait for its report |
| `host.restart` | Restart an idle module, check the new answer and wait for the old report |
| `host.stop.idle` | Stop an idle module and wait for its report |
| `host.stop.computing` | Interrupt a WebAssembly loop and wait for its report |
| `host.stop.sleeping` | Stop a module during a one-hour sleep and wait for its report |
| `host.stop.waiting` | Stop a caller with one pending request, check the interrupted answer and wait for the report |
| `host.tick` | Advance the tick number and engine epoch while a module computes |
| `host.wasi.print` | Write one short line to a module log with room for the line |
| `host.wasi.print.full` | Write the same line to a full log and discard the oldest line |
| `host.output.full` | Read a full 64 KiB log and replace carriage returns with spaces |
| `host.wasi.random` | Read 64 KiB of random bytes into a module |
| `host.wasi.sleep` | Set a timer for one nanosecond and wait for it to wake the module |
| `host.exit` | Run a loaded Rust program that exits with code 3 and wait for the report |

The [cache](wasm-host.md#compiled-code) rows prepare the folders
before timing. The cleanup row runs once per prepared folder so
the start always has to compile the component.

The stop rows each use one prepared module. The tick row measures
the work of the ticker. A module can miss ticks between deadline
checks. See [how the host counts time](wasm-host.md#computing-time).
Use the [call spike](spikes/C0.6.md) for existing measurements until
the host runs on a quiet machine.

The one-byte stream rows, and the other routing rows that share their
workbenches, run without a computing limit. A busy machine slows them
but does not stop them.

The host rows use a workbench, including its module table and byte
budgets. This changes the work even for rows that kept their names.
Use `host.request.running` for a call including the permit and
`host.request.between` for calls between modules.

## Module registry

Run the [registry benchmark](../crates/argone-policy/benches/module_registry.rs)
to exercise load transitions and service queries without running WASM.

```sh
cargo bench --locked -p argone-policy --bench module_registry --profile release
```

| Row | One operation |
|---|---|
| `registry.new` | Build a three-module catalog with two modules enabled and one provider choice |
| `registry.begin` | Start loading an inactive module |
| `registry.finish` | Mark a matching load active |
| `registry.stop` | Stop an active module |
| `registry.enable` | Turn off two modules, one loading and one active, and enable a third |
| `registry.end.late` | Ignore an exit report from a previous run |
| `registry.begin.loading` | Find a load already in progress |
| `registry.begin.active` | Find an active module |
| `registry.begin.disabled` | Refuse to load a disabled module |
| `registry.begin.down` | Refuse a background restart |
| `registry.retry` | Start a failed module on user action and record another failure |
| `registry.active.hit` | Check an active module |
| `registry.active.miss` | Check a failed module |
| `registry.provider` | Look up a unique service, a conflict and a chosen provider among 128 enabled modules |
| `registry.conflicts` | List the unresolved conflict among 128 enabled modules with two shared services and one choice |
| `registry.provider.hit` | Find a service with an available provider |
| `registry.provider.miss` | Look up a service whose only provider failed |
| `registry.enabled` | List enabled modules, including a failed one |
| `registry.available` | List the modules that can take background work |
| `registry.providers` | List two providers, one loading and one inactive |

## Editor text

Run the [text benchmark](../native/editor/benches/text.rs) to measure
document access, editing and undo history.

```sh
cargo bench --locked -p argone-editor --bench text --profile release
```

Unless a row says otherwise, the document starts at 1 MiB. It contains
16,384 lines of 64 bytes each, including the newline. The editor counts
one more empty line after the last newline.

| Row | One operation |
|---|---|
| `text.new` | Open the document |
| `text.size` | Read the byte and line counts |
| `text.line_start` | Find the byte offset where a line starts |
| `text.line_at` | Find the line at a byte offset |
| `text.read_line` | Copy one line |
| `text.edit.key` | Insert one character at the start of a line |
| `text.undo.key` | Undo one of those inserts |
| `text.redo.key` | Redo one of those inserts |
| `text.edit.refused` | Reject a batch of 1,001 edits because the last goes past the end, then format the error |
| `text.edit.cursors` | Replace one character at each of 1,000 cursors in one edit, then undo it |
| `text.edit.whole` | Delete the whole document and paste it back |
| `text.edit.large` | Delete an 18 MiB document with an empty undo history |
| `text.edit.drop_history` | Delete an 18 MiB document and discard the history of 196,608 earlier deletions |

On Linux, `text.history.empty` records memory just after opening the
1 MiB document. `text.history.full` records it after 196,608 deletions
of one byte each.

## Adding a benchmark

Use a Cargo bench target with `harness = false`. CI picks up new workspace
targets automatically. Each must pass in a debug build on Linux, macOS
and Windows.

From a file in `crates/<package>/benches/`, include the
[timer](../tools/bench/mod.rs)
with `#[path = "../../../tools/bench/mod.rs"] mod bench;`. A spike in a
separate workspace can adjust the relative path. Include the
[memory probe](../tools/bench/memory.rs) separately when you need it.

Call `bench::measure(name, iterations, operation)` with a nonzero count.
Use 1 to 64 ASCII letters, digits, dots, underscores or hyphens for the
name. Prepare inputs and verify the expected effect before timing. Pass
inputs through `std::hint::black_box` inside the closure. The timer passes
each return value through the same function and drops it before the next
iteration. Its total includes that drop. Divide by the count for a mean
cost per operation.

`snapshot()` returns no sample outside Linux and an error if the
Linux probe fails. Write a sample with
`sample.write_record(output, name)`. The name follows the same rules
as `measure`. Keep the workload and its checks on every system.

For event latency, include the [latency writer](../tools/bench/latency.rs)
and call `latency::write_record(output, name, id, start, end)` once per
event. Use two `Duration` values from the same clock origin. Start an
input event's clock when the event was due so a delay before delivery
counts. End it when the frame showing its effect is submitted.

Give each part of an event its own name and reuse the event's ID. If
only the duration is known, use zero for the start and the duration
for the end. If only some events have a reading, such as GPU time,
number those readings separately from 1.

For throughput, include the [throughput writer](../tools/bench/throughput.rs)
and call `throughput::write_record(output, name, bytes, elapsed)` once
per round. Use a positive byte count and a nonzero `Duration`. Both
writers use the same name rules as `measure` and write tab-separated
fields with times in nanoseconds.

| First three fields | Remaining fields, in order |
|---|---|
| `v1`, `latency`, name | Event ID, start, end |
| `v1`, `throughput`, name | Bytes, elapsed time |

## Module manifests

```sh
cargo bench --locked -p argone-policy --bench manifest --profile release
```

The [benchmark](../crates/argone-policy/benches/manifest.rs) prepares
the components and checks the results before timing each operation.
The small [manifest](manifest.md) contains just the four required keys.

| Row | One operation |
|---|---|
| `contract.parse` | Parse two short contract names with versions `0.1` and `1`. |
| `contract.from_interface` | Map the full versions `0.1.3` and `1.2.3` to those short names. |
| `contract.refused` | Reject a full version, a prerelease, a different namespace and the reserved `argone:core` package, then format the four errors. |
| `manifest.callers` | Check four callers interface names. One has a supported patch, one has a different minor version, one lacks a patch and one belongs to another package. |
| `manifest.exports` | Check 257 full interface names for 255 services, one declared command and the optional lifecycle hook. |
| `manifest.exports.refused` | Format six errors. Two cover invalid and repeated names. The other four cover missing and undeclared exports for services and commands. |
| `label.shorten` | Format a short file name, a 61-character title with a control character at each end and a 1 MiB title for display. |
| `capability.parse` | Parse `read-files` and a network request with a 253-byte host name. |
| `module.id.parse` | Parse `dev.example.hello` as a module ID. |
| `module.identity.new` | Clone the ID and pair it with a precomputed content hash. |
| `manifest.read.small` | Read the small manifest from a 3 MiB component. |
| `manifest.identify.unsigned.3mib` | Read the small manifest and hash the entire 3 MiB file to identify its owner. |
| `manifest.identify.signed` | Read the small manifest and use the publisher's key as the owner. The timing excludes signature verification. |
| `manifest.read.largest` | Read 64 KiB of TOML with 256 entries across all ten lists, including 121 commands with 60-character labels and 121 menu entries. |
| `manifest.parse.refused` | Reject an unknown 60,000-byte key and truncate the escaped parser message. |
| `manifest.parse.overlap` | Reject a manifest with 128 services and 128 subscriptions where only the last name in each list matches. |
| `manifest.read.sections` | Read the small manifest after 1,048,576 empty custom sections. |
| `module_file.unsigned.3mib` | Read and check an unsigned 3 MiB file and keep its identity and digest. |
| `module_file.read.3mib` | Read and check a signed file, including its signature, manifest, ID, interface and digest. |
| `module_file.again.3mib` | Reread that file and compare its digest before compilation. |
| `module_file.refused` | Check and format six errors for a missing file, excess size, damaged signature, missing manifest, wrong ID and unsupported interface. |

## Project paths

```sh
cargo bench --locked -p argone-policy --bench path --profile release
```

The [benchmark](../crates/argone-policy/benches/path.rs) checks each
result before timing it. The portability rows use [project paths](paths.md)
that have already been parsed.

| Row | One operation |
|---|---|
| `path.parse` | Parse `crates/argone-policy/src/path.rs`. |
| `path.parse.longest` | Parse 4,096 bytes in 2,048 parts. |
| `path.parse.refused` | Refuse a 4,096-byte path whose last part is `..`. |
| `path.portable` | Check all four names in the first path. |
| `path.portable.longest` | Check all 2,048 names in the longest path. |
| `path.portable.device` | Find the device name in the last part, `com1.rs`. |

## Caller chains

```sh
cargo bench --locked -p argone-policy --bench chain --profile release
```

The [benchmark](../crates/argone-policy/benches/chain.rs) checks the
chains before timing 100,000 operations per row. A chain holds module
identities, each with an ID and an owner. Passing a request leaves the
sender's chain intact. The number in the row name counts the identities
in the resulting chain.

| Row | One operation |
|---|---|
| `chain.begin` | Start a chain with one module. |
| `chain.pass.2` | Pass from one module to a second. |
| `chain.pass.2.present` | Pass back to the first module in a chain of two. |
| `chain.pass.17` | Pass from a chain of 16 modules to a new receiver. |

## Product measurements still needed

The [performance aims](design/2026-12-22-argone-ide-design.md#performance-aims)
apply to Linux release builds. They are reference points, not limits a run
passes or fails. The launcher currently exits without opening a window.

| Measure | Reference point | What we still need |
|---|---|---|
| Warm startup | 200 ms | A project window that accepts typing (#42). Time from launch until the editor accepts input. |
| Editor keypress to frame submission | 8 ms | A way to pair each keystroke with the submitted frame showing its edit in the drawing spike (#17). |
| Memory with a Rust project of about 50,000 lines | 150 MB | A window that opens a project (#47). Call `snapshot()` in that process once it settles. Exclude rust-analyzer and all other children. |
| Terminal keypress to echoed frame | 8 ms | A terminal that passes input through the WebAssembly module and draws the echo (#19). |
| Terminal output | 100 MB/s without freezing | A terminal renderer that counts bytes drawn and a way to verify continued response to input during the stream (#19). |

## Comparing runs

1. Keep the raw records with the commit, toolchain,
   build target and profile. Record the machine, kernel, CPU, GPU, driver,
   display backend, window size, cache state, workload revision and input size.
   Hold the environment, workload and operation count constant between builds.
2. Check load before, during and after each run. Discard a run if load rises
   by more than one or exceeds half the core count, the work count is zero,
   or the expected effect is missing. For a memory run, read `Swap` in the
   measured process's `/proc/<pid>/smaps_rollup` while it is still running.
   Discard the run if `Swap` is nonzero because PSS and RSS omit swapped pages.
3. Report the first launch after a build separately and describe which caches
   were cold. Use the median of three subsequent warm runs. For input latency,
   keep the timestamps and pair IDs for each event and its frame. A loop
   average can hide a delayed frame.
4. Keep RSS and PSS in bytes in the records. The tables show MB
   (1,000,000 bytes). Identify the largest PSS component.
   [Publish each result](#publishing-results) as it is. When one is
   clearly worse than the last published result, say why.

## Publishing results

Keep three files together in `docs/spikes/` for a spike or
`docs/benchmarks/` for a product benchmark. Use the capability ID or
benchmark name as the file stem. The `.md` page gives the conclusions,
method and run conditions and links to the `.tsv` records and the
generated `.results.md` tables.

Use a POSIX shell or PowerShell 7 to capture UTF-8 output. Windows
PowerShell 5.1 redirects to UTF-16. Discard trial output. Start a new
file and append the full sequence four times from the same build.
Keep timing operation counts and throughput byte counts fixed. The
tables show the first round separately and the median of the next
three warm rounds. Throughput uses MB/s, with 1 MB equal to 1,000,000
bytes.

For each latency name, start IDs at 1 and increase by one per event.
The next 1 starts a new round. Check that every expected event arrived
before writing records. A missing last event leaves no gap in the IDs.
Rounds can have different counts. The table gives the count, median,
95th percentile and longest time. For an even count, average the two
middle times and round down to whole nanoseconds. For the 95th
percentile, sort shortest first and round 95% of the count up to get
the rank, starting at 1. Each warm column has its own median.

Generate the tables from the repository root, as in the
[WebAssembly experiment](spikes/C0.6.md).

```sh
cargo run --locked -p argone --example results -- docs/spikes/C0.6.tsv
```

Only result records go to standard output. Send run conditions to
standard error. The first benchmark that needs a new record kind adds
its writer, reader and table in `tools/bench` and tests them in the
[harness tests](../crates/argone/tests/benchmarks.rs).

## Module signature verification

```sh
cargo bench --locked -p argone-policy --bench signature --profile release
```

The [benchmark](../crates/argone-policy/benches/signature.rs) prepares
signed components in memory and checks their sizes and signatures before
timing. Each row measures ten calls to verify and identify a signer for
one component or ten passes over a batch.

| Row | One operation |
|---|---|
| `signature.verify.1mib` | One 1 MiB component |
| `signature.verify.3mib` | One 3 MiB component |
| `signature.verify.16mib` | One 16 MiB component |
| `signature.verify.eight.3mib` | Eight distinct 3 MiB components in sequence on one thread |

Use the cost of the whole batch when comparing verification with the
startup aim. Timings are pending a run on a quiet machine.
