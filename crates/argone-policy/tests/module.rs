//! Check module names and the owners allowed to claim them.

use argone_policy::module::{Identity, ModuleError, ModuleId, Owner};
use argone_policy::signature::PublicKey;

#[test]
fn accepts_ids_of_dotted_parts() {
    for text in [
        "git",
        "lang-rust",
        "dev.example.hello",
        "a.b2",
        "corex",
        "x.core",
        "console",
        "com10",
        "dev.aux",
        "a-",
        &"a".repeat(64),
        &format!("a.{}", "b".repeat(62)),
    ] {
        let id = text.parse::<ModuleId>().unwrap();
        assert_eq!(id.as_str(), text);
        assert_eq!(id.to_string(), text);
    }
}

#[test]
fn refuses_every_other_spelling() {
    assert_eq!(ModuleError::InvalidId.to_string(), "invalid module ID");
    for text in [
        "",
        " ",
        ".",
        "git.",
        ".git",
        "a..b",
        "Git",
        "git ",
        " git",
        "gi t",
        "git\n",
        "2git",
        "a.2b",
        "-git",
        "a_b",
        "a/b",
        "a\\b",
        "g\u{131}t",
        "\u{430}",
        "a\0",
        "core",
        "core.x",
        &"a".repeat(65),
        &format!("a.{}", "b".repeat(63)),
        "con",
        "prn",
        "aux.tools",
        "nul",
        "com0",
        "com1.example",
        "com9",
        "lpt0",
        "lpt9",
    ] {
        assert_eq!(
            text.parse::<ModuleId>(),
            Err(ModuleError::InvalidId),
            "{text:?}"
        );
    }
}

#[test]
fn reserves_ids_without_a_dot_for_argone() {
    assert_eq!(
        ModuleError::ReservedId.to_string(),
        "module IDs without a dot belong to Argone"
    );
    let publisher = Owner::Publisher(PublicKey([1; 32]));
    let content = Owner::Content([1; 32]);
    let git = "git".parse::<ModuleId>().unwrap();
    let plugin = "dev.git".parse::<ModuleId>().unwrap();
    for owner in [publisher, content] {
        assert_eq!(
            Identity::new(git.clone(), owner),
            Err(ModuleError::ReservedId)
        );
    }
    let builtin = Identity::new(git.clone(), Owner::Argone).unwrap();
    assert_eq!(builtin.id(), &git);
    assert_eq!(builtin.owner(), Owner::Argone);
    let signed = Identity::new(plugin.clone(), publisher).unwrap();
    let unsigned = Identity::new(plugin.clone(), content).unwrap();
    let argone = Identity::new(plugin.clone(), Owner::Argone).unwrap();
    assert_eq!(signed.id(), &plugin);
    assert_eq!(unsigned.id(), &plugin);
    assert_eq!(signed.owner(), publisher);
    assert_eq!(unsigned.owner(), content);
    assert_ne!(signed, unsigned);
    assert_ne!(argone, signed);
    assert_ne!(argone, builtin);
}
