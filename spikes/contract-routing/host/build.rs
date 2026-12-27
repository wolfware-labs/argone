//! Build a component that imports the stream types the core can carry.

use std::{env, fs, path::PathBuf};
use wasm_encoder::{EntityType, ImportSection, Module, TypeSection, ValType};
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let contract = "../wit/routing.wit";
    println!("cargo::rerun-if-changed={contract}");
    let mut resolve = Resolve::new();
    let package = resolve.push_file(contract)?;
    let world = resolve.select_world(&[package], Some("reference"))?;

    let mut types = TypeSection::new();
    types.ty().function([ValType::I32; 5], []);
    let mut imports = ImportSection::new();
    imports.import(
        "argone:routing/streams@0.1.0",
        "shapes",
        EntityType::Function(0),
    );
    let mut module = Module::new();
    module.section(&types).section(&imports);
    let mut bytes = module.finish();
    embed_component_metadata(&mut bytes, &resolve, world, StringEncoding::UTF8, false)?;
    let component = ComponentEncoder::default()
        .validate(true)
        .module(&bytes)?
        .encode()?;
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?);
    fs::write(out.join("reference.wasm"), component)?;
    Ok(())
}
