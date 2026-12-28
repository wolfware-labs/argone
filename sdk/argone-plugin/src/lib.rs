//! Rust SDK for Argone's WebAssembly modules and plugins.

#[doc(hidden)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../../wit/core",
        world: "commands-module",
        pub_export_macro: true,
        export_macro_name: "export_commands",
        default_bindings_module: "argone_plugin::bindings",
    });
}

pub use bindings::argone::core::callers::{Caller, begin};
pub use bindings::exports::argone::core::commands::Guest as Commands;

/// Export a type's [`Commands`].
#[macro_export]
macro_rules! commands {
    ($module:ident) => {
        #[cfg(target_arch = "wasm32")]
        $crate::bindings::export_commands!($module with_types_in $crate::bindings);
        #[cfg(not(target_arch = "wasm32"))]
        const _: () = {
            const fn check<T: $crate::Commands>() {}
            check::<$module>()
        };
    };
}
