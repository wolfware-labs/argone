//! Run two components on separate threads, each with its own store.

use std::fs;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use futures_channel::{mpsc as queue, oneshot};
use futures_executor::block_on;
use wasmtime::component::{Component, Linker, Resource, ResourceTable, ResourceType};
use wasmtime::{Config, Engine, Error, Result, Store};

mod native;
mod route;
mod stream;

const CORE: &str = "argone:routing/core@0.1.0";
const DEADLINE: Duration = Duration::from_secs(30);

#[derive(Clone)]
struct Caller(Vec<&'static str>);
impl abi::Caller for Caller {}

#[derive(Clone, Copy)]
struct Document(u64);

struct State {
    id: &'static str,
    handles: ResourceTable,
    grants: Arc<Mutex<Vec<&'static str>>>,
    stats: Arc<Stats>,
    stream_event: mpsc::SyncSender<StreamEvent>,
}

#[derive(Default)]
struct Stats {
    copied_chains: Mutex<Vec<Vec<&'static str>>>,
    documents: Mutex<Vec<u64>>,
    in_flight: AtomicUsize,
    peak_in_flight: AtomicUsize,
    request_bytes: AtomicU64,
    calls: AtomicUsize,
}

enum StreamEvent {
    Full,
    Closed,
}

enum Request {
    Scenario(String, mpsc::Sender<Result<String>>),
    Call(route::Call, oneshot::Sender<route::Transfer>),
    Stop(mpsc::Sender<()>),
    Handles(mpsc::Sender<usize>),
}

pub struct Module {
    send: queue::UnboundedSender<Request>,
    grants: Arc<Mutex<Vec<&'static str>>>,
    stats: Arc<Stats>,
    events: mpsc::Receiver<StreamEvent>,
    exports: route::Exports,
}

impl Module {
    fn start(
        engine: &Engine,
        component: &Component,
        id: &'static str,
        provider: route::Provider<'_>,
    ) -> Result<Self> {
        let shapes = Arc::new(stream::Shapes::new(engine)?);
        route::check(engine, component, &shapes)?;
        let mut linker = Linker::<State>::new(engine);
        let mut core = linker.instance(CORE)?;
        core.resource("caller", ResourceType::host::<Caller>(), |mut cx, rep| {
            cx.data_mut()
                .handles
                .delete(Resource::<Caller>::new_own(rep))?;
            Ok(())
        })?;
        core.resource(
            "document",
            ResourceType::host::<Document>(),
            |mut cx, rep| {
                cx.data_mut()
                    .handles
                    .delete(Resource::<Document>::new_own(rep))?;
                Ok(())
            },
        )?;
        core.func_wrap("begin", |mut cx, ()| {
            let state = cx.data_mut();
            Ok((state.handles.push(Caller(vec![state.id]))?,))
        })?;
        core.func_wrap("test-document", |mut cx, ()| {
            Ok((cx.data_mut().handles.push(Document(73))?,))
        })?;
        core.func_wrap(
            "[method]caller.copy",
            |mut cx, (key,): (Resource<Caller>,)| {
                let state = cx.data_mut();
                let caller = state.handles.get(&key)?.clone();
                let copy = state.handles.push(caller)?;
                let chain = state.handles.get(&copy)?.0.clone();
                state.stats.copied_chains.lock().unwrap().push(chain);
                Ok((copy,))
            },
        )?;
        route::link(&mut linker, engine, component, provider, shapes)?;
        linker.define_unknown_imports_as_traps(component)?;
        let stats = Arc::new(Stats::default());
        let grants = Arc::new(Mutex::new(vec!["sender", "provider"]));
        let (stream_event, events) = mpsc::sync_channel(2);
        let state = State {
            id,
            handles: ResourceTable::new(),
            grants: Arc::clone(&grants),
            stats: Arc::clone(&stats),
            stream_event,
        };
        let mut store = Store::new(engine, state);
        let instance = block_on(linker.instantiate_async(&mut store, component))?;
        let exports = route::exports(&mut store, instance, component, engine)?;
        let scenario = instance.get_typed_func::<(String,), (String,)>(&mut store, "scenario")?;
        let (send, mut receive) = queue::unbounded();
        thread::spawn(move || {
            while let Ok(Ok(request)) =
                block_on(store.run_concurrent(async |_| receive.recv().await))
            {
                match request {
                    Request::Scenario(name, reply) => {
                        let result = block_on(store.run_concurrent(async |cx| {
                            let (text,) = scenario.call_concurrent(cx, (name,)).await?;
                            Ok(text)
                        }))
                        .and_then(|r| r);
                        if result.is_err() {
                            drop(receive);
                            let _ = reply.send(result);
                            break;
                        }
                        let _ = reply.send(result);
                    }
                    Request::Call(call, reply) => {
                        let Ok(answer) = call.deliver(&mut store) else {
                            drop(receive);
                            break;
                        };
                        let _ = reply.send(answer);
                    }
                    Request::Handles(reply) => {
                        let _ = reply.send(store.data().handles.len());
                    }
                    Request::Stop(reply) => {
                        drop(receive);
                        drop(store);
                        let _ = reply.send(());
                        return;
                    }
                }
            }
        });
        Ok(Self {
            send,
            grants,
            stats,
            events,
            exports,
        })
    }

    pub fn set_grants(&self, modules: &[&'static str]) {
        *self.grants.lock().unwrap() = modules.to_vec();
    }

    pub fn calls(&self) -> usize {
        self.stats.calls.load(Ordering::Relaxed)
    }

    pub fn request_bytes(&self) -> u64 {
        self.stats.request_bytes.load(Ordering::Relaxed)
    }

    pub fn scenario(&self, name: &str) -> Result<String> {
        let (send, receive) = mpsc::channel();
        self.send
            .unbounded_send(Request::Scenario(name.to_owned(), send))
            .map_err(|_| Error::msg("module stopped"))?;
        receive.recv_timeout(DEADLINE)?
    }

    fn handles(&self) -> Result<usize> {
        let (send, receive) = mpsc::channel();
        self.send
            .unbounded_send(Request::Handles(send))
            .map_err(|_| Error::msg("module stopped"))?;
        Ok(receive.recv_timeout(DEADLINE)?)
    }

    fn stop(&self) -> Result<()> {
        let (send, receive) = mpsc::channel();
        self.send
            .unbounded_send(Request::Stop(send))
            .map_err(|_| Error::msg("module already stopped"))?;
        Ok(receive.recv_timeout(DEADLINE)?)
    }
}

/// The experiment uses one sender and one provider.
pub struct Core {
    sender: Module,
    provider: Module,
}

impl Core {
    pub fn engine() -> Result<Engine> {
        let mut config = Config::new();
        config
            .wasm_component_model(true)
            .wasm_component_model_async(true)
            .concurrency_support(true);
        Engine::new(&config)
    }

    pub fn native(sender: &str) -> Result<Module> {
        let engine = Self::engine()?;
        let source = Component::from_binary(&engine, &fs::read(sender)?)?;
        Module::start(
            &engine,
            &source,
            "sender",
            route::Provider::Native(&native::Notes),
        )
    }

    pub fn load(sender: &str, provider: &str) -> Result<Self> {
        let engine = Self::engine()?;
        let source = Component::from_binary(&engine, &fs::read(sender)?)?;
        let target = if sender == provider {
            source.clone()
        } else {
            Component::from_binary(&engine, &fs::read(provider)?)?
        };
        let provider = Module::start(&engine, &target, "provider", route::Provider::None)?;
        let sender = Module::start(&engine, &source, "sender", route::Provider::Wasm(&provider))?;
        Ok(Self { sender, provider })
    }

    pub fn scenario(&self, name: &str) -> Result<String> {
        self.sender.scenario(name)
    }

    pub fn sender(&self) -> &Module {
        &self.sender
    }

    pub fn calls(&self) -> usize {
        self.provider.calls()
    }

    pub fn handle_counts(&self) -> Result<(usize, usize)> {
        Ok((self.sender.handles()?, self.provider.handles()?))
    }

    pub fn copied_chains(&self) -> Vec<Vec<&'static str>> {
        self.provider.stats.copied_chains.lock().unwrap().clone()
    }

    pub fn documents(&self) -> Vec<u64> {
        self.provider.stats.documents.lock().unwrap().clone()
    }

    pub fn peak_in_flight(&self) -> usize {
        self.provider.stats.peak_in_flight.load(Ordering::Relaxed)
    }

    pub fn wait_for_full_buffer(&self) -> Result<usize> {
        match self.provider.events.recv_timeout(DEADLINE)? {
            StreamEvent::Full => Ok(self.peak_in_flight()),
            StreamEvent::Closed => Err(Error::msg("reader stopped before the buffer filled")),
        }
    }

    pub fn wait_for_reader_drop(&self) -> Result<()> {
        match self.provider.events.recv_timeout(DEADLINE)? {
            StreamEvent::Closed => Ok(()),
            StreamEvent::Full => Err(Error::msg("expected the reader to stop")),
        }
    }

    pub fn stop_sender(&self) -> Result<()> {
        self.sender.stop()
    }

    pub fn stop_provider(&self) -> Result<()> {
        self.provider.stop()
    }

    pub fn provider_scenario(&self, name: &str) -> Result<String> {
        self.provider.scenario(name)
    }
}
