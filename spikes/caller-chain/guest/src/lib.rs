//! One component plays each module in the caller chain tests.

use std::cell::RefCell;

use argone::caller_chain::core as host;

wit_bindgen::generate!({
    path: "../wit",
    world: "module",
});

thread_local! {
    static KEPT: RefCell<Vec<Caller>> = const { RefCell::new(Vec::new()) };
}

struct GuestImpl;

impl Guest for GuestImpl {
    async fn run(caller: Caller, task: Task) {
        match task {
            Task::Read => host::read(&caller),
            Task::Keep => KEPT.with_borrow_mut(|kept| kept.push(caller)),
            Task::Claim => host::read(&host::begin()),
        }
    }

    async fn ask(caller: Caller, module: String, task: Task) -> Result<(), ()> {
        let result = host::call(&caller, module, task).await;
        host::read(&caller);
        result
    }

    async fn timer() {
        for caller in KEPT.take() {
            host::read(&caller);
        }
        host::read(&host::begin());
    }

    async fn kept() -> u32 {
        KEPT.with_borrow(|kept| kept.last().expect("no caller kept").handle())
    }

    async fn forge(handle: u32) {
        #[link(wasm_import_module = "argone:caller-chain/core")]
        unsafe extern "C" {
            #[link_name = "read"]
            fn read_number(handle: i32);
        }
        // SAFETY: This matches the generated read import's single i32.
        // The component checks the number before passing a handle to the
        // host. The test must never construct an invalid Rust Caller.
        unsafe { read_number(handle as i32) }
    }
}

export!(GuestImpl);
