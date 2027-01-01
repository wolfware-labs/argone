//! The errors a module can return to its caller.

wasmtime::component::bindgen!({
    path: "../../sdk/argone-plugin/wit/core",
    inline: "package argone:host;
        world host {
            use argone:core/contracts@0.1.0.{refusal};
        }",
});
