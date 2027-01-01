//! Publish and receive events through a module's contract.

use super::contract::{refused, starts};
use super::support::{
    CHANGED, CONTRACT_TYPES, EVENT, Files, STREAM_EVENT, event_export, event_import, open,
    ping_with_exports,
};

const ANSWER: &str = r#"async (param "who" (own $caller)) (result (result u32 (error $refusal)))"#;
const SERVICE: &str = r#"
id = "test.service"
name = "Service"
version = "1.0.0"
interface = "0.1.0"
services = [{ name = "argone:test/changed@0.1", requires = [], reveals = [] }]
"#;

#[test]
fn an_event_returns_nothing_and_takes_no_stream() {
    for (signature, flat, reason) in [
        (ANSWER, "i32", "returns a value"),
        (STREAM_EVENT, "i32 i32 i32", "takes a byte stream"),
    ] {
        let mut files = Files::new();
        let component = |body| ping_with_exports(&format!("{CONTRACT_TYPES}{body}"));
        let publisher = files.add("publisher", &component(event_import(signature)));
        let subscriber = files.add_with_subscriptions(
            "subscriber",
            &component(event_export(signature, flat)),
            &["changed"],
        );
        let (host, reports) = open(&files);
        for id in [&publisher, &subscriber] {
            assert_eq!(
                refused(&host, &reports, id),
                format!("{CHANGED} edited is an event but {reason}")
            );
        }
    }
}

#[test]
fn a_service_that_is_also_a_subscription_follows_the_event_rules() {
    let manifest = format!("{SERVICE}subscriptions = ['argone:test/changed@0.1']");
    for signature in [EVENT, ANSWER] {
        let mut files = Files::new();
        let function = event_export(signature, "i32");
        let component = ping_with_exports(&format!("{CONTRACT_TYPES}{function}"));
        let id = files.add_packed(&wat::parse_str(component).unwrap(), &manifest);
        let (host, reports) = open(&files);
        if signature == EVENT {
            starts(&host, &reports, &id);
        } else {
            assert_eq!(
                refused(&host, &reports, &id),
                format!("{CHANGED} edited is an event but returns a value")
            );
        }
    }
}

#[test]
fn a_service_with_the_name_of_an_event_can_return_a_value() {
    let manifest = format!(
        "{SERVICE}events = [{{ name = 'argone:test/changed@0.1', requires = [], reveals = [] }}]"
    );
    let mut files = Files::new();
    let publisher = event_import(EVENT);
    let provider = event_export(ANSWER, "i32");
    let component = ping_with_exports(&format!("{CONTRACT_TYPES}{publisher}{provider}"));
    let id = files.add_packed(&wat::parse_str(component).unwrap(), &manifest);
    let (host, reports) = open(&files);
    starts(&host, &reports, &id);
}
