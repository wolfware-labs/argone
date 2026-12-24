//! Measure the built-in declarations and a larger catalog of text settings.

use std::hint::black_box;
use std::io;

use argone_policy::settings::{
    Declarations, Effect, Kind, Layers, Setting, Value, built_in, resolve,
};
use argone_policy::store::{MAX_UNTRUSTED_BYTES, read};
use toml_edit::{Table, value};

#[path = "../../../tools/bench/mod.rs"]
mod bench;

fn main() -> io::Result<()> {
    let empty = Table::new();
    let project = read(
        b"editor.undo-limit-mib = 64".as_slice(),
        MAX_UNTRUSTED_BYTES,
    )?;
    let layers = Layers {
        workbench: &empty,
        approved: &empty,
        yours: &empty,
        project: project.as_table(),
        trusted: false,
    };
    let declare = |batch| {
        let mut declarations = Declarations::default();
        declarations.add(black_box(batch)).expect("distinct keys");
        declarations
    };
    let current = || resolve(black_box(&declare(built_in())), black_box(&layers));
    assert_eq!(current()["editor.undo-limit-mib"], Value::Limit(64));
    bench::measure("settings.resolve.built_in", 100_000, current)?;

    let mut settings = Vec::new();
    let mut workbench = Table::new();
    let mut yours = Table::new();
    let mut project = Table::new();
    for i in 0..1000 {
        let key = format!("key{i}");
        workbench.insert(&key, value("workbench"));
        yours.insert(&key, value("yours"));
        project.insert(&key, value("project"));
        settings.push(Setting {
            key,
            kind: Kind::Text {
                default: "default".into(),
            },
            effect: Effect::Ordinary,
            workbench: true,
            project: true,
        });
    }
    let layers = Layers {
        workbench: &workbench,
        approved: &empty,
        yours: &yours,
        project: &project,
        trusted: true,
    };
    let mut batches = vec![settings.clone(); 100].into_iter();
    let declarations = declare(settings);
    let many = || resolve(black_box(&declarations), black_box(&layers));
    let result = many();
    assert_eq!(result.len(), 1000);
    let expected = Value::Text("project".into());
    assert!(result.values().all(|v| *v == expected));
    bench::measure("settings.declare.1000", 100, || {
        declare(batches.next().expect("one batch per declaration"))
    })?;
    bench::measure("settings.resolve.1000", 1000, many)
}
