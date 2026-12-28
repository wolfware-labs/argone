//! A native provider of the notes contract.

use abi::{Caller, Provider, Value};

pub(super) struct Notes;

impl Provider for Notes {
    fn exports(&self, interface: &str, function: &str) -> bool {
        interface == "argone:routing/notes@0.1.0" && matches!(function, "find" | "read" | "pieces")
    }

    fn call(&self, _caller: &dyn Caller, function: &str, args: &[Value]) -> Option<Value> {
        match (function, args) {
            ("find", [Value::Text(prefix)]) => {
                let id = if prefix == "wrong" {
                    Value::Text("99".into())
                } else {
                    Value::U32(99)
                };
                let (id_name, title_name) = if prefix == "swapped" {
                    ("title", "id")
                } else {
                    ("id", "title")
                };
                Some(Value::List(vec![Value::Record(vec![
                    (id_name, id),
                    (title_name, Value::Text(format!("{prefix}st"))),
                    ("tags", Value::List(vec![Value::Text("native".into())])),
                ])]))
            }
            ("read", [Value::U64(size)]) => {
                let size = *size;
                let chunks = (0..size).step_by(65536).map(move |start| {
                    (start..start.saturating_add(65536).min(size))
                        .map(|n| n as u8)
                        .collect()
                });
                Some(Value::Stream(Box::new(chunks)))
            }
            ("pieces", [Value::U64(_)]) => Some(Value::Stream(Box::new(std::iter::once(vec![1])))),
            _ => None,
        }
    }
}
