//! Parse and format Rust source to give the startup benchmarks a larger guest.

wit_bindgen::generate!({
    path: "../wit",
    world: "module",
});

struct RustFormatter;

impl Guest for RustFormatter {
    async fn format(source: String) -> String {
        let file = syn::parse_file(&source).expect("expected Rust source");
        prettyplease::unparse(&file)
    }
}

export!(RustFormatter);
