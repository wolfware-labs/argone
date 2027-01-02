# WASM host

The [host](../crates/argone-core/src/host.rs) runs each WebAssembly
module on its own thread. The window can keep working while the thread
loads the component or answers a request.

## Loading and first use

Call `Host::new` off the UI thread. Pass `Modules` with the module files,
[native providers](#native-providers), a `Selection` and an
[access store](access.md). The host registers each file's verified
identity and declared capabilities.
Supply the engine, limits, optional cache and callbacks for imports
and exit reports separately. Only use paths to module files
the core manages. A path to a pipe, for example, could block the read.

The host [checks the files](manifest.md#loading-order) and returns
each refused ID with its error. Other modules remain available.
`Host::manifests` pairs each enabled file's verified identity with
its declarations in ID order. The shell can name the owner and draw
menus and buttons before any module runs.
Changing a file on disk cannot change that list. Open a new host to
pick up added or replaced files.

`Host::providers` lists available candidates by service declaration.
Before first use, it can list a module that lacks a matching export.
Use this list to offer a choice. The host resolves calls itself.

Opening a view, running a command, calling a service or delivering a
subscribed event starts a WebAssembly module on first use. The thread
rereads the file and checks its digest. A [saved entry](#compiled-code) lets
the thread skip only the compilation step. The host checks the
[imported and exported contracts](manifest.md#contract-names) on every
start. It compares exports with the manifest and checks the signatures
of contract functions in both directions.

Outside the core package, each contract function must be async and take
an owned `caller` first. The host checks that the resource comes from
`argone:core/callers` at a supported patch version. Each function
returns a `result` whose error is the
[core refusal](../sdk/argone-plugin/wit/core/core.wit) or a variant with
a case that holds one. The nine refusal cases must appear in the same
order as in the core package. The host checks the
[type and name limits](sdk.md#choose-types-for-the-contract) inside
each argument and result. If a signature fails a check, the module's
exit report names the interface, function and rule.

After these checks the linker supplies all imports, including the
[system interfaces](#system-interfaces).

A changed file, a mismatch between exports and declarations or a missing
import fails the load. The module then drops out of `Host::providers`.
Calls that arrive during loading share the same queue. If loading fails,
they all get `Unavailable`.

A module that has ended provides no services. Only a user action
can start it again. Background calls and events skip it. Turning a
module off stops it and prevents all starts. Turning it back on makes
it available for first use again. Each load has a new `LoadId`, so a
late report from the previous run cannot stop the replacement.

## System interfaces

Build modules for [WASI 0.3](layout.md). The host supplies these
interfaces at version 0.3.0. It accepts other patch versions of 0.3.
A module that needs a WASI 0.2 function or requests direct access to
files, sockets or processes through WASI fails to load. The report
names the missing import.

| Package | Interfaces |
|---|---|
| `wasi:cli` | `environment`, `exit`, `types`, `stdin`, `stdout`, `stderr`, `terminal-input`, `terminal-output`, `terminal-stdin`, `terminal-stdout`, `terminal-stderr` |
| `wasi:clocks` | `types`, `monotonic-clock`, `system-clock` |
| `wasi:random` | `random`, `insecure`, `insecure-seed` |

The environment and argument lists are empty. There is no current
directory or terminal. Standard input ends immediately.

Standard output and standard error share one [log](../crates/argone-core/src/host/log.rs)
per module. The log keeps the newest bytes in arrival order, even
after a crash or restart. A full log drops old bytes so the module
can keep writing.

`Host::output(&id)` returns `None` for an unknown module. Otherwise
it returns the text and a count of discarded bytes. Reading preserves
line feeds, replaces invalid UTF-8 with U+FFFD and turns other
[undrawable characters](../crates/argone-policy/src/text.rs) into
spaces. A replacement can take more space than the original bytes,
so the [limit](#store-limits-and-exit-reports) applies before conversion.

Use the system clock for dates and the monotonic clock for elapsed
time. A module can wait for a duration or a mark on its monotonic
clock. The module thread parks between polls. The host can still
stop it, and the wait uses no [computing time](#computing-time).

Both random interfaces and the hash map seed use the system source.
A request for random bytes returns at most 64 KiB. Ask again for the
remainder if you need more. If the source fails, the module ends
with a [failure report](#store-limits-and-exit-reports).

## Compiled code

Pass a [`CodeCache`](../crates/argone-core/src/host/code_cache.rs) to
`Host::new` to keep compiled modules between starts. Pass `None` to
compile on every start. You can delete the cache at any time.

Choose an absolute path outside every project. Only the core may use
this folder. The file service (#30) must keep it out of every grant.
Choose parent folders and link targets you trust. Argone checks the
[folder permissions](settings.md#choosing-a-folder-and-file) before
reading or writing an entry.

**Delete a cache folder that other users could once open.** Never
repair its permissions or copy entries back. Code someone put there
can run as you once the permissions are repaired. A digest detects
damage, but anyone who can write an entry can compute its digest.
The check cannot protect against programs running as you.

An entry belongs to one exact module file, Argone version and
Wasmtime engine. The engine check covers the full Wasmtime version,
target, processor features and settings. A change to Cranelift alone
leaves the entry valid. **A release that takes a Cranelift fix must
raise Argone's version.** For a development build, delete the cache.

A missing, damaged or incompatible entry makes Argone compile the
checked module again. One window at a time saves compiled code.
If another window holds the lock, the module starts without saving.
Argone may have to compile it again at the next start. Readers never
wait for the lock. They see a complete entry because the core writes
a draft and renames it over the old entry.

On a disk without file locks, Argone saves no compiled code. Each
cache reports its first failure on a module thread. The module can
still start.

A hit updates the entry's modification time. After a write, Argone
removes entries unused for more than 30 days, then the least recently
used until the folder holds at most 512 MiB of them.
It skips entries larger than that limit.

## Calls between modules

### Choose a provider

`Host::select` applies the enabled modules and provider choices together.
Each choice maps a [short service name](manifest.md#contract-names) to a
module ID. The chosen module must be enabled, declare the service and
be able to take calls. A failed provider never hands its calls to another
module. Changing the choice affects subsequent calls.

Without a choice, exactly one enabled module must declare the service.
An enabled module that stopped still counts. `Host::conflicts` lists
services with several enabled providers and no choice, in name order.

### Route a contract call

If the sender lists the import's short name in `events`, the host
[publishes an event](#events) instead of calling a provider.
For a service call, the host follows these steps.

1. The host takes the sender's caller handle, even if it refuses the
   call. It finds the provider and adds its verified identity to the chain.
2. After releasing the module table lock, it [checks grants](access.md)
   for both `requires` and `reveals`. It counts the arguments without
   the handle and queues the request on the sender's account.
3. A WebAssembly receiver looks up the full interface and function.
   Compatible patches can call each other. Parameter names, types and the result
   must match. A failed lookup or comparison releases the receiver's
   handle and returns a refusal. Both modules can keep working.
4. The host calls the export with a new local handle, counts the answer
   and checks `reveals` again before passing the answer back.

| Refusal | Cause |
|---|---|
| `busy` | No space for this request, its stream buffers or its caller handle |
| `too-large` | The request alone exceeds the allowance |
| `unavailable` | No single available provider, missing function, failed start or closed workbench |
| `not-allowed` | The first grant check failed |
| `different-type` | The two signatures differ |
| `unsupported-type` | Reserved. The host never sends this refusal because a module with an unsupported contract type does not load. |
| `interrupted` | The provider stopped during the call or returned a refusal |
| `answer-lost` | The answer exceeded the allowance or a native answer had the wrong type |
| `withheld` | A grant check failed before delivery of the answer or a piece of a stream |

The host reports a refusal in the import's error type. For a variant
it uses the first case holding a refusal. A refusal from the provider,
either as the error itself or directly inside any of its cases,
becomes `interrupted`. Elsewhere the same value is ordinary data.

### Native providers

To link a service into Argone, implement [`Provider`](../crates/argone-abi/src/lib.rs).
In the workbench, put [`Native::new(services, provider)`](../crates/argone-core/src/host/native.rs)
under its module ID in `Modules::native`. Declare each short service name
once with its `requires` and `reveals`. Enable the ID in the selection.
A linked service follows the [same choice rules](#choose-a-provider)
as a WebAssembly service. The host registers the module as a built-in.
It has no file, manifest, store or thread to start or restart.
Turning off a linked module makes new calls return `unavailable`.
Calls it already accepted can finish because the host has no run to stop.

The host checks grants and charges the sender as usual. It calls
`Provider::call` on the sender's thread with an owned `Caller`, a `Hold`,
the full interface name, the function name and the arguments in
declaration order. Only the issuing workbench can read the caller chain.
Return a future promptly and hand slow work to another thread. The
sender can answer other calls while the future waits.

The interface name carries the caller's version, including the patch
number. Accept every version covered by the declared
[short name](manifest.md#contract-names). Check the function and decode
its arguments. Return `Answer::NoFunction` for an unknown function.

All callers share the provider's places for unfinished requests.
Move the `Hold` into any work that outlives the future and drop it
when that work ends. Dropping the hold immediately counts the
provider's work only while the future lives. Cancellation drops the
future. The hold gives no notification. Stopping or restarting a
module cannot release a hold. Only dropping it or closing the
workbench gives its place back.

Use `Value::Record` with the declared field names in order. Use
`Value::Case` for an enum or variant, with a payload only when the
case declares one. An absent result payload is distinct from a
present `Value::Option(None)`.

| Provider answer | What the caller gets |
|---|---|
| `Answer::Done` | The contract's success or error. The host checks it against the import, replaces provider refusals and checks `reveals` again. |
| `Answer::NoFunction` | `unavailable`. Nothing ran. |
| `Answer::WrongType` | `different-type`. Nothing ran. |
| `Answer::Stopped` | `interrupted`. The work may have taken effect. |

If a value is missing or two record fields are out of order, the host
reports `answer-lost` without repeating the call. A panic while calling
the provider, polling its future or dropping the future interrupts
the call. The sender can keep running.

For a stream argument or success value, use `Value::Bytes`. Poll
`Bytes::poll_next` until it returns `Ok(None)` for success or
`Err(Stopped)` for failure. A pending writer must arrange to wake
the task. The host skips empty pieces and yields before polling
again. It splits large pieces across the [64 KiB buffer](#send-a-byte-stream).
Keep pieces small because the writer's allocation is separate from
that buffer. A writer panic interrupts the stream. Dropping the reader
stops further delivery. The sender pays for the request until the host
has dropped the future, the sender has read or dropped the answer,
the stream source and buffers are gone and the provider has dropped
its hold.

See the [native provider tests](../crates/argone-core/src/host/tests/native.rs)
for calls from a WebAssembly module.

### Send a byte stream

1. The writer supplies a byte stream and a future for the final result.
   The host gives the reader a new pair in its own store. This also
   works when a module calls its own service.
2. The host gathers writes in a 64 KiB buffer. A full buffer makes
   the writer wait. Each read takes as many available bytes as fit.
3. Before handing over bytes, the reader's thread checks the chain
   against `requires` and `reveals` for an argument, or just `reveals`
   for an answer. The writer can keep filling the buffer during this
   check. A failed check discards waiting bytes. It cannot take back
   bytes already delivered.
4. Read to the end and check the final result. There is no deadline
   for the writer to report it. The user can stop either module.

A module can pass a stream on, with a separate buffer and grant check
at each step. The final result is `ok` only when every byte reached
the next step. When the last reader drops both the stream and the final
result, the buffers along the way close too. If a module supplied its
own final result and kept the original, the original can then report
`interrupted`.

| Event | What the reader sees | What the writer sees |
|---|---|---|
| The writer finishes successfully | `ok` | All writes completed |
| The writer returns any refusal | `interrupted` | The stream ended |
| The writer stops or closes without a result | `interrupted` | The stream ended |
| A module passing the stream on stops before handing over every byte | The bytes that arrived, then `interrupted` | If still writing, the next write reports that the reader left |
| A grant check fails during a read | `withheld` | The next write reports that the reader left |
| The reader takes every byte and keeps or drops the stream | The writer's result once the writer finishes, without another read | All writes completed |
| The reader drops the stream with bytes waiting or the writer sends more bytes after the reader leaves | `interrupted` | The next write reports that the reader left |
| The reader's module stops | Nothing further | The next write reports that the reader left |
| The reader cancels a pending read | The next read can continue | The writer can still wait for space |
| The writer cancels a waiting write | The reader gets the bytes already accepted | The writer can write again |
| The host refuses the call before it runs | No stream reaches the provider | The caller gets the refusal and the next write reports that the reader left |

When a plugin needs a grant, one check can read up to 1 MiB from
the grants file. Bytes gathered from many writes need only one check
if the reader takes them together. Reading one byte at a time can
require a check per byte.

### Queue a request

`Host::request` queues a call and returns an `Answer` future. The
`Source` determines which account pays and which caller chain the
receiver gets. The chain lists each module identity once, in the
order it first received the request.

| Source | Account | Chain | Can restart a module that has ended |
|---|---|---|---|
| `User` | Core | Receiver alone | Yes |
| `Core` | Core | Receiver alone | No |
| `Running(load)` | Core | Receiver alone | No |
| `Module` | Calling module | Incoming chain with the receiver added if new | No |

`Core` can start a module for the first time. `Running(load)` names one
run. It queues work only while that run is loading or running. The work
never reaches a later run.

A host function takes the calling module's ID and load number from
`State`. If A calls B and B calls A back, the chain still reads A, B.
When A then calls C, A pays and C gets A, B, C. Using the last module
in the chain would charge B. The host refuses requests and events from
a run that has already been replaced. The chain records who took part.
The contract router and `Host::publish` check grants. Direct calls to
`Host::request` make no permission check.

The host links [`argone:core/callers@0.1.0`](../sdk/argone-plugin/wit/core/core.wit)
for every module. Each delivery owns a handle to its chain. Pass it to
the guest or consume it with `State::take_caller`. The guest can keep
the handle or call `copy` to get a second handle to the same chain.
Dropping one leaves the other valid. Use `begin` to start a chain
with the guest's own identity.

Handles are local to a store. A full caller table makes a delivery return
`Busy` before the call runs. The receiver drops the refused call. A panic in that
cleanup ends the receiver as `Failed`. If the guest calls `begin` or
`copy` when the table is full, the module stops.

Use **async exports and async imports** for contract calls. A module
waiting for another module can then answer a call back from it. With
a synchronous import, the call back can wait until the first call
returns. If each call needs the other's answer, neither can finish.
While a module computes, a call back waits for it to yield or finish.

The core starts each delivery as a task in the receiver's store.
Canceling a call, stopping the caller or trapping in it ends the
caller's wait. The receiver can still complete the work. A caller
must account for this when deciding whether to retry a write.

An `Err` from the core's Rust call stops the receiver for every caller.
Return expected errors inside the answer. The contract router does this
even for a missing export. A queued contract call holds only host data.
Dropping it on refusal runs no module code, so a guest cannot panic
during this cleanup.

### Run a command

`Host::run_command` takes a module ID and a local command ID. An unknown
module or undeclared command returns `Unavailable` without starting
anything. For a declared command, the host sends a `Source::User` request
and passes the caller handle and command ID to the plugin's async `run`.
The host makes no permission check. The window does not offer commands yet.

- A plugin error arrives inside the answer. The host charges the full
  error length, replaces undrawable characters with spaces and returns
  one line of at most 1,024 bytes. The module keeps running.
- A panic or a mismatch in the parameter or result types interrupts
  the request and ends the module. The next user command can start it
  again. See the [sample plugin](sdk.md).

### Tabs and unsaved work

`Host::tabs` lists the open tabs. Keep the module ID, load number and
tab number together. A module can reuse a number after a restart.
`Host::close_tab` ignores a close for a previous run.

The host can ask about one tab or a list of modules about to stop.
The window does not make these calls yet.

1. Call `Host::prepare_change` with `Change::Tab` or `Change::Modules`.
   `None` means the module has no run or the tab belongs to an earlier
   run. Otherwise keep the `Asked` value and await the answer.
2. Treat **every error** as an unresponsive module. This includes an
   unreadable reply and `Unavailable` if the run ended before it could
   answer. An empty list means ready. A loaded module without the hook
   is ready at once, even when it is busy or a limit is full. The host
   queues the question for a module that is still loading or has the
   hook. A full limit then gives `Busy`, which also counts as unresponsive.
   A tab the module already closed in this run gives an empty list.
3. If the close goes ahead, call `Host::close_tab`. Tell modules that
   stay open how the change ended with `Host::finish_change`. Pass a
   reference to the `Asked` value and set `canceled` to `true` if the
   user canceled. If you get `Busy`, try again with the same value.
   If the run you asked has ended, you get `Unavailable` even if a new
   run has started. After a restart, ask the new run again.

The host charges the full reply before keeping the first 100 names.
`Unsaved::more` counts the rest. Titles and names use one line of plain
text. Each control, line-break or text-direction character becomes a
space. A line longer than 60 Unicode scalar values keeps the first 30,
an ellipsis and the last 29. See the [plugin example](sdk.md#tabs-and-unsaved-work).

## What a request costs

The host charges one account per caller across all receivers. The core
has its own account for commands and background work. The code making
the call supplies its size, including every string and list. The host
reserves those bytes before it starts the receiver. It adds the size
of the answer when the receiver replies. The permit comes back when
all these conditions hold.

- The receiver has finished all work the request started.
- A WebAssembly receiver has dropped its handles to the calls it made
  (`subtask.drop`). For a native receiver the host has dropped the
  future and the provider has dropped its hold.
- The caller has read or dropped the answer.
- Each stream has ended and its source and buffer are gone. Dropping
  the reader frees the buffer. A native source can still be working.

The host reserves 64 KiB per stream argument and per possible stream
answer before the provider runs. Each buffer counts toward the caller's
total and the workbench budget. The receiver's share counts only the
message. A stream itself costs 192 bytes, plus 64 for the result around
a stream answer. The host charges that message when the answer arrives,
so the caller can still get `answer-lost`.

If there is too little room for the buffers, the call returns `busy`
and nothing ran. If the request and buffers could never fit together,
it returns `too-large`. Even an error answer or a type mismatch keeps
the reservation until the host releases the request.

Work that continues after the answer still counts. A WebAssembly module that
keeps those handles can fill up and answer `Busy` even with nothing
running. If it never drops them, it stays full until it is stopped.

| Default allowance per caller | Requests | Bytes |
|---|---:|---:|
| All receivers together | 256 | 128 MiB |
| Any one receiver | 64 | 32 MiB |

For each request, the receiver's share counts the larger of the request
and its answer. The caller's total counts both. A 32 MiB request with a
32 MiB answer uses 32 MiB of the receiver's share and 64 MiB of the
caller's total. Two such exchanges with different receivers can fill
the caller's byte allowance. Other callers have their own limits.

A receiver has 512 places for requests and events together. A queued
request takes a place, as does an unread answer. Eight callers with
64 requests each can fill the receiver. A restart gives a caller no
extra allowance for work still running on other modules. A module that
uses more than eight handles per request can still reach the store's
handle limit.

## How the workbench shares memory

The default budgets are 512 MiB for requests, answers and their stream
buffers and 128 MiB for events. The host divides half of each budget
equally among its accounts and shares the rest. An account uses its
own part first.
The number of accounts stays fixed for the life of the workbench.
Each module file counts even when turned off. Requests have one extra
account for the core.

| Module files | Request accounts | Guaranteed bytes per request account, rounded |
|---:|---:|---:|
| 10 | 11 | 23.3 MiB |
| 50 | 51 | 5.0 MiB |
| 100 | 101 | 2.5 MiB |

One caller can hold at most 128 MiB, leaving room in the shared
256 MiB for another full account. Several callers together can use
all the shared bytes. For example, with 100 modules, three busy callers
can leave the core only its own 2.5 MiB. A command can finish a write
and still lose its answer. Check the result before trying again.

| Result | What happened | When to retry |
|---|---|---|
| `Busy` | Nothing ran. The caller reached its allowance, the receiver is full or other modules used up the shared half. | When space is available |
| `TooLarge` | Nothing ran. The request cannot fit on its own. | With less data |
| `Unavailable` | The receiver never started the request. | When it is available |
| `Interrupted` | The work may have made changes before the wait ended. | Check the effect first |
| `AnswerDropped` | The work produced an answer that did not fit. Other modules can cause this. When they have used up the shared half, an answer above the caller's own part is dropped although the work is done. | Do not repeat the work |

The two budgets cover up to 640 MiB of reported sizes. They exclude
request bookkeeping, the stores and data in transit before the host
knows its size. Each module can have one such copy of up to 64 MiB.
If 100 modules copy that much at once, the copies can add 6,400 MiB.

During a call between WebAssembly modules, Wasmtime keeps the sender's
arguments until the answer arrives. The host counts the request once and makes a
second copy for the receiver. It drops that copy before charging
the answer.

## Events

When linking a module, the host compares each contract import's short
name with the module's `events`. A match makes each function on that
interface [publish to subscribers](sdk.md#publish-and-receive-events).
At startup the host rejects an event import or subscription export if
any function takes a byte stream or returns a success value.

`Host::subscriptions` looks up available subscribers by the event's
[short contract name](manifest.md#contract-names), such as
`argone:text/saved@0.1`. The name must match the manifest exactly.
Each subscription starts with that module alone, even before it runs.
Listing subscribers does not check grants.

Run `Host::publish` off the UI thread because it can read the grants
file. Pass the publisher ID, load and caller chain from the store.
The host checks the run and event size first, then [checks grants](access.md).

1. The publisher must declare the event. The host adds the publisher
   to its caller chain if it is missing. Every module in the chain
   must have every capability listed under `requires` or `reveals`.
   If either check fails, `Host::publish` returns `NotAllowed` without
   starting any subscriber.
2. The host checks the same capabilities for each subscriber's own
   chain. It skips any subscriber that fails the check. For delivery,
   it adds the subscriber to the publisher's incoming chain.

| Default allowance per inbox | Events | Bytes |
|---|---:|---:|
| All publishers together | 512 | 32 MiB |
| Any one publisher | 64 | 4 MiB |

An event over 4 MiB gets `TooLarge` before anyone receives it.
For each subscriber that passes the check, the host reserves room in
its inbox before starting it. The host skips delivery if the inbox is full,
the event budget has no room or the receiver has no free places.
The others can still receive it. Publication succeeds, so sending it
again could deliver duplicates.

The closure `call` passed to `Host::publish` runs once per delivery on
the subscriber's thread. A panic in `call` ends that subscriber. A
`call` that always panics ends every subscriber it reaches.

### Deliver to a WebAssembly subscriber

1. The host copies the arguments only if it reserved at least one
   delivery. Each subscriber gets its own copy on its module thread.
2. The host looks up the exported function and compares parameter
   names, types and the result. If the function is missing or the
   signature differs, the host silently skips that delivery. The
   subscriber keeps running.
3. The host calls the matching function and discards its answer,
   including a refusal. A trap stops only that subscriber.

A subscriber starts events from one publisher in order. A later event
can finish while an earlier one waits. Events from different publishers
have no guaranteed order.

### Missed events

The flag passed to `call` tells it whether the subscriber missed events
before this delivery ran. A queued event can report a later publication
that the host skipped. WebAssembly subscribers cannot read the flag or
the publisher's ID yet. Read the current state on delivery.

If the caller table is full when an event arrives, the host sets the
flag. The next delivery that runs carries it. If the host skips the
last event and nothing else is queued, `call` gets the flag only
when another event arrives. A module that has ended gets no flag for
the time it was down.

A failed grant check sets no flag, even when the host could not read
the grants file. A subscriber can miss an event this way without
learning that it happened.

One publisher can exhaust the shared half of the event budget. For
example, send a 4 MiB event to 20 subscribers in a workbench with
101 modules. Starting with empty inboxes, 19 deliveries fit. If none
has finished, the twentieth misses the event. Events from other
publishers can also be skipped and marked missed until those deliveries
finish. A delivery that fits in an inbox's own part can still arrive.
The request budget stays separate.

## Activity and restart

`Host::activity` returns a reading for each loading or running module
in ID order. Modules can keep working during the readings.

- `oldest_unanswered` gives the age of the oldest request someone
  still waits for. The host measures it in ticks. An event or a
  canceled wait has no age.
- `waiting_for` names the modules that still owe this one an answer.
  A linked provider can appear here. It has no reading of its own
  and cannot be restarted.
  A module waiting on another can look unresponsive too.
- `unfinished` counts occupied places, including work after an answer.
  At the limit, `at_limit` is true and a command gets `Busy`, even
  when no request has an age.
- `computing` adds the time spent polling the module, including the
  current poll. It stops growing between polls. This elapsed time can
  include time waiting for a CPU. On Windows, system sleep can inflate
  a reading.
- `loading` stays true during compilation and startup. Restarting
  during compilation can compile the same file twice.

The shell (#23) can use these readings to offer Wait or Restart. The
host never restarts a slow module automatically. Call `Host::restart`
only when the user asks. **Restart loses unsaved work in the module.**
Until the window uses the [lifecycle hook](#tabs-and-unsaved-work)
([#108](https://github.com/wolfware-labs/argone/issues/108)), turning a
module off also stops it without asking about unsaved work.

## Computing time

Each engine has one ticker. It waits for work to start, then ticks
every 100 ms while it waits for that work to end. Overlapping
computations and unanswered deliveries share one channel. The last
one to finish closes the channel and wakes the ticker without a tick.
A queued delivery keeps the ticker running. An unread answer alone
does not.

Each tick advances the engine's epoch, which tells running WebAssembly
code to check its deadline. The host counts a tick only when the code
observes a new tick number. It never adds missed ticks. The count
resets when the module thread polls its work again and when a delivery
starts or finishes its call. Calling the core in a loop does not reset
the count.

At 50 observed ticks, about five seconds of continuous computation,
the host stops the module. This also applies during instantiation.
Waiting for an answer has no timeout. A module that yields repeatedly
can keep using a CPU core. Several calls resuming in one poll can
share the same count until one finishes or the thread polls again.

## Store limits and exit reports

Each module has its own Wasmtime store. The default limits have yet to
be measured against a real module.

| Resource | Limit |
|---|---:|
| Linear memories and tables together | 256 MiB, counting 16 bytes per table element |
| Linear memories | 16 |
| Tables | 64 |
| Instances | 256 |
| Component handles, including the startup thread | 4,096 |
| Table entries for streams, futures, tasks and threads in Wasmtime | 16,384 |
| Caller chains | 1,024 |
| Open tabs per module | 256 |
| Standard output and standard error together | 64 KiB per module |
| Data copied on a host call | 64 MiB |

Each stream or future takes three entries in Wasmtime's table. Some entries
need no handle in the module, so the table has its own limit and reaching it
ends the module.

The 256 MiB limit applies to each module. There is no total for all of them, so 100 modules can reach 25 GiB.
The totals for requests, answers and events limit only what the core holds for modules.

The copy limit is twice one receiver's share. Up to that limit, the
host refuses a request that does not fit or drops an answer that does
not fit. Copying more stops the module.

The [SDK's size check](sdk.md#check-the-size-before-sending) counts
64 bytes per value, including each container and each value inside it.
Add the UTF-8 bytes of every string. Omit the leading caller handle.
A byte stream and its final result count as three values. Split a
message over 32 MiB across calls. The [stream buffer](#what-a-request-costs)
counts separately.

The copy limit leaves room for a field name and a case name on the
same value. Each name can take up to 40 bytes. The host checks at
compile time that a Wasmtime value and both names fit in 128 bytes.

A request to grow a memory or table beyond the budget fails inside
the module. A trap ends only that module. Stopping a module raises
the epoch without advancing the tick number, so it costs other
modules no computing time. It can interrupt a WebAssembly loop.
It cannot interrupt compilation or a blocking native function.

If a thread cannot start, the requesting thread reports the failure.
Otherwise the module thread reports the outcome once after cleanup,
even if another run has replaced it. The first recorded cause decides
the report.

- `Stopped` means someone stopped the module or dropped the last
  host handle, even during loading. A later host panic still appears on
  standard error and leaves the report as `Stopped`. If a call itself
  drops the last host handle before it fails, the report is `Stopped`.
- `Overran` means the module reached its computing limit.
- `Exited(code)` means the module called WASI `exit` or `exit-with-code`.
  The first reports 0 for success or 1 for failure. The second reports
  the supplied code from 0 to 255. Even code 0 ends the module.
  Other modules keep running.
- `Failed` reports a load error, trap or host panic. A failed call
  records the error before waking its caller, so stopping the module
  in response leaves the report as `Failed`.

After cleaning up the module and before sending the report, the host
answers every caller still waiting. A request that never started gets
`Unavailable`. A request that started but produced no answer gets
`Interrupted`. This holds even if a host function panics during cleanup
or a caller's waker panics.

When a module ends, the host also drops the answers it was waiting
for, even if a host function panics during cleanup. Its pending waits
return `Interrupted`. Work still in progress on another module keeps
its permit until that work ends.

The error text starts with the cause. The host replaces control,
line-break and text-direction characters with spaces and limits the
text to 1,024 bytes. Forward the report to the window with artic's
`Dispatcher::post`.

See the [WASM host benchmarks](benchmarks.md#wasm-host) for the
operations covered by the benchmark harness.
