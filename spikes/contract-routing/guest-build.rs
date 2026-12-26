//! Omit only the nested borrow that wit-bindgen cannot lift for a Rust export.

use std::{env, fs, path::PathBuf};

fn main() {
    let path = match env!("CARGO_PKG_NAME") {
        "contract-routing-guest" => "../wit/routing.wit",
        "contract-routing-other-guest" => "../wit-other/routing.wit",
        name => panic!("unexpected guest {name}"),
    };
    println!("cargo::rerun-if-changed={path}");
    let wit = fs::read_to_string(path).unwrap();
    let mut lines: Vec<_> = wit.lines().collect();
    let count = lines.len();
    lines.retain(|line| !line.trim_start().starts_with("attach:"));
    assert_eq!(lines.len() + 1, count);
    let source = lines.join("\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(
        out.join("bindings.rs"),
        format!(r#"wit_bindgen::generate!({{inline: {source:?}, world: "module"}});"#),
    )
    .unwrap();
}
