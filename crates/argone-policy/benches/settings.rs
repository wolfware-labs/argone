//! Measure the built-in declarations and a catalog with all four kinds of settings.

use std::collections::BTreeMap;
use std::hint::black_box;
use std::io;

use argone_policy::module::{Identity, Owner};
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
    let editor = Identity::new("editor".parse().unwrap(), Owner::Argone).unwrap();
    let plugin = Identity::new("dev.example".parse().unwrap(), Owner::Content([1; 32])).unwrap();
    let declare = |module: &Identity, batch| {
        let mut declarations = Declarations::default();
        declarations
            .add(black_box(module), black_box(batch))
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
        readable: false,
    };
    let limit = || {
        Setting::limit("key".into(), black_box(3), black_box(1..=10), policy)
            .expect("default in range")
    };
    let text =
        |key| Setting::text(key, "default".into(), black_box(policy)).expect("ordinary text");
    let shared = Policy {
        readable: true,
        effect: Effect::Access,
        ..policy
    };
    let switch = |key| Setting::switch(key, black_box(false), shared).unwrap();
    let choice = |key| {
        Setting::choice(
            key,
            black_box("warm".into()),
            vec!["warm".into(), "dry".into()],
            shared,
        )
        .unwrap()
    };
    let sample = declare(
        &editor,
        vec![
            limit(),
            text("color".into()),
            switch("enabled".into()),
            choice("tone".into()),
        ],
    );
    let defaults = resolve(&sample, &layers);
    assert_eq!(defaults["editor.key"], Value::Limit(3));
    assert_eq!(defaults["editor.color"], Value::Text("default".into()));
    assert_eq!(defaults["editor.enabled"], Value::Switch(false));
    assert_eq!(defaults["editor.tone"], Value::Text("warm".into()));
    bench::measure("settings.construct.limit", 100_000, limit)?;
    bench::measure("settings.construct.text", 100_000, || text("key".into()))?;
    bench::measure("settings.construct.switch", 100_000, || {
        switch("key".into())
    })?;
    bench::measure("settings.construct.choice", 100_000, || {
        choice("key".into())
    })?;
    let can_read = || {
        let check = |reader, key| black_box(&sample).can_read(black_box(reader), black_box(key));
        [
            check(&editor, "editor.key"),
            check(&plugin, "editor.enabled"),
            check(&plugin, "editor.key"),
            check(&editor, "editor.unknown"),
        ]
    };
    assert_eq!(can_read(), [true, true, false, false]);
    bench::measure("settings.can_read", 100_000, can_read)?;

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
            Setting::choice(
                "key".into(),
                "a".into(),
                vec!["a".into(), "a".into()],
                policy,
            ),
            Setting::choice("key".into(), "a".into(), vec!["1".into()], policy),
            Setting::choice("key".into(), "a".into(), vec![], policy),
        ]
        .map(|result| result.expect_err("invalid setting").to_string())
    };
    assert!(rejected().iter().all(|message| message.contains("key")));
    bench::measure("settings.construct.rejected", 100_000, rejected)?;

    let mut settings = Vec::new();
    let mut expected = BTreeMap::new();
    let layer = |values| {
        let mut layer = Table::new();
        layer.insert("editor", Item::Table(values));
        layer
    };
    let mut project = Table::new();
    let mut workbench = Table::new();
    let mut approved = Table::new();
    for i in 0..1000 {
        let key = format!("key{i}");
        let full = format!("editor.{key}");
        let accepted = i % 8 < 4;
        let (setting, output) = match i % 4 {
            0 => {
                project.insert(&key, value(5));
                (
                    Setting::limit(key, 3, 1..=10, inert).unwrap(),
                    Value::Limit(5),
                )
            }
            1 => {
                project.insert(&key, value("project"));
                (text(key), Value::Text("project".into()))
            }
            2 => {
                workbench.insert(&key, value(true));
                approved.insert(&key, value(accepted));
                (switch(key), Value::Switch(accepted))
            }
            _ => {
                workbench.insert(&key, value(if accepted { "dry" } else { "unknown" }));
                approved.insert(&key, value("dry"));
                let tone = if accepted { "dry" } else { "warm" };
                (choice(key), Value::Text(tone.into()))
            }
        };
        settings.push(setting);
        expected.insert(full, output);
    }
    let layers = Layers {
        workbench: &layer(workbench),
        approved: &layer(approved),
        yours: &empty,
        project: &layer(project),
        trusted: true,
    };
    for (row, module) in [
        ("settings.declare.1000", &editor),
        ("settings.declare.plugin.1000", &plugin),
    ] {
        let check = declare(module, settings.clone());
        assert!(check.can_read(module, &format!("{}.key999", module.id())));
        let mut batches = vec![settings.clone(); 100].into_iter();
        bench::measure(row, 100, || {
            declare(module, batches.next().expect("one batch per declaration"))
        })?;
    }
    let declarations = declare(&editor, settings);
    let many = || resolve(black_box(&declarations), black_box(&layers));
    assert_eq!(many(), expected);
    bench::measure("settings.resolve.1000", 1000, many)
}
