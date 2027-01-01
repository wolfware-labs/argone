//! Check the manifest bytes, declarations and module identity.

use std::collections::BTreeSet;

use argone_policy::capability::Capability;
use argone_policy::manifest::{
    Command, CommandRef, Contract, Entry, ExportError, ManifestError, SettingEntry, View, embed,
    identify, is_callers, parse, read,
};
use argone_policy::module::{ModuleError, ModuleId, Owner};
use argone_policy::settings::{
    Declarations, Effect, Layers, Policy, Setting, SettingError, Value, resolve,
};
use argone_policy::signature::{PublicKey, verify};
use argone_policy::signer::{Signer, TrustedKeys};
use argone_policy::version::Version;
use sha2::{Digest, Sha256};
use toml_edit::Table;

#[path = "support/manifest.rs"]
mod support;
use support::{COMPONENT, signed};

const HEAD: &str = "\
id = 'dev.example.hello'
name = 'Hello'
version = '1.2.3'
interface = '0.1.0'
";
const FULL: &str = "\
id = 'dev.example.hello'
name = 'Hello'
version = '1.2.3'
interface = '0.1.0'
description = 'Says hello.'
capabilities = ['read-files', 'network:example.org', 'storage']
subscriptions = ['argone:text/saved@0.1']
menu = ['dev.example.hello.greet', 'git.commit']
toolbar = ['dev.example.hello.greet']

[[services]]
name = 'argone:text/changes@0.1'
requires = ['read-files']
reveals = ['network:example.org']

[[events]]
name = 'argone:text/changes@0.1'
requires = []
reveals = ['read-files']

[[commands]]
id = 'greet'
label = 'Say hello'
requires = ['network:example.org']
reveals = []

[[tool-windows]]
id = 'log'
label = 'Greetings'
";

#[test]
fn refuses_the_text_that_stopped_the_parser() {
    let text = format!("k={{{},b}}\n[t]\n", vec!["a"; 81].join("."));
    let result = parse(text.as_bytes());
    assert!(matches!(result, Err(ManifestError::Malformed(_))));
}

#[test]
fn reads_what_was_embedded() {
    let file = embed(COMPONENT, FULL.as_bytes()).unwrap();
    let manifest = read(&file).unwrap();
    assert_eq!(manifest.id.as_str(), "dev.example.hello");
    assert_eq!(manifest.name, "Hello");
    assert_eq!(manifest.version.to_string(), "1.2.3");
    assert_eq!(manifest.interface.to_string(), "0.1.0");
    assert_eq!(manifest.description, "Says hello.");
    let network = Capability::Network("example.org".into());
    assert_eq!(
        manifest.capabilities,
        BTreeSet::from([Capability::ReadFiles, network.clone(), Capability::Storage])
    );
    assert_eq!(
        manifest.services,
        [Contract {
            name: "argone:text/changes@0.1".parse().unwrap(),
            requires: BTreeSet::from([Capability::ReadFiles]),
            reveals: BTreeSet::from([network.clone()]),
        }]
    );
    assert_eq!(
        manifest.events,
        [Contract {
            name: "argone:text/changes@0.1".parse().unwrap(),
            requires: BTreeSet::new(),
            reveals: BTreeSet::from([Capability::ReadFiles]),
        }]
    );
    assert_eq!(
        manifest.subscriptions,
        ["argone:text/saved@0.1".parse().unwrap()]
    );
    assert_eq!(
        manifest.commands,
        [Command {
            id: "greet".into(),
            label: "Say hello".into(),
            requires: BTreeSet::from([network]),
            reveals: BTreeSet::new(),
        }]
    );
    assert_eq!(
        manifest.tool_windows,
        [Entry {
            id: "log".into(),
            label: "Greetings".into()
        }]
    );
    let greet = CommandRef {
        module: "dev.example.hello".parse().unwrap(),
        command: "greet".into(),
    };
    let commit = CommandRef {
        module: "git".parse().unwrap(),
        command: "commit".into(),
    };
    assert_eq!(manifest.menu, [greet.clone(), commit]);
    assert_eq!(manifest.toolbar, [greet]);
}

#[test]
fn writes_the_documented_bytes() {
    let expected = [COMPONENT, b"\0\x5f\x0fargone:manifest\x01", HEAD.as_bytes()].concat();
    assert_eq!(embed(COMPONENT, HEAD.as_bytes()).unwrap(), expected);
}

#[test]
fn finds_the_section_anywhere_at_the_top_level() {
    let before = [COMPONENT, b"\0\x81\0\0"].concat();
    let mut file = embed(&before, HEAD.as_bytes()).unwrap();
    file.extend_from_slice(b"\0\x02\x01z");
    assert_eq!(read(&file).unwrap(), parse(HEAD.as_bytes()).unwrap());
}

#[test]
fn refuses_a_missing_repeated_or_nested_manifest() {
    let file = embed(COMPONENT, HEAD.as_bytes()).unwrap();
    let section = &file[COMPONENT.len()..];
    assert_eq!(read(COMPONENT), Err(ManifestError::Missing));
    assert_eq!(
        read(&[&file[..], section].concat()),
        Err(ManifestError::Repeated)
    );
    assert_eq!(embed(&file, HEAD.as_bytes()), Err(ManifestError::Repeated));
    let nested = [COMPONENT, b"\x01\x69\0asm\x01\0\0\0", section].concat();
    assert_eq!(read(&nested), Err(ManifestError::Missing));
}

#[test]
fn refuses_a_damaged_file_or_unknown_format() {
    let file = embed(COMPONENT, HEAD.as_bytes()).unwrap();
    let damaged = [&file[..], b"\0"].concat();
    for bytes in [
        &b""[..],
        b"\0asm\x01\0\0\0",
        &file[..file.len() - 1],
        &damaged,
    ] {
        assert_eq!(read(bytes), Err(ManifestError::NotAComponent), "{bytes:?}");
        assert_eq!(
            embed(bytes, HEAD.as_bytes()),
            Err(ManifestError::NotAComponent),
            "{bytes:?}"
        );
    }
    for byte in [2, 255] {
        let newer = [COMPONENT, b"\0\x12\x0fargone:manifest", &[byte, 255]].concat();
        assert_eq!(read(&newer), Err(ManifestError::NewerFormat));
    }
    for section in [
        &b"\0\x10\x0fargone:manifest"[..],
        b"\0\x11\x0fargone:manifest\0",
    ] {
        assert!(matches!(
            read(&[COMPONENT, section].concat()),
            Err(ManifestError::Malformed(_))
        ));
    }
}

#[test]
fn signing_covers_the_manifest_and_ends_editing() {
    let mut file = signed(HEAD);
    assert_eq!(read(&file).unwrap(), parse(HEAD.as_bytes()).unwrap());
    assert_eq!(embed(&file, HEAD.as_bytes()), Err(ManifestError::Signed));
    let index = file.windows(5).position(|name| name == b"Hello").unwrap();
    file[index] = b'J';
    assert!(verify(&file).is_err());
}

#[test]
fn identifies_a_file_by_its_signer_or_content() {
    let next = HEAD.replace("1.2.3", "1.2.4");
    let publisher = Signer::Publisher(PublicKey([4; 32]));
    let file = embed(COMPONENT, HEAD.as_bytes()).unwrap();
    let updated = embed(COMPONENT, next.as_bytes()).unwrap();
    let (identity, manifest) = identify(&file, publisher).unwrap();
    assert_eq!(manifest, read(&file).unwrap());
    assert_eq!(identity.id(), &manifest.id);
    assert_eq!(identity.owner(), Owner::Publisher(PublicKey([4; 32])));
    assert_eq!(identity, identify(&updated, publisher).unwrap().0);
    let unsigned = identify(&file, Signer::Unsigned).unwrap().0;
    assert_eq!(
        unsigned.owner(),
        Owner::Content(Sha256::digest(&file).into())
    );
    assert_ne!(unsigned, identify(&updated, Signer::Unsigned).unwrap().0);
}

#[test]
fn refuses_a_reserved_id_from_anyone_but_argone() {
    assert_eq!(
        ManifestError::ReservedId.to_string(),
        ModuleError::ReservedId.to_string()
    );
    let text = HEAD.replace("dev.example.hello", "git");
    let file = embed(COMPONENT, text.as_bytes()).unwrap();
    for signer in [Signer::Unsigned, Signer::Publisher(PublicKey([1; 32]))] {
        assert_eq!(identify(&file, signer), Err(ManifestError::ReservedId));
    }
    assert_eq!(
        identify(&file, Signer::Argone).unwrap().0.owner(),
        Owner::Argone
    );
}

#[test]
fn tells_a_signed_module_from_the_expected_one() {
    let file = signed(HEAD);
    let signer = TrustedKeys::built_in().signer(&file).unwrap();
    let (identity, _) = identify(&file, signer).unwrap();
    let expected: ModuleId = "dev.example.other".parse().unwrap();
    assert_ne!(identity.id(), &expected);
    assert_eq!(identity.id().as_str(), "dev.example.hello");
}

#[test]
fn requires_exactly_the_known_keys() {
    for line in HEAD.lines() {
        let text = HEAD.replace(line, "");
        assert!(
            matches!(parse(text.as_bytes()), Err(ManifestError::Malformed(_))),
            "{line}"
        );
    }
    for extra in [
        "extra = true",
        "name = 'again'",
        "Name = 'title'",
        "description = 1",
        "commands = [1]",
        "commands = [['greet', 'Say hello', [], []]]",
        "tool-windows = [['log', 'Greetings']]",
        "menu = 'item'",
        "tool_windows = []",
        "commands = [{id='one', label='One', requires=[], reveals=[], extra=1}]",
        "commands = [{id='one', label='One', requires=[], reveals=[], extra='two'}]",
        "tool-windows = [{id='log'}]",
    ] {
        let text = format!("{HEAD}{extra}");
        assert!(
            matches!(parse(text.as_bytes()), Err(ManifestError::Malformed(_))),
            "{extra}"
        );
    }
    for text in [&b""[..], b"\xff"] {
        assert!(matches!(parse(text), Err(ManifestError::Malformed(_))));
    }
}

#[test]
fn accepts_every_toml_spelling_of_a_list() {
    let inline = format!(
        "{HEAD}\"commands\" = [{{id='greet',label=\"Say \\u0068ello\",requires=[],reveals=[]}}]\n"
    );
    let tables =
        format!("{HEAD}[[commands]]\nid='greet'\nlabel='Say hello'\nrequires=[]\nreveals=[]\n");
    let expected = parse(tables.as_bytes()).unwrap();
    assert_eq!(
        parse(inline.replace('\n', "\r\n").as_bytes()).unwrap(),
        expected
    );
}

#[test]
fn escapes_the_parser_message() {
    let reason = |key: &str| {
        let text = format!("{HEAD}\"{key}\" = 1");
        let ManifestError::Malformed(reason) = parse(text.as_bytes()).unwrap_err() else {
            panic!("expected a parser error");
        };
        assert!(!reason.chars().any(char::is_control));
        reason
    };
    let short = reason("bad\\u001B\\nkey");
    assert!(short.contains("key"));
    assert!(!short.ends_with("..."));
    for key in ["a".repeat(60_000), "\\u001B".repeat(5_000)] {
        let message = reason(&key);
        assert_eq!(message.chars().count(), 403);
        assert!(message.ends_with("..."));
    }
}

#[test]
fn own_entries_name_a_declared_command() {
    for list in ["menu", "toolbar"] {
        let check = |entry: &str, declarations: &str| {
            let text = format!("{HEAD}{list}=['{entry}']\n{declarations}");
            parse(text.as_bytes())
        };
        let commands = "commands=[{id='greet', label='Say hello', requires=[], reveals=[]}]";
        assert!(check("dev.example.hello.greet", commands).is_ok());
        assert!(check("git.commit", "").is_ok());
        assert_eq!(
            check("dev.example.hello.nope", commands),
            Err(ManifestError::Invalid(list))
        );
        let with_window = format!("{commands}\ntool-windows=[{{id='log', label='Log'}}]");
        assert_eq!(
            check("dev.example.hello.log", &with_window),
            Err(ManifestError::Invalid(list))
        );
    }
}

#[test]
fn limits_every_text_the_core_draws() {
    for (field, limit) in [
        ("name", 60),
        ("commands", 60),
        ("tool-windows", 60),
        ("description", 200),
    ] {
        let check = |value: &str| {
            let text = match field {
                "name" => HEAD.replace("'Hello'", &format!("\"{value}\"")),
                "description" => format!("{HEAD}description=\"{value}\""),
                "commands" => format!(
                    "{HEAD}[[commands]]\nid='greet'\nlabel=\"{value}\"\nrequires=[]\nreveals=[]"
                ),
                _ => format!("{HEAD}[[{field}]]\nid='greet'\nlabel=\"{value}\""),
            };
            parse(text.as_bytes())
        };
        for n in [0, 1, limit, limit + 1] {
            let valid = n <= limit && (n > 0 || field == "description");
            assert_eq!(check(&"é".repeat(n)).is_ok(), valid, "{field} {n}");
        }
        if field != "description" {
            for blank in [
                "  ", "\\u200B", "\\u2800", "\\u115F", "\\u1160", "\\u3164", "\\uFFA0", "+",
            ] {
                assert_eq!(
                    check(blank),
                    Err(ManifestError::Invalid(field)),
                    "{field} {blank}"
                );
            }
            for label in ["7", "+ a"] {
                assert!(check(label).is_ok(), "{field} {label}");
            }
        }
        for code in [
            0, 9, 10, 13, 27, 127, 133, 0x2028, 0x2029, 0x061c, 0x200e, 0x200f, 0x202a, 0x202b,
            0x202c, 0x202d, 0x202e, 0x2066, 0x2067, 0x2068, 0x2069,
        ] {
            assert_eq!(
                check(&format!("a\\u{code:04X}b")),
                Err(ManifestError::Invalid(field)),
                "{field} {code}"
            );
        }
    }
}

#[test]
fn refuses_values_outside_their_rules() {
    for (field, bad) in [("id", "a..b"), ("interface", "1.0"), ("version", "v0.1.0")] {
        let line = HEAD.lines().find(|line| line.starts_with(field)).unwrap();
        let text = HEAD.replace(line, &format!("{field} = '{bad}'"));
        assert_eq!(parse(text.as_bytes()), Err(ManifestError::Invalid(field)));
    }
    for field in ["commands", "tool-windows"] {
        let entry = |id: &str| {
            let extra = if field == "commands" {
                ",requires=[],reveals=[]"
            } else {
                ""
            };
            format!("{{id='{id}',label='A'{extra}}}")
        };
        for value in [entry("a.b"), format!("{},{}", entry("a"), entry("a"))] {
            assert_eq!(
                parse(format!("{HEAD}{field}=[{value}]").as_bytes()),
                Err(ManifestError::Invalid(field)),
                "{value}"
            );
        }
    }
    for field in ["menu", "toolbar"] {
        for value in [
            "'cmd'",
            "'.cmd'",
            "'x.'",
            "'x.Bad'",
            "'dev..cmd'",
            "'core.open'",
            "'x.cmd','x.cmd'",
        ] {
            assert_eq!(
                parse(format!("{HEAD}{field}=[{value}]").as_bytes()),
                Err(ManifestError::Invalid(field)),
                "{value}"
            );
        }
    }
}

#[test]
fn versions_have_one_spelling_and_compare_as_numbers() {
    let error = "0.1".parse::<Version>().unwrap_err();
    assert!(error.to_string().contains("major.minor.patch"));
    for bad in [
        "1",
        "1.0",
        "1.0.0.0",
        "01.0.0",
        "+1.0.0",
        "1.0.0-rc.1",
        "v1.0.0",
        "18446744073709551616.0.0",
    ] {
        assert!(bad.parse::<Version>().is_err(), "{bad}");
    }
    assert!("1.10.0".parse::<Version>().unwrap() > "1.9.9".parse().unwrap());
}

fn refuses_unnamed_tables(key: &str, positional: &str) {
    for value in [positional, "'argone:a/b@1'", "2026-01-01"] {
        let text = format!("{HEAD}{key}=[{value}]");
        assert!(
            matches!(parse(text.as_bytes()), Err(ManifestError::Malformed(_))),
            "{key} {value}"
        );
    }
}

#[test]
fn tables_take_named_fields_only() {
    for key in ["services", "events"] {
        refuses_unnamed_tables(key, "['argone:a/b@1',[],[]]");
    }
    refuses_unnamed_tables("commands", "['hello','Hello',[],[]]");
    refuses_unnamed_tables("tool-windows", "['hello','Hello']");
}

#[test]
fn a_service_name_alone_gets_a_hint_about_the_table() {
    let text = format!("{HEAD}services = ['argone:text/changes@0.1']");
    let ManifestError::Malformed(reason) = parse(text.as_bytes()).unwrap_err() else {
        panic!("expected a parser error");
    };
    assert!(reason.contains("a table with named fields"), "{reason}");
}

#[test]
fn requires_and_reveals_are_mandatory_subsets_without_storage() {
    for (key, fields) in [
        ("services", "name='argone:a/b@1'"),
        ("events", "name='argone:a/b@1'"),
        ("commands", "id='a',label='A'"),
    ] {
        let check = |extra: &str| {
            let text =
                format!("{HEAD}capabilities=['storage','network:a']\n{key}=[{{{fields},{extra}}}]");
            parse(text.as_bytes())
        };
        assert!(check("requires=[],reveals=[]").is_ok());
        for missing in [
            "requires=[]",
            "reveals=[]",
            "requires=[],reveals=[],other=1",
            "requires=[],reveals=[],reveals=[]",
        ] {
            assert!(
                matches!(check(missing), Err(ManifestError::Malformed(_))),
                "{key} {missing}"
            );
        }
        for (side, other) in [("requires", "reveals"), ("reveals", "requires")] {
            for value in [
                "'storage'",
                "'network:b'",
                "'search'",
                "'unknown'",
                "'network:a','network:a'",
            ] {
                let extra = format!("{side}=[{value}],{other}=[]");
                assert_eq!(
                    check(&extra),
                    Err(ManifestError::Invalid(key)),
                    "{key} {extra}"
                );
            }
        }
    }
}

#[test]
fn capabilities_must_be_known_and_distinct() {
    for value in [
        "'READ-FILES'",
        "'read-files','read-files'",
        "'network:a','network:a'",
        "'network:example.org.'",
    ] {
        let text = format!("{HEAD}capabilities=[{value}]");
        assert_eq!(
            parse(text.as_bytes()),
            Err(ManifestError::Invalid("capabilities")),
            "{value}"
        );
    }
    let empty = parse(HEAD.as_bytes()).unwrap();
    assert!(empty.capabilities.is_empty());
    assert!(empty.services.is_empty());
    assert!(empty.events.is_empty());
    assert!(empty.subscriptions.is_empty());
    assert!(empty.settings.is_empty());
    assert!(empty.views.is_empty());
}

#[test]
fn contract_lists_require_distinct_short_names() {
    for key in ["services", "events", "subscriptions"] {
        let entry = |name: &str| {
            if key == "subscriptions" {
                format!("'{name}'")
            } else {
                format!("{{name='{name}',requires=[],reveals=[]}}")
            }
        };
        let check = |value: &str| parse(format!("{HEAD}{key}=[{value}]").as_bytes());
        let valid = entry("argone:text/changes@0.1");
        let longest = format!("argone:a/{}@1", "b".repeat(117));
        assert!(check(&format!("{valid},{}", entry(&longest))).is_ok());
        for name in [
            "",
            "X",
            "a b",
            "a_",
            "a",
            "@@::",
            "a@1.0.0",
            "argone:a/b@0.0.3",
            "argone:core/window@0.1",
            &format!("{longest}0"),
        ] {
            assert_eq!(
                check(&entry(name)),
                Err(ManifestError::Invalid(key)),
                "{key} {name}"
            );
        }
        assert_eq!(
            check(&format!("{valid},{valid}")),
            Err(ManifestError::Invalid(key))
        );
        let error = check(&entry("argone:text/changes@0.1.3")).unwrap_err();
        assert_eq!(
            error,
            ManifestError::FullVersion {
                key,
                short: "argone:text/changes@0.1".parse().unwrap()
            }
        );
        assert!(error.to_string().contains(key));
        assert!(error.to_string().contains("argone:text/changes@0.1"));
    }
}

#[test]
fn services_accept_any_patch_of_the_declared_version() {
    let manifest = parse(FULL.as_bytes()).unwrap();
    for name in ["argone:text/changes@0.1.0", "argone:text/changes@0.1.3"] {
        assert_eq!(
            manifest.check_exports([name, "argone:core/commands@0.1.0"]),
            Ok(()),
            "{name}"
        );
    }
    let empty = parse(HEAD.as_bytes()).unwrap();
    assert_eq!(empty.check_exports([]), Ok(()));
}

#[test]
fn only_the_callers_interface_at_a_supported_patch_matches() {
    for name in ["argone:core/callers@0.1.0", "argone:core/callers@0.1.3"] {
        assert!(is_callers(name), "{name}");
    }
    for name in [
        "argone:core/callers@0.2.0",
        "argone:core/callers@1.1.0",
        "argone:core/callers@0.1",
        "argone:core/callers@0.1.0-rc.1",
        "argone:core/callers",
        "argone:core/commands@0.1.0",
        "argone:test/callers@0.1.0",
    ] {
        assert!(!is_callers(name), "{name}");
    }
}

#[test]
fn lifecycle_is_optional_and_accepts_one_compatible_version() {
    let empty = parse(HEAD.as_bytes()).unwrap();
    let full = parse(FULL.as_bytes()).unwrap();
    let first = "argone:core/lifecycle@0.1.0";
    let later = "argone:core/lifecycle@0.1.3";
    for name in [first, later] {
        assert_eq!(empty.check_exports([name]), Ok(()));
        assert_eq!(
            full.check_exports([
                name,
                "argone:core/commands@0.1.0",
                "argone:text/changes@0.1.0"
            ]),
            Ok(())
        );
    }
    assert_eq!(
        empty.check_exports([first, later]),
        Err(ExportError::Repeated {
            first: first.into(),
            second: later.into()
        })
    );
    let other = "argone:core/lifecycle@0.2.0";
    assert_eq!(
        empty.check_exports([other]),
        Err(ExportError::Name(other.into()))
    );
}

#[test]
fn declared_commands_need_one_compatible_export() {
    let manifest = parse(FULL.as_bytes()).unwrap();
    let service = "argone:text/changes@0.1.0";
    let first = "argone:core/commands@0.1.0";
    let later = "argone:core/commands@0.1.3";
    for name in [first, later] {
        assert_eq!(manifest.check_exports([name, service]), Ok(()), "{name}");
    }
    assert_eq!(
        manifest.check_exports([first, later]),
        Err(ExportError::Repeated {
            first: first.into(),
            second: later.into(),
        })
    );
    let error = manifest.check_exports([service]).unwrap_err();
    assert_eq!(error, ExportError::MissingCommands);
    assert_eq!(
        error.to_string(),
        "the module declares commands but does not export argone:core/commands@0.1"
    );
}

#[test]
fn a_commands_export_needs_a_declaration() {
    let manifest = parse(HEAD.as_bytes()).unwrap();
    let name = "argone:core/commands@0.1.0";
    let error = manifest.check_exports([name]).unwrap_err();
    assert_eq!(error, ExportError::UndeclaredCommands(name.into()));
    assert_eq!(
        error.to_string(),
        "the module exports argone:core/commands@0.1.0 but declares no commands"
    );
}

#[test]
fn only_commands_at_a_compatible_version_can_use_the_core_package() {
    let manifest = parse(FULL.as_bytes()).unwrap();
    for name in [
        "argone:core/commands@0.2.0",
        "argone:core/commands@1.1.0",
        "argone:core/commands@0.1",
        "argone:core/commands@0.1.0-rc.1",
        "argone:core/commands",
        "argone:core/callers@0.1.0",
    ] {
        assert_eq!(
            manifest.check_exports([name]),
            Err(ExportError::Name(name.into())),
            "{name}"
        );
    }
}

#[test]
fn a_missing_service_comes_before_missing_commands() {
    let manifest = parse(FULL.as_bytes()).unwrap();
    assert_eq!(
        manifest.check_exports(["argone:text/saved@0.1.2"]),
        Err(ExportError::Missing(
            "argone:text/changes@0.1".parse().unwrap()
        ))
    );
}

#[test]
fn two_exports_cannot_share_a_short_name() {
    let first = "argone:text/changes@0.1.3";
    let second = "argone:text/changes@0.1.0";
    for text in [FULL, HEAD] {
        let manifest = parse(text.as_bytes()).unwrap();
        let error = manifest.check_exports([first, second]).unwrap_err();
        assert_eq!(
            error,
            ExportError::Repeated {
                first: first.into(),
                second: second.into(),
            }
        );
        assert_eq!(
            error.to_string(),
            "the module exports both argone:text/changes@0.1.3 and argone:text/changes@0.1.0"
        );
    }
}

#[test]
fn a_service_needs_an_export_of_the_right_version() {
    let manifest = parse(FULL.as_bytes()).unwrap();
    for error in [
        manifest.check_exports([]).unwrap_err(),
        manifest
            .check_exports(["argone:text/changes@0.2.0"])
            .unwrap_err(),
    ] {
        assert_eq!(
            error,
            ExportError::Missing("argone:text/changes@0.1".parse().unwrap())
        );
        assert_eq!(
            error.to_string(),
            "the module declares argone:text/changes@0.1 but does not export it"
        );
    }
}

#[test]
fn exports_need_full_interface_names() {
    let manifest = parse(HEAD.as_bytes()).unwrap();
    for name in [
        "argone:test/ping",
        "argone:test/PING@0.1.0",
        "argone:test/ping@0.1.0-rc.1",
        "argone:core/window@0.1.0",
        "other:test/ping@0.1.0",
    ] {
        let error = manifest.check_exports([name]).unwrap_err();
        assert_eq!(error, ExportError::Name(name.into()));
        assert_eq!(
            error.to_string(),
            format!("the module exports {name}, which is not a contract name")
        );
    }
}

#[test]
fn a_contract_is_a_service_or_a_subscription() {
    let changed = "{name='argone:test/changed@0.1',requires=[],reveals=[]}";
    let other = "{name='argone:test/other@0.1',requires=[],reveals=[]}";
    let shared = "'argone:test/changed@0.1'";
    let one = format!("{HEAD}services=[{changed}]\nsubscriptions=[{shared}]");
    let last = format!(
        "{HEAD}services=[{other},{changed}]\nsubscriptions=['argone:test/saved@0.1',{shared}]"
    );
    assert_eq!(
        [one, last].map(|text| parse(text.as_bytes())),
        [
            Err(ManifestError::Invalid("subscriptions")),
            Err(ManifestError::Invalid("subscriptions")),
        ]
    );
    let versions = format!("{HEAD}services=[{changed}]\nsubscriptions=['argone:test/changed@0.2']");
    assert!(parse(versions.as_bytes()).is_ok());
    let own = format!("{HEAD}events=[{changed}]\nsubscriptions=[{shared}]");
    assert!(parse(own.as_bytes()).is_ok());
}

#[test]
fn a_subscription_can_have_an_export_but_needs_none() {
    let text = format!("{HEAD}subscriptions=['argone:test/changed@0.1']");
    let manifest = parse(text.as_bytes()).unwrap();
    assert_eq!(manifest.check_exports([]), Ok(()));
    assert_eq!(
        manifest.check_exports(["argone:test/changed@0.1.0"]),
        Ok(())
    );
}

#[test]
fn publishing_an_event_does_not_declare_an_export() {
    let event = format!("{HEAD}events=[{{name='argone:test/ping@0.1',requires=[],reveals=[]}}]");
    for text in [HEAD, &event] {
        let manifest = parse(text.as_bytes()).unwrap();
        let error = manifest
            .check_exports(["argone:test/ping@0.1.0"])
            .unwrap_err();
        assert_eq!(
            error,
            ExportError::Undeclared("argone:test/ping@0.1".parse().unwrap())
        );
        assert_eq!(
            error.to_string(),
            "the module exports argone:test/ping@0.1 but does not declare it"
        );
    }
}

#[test]
fn repeated_exports_come_before_missing_services_and_extra_exports() {
    let manifest = parse(FULL.as_bytes()).unwrap();
    let first = "argone:test/ping@0.1.0";
    let second = "argone:test/ping@0.1.3";
    assert_eq!(
        manifest.check_exports([first, second]),
        Err(ExportError::Repeated {
            first: first.into(),
            second: second.into(),
        })
    );
    assert_eq!(
        manifest.check_exports([first]),
        Err(ExportError::Missing(
            "argone:text/changes@0.1".parse().unwrap()
        ))
    );
}

#[test]
fn missing_services_follow_the_manifest_and_extra_exports_follow_name_order() {
    let text = format!(
        "{HEAD}services=[{{name='argone:test/z@1',requires=[],reveals=[]}},\
                         {{name='argone:test/a@1',requires=[],reveals=[]}}]"
    );
    let manifest = parse(text.as_bytes()).unwrap();
    assert_eq!(
        manifest.check_exports([]),
        Err(ExportError::Missing("argone:test/z@1".parse().unwrap()))
    );
    let empty = parse(HEAD.as_bytes()).unwrap();
    assert_eq!(
        empty.check_exports(["argone:test/z@1.0.0", "argone:test/a@1.0.0"]),
        Err(ExportError::Undeclared("argone:test/a@1".parse().unwrap()))
    );
}

#[test]
fn limits_size_and_items() {
    let mut text = HEAD.as_bytes().to_vec();
    text.resize(65_536, b' ');
    assert!(parse(&text).is_ok());
    text.push(b' ');
    assert_eq!(parse(&text), Err(ManifestError::TooLarge));
    assert_eq!(embed(COMPONENT, &text), Err(ManifestError::TooLarge));

    let mut items = format!("{HEAD}events=[");
    for i in 0..237 {
        items.push_str(&format!(
            "{{name='argone:a/s{i}@1',requires=[],reveals=[]}},"
        ));
    }
    items.push_str("]\n");
    let capabilities = "'read-files','write-files','write-git','write-argone','watch-files',\
                        'search','read-sources','run-programs','terminal','network:a'";
    items.push_str(&format!("capabilities=[{capabilities},'storage']\n"));
    items.push_str(&format!(
        "services=[{{name='argone:a/b@1',requires=[{capabilities}],reveals=[{capabilities}]}}]\n"
    ));
    items.push_str("subscriptions=['argone:a/c@1']\nmenu=['x.a']\ntoolbar=['x.a']\n");
    items.push_str(
        "commands=[{id='a',label='A',requires=[],reveals=[]}]\ntool-windows=[{id='a',label='A'}]\n",
    );
    items
        .push_str("settings=[{name='a',label='A',default='x',choices=['x','y'],effect='inert'}]\n");
    items.push_str("views=[{id='a',label='A',file-types=['.csv','makefile']}]\n");
    assert!(parse(items.as_bytes()).is_ok());
    let extra = items.replace("menu=['x.a']", "menu=['x.a','x.b']");
    assert_eq!(parse(extra.as_bytes()), Err(ManifestError::TooManyItems));
    let before_checks = items.replace("menu=['x.a']", "menu=['bad','bad']");
    assert_eq!(
        parse(before_checks.as_bytes()),
        Err(ManifestError::TooManyItems)
    );
    let deep = format!("{HEAD}services = {}", "[".repeat(30_000));
    assert!(matches!(
        parse(deep.as_bytes()),
        Err(ManifestError::Malformed(_))
    ));
}

#[test]
fn reads_each_kind_of_setting_with_optional_permissions() {
    for enabled in [false, true] {
        let optional = if enabled {
            ",workbench=true,project=true,readable=true"
        } else {
            ""
        };
        let text = format!(
            "{HEAD}settings=[\
            {{name='number',label='Number',default=5,min=1,max=8,effect='inert'{optional}}},\
            {{name='host',label='Host',default='example.org',effect='access'{optional}}},\
            {{name='enabled',label='Enabled',default=true,effect='ordinary'{optional}}},\
            {{name='tone',label='Tone',default='dry',choices=['dry','warm'],effect='inert'{optional}}}]"
        );
        let manifest = parse(text.as_bytes()).unwrap();
        let policy = |effect| Policy {
            effect,
            workbench: enabled,
            project: enabled,
            readable: enabled,
        };
        let expected = [
            (
                "Number",
                Setting::limit("number".into(), 5, 1..=8, policy(Effect::Inert)),
            ),
            (
                "Host",
                Setting::text("host".into(), "example.org".into(), policy(Effect::Access)),
            ),
            (
                "Enabled",
                Setting::switch("enabled".into(), true, policy(Effect::Ordinary)),
            ),
            (
                "Tone",
                Setting::choice(
                    "tone".into(),
                    "dry".into(),
                    vec!["dry".into(), "warm".into()],
                    policy(Effect::Inert),
                ),
            ),
        ]
        .map(|(label, setting)| SettingEntry {
            label: label.into(),
            setting: setting.unwrap(),
        });
        assert_eq!(manifest.settings, expected);
        assert_eq!(manifest.settings[0].setting.name(), "number");
    }
}

fn setting_error(fields: &str) -> ManifestError {
    let text = format!("{HEAD}[[settings]]\n{fields}");
    parse(text.as_bytes()).unwrap_err()
}

#[test]
fn setting_tables_require_named_fields_and_a_supported_default() {
    refuses_unnamed_tables("settings", "['a','A',true,'ordinary']");
    for key in [
        "extra=1",
        "readable='yes'",
        "workbench=[]",
        "project=1",
        "effect='access'",
    ] {
        let fields = format!("name='a'\nlabel='A'\neffect='ordinary'\ndefault=true\n{key}");
        assert!(
            matches!(setting_error(&fields), ManifestError::Malformed(_)),
            "{key}"
        );
    }
    for (fields, reason) in [
        (
            "name='a'\ndefault=true\neffect='ordinary'",
            "missing field `label`",
        ),
        (
            "name='a'\nlabel='A'\ndefault=true",
            "missing field `effect`",
        ),
        (
            "name='a'\nlabel='A'\neffect='inert'",
            "missing field `default`",
        ),
    ] {
        assert_eq!(
            setting_error(fields),
            ManifestError::Malformed(reason.into()),
            "{fields}"
        );
    }
    for (default, problem) in [
        ("-1", "invalid value: integer `-1`"),
        ("0.5", "invalid type: floating point `0.5`"),
        ("2026-01-01", "invalid type: map"),
        ("[]", "invalid type: sequence"),
        ("{}", "invalid type: map"),
    ] {
        let fields = format!("name='a'\nlabel='A'\neffect='ordinary'\ndefault={default}");
        assert_eq!(
            setting_error(&fields),
            ManifestError::Malformed(format!(
                "{problem}, expected a nonnegative integer, a string or a boolean for `default`"
            )),
            "{default}"
        );
    }
}

#[test]
fn refuses_a_nested_setting_default_on_a_small_stack() {
    let error = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            setting_error("name='a'\nlabel='A'\neffect='ordinary'\ndefault={style={tone='warm'}}")
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(
        error,
        ManifestError::Malformed(
            "invalid type: map, expected a nonnegative integer, a string or a boolean for `default`"
                .into()
        )
    );
}

#[test]
fn refuses_a_setting_default_of_many_tables_without_reading_them() {
    let key = vec!["a"; 79].join(".");
    let default = (0..14).fold("1".to_owned(), |value, _| format!("{{{key}={value}}}"));
    let fields = format!("name='a'\nlabel='A'\neffect='ordinary'\ndefault={default}");
    let error = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || setting_error(&fields))
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(
        error,
        ManifestError::Malformed(
            "invalid type: map, expected a nonnegative integer, a string or a boolean for `default`"
                .into()
        )
    );
}

#[test]
fn refuses_invalid_settings_without_echoing_unchecked_text() {
    let name = "a".repeat(60_000);
    for fields in [
        "name='a'\nlabel='A'\neffect='inert'\ndefault=1\nmin=1",
        "name='a'\nlabel='A'\neffect='inert'\ndefault=1\nmax=2",
        "name='a'\nlabel='A'\neffect='inert'\ndefault=1",
        "name='a'\nlabel='A'\neffect='access'\ndefault='x'\nmin=1",
        "name='a'\nlabel='A'\neffect='access'\ndefault='x'\nmax=1",
        "name='a'\nlabel='A'\neffect='access'\ndefault='x'\nmin=1\nmax=2",
        "name='a'\nlabel='A'\neffect='inert'\ndefault='x'\nchoices=['x']\nmin=1",
        "name='a'\nlabel='A'\neffect='inert'\ndefault='x'\nchoices=['x']\nmax=1",
        "name='a'\nlabel='A'\neffect='inert'\ndefault=1\nmin=1\nmax=2\nchoices=['x']",
        "name='a'\nlabel='A'\neffect='inert'\ndefault=true\nmin=1",
        "name='a'\nlabel='A'\neffect='inert'\ndefault=true\nmax=1",
        "name='a'\nlabel='A'\neffect='inert'\ndefault=true\nchoices=[]",
        "name='a'\nlabel='A'\neffect='other'\ndefault=true",
        "name='a'\nlabel=' '\neffect='inert'\ndefault=true",
        "name='other.a'\nlabel='A'\neffect='inert'\ndefault=true",
        "name='a'\nlabel='A'\neffect='inert'\ndefault=true\n\
         [[settings]]\nname='a'\nlabel='B'\neffect='ordinary'\ndefault=false",
        &format!("name='{name}'\nlabel='A'\neffect='inert'\ndefault='text'"),
    ] {
        assert_eq!(setting_error(fields), ManifestError::Invalid("settings"));
    }
}

#[test]
fn preserves_the_constructor_reason_with_a_checked_setting_name() {
    for (fields, expected) in [
        ("default='x'", SettingError::InertText("a".into())),
        (
            "default=1\nmin=3\nmax=2",
            SettingError::EmptyRange("a".into()),
        ),
        (
            "default=3\nmin=1\nmax=2",
            SettingError::DefaultOutOfRange("a".into()),
        ),
        (
            "default='x'\nchoices=[]",
            SettingError::DefaultOutOfRange("a".into()),
        ),
        (
            "default='x'\nchoices=['x','x']",
            SettingError::RepeatedChoice("a".into()),
        ),
        (
            "default='x'\nchoices=['x','2024']",
            SettingError::InvalidChoice("a".into()),
        ),
    ] {
        let error = setting_error(&format!("name='a'\nlabel='A'\neffect='inert'\n{fields}"));
        assert_eq!(error.to_string(), expected.to_string());
        assert_eq!(error, ManifestError::Setting(expected), "{fields}");
    }
}

#[test]
fn text_defaults_are_short_drawable_lines() {
    let text = |value: &str| {
        format!("{HEAD}[[settings]]\nname='a'\nlabel='A'\neffect='ordinary'\ndefault=\"{value}\"")
    };
    assert!(parse(text(&"é".repeat(200)).as_bytes()).is_ok());
    for value in [&"é".repeat(201), "a\\nb", "a\\u202Eb"] {
        assert_eq!(
            parse(text(value).as_bytes()),
            Err(ManifestError::Invalid("settings")),
            "{value}"
        );
    }
}

#[test]
fn verified_plugin_text_needs_workbench_approval_and_never_uses_project_values() {
    let text = format!(
        "{HEAD}[[settings]]\nname='host'\nlabel='Host'\neffect='ordinary'\ndefault='default'\nworkbench=true\nproject=true"
    );
    let inert = text.replace("ordinary", "inert");
    assert_eq!(
        embed(COMPONENT, inert.as_bytes()),
        Err(ManifestError::Setting(SettingError::InertText(
            "host".into()
        )))
    );
    let mut invalid = embed(COMPONENT, text.as_bytes()).unwrap();
    let offset = invalid
        .windows(10)
        .position(|s| s == b"'ordinary'")
        .unwrap();
    invalid[offset..offset + 10].copy_from_slice(b"'inert'   ");
    for file in [support::sign_component(&invalid), invalid] {
        let signer = TrustedKeys::built_in().signer(&file).unwrap();
        assert_eq!(
            identify(&file, signer),
            Err(ManifestError::Setting(SettingError::InertText(
                "host".into()
            )))
        );
    }
    let empty = Table::new();
    let table = |source: &str| {
        source
            .parse::<toml_edit::DocumentMut>()
            .unwrap()
            .into_table()
    };
    let workbench = table("'dev.example.hello'.host='offered'");
    let project = table("'dev.example.hello'.host='project'");
    for file in [embed(COMPONENT, text.as_bytes()).unwrap(), signed(&text)] {
        let signer = TrustedKeys::built_in().signer(&file).unwrap();
        let (identity, manifest) = identify(&file, signer).unwrap();
        let mut declarations = Declarations::default();
        declarations
            .add(
                &identity,
                manifest
                    .settings
                    .into_iter()
                    .map(|entry| entry.setting)
                    .collect(),
            )
            .unwrap();
        for (approved, expected) in [(&empty, "default"), (&workbench, "offered")] {
            let layers = Layers {
                workbench: &workbench,
                approved,
                yours: &empty,
                project: &project,
                trusted: true,
            };
            assert_eq!(
                resolve(&declarations, &layers)["dev.example.hello.host"],
                Value::Text(expected.into())
            );
        }
    }
}

#[test]
fn views_and_tool_windows_have_separate_ids() {
    let long = "a".repeat(64);
    let text = format!(
        "{HEAD}tool-windows=[{{id='table',label='Tools'}}]\n\
        [[views]]\nid='table'\nlabel='Table'\n\
        file-types=['.csv','.tar.gz','makefile','c++','_a-1','1','{long}']\n\
        [[views]]\nid='other'\nlabel='Other'\nfile-types=['.csv']"
    );
    let manifest = parse(text.as_bytes()).unwrap();
    assert_eq!(
        manifest.views,
        [
            View {
                id: "table".into(),
                label: "Table".into(),
                file_types: vec![
                    ".csv".into(),
                    ".tar.gz".into(),
                    "makefile".into(),
                    "c++".into(),
                    "_a-1".into(),
                    "1".into(),
                    long
                ]
            },
            View {
                id: "other".into(),
                label: "Other".into(),
                file_types: vec![".csv".into()]
            },
        ]
    );
}

#[test]
fn view_tables_require_a_label_an_id_and_file_types() {
    refuses_unnamed_tables("views", "['a','A',['.csv']]");
    for fields in [
        "id='a',file-types=['.csv']",
        "label='A',file-types=['.csv']",
        "id='a',label='A'",
        "id='a',label='A',file_types=['.csv']",
        "id='a',label='A',file-types=['.csv'],extra=1",
    ] {
        let text = format!("{HEAD}views=[{{{fields}}}]");
        assert!(
            matches!(parse(text.as_bytes()), Err(ManifestError::Malformed(_))),
            "{fields}"
        );
    }
}

#[test]
fn views_refuse_invalid_ids_labels_and_file_types() {
    let view = "{id='a',label='A',file-types=['.csv']}";
    let check = |items: &str| parse(format!("{HEAD}views=[{items}]").as_bytes());
    for item in [
        view.replace("'a'", "'a.b'"),
        view.replace("'A'", "' '"),
        view.replace("'.csv'", ""),
        view.replace("'.csv'", "'.csv','.csv'"),
        format!("{view},{view}"),
    ] {
        assert_eq!(check(&item), Err(ManifestError::Invalid("views")), "{item}");
    }
    for value in [
        "",
        ".",
        "..",
        "_.-+",
        "file.",
        ".CSV",
        "Makefile",
        "a/b",
        "a\\b",
        "*.csv",
        "x y",
        "a:b",
        "é",
        &"a".repeat(65),
    ] {
        let item = view.replace(".csv", value);
        assert_eq!(
            check(&item),
            Err(ManifestError::Invalid("views")),
            "{value}"
        );
    }
}
