//! Check manifest contract names and the versions components use.

use argone_policy::contract::{ContractError, ContractName};

#[test]
fn short_names_round_trip() {
    for text in [
        "argone:text/changes@0.1",
        "argone:core-text/window@0.1",
        "argone:text/core@0.1",
        "argone:text-2/a-1b@12",
        "argone:a/b@1",
        "argone:a1-b-2/c3-4-d@0.18446744073709551615",
        "argone:a/b@18446744073709551615",
    ] {
        let name = text.parse::<ContractName>().unwrap();
        assert_eq!(name.as_str(), text);
        assert_eq!(name.to_string(), text);
    }
}

#[test]
fn reserves_the_core_package() {
    assert_eq!(
        "argone:core/window@0.1".parse::<ContractName>(),
        Err(ContractError::Invalid)
    );
    assert_eq!(
        ContractName::from_interface("argone:core/window@0.1.0"),
        Err(ContractError::Invalid)
    );
}

#[test]
fn refuses_other_spellings() {
    assert_eq!(ContractError::Invalid.to_string(), "invalid contract name");
    for text in [
        "",
        "text/changes@1",
        "other:text/changes@1",
        "Argone:text/changes@1",
        "argone:Text/changes@1",
        "argone:text/CHANGES@1",
        "argone:/changes@1",
        "argone:text/@1",
        "argone:text@1",
        "argone:text/nested/changes@1",
        "argone:text:inner/changes@1",
        "argone:2text/changes@1",
        "argone:text/2changes@1",
        "argone:-text/changes@1",
        "argone:text/changes-@1",
        "argone:text--2/changes@1",
        "argone:text/some_changes@1",
        "argone:tëxt/changes@1",
        "argone:text/changes @1",
        "argone:text/changes@1 ",
        "argone:text/changes",
        "argone:text/changes@",
        "argone:text/changes@1@2",
        "argone:text/changes@0",
        "argone:text/changes@0.0",
        "argone:text/changes@0.01",
        "argone:text/changes@1.2",
        "argone:text/changes@01",
        "argone:text/changes@+1",
        "argone:text/changes@0.+1",
        "argone:text/changes@0.1-rc",
        "argone:text/changes@18446744073709551616",
        "argone:text/changes@0.18446744073709551616",
    ] {
        assert_eq!(
            text.parse::<ContractName>(),
            Err(ContractError::Invalid),
            "{text:?}"
        );
    }
}

#[test]
fn keeps_the_minor_below_one() {
    let name = ContractName::from_interface("argone:text/changes@0.1.3").unwrap();
    assert_eq!(name.as_str(), "argone:text/changes@0.1");
}

#[test]
fn keeps_only_the_major_from_one_on() {
    let name = ContractName::from_interface("argone:text/changes@1.2.3").unwrap();
    assert_eq!(name.as_str(), "argone:text/changes@1");
}

#[test]
fn refuses_zero_major_and_minor() {
    let name = "argone:text/changes@0.0.3";
    assert_eq!(
        ContractName::from_interface(name),
        Err(ContractError::Invalid)
    );
    assert_eq!(name.parse::<ContractName>(), Err(ContractError::Invalid));
}

#[test]
fn refuses_suffixes() {
    for name in [
        "argone:text/changes@0.1.3-rc.1",
        "argone:text/changes@0.1.3+build",
    ] {
        assert_eq!(
            ContractName::from_interface(name),
            Err(ContractError::Invalid),
            "{name}"
        );
        assert_eq!(
            name.parse::<ContractName>(),
            Err(ContractError::Invalid),
            "{name}"
        );
    }
}

#[test]
fn a_component_needs_a_full_version() {
    for name in [
        "argone:text/changes",
        "argone:text/changes@0.1",
        "argone:text/changes@1",
        "argone:text/changes@1.2.18446744073709551616",
        "argone:text/changes@1.02.3",
        "other:text/changes@1.2.3",
        "argone:text/changes-@1.2.3",
    ] {
        assert_eq!(
            ContractName::from_interface(name),
            Err(ContractError::Invalid),
            "{name}"
        );
    }
}

#[test]
fn a_full_version_in_a_manifest_names_the_short_form() {
    for (full, short) in [
        ("argone:text/changes@0.1.3", "argone:text/changes@0.1"),
        ("argone:text/changes@2.0.0", "argone:text/changes@2"),
    ] {
        let error = full.parse::<ContractName>().unwrap_err();
        assert_eq!(error, ContractError::FullVersion(short.parse().unwrap()));
        assert!(error.to_string().contains(short));
    }
}

#[test]
fn limits_the_short_name_to_128_bytes() {
    for (length, version, full_version) in [(117, "1", "1.0.0"), (115, "0.1", "0.1.3")] {
        let name = |n, v| format!("argone:a/{}@{v}", "b".repeat(n));
        let short = name(length, version);
        let full = name(length, full_version);
        assert_eq!(short.len(), 128);
        let expected = short.parse::<ContractName>().unwrap();
        assert_eq!(ContractName::from_interface(&full).unwrap(), expected);
        assert_eq!(
            full.parse::<ContractName>(),
            Err(ContractError::FullVersion(expected))
        );

        let short = name(length + 1, version);
        let full = name(length + 1, full_version);
        assert_eq!(short.len(), 129);
        assert_eq!(short.parse::<ContractName>(), Err(ContractError::Invalid));
        assert_eq!(
            ContractName::from_interface(&full),
            Err(ContractError::Invalid)
        );
        assert_eq!(full.parse::<ContractName>(), Err(ContractError::Invalid));
    }
}
