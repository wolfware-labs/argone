use argone_core::host::{Ended, Module, Refused, State, engine, start};
use futures_executor::block_on;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;
use wasmtime::Result;
use wasmtime::component::{Component, Linker};

pub const WAIT: Duration = Duration::from_secs(60);

pub fn wait<T: Send + 'static>(answer: impl Future<Output = T> + Send + 'static) -> T {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || send.send(block_on(answer)).unwrap());
    receive.recv_timeout(WAIT).unwrap()
}

pub fn module(
    text: &str,
    link: impl FnOnce(&mut Linker<State>) -> Result<()> + Send + 'static,
) -> (Module, Receiver<Ended>) {
    let bytes = wat::parse_str(text).unwrap();
    let (send, reports) = mpsc::channel();
    let module = start(
        &engine().unwrap(),
        Default::default(),
        move |engine| Component::from_binary(engine, &bytes),
        link,
        move |end| {
            let _ = send.send(end);
        },
    );
    (module, reports)
}

pub fn ping(module: &Module) -> impl Future<Output = Result<u32, Refused>> + Send + 'static {
    module.request(
        argone_core::host::Permit,
        Box::new(|accessor, instance| {
            Box::pin(async move {
                let ping = accessor.with(|cx| instance.get_typed_func::<(), (u32,)>(cx, "ping"))?;
                let (result,) = ping.call_concurrent(accessor, ()).await?;
                Ok((result, 4))
            })
        }),
    )
}

pub const PING: &str = r#"(component
    (core module $m (func (export "ping") (result i32) i32.const 42))
    (core instance $i (instantiate $m))
    (func (export "ping") (result u32) (canon lift (core func $i "ping"))))"#;
