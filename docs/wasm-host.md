# WASM host

The [host](../crates/argone-core/src/host.rs) runs a WebAssembly
component on its own thread. That thread compiles the component,
creates its instance and runs requests. Requests can queue while the
module loads. The window never has to wait for loading or for a call
to finish.

The current entry point, `start`, takes a loader and a function that
supplies imports. It does not check the file's signature or module ID.
Only the imports supplied through the linker are available. A missing
import fails the load.

## Calls between modules

Use **async exports and async imports** for contract calls. A module
waiting for another module can then answer a call back from it. With
a synchronous import, the call back can wait until the first call
returns. If each call needs the other's answer, neither can finish.
While a module computes, a call back waits for it to yield or finish.

The core starts each delivery as a task in the receiver's store.
Canceling a call, stopping the caller or trapping in it ends the
caller's wait. The receiver can still complete the work. A caller
must account for this when deciding whether to retry a write.

An `Err` from a call stops the receiver for every caller. This includes
a missing export. Return expected errors inside the answer.

## What a request costs

Keep one `Permits` account per caller across all its receivers. The core
uses an account for its own requests too. Pass the size of the request
to `take`, including every string and list. When the receiver answers,
the host adds the answer's size to the permit. The caller gets the
permit back when all three conditions hold.

- The receiver has finished all work the request started.
- The module has dropped its handles to the calls it made (`subtask.drop`).
- The caller has read or dropped the answer.

Work that continues after the answer still counts. A module that
keeps those handles can fill up and answer `Busy` even with nothing
running. If it never drops them, it stays full until it is stopped.

| Default allowance per caller | Requests | Bytes |
|---|---:|---:|
| All receivers together | 256 | 128 MiB |
| Any one receiver | 64 | 32 MiB |

One silent receiver can use its share. Four can use the entire
allowance. Other callers have their own limits.

There is no byte limit across callers yet. The memory the core holds
for requests and unread answers can grow with the number of calling
modules. By default, each caller's account covers up to 128 MiB in
reported request and answer sizes. The core will limit the total
when it takes over module loading.

A receiver accepts up to 512 unfinished requests from all callers
together, including queued requests. Eight callers at 64 requests
each can fill it. A module that uses more than eight handles per
request can still reach the store's handle limit.

| Result | What the receiver did | When to retry |
|---|---|---|
| `Busy` | Nothing. The caller has used its allowance or the receiver is full. | When space is available |
| `TooLarge` | Nothing. The request cannot fit on its own. | With less data |
| `Unavailable` | The receiver never started the request. | When it is available |
| `Interrupted` | The receiver started work and may have changed something. | Check the effect first |
| `AnswerDropped` | The receiver answered, but the answer did not fit. It may still be working. | Do not repeat the work |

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
| Data copied on a host call | 64 MiB |

The copy limit is twice one receiver's share. Up to that limit, the
host refuses a request that does not fit or drops an answer that does
not fit. Copying more stops the module. A list also costs its elements'
size in the host, on top of their text. Split large transfers across
calls.

A request to grow a memory or table beyond the budget fails inside
the module. A trap ends only that module. Stopping a module raises
the epoch without advancing the tick number, so it costs other
modules no computing time. It can interrupt a WebAssembly loop.
It cannot interrupt compilation or a blocking native function.

If the thread cannot start, `start` returns an error without a report.
Otherwise the module thread reports the outcome once, after cleanup.
The first cause recorded decides the report.

- `Stopped` means someone stopped the module or dropped its handle,
  even while it was loading. A later host panic still appears on
  standard error and leaves the report as `Stopped`. If a call itself
  drops the last handle before it fails, the report is `Stopped`.
- `Overran` means the module reached its computing limit.
- `Failed` reports a load error, trap or host panic. A failed call
  records the error before waking its caller, so stopping the module
  in response leaves the report as `Failed`.

After cleaning up the module and before sending the report, the host
answers every caller still waiting. A request that never started gets
`Unavailable`. A request that started but produced no answer gets
`Interrupted`. This holds even if a host function panics during cleanup
or a caller's waker panics.

If a host function panics during cleanup, the module can lose answers
from other modules that it had not yet read. Those answers still
count against the ended module's allowance and take up places in the
other modules until Argone restarts. No host function does this today.

The error text starts with the cause. The host replaces control,
line-break and text-direction characters with spaces and limits the
text to 1,024 bytes. Forward the report to the window with artic's
`Dispatcher::post`.

See the [WASM host benchmarks](benchmarks.md#wasm-host) for the
operations covered by the benchmark harness.
