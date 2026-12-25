//! Measure the built-in declarations and a larger catalog of text settings.

use std::hint::black_box;
use std::io;

use argone_policy::settings::{
    Declarations, Effect, Layers, Policy, Setting, Value, built_in, resolve,
};
use argone_policy::store::{MAX_UNTRUSTED_BYTES, read};
use toml_edit::{Item, Table, value};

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
    let editor = "editor".parse().unwrap();
    let declare = |batch| {
        let mut declarations = Declarations::default();
        declarations
            .add(black_box(&editor), black_box(batch))
            .expect("distinct keys");
        declarations
    };
    let current = || resolve(black_box(&built_in()), black_box(&layers));
    assert_eq!(current()["editor.undo-limit-mib"], Value::Limit(64));
    bench::measure("settings.resolve.built_in", 100_000, current)?;

    let policy = Policy {
        effect: Effect::Ordinary,
        workbench: true,
        project: true,
    };
    let limit = || {
        Setting::limit("key".into(), black_box(3), black_box(1..=10), policy)
            .expect("default in range")
    };
    let text =
        |key| Setting::text(key, "default".into(), black_box(policy)).expect("ordinary text");
    let defaults = resolve(&declare(vec![limit(), text("color".into())]), &layers);
    assert_eq!(defaults["editor.key"], Value::Limit(3));
    assert_eq!(defaults["editor.color"], Value::Text("default".into()));
    bench::measure("settings.construct.limit", 100_000, limit)?;
    bench::measure("settings.construct.text", 100_000, || text("key".into()))?;

    let inert = Policy {
        effect: Effect::Inert,
        ..policy
    };
    let rejected = || {
        [
            Setting::limit("other.key".into(), 3, 1..=10, policy),
            Setting::limit("key".into(), 3, black_box(4)..=2, policy),
            Setting::limit("key".into(), black_box(11), 1..=10, policy),
            Setting::text("key".into(), "default".into(), black_box(inert)),
        ]
        .map(|result| result.expect_err("invalid setting").to_string())
    };
    assert!(rejected().iter().all(|message| message.contains("key")));
    bench::measure("settings.construct.rejected", 100_000, rejected)?;

    let mut settings = Vec::new();
    let layer = |values| {
        let mut layer = Table::new();
        layer.insert("editor", Item::Table(values));
        layer
    };
    let mut workbench = Table::new();
    let mut yours = Table::new();
    let mut project = Table::new();
    for i in 0..1000 {
        let key = format!("key{i}");
        workbench.insert(&key, value("workbench"));
        yours.insert(&key, value("yours"));
        project.insert(&key, value("project"));
        settings.push(text(key));
    }
    let layers = Layers {
        workbench: &layer(workbench),
        approved: &empty,
        yours: &layer(yours),
        project: &layer(project),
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
