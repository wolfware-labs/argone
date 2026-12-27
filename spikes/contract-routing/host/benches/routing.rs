//! Compare two direct calls to the same provider with a trip through both stores.

use contract_routing_host::Core;
use futures_executor::block_on;
use wasmtime::component::{Component, ComponentType, Lift, Linker, Resource, ResourceType, Val};
use wasmtime::{Result, Store};

#[path = "../../../../tools/bench/mod.rs"]
mod bench;

const GUEST: &str = env!("CONTRACT_ROUTING_GUEST");

#[derive(ComponentType, Lift)]
#[component(record)]
struct Note {
    id: u32,
    title: String,
    tags: Vec<String>,
}

#[derive(ComponentType, Lift, Debug)]
#[component(enum)]
#[repr(u8)]
#[expect(dead_code, reason = "only the guest constructs these cases")]
enum Refusal {
    #[component(name = "unavailable")]
    Unavailable,
    #[component(name = "different-type")]
    DifferentType,
    #[component(name = "unsupported-type")]
    UnsupportedType,
    #[component(name = "interrupted")]
    Interrupted,
}

#[derive(ComponentType, Lift)]
#[component(variant)]
enum FindError {
    #[component(name = "refused")]
    Refused(Refusal),
    #[component(name = "empty-prefix")]
    EmptyPrefix,
}

fn direct() -> Result<()> {
    let engine = Core::engine()?;
    let component = Component::from_binary(&engine, &std::fs::read(GUEST)?)?;
    let mut store = Store::new(&engine, ());
    let mut linker = Linker::<()>::new(&engine);
    linker.instance("argone:routing/core@0.1.0")?.resource(
        "caller",
        ResourceType::host::<()>(),
        |_, _| Ok(()),
    )?;
    linker.define_unknown_imports_as_traps(&component)?;
    let instance = block_on(linker.instantiate_async(&mut store, &component))?;
    let notes = instance
        .get_export_index(&mut store, None, "argone:routing/notes@0.1.0")
        .unwrap();
    let index = instance
        .get_export_index(&mut store, Some(&notes), "find")
        .unwrap();
    let find = instance.get_func(&mut store, index).unwrap();
    let typed = find.typed::<(Resource<()>, String), (Result<Vec<Note>, FindError>,)>(&store)?;

    bench::measure("routing.direct.typed", 1000, || {
        let args = (Resource::<()>::new_own(0), String::from("hundred"));
        let (result,) =
            block_on(store.run_concurrent(async |cx| typed.call_concurrent(cx, args).await))
                .unwrap()
                .unwrap();
        let notes = match result {
            Ok(notes) => notes,
            Err(FindError::Refused(reason)) => panic!("typed find refused: {reason:?}"),
            Err(FindError::EmptyPrefix) => panic!("empty prefix"),
        };
        assert_eq!(notes.len(), 100);
        assert_eq!(notes[99].id, 99);
        assert_eq!(notes[99].title, "note 99");
        assert_eq!(notes[99].tags, ["one", "two"]);
        notes
    })?;
    let last = Val::Record(vec![
        ("id".into(), Val::U32(99)),
        ("title".into(), Val::String("note 99".into())),
        (
            "tags".into(),
            Val::List(vec![Val::String("one".into()), Val::String("two".into())]),
        ),
    ]);
    bench::measure("routing.direct.dynamic", 1000, || {
        let caller = Resource::<()>::new_own(0)
            .try_into_resource_any(&mut store)
            .unwrap();
        let args = [Val::Resource(caller), Val::String("hundred".into())];
        let mut answer = [Val::Bool(false)];
        block_on(
            store.run_concurrent(async |cx| find.call_concurrent(cx, &args, &mut answer).await),
        )
        .unwrap()
        .unwrap();
        let [Val::Result(Ok(Some(value)))] = &answer else {
            panic!("dynamic find failed");
        };
        let Val::List(notes) = &**value else {
            panic!("expected a list");
        };
        assert_eq!(notes.len(), 100);
        assert_eq!(notes[99], last);
        answer
    })?;
    Ok(())
}

fn main() -> Result<()> {
    println!("Val occupies {} bytes", size_of::<Val>());
    direct()?;
    let core = Core::load(GUEST, GUEST)?;
    bench::measure("routing.find.100", 1000, || {
        let answer = core.scenario("hundred").unwrap();
        assert_eq!(answer, "100 notes");
        answer
    })?;
    bench::measure("routing.read.16MiB", 5, || {
        let answer = core.scenario("large").unwrap();
        assert_eq!(answer, "16777216 bytes, complete");
        answer
    })?;
    assert_eq!(core.calls(), 1005);
    Ok(())
}
