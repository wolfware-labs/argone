//! Set workbench and module limits.

/// Limits for each module and for the workbench. Sizes are in bytes.
/// The defaults have not yet been measured against a real module.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Maximum size of one module file.
    pub file: u64,
    /// Newest bytes of standard output and standard error to keep per module.
    pub log: usize,
    /// Combined budget for linear memories and tables.
    pub memory: usize,
    /// Maximum observed ticks of continuous computation. One tick is 100 ms.
    pub ticks: u64,
    /// Maximum number of component handles in the store.
    pub handles: usize,
    /// Maximum entries for streams, futures, tasks and threads in Wasmtime's table.
    pub async_entries: usize,
    /// Maximum caller chains held by one module.
    pub callers: usize,
    /// Maximum open tabs per module.
    pub tabs: usize,
    /// Maximum unfinished requests to this receiver, including queued requests.
    pub unfinished: usize,
    /// Requests and answers for each caller, including the core.
    pub requests: Allowance,
    /// Bytes for requests and answers across the workbench, including 64 KiB per open stream.
    pub total_bytes: usize,
    /// Events held by each subscriber, counted by publisher.
    pub events: Allowance,
    /// Bytes for events across the whole workbench.
    pub total_event_bytes: usize,
}

/// What one account can hold, across all its peers and with each peer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Allowance {
    /// Maximum number of outstanding requests or events.
    pub requests: usize,
    /// Maximum outstanding requests or events with one peer.
    pub requests_per_peer: usize,
    /// Total bytes for events or for requests plus their answers and 64 KiB per open stream.
    pub bytes: usize,
    /// Bytes with one peer. Count each event or the larger of each request and its answer.
    /// Excludes the 64 KiB buffer for each open stream.
    pub bytes_per_peer: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            file: 64 << 20,
            log: 64 << 10,
            memory: 256 << 20,
            ticks: 50,
            handles: 4096,
            async_entries: 16_384,
            callers: 1024,
            tabs: 256,
            unfinished: 512,
            total_bytes: 512 << 20,
            total_event_bytes: 128 << 20,
            events: Allowance {
                requests: 512,
                requests_per_peer: 64,
                bytes: 32 << 20,
                bytes_per_peer: 4 << 20,
            },
            requests: Allowance {
                requests: 256,
                requests_per_peer: 64,
                bytes: 128 << 20,
                bytes_per_peer: argone_abi::MESSAGE_BYTES,
            },
        }
    }
}
