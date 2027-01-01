//! Rust SDK for Argone's WebAssembly modules and plugins.

mod size;
mod state;
mod stream;

#[doc(hidden)]
pub mod bindings {
    // Only for size! expansion. This path is unsupported.
    pub use argone_message_size::VALUE_BYTES;

    wit_bindgen::generate!({
        path: "wit/core",
        inline: "
            package argone:sdk;
            world sdk {
                use argone:core/contracts@0.1.0.{byte-stream};
                include argone:core/commands-module@0.1.0;
                import argone:core/tabs@0.1.0;
                import streams: func(bytes: byte-stream);
            }
        ",
        world: "argone:sdk/sdk",
        generate_all,
        pub_export_macro: true,
        export_macro_name: "export_commands",
        default_bindings_module: "argone_plugin::bindings",
    });

    pub mod lifecycle {
        wit_bindgen::generate!({
            path: "wit/core",
            world: "lifecycle-module",
            with: {
                "argone:core/callers@0.1.0": crate::bindings::argone::core::callers,
                "argone:core/tabs@0.1.0": crate::bindings::argone::core::tabs,
            },
            pub_export_macro: true,
            export_macro_name: "export_lifecycle",
            default_bindings_module: "argone_plugin::bindings::lifecycle",
        });
    }
}

pub use bindings::argone::core::callers::{Caller, begin};
pub use bindings::argone::core::contracts::{ByteStream, Refusal};
pub use bindings::argone::core::tabs;
pub use bindings::exports::argone::core::commands::Guest as Commands;
pub use bindings::lifecycle::exports::argone::core::lifecycle::{Change, Guest as Lifecycle};
pub use size::{Size, check_size};
pub use state::State;
pub use stream::{Reader, Stopped, Writer, send};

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

/// Export a type's optional [`Lifecycle`] hook.
#[macro_export]
macro_rules! lifecycle {
    ($module:ident) => {
        #[cfg(target_arch = "wasm32")]
        $crate::bindings::lifecycle::export_lifecycle!($module with_types_in $crate::bindings::lifecycle);
        #[cfg(not(target_arch = "wasm32"))]
        const _: () = {
            const fn check<T: $crate::Lifecycle>() {}
            check::<$module>()
        };
    };
}
