//! Resolve the declared keys of the current workbench, user and project.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, ErrorKind};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use argone_policy::settings::{
    DeclarationError, Declarations, Effect, Kind, Layers, Setting, Value, built_in, resolve,
};
use argone_policy::store::{MAX_UNTRUSTED_BYTES, Store, read};
use toml_edit::{Table, value};

const UNDO: &str = "editor.undo-limit-mib";

fn table(text: &str) -> Table {
    read(text.as_bytes(), MAX_UNTRUSTED_BYTES)
        .unwrap()
        .into_table()
}

fn undo(workbench: &str, yours: &str, project: &str) -> Value {
    let layers = Layers {
        workbench: &table(workbench),
        approved: &Table::new(),
        yours: &table(yours),
        project: &table(project),
        trusted: false,
    };
    resolve(&declarations(built_in()), &layers)
        .remove(UNDO)
        .unwrap()
}

#[test]
fn later_layers_win() {
    for workbench in ["", "editor.undo-limit-mib = 32"] {
        for yours in ["", "editor.undo-limit-mib = 64"] {
            for project in ["", "editor.undo-limit-mib = 128"] {
                let expected = if !project.is_empty() {
                    128
                } else if !yours.is_empty() {
                    64
                } else if !workbench.is_empty() {
                    32
                } else {
                    16
                };
                assert_eq!(undo(workbench, yours, project), Value::Limit(expected));
            }
        }
    }
}

#[test]
fn limits_stay_in_their_range() {
    for (number, expected) in [
        (i64::MIN, 1),
        (-1, 1),
        (0, 1),
        (1, 1),
        (2, 2),
        (255, 255),
        (256, 256),
        (257, 256),
        (i64::MAX, 256),
    ] {
        let input = format!("{UNDO} = {number}");
        let limit = Value::Limit(expected);
        assert_eq!(undo(&input, "", ""), limit);
        assert_eq!(undo("", &input, ""), limit);
        assert_eq!(undo("", "editor.undo-limit-mib = 64", &input), limit);
    }
}

#[test]
fn reads_every_spelling() {
    for input in [
        "[editor]\nundo-limit-mib = 64",
        "editor.undo-limit-mib = 64",
        "editor = { undo-limit-mib = 64 }",
        "'editor'.'undo-limit-mib' = 64",
        "editor.undo-limit-mib = 0x40",
        "editor.undo-limit-mib = 6_4",
        "\u{feff}editor.undo-limit-mib = 64",
    ] {
        assert_eq!(undo("", "", input), Value::Limit(64), "{input}");
    }
}

#[test]
fn skips_values_it_cannot_use() {
    for input in [
        "editor.undo-limit-mib = 64.0",
        "editor.undo-limit-mib = '64'",
        "editor = 3",
        "[[editor]]\nundo-limit-mib = 64",
        "Editor.undo-limit-mib = 64",
        "'editor.undo-limit-mib' = 64",
    ] {
        assert_eq!(
            undo("", "editor.undo-limit-mib = 32", input),
            Value::Limit(32),
            "{input}"
        );
    }
    for invalid in [
        "editor.undo-limit-mib = 2\neditor.undo-limit-mib = 1",
        "editor.undo-limit-mib = 9223372036854775808",
    ] {
        assert_eq!(
            read(invalid.as_bytes(), MAX_UNTRUSTED_BYTES)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
    }
}

fn text_setting(effect: Effect) -> Setting {
    Setting {
        key: "key".into(),
        kind: Kind::Text {
            default: "default".into(),
        },
        effect,
        workbench: true,
        project: true,
    }
}

fn limit_setting(effect: Effect) -> Setting {
    Setting {
        key: "key".into(),
        kind: Kind::Limit {
            default: 3,
            min: 1,
            max: 10,
        },
        effect,
        workbench: true,
        project: true,
    }
}

fn declarations(batch: Vec<Setting>) -> Declarations {
    let mut declarations = Declarations::default();
    declarations.add(batch).unwrap();
    declarations
}

#[test]
fn refuses_inert_text() {
    let empty = Table::new();
    let layers = Layers {
        workbench: &empty,
        approved: &empty,
        yours: &empty,
        project: &empty,
        trusted: false,
    };
    for (project, workbench) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut declared = Declarations::default();
        let color = Setting {
            key: "color".into(),
            ..text_setting(Effect::Ordinary)
        };
        let key = Setting {
            project,
            workbench,
            ..text_setting(Effect::Inert)
        };
        let error = declared.add(vec![color, key]).unwrap_err();
        assert_eq!(error, DeclarationError::InertText("key".into()));
        assert!(error.to_string().contains(r#""key""#));
        assert!(resolve(&declared, &layers).is_empty());
    }
}

#[test]
fn refuses_a_repeated_key_across_batches_in_either_order() {
    let empty = Table::new();
    let layers = Layers {
        workbench: &empty,
        approved: &empty,
        yours: &empty,
        project: &table("key = 'project'"),
        trusted: true,
    };
    for (first, second, expected) in [
        (Effect::Ordinary, Effect::Access, "project"),
        (Effect::Access, Effect::Ordinary, "default"),
    ] {
        let mut declared = declarations(vec![text_setting(first)]);
        let error = declared.add(vec![text_setting(second)]).unwrap_err();
        assert_eq!(error, DeclarationError::RepeatedKey("key".into()));
        assert_eq!(
            resolve(&declared, &layers)["key"],
            Value::Text(expected.into())
        );
    }
}

#[test]
fn refuses_a_repeated_key_in_one_batch() {
    let mut declared = Declarations::default();
    let setting = text_setting(Effect::Ordinary);
    let error = declared
        .add(vec![setting.clone(), setting.clone()])
        .unwrap_err();
    assert_eq!(error, DeclarationError::RepeatedKey("key".into()));
    assert!(error.to_string().contains(r#""key""#));
    declared.add(vec![setting]).unwrap();
}

#[test]
fn refuses_the_whole_batch_on_a_repeated_key() {
    let mut declared = declarations(vec![text_setting(Effect::Ordinary)]);
    let new = Setting {
        key: "color".into(),
        ..text_setting(Effect::Ordinary)
    };
    let error = declared
        .add(vec![new, text_setting(Effect::Ordinary)])
        .unwrap_err();
    assert_eq!(error, DeclarationError::RepeatedKey("key".into()));

    let empty = Table::new();
    let layers = Layers {
        workbench: &empty,
        approved: &empty,
        yours: &empty,
        project: &empty,
        trusted: false,
    };
    let result = resolve(&declared, &layers);
    assert!(!result.contains_key("color"));
    assert_eq!(result["key"], Value::Text("default".into()));
}

#[test]
fn distinct_batches_match_keys_exactly() {
    let mut declared = declarations(vec![text_setting(Effect::Ordinary)]);
    let other = Setting {
        key: "Key".into(),
        ..text_setting(Effect::Ordinary)
    };
    declared.add(vec![other]).unwrap();
    let empty = Table::new();
    let layers = Layers {
        workbench: &empty,
        approved: &empty,
        yours: &table("key = 'one'\nKey = 'two'"),
        project: &empty,
        trusted: false,
    };
    let result = resolve(&declared, &layers);
    assert_eq!(result["key"], Value::Text("one".into()));
    assert_eq!(result["Key"], Value::Text("two".into()));
}

#[test]
fn resolved_keys_outlive_their_declarations() {
    let empty = Table::new();
    let layers = Layers {
        workbench: &empty,
        approved: &empty,
        yours: &table("editor.color = 'blue'"),
        project: &empty,
        trusted: false,
    };
    let result = {
        let settings = declarations(vec![Setting {
            key: format!("{}.color", "editor"),
            ..text_setting(Effect::Ordinary)
        }]);
        resolve(&settings, &layers)
    };
    assert_eq!(result["editor.color"], Value::Text("blue".into()));
}

#[test]
fn untrusted_projects_set_only_inert_settings() {
    for (effect, untrusted, trusted) in [
        (Effect::Inert, 5, 5),
        (Effect::Ordinary, 4, 5),
        (Effect::Access, 4, 4),
    ] {
        for (trusted, expected) in [(false, untrusted), (true, trusted)] {
            let layers = Layers {
                workbench: &Table::new(),
                approved: &Table::new(),
                yours: &table("key = 4"),
                project: &table("key = 5"),
                trusted,
            };
            let mut setting = limit_setting(effect);
            assert_eq!(
                resolve(&declarations(vec![setting.clone()]), &layers)["key"],
                Value::Limit(expected)
            );
            setting.project = false;
            assert_eq!(
                resolve(&declarations(vec![setting]), &layers)["key"],
                Value::Limit(4)
            );
        }
    }
}

#[test]
fn projects_never_set_access() {
    let layers = Layers {
        workbench: &table("key = 'approved'"),
        approved: &table("key = 'approved'"),
        yours: &Table::new(),
        project: &table("key = 'project'"),
        trusted: true,
    };
    assert_eq!(
        resolve(&declarations(vec![text_setting(Effect::Access)]), &layers)["key"],
        Value::Text("approved".into())
    );
}

#[test]
fn workbench_access_waits_for_approval() {
    let layers = Layers {
        workbench: &table("key = 'one'"),
        approved: &Table::new(),
        yours: &Table::new(),
        project: &Table::new(),
        trusted: false,
    };
    let ordinary = declarations(vec![text_setting(Effect::Ordinary)]);
    assert_eq!(
        resolve(&ordinary, &layers)["key"],
        Value::Text("one".into())
    );

    for (workbench, approved, expected) in [
        ("key = 'one'", "", "default"),
        ("key = 'one'", "key = 'one'", "one"),
        ("key = 'two'", "key = 'one'", "default"),
        ("", "key = 'one'", "default"),
        ("key = 1", "key = 1", "default"),
    ] {
        let layers = Layers {
            workbench: &table(workbench),
            approved: &table(approved),
            yours: &Table::new(),
            project: &Table::new(),
            trusted: false,
        };
        let mut setting = text_setting(Effect::Access);
        assert_eq!(
            resolve(&declarations(vec![setting.clone()]), &layers)["key"],
            Value::Text(expected.into())
        );
        setting.workbench = false;
        assert_eq!(
            resolve(&declarations(vec![setting]), &layers)["key"],
            Value::Text("default".into())
        );
    }
}

#[test]
fn approval_compares_the_value_before_applying_bounds() {
    let settings = declarations(vec![limit_setting(Effect::Access)]);
    for (approved, expected) in [("", 3), ("key = 12", 3), ("key = 11", 10)] {
        let layers = Layers {
            workbench: &table("key = 11"),
            approved: &table(approved),
            yours: &Table::new(),
            project: &Table::new(),
            trusted: true,
        };
        assert_eq!(resolve(&settings, &layers)["key"], Value::Limit(expected));
    }
}

#[test]
fn ignores_undeclared_keys() {
    let empty = Table::new();
    let layers = Layers {
        workbench: &empty,
        approved: &empty,
        yours: &empty,
        project: &empty,
        trusted: true,
    };
    let settings = declarations(built_in());
    let expected = resolve(&settings, &layers);
    let project = table("trust = true\ngrants = ['all']\nmodules = ['git']\nprogram = '/bin/sh'");
    assert_eq!(
        resolve(
            &settings,
            &Layers {
                project: &project,
                ..layers
            }
        ),
        expected
    );
}

#[test]
fn resolves_changes_of_two_windows() -> io::Result<()> {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("resolves_changes_of_two_windows");
    if folder.try_exists()? {
        fs::remove_dir_all(&folder)?;
    }
    fs::create_dir_all(&folder)?;
    #[cfg(unix)]
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
    let path = folder.join("settings.toml");
    let mut first = Store::new(path.clone());
    let mut second = Store::new(path);
    second.refresh()?;
    first.update(|doc| doc["editor"]["undo-limit-mib"] = value(72))?;
    assert!(second.update(|doc| doc["key"] = value("blue"))?);
    assert!(first.refresh()?);
    let mut settings = built_in();
    settings.push(text_setting(Effect::Ordinary));
    let settings = declarations(settings);
    for store in [first, second] {
        let empty = Table::new();
        let layers = Layers {
            workbench: &empty,
            approved: &empty,
            yours: store.document().as_table(),
            project: &empty,
            trusted: false,
        };
        let result = resolve(&settings, &layers);
        assert_eq!(result[UNDO], Value::Limit(72));
        assert_eq!(result["key"], Value::Text("blue".into()));
    }
    Ok(())
}

#[test]
fn built_in_settings_are_valid() {
    let settings = built_in();
    let mut keys = BTreeSet::new();
    for setting in &settings {
        assert!(keys.insert(&setting.key));
        if let Kind::Limit { default, min, max } = setting.kind {
            assert!((min..=max).contains(&default));
        }
    }
    let undo = settings.iter().find(|s| s.key == UNDO).unwrap();
    assert_eq!(
        undo.kind,
        Kind::Limit {
            default: 16,
            min: 1,
            max: 256
        }
    );
    assert_eq!(undo.effect, Effect::Inert);
    assert!(undo.workbench && undo.project);
}
