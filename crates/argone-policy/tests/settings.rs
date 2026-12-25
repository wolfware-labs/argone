//! Resolve the declared keys of the current workbench, user and project.

use std::fs;
use std::io::{self, ErrorKind};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use argone_policy::module::ModuleId;
use argone_policy::settings::{
    DeclarationError, Declarations, Effect, Layers, Policy, Setting, SettingError, Value, built_in,
    resolve,
};
use argone_policy::store::{MAX_UNTRUSTED_BYTES, Store, read};
use toml_edit::{Table, value};

const UNDO: &str = "editor.undo-limit-mib";

fn id(text: &str) -> ModuleId {
    text.parse().unwrap()
}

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
    resolve(&built_in(), &layers).remove(UNDO).unwrap()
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
        "editor.Undo-limit-mib = 64",
        "['editor.undo-limit-mib']\nkey = 64",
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

fn policy(effect: Effect) -> Policy {
    Policy {
        effect,
        workbench: true,
        project: true,
    }
}

fn text_setting(effect: Effect) -> Setting {
    Setting::text("key".into(), "default".into(), policy(effect)).unwrap()
}

fn limit_setting(effect: Effect) -> Setting {
    Setting::limit("key".into(), 3, 1..=10, policy(effect)).unwrap()
}

fn declarations(batch: Vec<Setting>) -> Declarations {
    let mut declarations = Declarations::default();
    declarations.add(&id("editor"), batch).unwrap();
    declarations
}

#[test]
fn refuses_empty_limit_ranges() {
    let mut exhausted = u64::MAX..=u64::MAX;
    assert_eq!(exhausted.next(), Some(u64::MAX));
    let min = 3;
    for bounds in [min..=2, exhausted] {
        let error = Setting::limit("key".into(), 3, bounds, policy(Effect::Inert)).unwrap_err();
        assert_eq!(error, SettingError::EmptyRange("key".into()));
        assert!(error.to_string().contains(r#""key""#));
    }
}

#[test]
fn refuses_defaults_outside_the_limit() {
    for default in [1, 4] {
        let error =
            Setting::limit("key".into(), default, 2..=3, policy(Effect::Ordinary)).unwrap_err();
        assert_eq!(error, SettingError::DefaultOutOfRange("key".into()));
        assert!(error.to_string().contains(r#""key""#));
    }
}

#[test]
fn accepts_both_endpoints_as_defaults() {
    let empty = Table::new();
    let layers = Layers {
        workbench: &empty,
        approved: &empty,
        yours: &empty,
        project: &empty,
        trusted: false,
    };
    for (default, bounds) in [
        (2, 2..=3),
        (3, 2..=3),
        (7, 7..=7),
        (0, 0..=u64::MAX),
        (u64::MAX, 0..=u64::MAX),
    ] {
        let setting =
            Setting::limit("key".into(), default, bounds, policy(Effect::Access)).unwrap();
        let settings = declarations(vec![setting]);
        assert_eq!(
            resolve(&settings, &layers)["editor.key"],
            Value::Limit(default)
        );
    }
}

#[test]
fn refuses_inert_text() {
    for (project, workbench) in [(true, true), (true, false), (false, true), (false, false)] {
        let policy = Policy {
            effect: Effect::Inert,
            project,
            workbench,
        };
        let error = Setting::text("key".into(), "default".into(), policy).unwrap_err();
        assert_eq!(error, SettingError::InertText("key".into()));
        assert!(error.to_string().contains(r#""key""#));
    }
}

#[test]
fn refuses_a_repeated_key_across_batches_in_either_order() {
    let empty = Table::new();
    let layers = Layers {
        workbench: &empty,
        approved: &empty,
        yours: &empty,
        project: &table("editor.key = 'project'"),
        trusted: true,
    };
    for (first, second, expected) in [
        (Effect::Ordinary, Effect::Access, "project"),
        (Effect::Access, Effect::Ordinary, "default"),
    ] {
        let mut declared = declarations(vec![text_setting(first)]);
        let error = declared
            .add(&id("editor"), vec![text_setting(second)])
            .unwrap_err();
        assert_eq!(error, DeclarationError::RepeatedKey("editor.key".into()));
        assert_eq!(
            resolve(&declared, &layers)["editor.key"],
            Value::Text(expected.into())
        );
    }
}

#[test]
fn refuses_a_repeated_key_in_one_batch() {
    let mut declared = Declarations::default();
    let setting = text_setting(Effect::Ordinary);
    let error = declared
        .add(&id("editor"), vec![setting.clone(), setting.clone()])
        .unwrap_err();
    assert_eq!(error, DeclarationError::RepeatedKey("editor.key".into()));
    assert!(error.to_string().contains(r#""editor.key""#));
    declared.add(&id("editor"), vec![setting]).unwrap();
}

#[test]
fn refuses_the_whole_batch_on_a_repeated_key() {
    let mut declared = declarations(vec![text_setting(Effect::Ordinary)]);
    let new = Setting::text("color".into(), "default".into(), policy(Effect::Ordinary)).unwrap();
    let error = declared
        .add(&id("editor"), vec![new, text_setting(Effect::Ordinary)])
        .unwrap_err();
    assert_eq!(error, DeclarationError::RepeatedKey("editor.key".into()));

    let empty = Table::new();
    let layers = Layers {
        workbench: &empty,
        approved: &empty,
        yours: &empty,
        project: &empty,
        trusted: false,
    };
    let result = resolve(&declared, &layers);
    assert!(!result.contains_key("editor.color"));
    assert_eq!(result["editor.key"], Value::Text("default".into()));
}

#[test]
fn each_module_has_one_table() {
    let mut declared = Declarations::default();
    for module in ["editor", "editor.key", "dev.editor"] {
        declared
            .add(&id(module), vec![text_setting(Effect::Ordinary)])
            .unwrap();
    }
    let empty = Table::new();
    let values = |text| {
        let layers = Layers {
            workbench: &empty,
            approved: &empty,
            yours: &table(text),
            project: &empty,
            trusted: false,
        };
        resolve(&declared, &layers)
    };
    let result =
        values("[editor]\nkey='one'\n['editor.key']\nkey='two'\n['dev.editor']\nkey='three'");
    assert_eq!(result["editor.key"], Value::Text("one".into()));
    assert_eq!(result["editor.key.key"], Value::Text("two".into()));
    assert_eq!(result["dev.editor.key"], Value::Text("three".into()));
    let nested = values("dev.editor.key = 'nested'");
    for key in result.keys() {
        assert_eq!(nested[key], Value::Text("default".into()), "{key}");
    }
}

#[test]
fn approval_belongs_to_one_module() {
    let mut declared = declarations(vec![text_setting(Effect::Access)]);
    declared
        .add(&id("dev.editor"), vec![text_setting(Effect::Access)])
        .unwrap();
    let layers = Layers {
        workbench: &table("editor.key='one'\n'dev.editor'.key='one'"),
        approved: &table("'dev.editor'.key='one'"),
        yours: &Table::new(),
        project: &Table::new(),
        trusted: false,
    };
    let result = resolve(&declared, &layers);
    assert_eq!(result["editor.key"], Value::Text("default".into()));
    assert_eq!(result["dev.editor.key"], Value::Text("one".into()));
}

#[test]
fn refuses_a_name_that_reaches_outside_the_module() {
    for name in [
        "",
        "other.key",
        "Key",
        "a b",
        ".key",
        "key.",
        "2key",
        &"a".repeat(65),
    ] {
        for setting in [
            Setting::limit(name.into(), 3, 1..=10, policy(Effect::Ordinary)),
            Setting::text(name.into(), "default".into(), policy(Effect::Ordinary)),
            Setting::limit(name.into(), 0, 1..=10, policy(Effect::Inert)),
            Setting::text(name.into(), "default".into(), policy(Effect::Inert)),
        ] {
            let error = setting.unwrap_err();
            assert_eq!(error, SettingError::InvalidName(name.into()));
            assert!(error.to_string().contains(&format!("{name:?}")));
        }
    }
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
        let setting =
            Setting::text("color".into(), "default".into(), policy(Effect::Ordinary)).unwrap();
        let settings = declarations(vec![setting]);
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
                yours: &table("editor.key = 4"),
                project: &table("editor.key = 5"),
                trusted,
            };
            let setting = limit_setting(effect);
            assert_eq!(
                resolve(&declarations(vec![setting]), &layers)["editor.key"],
                Value::Limit(expected)
            );
            let restricted = Policy {
                project: false,
                ..policy(effect)
            };
            let setting = Setting::limit("key".into(), 3, 1..=10, restricted).unwrap();
            assert_eq!(
                resolve(&declarations(vec![setting]), &layers)["editor.key"],
                Value::Limit(4)
            );
        }
    }
}

#[test]
fn projects_never_set_access() {
    let layers = Layers {
        workbench: &table("editor.key = 'approved'"),
        approved: &table("editor.key = 'approved'"),
        yours: &Table::new(),
        project: &table("editor.key = 'project'"),
        trusted: true,
    };
    assert_eq!(
        resolve(&declarations(vec![text_setting(Effect::Access)]), &layers)["editor.key"],
        Value::Text("approved".into())
    );
}

#[test]
fn workbench_access_waits_for_approval() {
    let layers = Layers {
        workbench: &table("editor.key = 'one'"),
        approved: &Table::new(),
        yours: &Table::new(),
        project: &Table::new(),
        trusted: false,
    };
    let ordinary = declarations(vec![text_setting(Effect::Ordinary)]);
    assert_eq!(
        resolve(&ordinary, &layers)["editor.key"],
        Value::Text("one".into())
    );

    for (workbench, approved, expected) in [
        ("editor.key = 'one'", "", "default"),
        ("editor.key = 'one'", "editor.key = 'one'", "one"),
        ("editor.key = 'two'", "editor.key = 'one'", "default"),
        ("", "editor.key = 'one'", "default"),
        ("editor.key = 1", "editor.key = 1", "default"),
    ] {
        let layers = Layers {
            workbench: &table(workbench),
            approved: &table(approved),
            yours: &Table::new(),
            project: &Table::new(),
            trusted: false,
        };
        let setting = text_setting(Effect::Access);
        assert_eq!(
            resolve(&declarations(vec![setting]), &layers)["editor.key"],
            Value::Text(expected.into())
        );
        let restricted = Policy {
            workbench: false,
            ..policy(Effect::Access)
        };
        let setting = Setting::text("key".into(), "default".into(), restricted).unwrap();
        assert_eq!(
            resolve(&declarations(vec![setting]), &layers)["editor.key"],
            Value::Text("default".into())
        );
    }
}

#[test]
fn approval_compares_the_value_before_applying_bounds() {
    let settings = declarations(vec![limit_setting(Effect::Access)]);
    for (approved, expected) in [("", 3), ("editor.key = 12", 3), ("editor.key = 11", 10)] {
        let layers = Layers {
            workbench: &table("editor.key = 11"),
            approved: &table(approved),
            yours: &Table::new(),
            project: &Table::new(),
            trusted: true,
        };
        assert_eq!(
            resolve(&settings, &layers)["editor.key"],
            Value::Limit(expected)
        );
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
    let settings = built_in();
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
    assert!(second.update(|doc| doc["editor"]["key"] = value("blue"))?);
    assert!(first.refresh()?);
    let mut settings = built_in();
    settings
        .add(&id("editor"), vec![text_setting(Effect::Ordinary)])
        .unwrap();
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
        assert_eq!(result["editor.key"], Value::Text("blue".into()));
    }
    Ok(())
}

#[test]
fn built_in_settings_belong_to_the_editor() {
    let undo = Setting::limit("undo-limit-mib".into(), 16, 1..=256, policy(Effect::Inert)).unwrap();
    let error = built_in().add(&id("editor"), vec![undo]).unwrap_err();
    assert_eq!(error, DeclarationError::RepeatedKey(UNDO.into()));
}
