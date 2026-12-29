//! Check the closed set of capability names and network hosts.

use argone_policy::capability::{Capability, CapabilityError};

#[test]
fn a_capability_error_describes_the_problem() {
    let error: &dyn std::error::Error = &CapabilityError;
    assert_eq!(error.to_string(), "invalid capability");
}

#[test]
fn only_access_to_project_files_belongs_to_one_project() {
    for (name, project) in [
        ("read-files", true),
        ("write-files", true),
        ("write-git", true),
        ("write-argone", true),
        ("watch-files", true),
        ("search", true),
        ("read-sources", false),
        ("run-programs", false),
        ("terminal", false),
        ("storage", false),
        ("network:example.com", false),
    ] {
        assert_eq!(
            name.parse::<Capability>().unwrap().is_for_project(),
            project,
            "{name}"
        );
    }
}

#[test]
fn names_have_one_spelling() {
    for (name, expected) in [
        ("read-files", Capability::ReadFiles),
        ("write-files", Capability::WriteFiles),
        ("write-git", Capability::WriteGit),
        ("write-argone", Capability::WriteArgone),
        ("watch-files", Capability::WatchFiles),
        ("search", Capability::Search),
        ("read-sources", Capability::ReadSources),
        ("run-programs", Capability::RunPrograms),
        ("terminal", Capability::Terminal),
        ("storage", Capability::Storage),
        (
            "network:example.com",
            Capability::Network("example.com".into()),
        ),
    ] {
        assert_eq!(name.parse::<Capability>().unwrap(), expected);
        assert_eq!(expected.to_string(), name);
    }
    for name in [
        "",
        "read",
        "Read-files",
        "write-git ",
        " search",
        "storage:a",
        "network",
        "network:",
        "Network:a",
    ] {
        assert_eq!(name.parse::<Capability>(), Err(CapabilityError), "{name:?}");
    }
}

#[test]
fn network_takes_a_lowercase_dns_name() {
    let label = "a".repeat(63);
    let longest = format!("{label}.{label}.{label}.{}", "b".repeat(61));
    assert_eq!(longest.len(), 253);
    for host in [
        "a",
        "localhost",
        "a-b.example",
        "1.2.a3",
        "xn--bcher-kva.example",
        &label,
        &longest,
    ] {
        let name = format!("network:{host}");
        let capability = name.parse::<Capability>().unwrap();
        assert_eq!(capability, Capability::Network(host.into()));
        assert_eq!(capability.to_string(), name);
    }
    for host in [
        ".",
        ".host",
        "host.",
        "a..b",
        "a.-b.c",
        "a.b-.c",
        "-host",
        "host-",
        "_a.b",
        "a.1b",
        "123",
        "127.0.0.1",
        "::1",
        "[::1]",
        "example.com:443",
        "*.example.com",
        "user@host",
        "a/b",
        "example.com?x",
        "é.org",
        "a.B",
        "Localhost",
        "a b",
        "host ",
        " host",
        &format!("{label}a.example"),
        &format!("{longest}c"),
    ] {
        assert_eq!(
            format!("network:{host}").parse::<Capability>(),
            Err(CapabilityError),
            "{host:?}"
        );
    }
}
