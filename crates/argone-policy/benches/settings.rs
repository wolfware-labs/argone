//! Measure the built-in declarations and a larger catalog of text settings.

use std::hint::black_box;
use std::io;
use std::sync::LazyLock;

use argone_policy::settings::{Effect, Kind, Layers, Setting, Value, built_in, resolve};
use argone_policy::store::read;
use toml_edit::{Table, value};

#[path = "../../../tools/bench/mod.rs"]
mod bench;

fn main() -> io::Result<()> {
    let empty = Table::new();
    let project = read(b"editor.undo-limit-mib = 64".as_slice())?;
    let layers = Layers {
        workbench: &empty,
        approved: &empty,
        yours: &empty,
        project: project.as_table(),
        trusted: false,
    };
    let current = || resolve(black_box(&built_in()), black_box(&layers));
    assert_eq!(current()["editor.undo-limit-mib"], Value::Limit(64));
    bench::measure("settings.resolve.built_in", 100_000, current)?;

    static KEYS: LazyLock<Vec<String>> =
        LazyLock::new(|| (0..1000).map(|i| format!("key{i}")).collect());
    let mut settings = Vec::new();
    let mut workbench = Table::new();
    let mut yours = Table::new();
    let mut project = Table::new();
    for key in KEYS.iter() {
        settings.push(Setting {
            key,
            kind: Kind::Text {
                default: "default".into(),
            },
            effect: Effect::Ordinary,
            workbench: true,
            project: true,
        });
        workbench.insert(key, value("workbench"));
        yours.insert(key, value("yours"));
        project.insert(key, value("project"));
    }
    let layers = Layers {
        workbench: &workbench,
        approved: &empty,
        yours: &yours,
        project: &project,
        trusted: true,
    };
    let many = || resolve(black_box(&settings), black_box(&layers));
    let result = many();
    assert_eq!(result.len(), 1000);
    let expected = Value::Text("project".into());
    assert!(result.values().all(|v| *v == expected));
    bench::measure("settings.resolve.1000", 1000, many)
}
