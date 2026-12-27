//! Check the manifest bytes, declarations and module identity.

use argone_policy::manifest::{CommandRef, Entry, ManifestError, embed, identify, parse, read};
use argone_policy::module::{ModuleError, ModuleId, Owner};
use argone_policy::signature::{PublicKey, attach, signed_message, verify};
use argone_policy::signer::{Signer, TrustedKeys};
use argone_policy::version::Version;
use ed25519_dalek::{Signer as _, SigningKey};
use sha2::{Digest, Sha256};

const COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";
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
services = ['argone:text/changes@0.1.0']
subscriptions = ['argone:text/saved@0.1.0']
menu = ['dev.example.hello.greet', 'git.commit']
toolbar = ['dev.example.hello.greet']

[[commands]]
id = 'greet'
label = 'Say hello'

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
    assert_eq!(manifest.services, ["argone:text/changes@0.1.0"]);
    assert_eq!(manifest.subscriptions, ["argone:text/saved@0.1.0"]);
    assert_eq!(
        manifest.commands,
        [Entry {
            id: "greet".into(),
            label: "Say hello".into()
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

fn signed(text: &str) -> Vec<u8> {
    let file = embed(COMPONENT, text.as_bytes()).unwrap();
    let key = SigningKey::from_bytes(&[1; 32]);
    let signature = key.sign(&signed_message(&file).unwrap());
    attach(
        &file,
        PublicKey(key.verifying_key().to_bytes()),
        &signature.to_bytes(),
    )
    .unwrap()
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
        "commands = [['greet', 'Say hello']]",
        "tool-windows = [['log', 'Greetings']]",
        "menu = 'item'",
        "tool_windows = []",
        "commands = [{id='one', label='One', extra=1}]",
        "commands = [{id='one', label='One', extra='two'}]",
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
    let inline = format!("{HEAD}\"commands\" = [{{id='greet',label=\"Say \\u0068ello\"}}]\n");
    let tables = format!("{HEAD}[[commands]]\nid='greet'\nlabel='Say hello'\n");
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
        assert_eq!(message.chars().count(), 203);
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
        let commands = "commands=[{id='greet', label='Say hello'}]";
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
    for field in ["services", "subscriptions"] {
        for value in [
            "'a','a'",
            "''",
            "'X'",
            "'a b'",
            "'a_'",
            &format!("'{}'", "a".repeat(129)),
        ] {
            assert_eq!(
                parse(format!("{HEAD}{field}=[{value}]").as_bytes()),
                Err(ManifestError::Invalid(field)),
                "{value}"
            );
        }
        assert!(
            parse(
                format!(
                    "{HEAD}{field}=['{}', '@@::', 'a@1.0.0', 'a']",
                    "a".repeat(128)
                )
                .as_bytes()
            )
            .is_ok()
        );
    }
    for field in ["commands", "tool-windows"] {
        for value in [
            "{id='a.b',label='A'}",
            "{id='a',label='A'},{id='a',label='B'}",
        ] {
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

#[test]
fn limits_size_and_items() {
    let mut text = HEAD.as_bytes().to_vec();
    text.resize(65_536, b' ');
    assert!(parse(&text).is_ok());
    text.push(b' ');
    assert_eq!(parse(&text), Err(ManifestError::TooLarge));
    assert_eq!(embed(COMPONENT, &text), Err(ManifestError::TooLarge));

    let services = |count| {
        let mut text = format!("{HEAD}services = [");
        for i in 0..count {
            text.push_str(&format!("'s{i}',"));
        }
        text.push(']');
        text
    };
    assert_eq!(
        parse(services(257).as_bytes()),
        Err(ManifestError::TooManyItems)
    );
    let mut items = services(251);
    items.push_str("\nsubscriptions=['a']\nmenu=['x.a']\ntoolbar=['x.a']\n");
    items.push_str("commands=[{id='a',label='A'}]\ntool-windows=[{id='a',label='A'}]");
    assert!(parse(items.as_bytes()).is_ok());
    let extra = items.replace("subscriptions=['a']", "subscriptions=['a','b']");
    assert_eq!(parse(extra.as_bytes()), Err(ManifestError::TooManyItems));
    let deep = format!("{HEAD}services = {}", "[".repeat(30_000));
    assert!(matches!(
        parse(deep.as_bytes()),
        Err(ManifestError::Malformed(_))
    ));
}
