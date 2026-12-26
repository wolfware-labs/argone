//! A component that answers a request while the host function keeps working.

use super::support::ASYNC;

pub fn component() -> String {
    ASYNC
        .replace(
            "(global.set $set (call $new))",
            "(call $return (i32.const 42)) (global.set $set (call $new))",
        )
        .replace(
            "call $done))\n    (core instance",
            "i32.const 0))\n    (core instance",
        )
        .replace("(call $return (global.get $returned))", "unreachable")
}
