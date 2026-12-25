//! Measure module IDs, manifests and identities.

use std::hint::black_box;
use std::io;

use argone_policy::manifest::{self, MAX_BYTES, MAX_ITEMS};
use argone_policy::module::{Identity, ModuleId, Owner};
use argone_policy::signature::{PublicKey, attach, signed_message};
use argone_policy::signer::Signer;
use ed25519_dalek::{Signer as _, SigningKey};
use sha2::{Digest, Sha256};

#[path = "../../../tools/bench/mod.rs"]
mod bench;

const COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";
const SMALL: &str = "id='dev.example.hello'\nname='Hello'\nversion='1.0.0'\ninterface='0.1.0'\n";

fn component(text: &[u8]) -> Vec<u8> {
    let mut file = manifest::embed(COMPONENT, text).expect("valid manifest");
    let size = 3 * 1024 * 1024;
    let payload = size - file.len() - 5;
    file.push(0);
    for shift in [0, 7, 14] {
        file.push((payload >> shift) as u8 | 0x80);
    }
    file.push((payload >> 21) as u8);
    file.push(0);
    file.resize(size, 0);
    file
}

fn main() -> io::Result<()> {
    let text = "dev.example.hello";
    let parse = || black_box(text).parse::<ModuleId>().expect("valid ID");
    let id = parse();
    assert_eq!(id.as_str(), text);

    let owner = Owner::Content([1; 32]);
    let identify = || Identity::new(black_box(&id).clone(), black_box(owner)).expect("plugin ID");
    let identity = identify();
    assert_eq!(identity.id(), &id);
    assert_eq!(identity.owner(), owner);

    bench::measure("module.id.parse", 100_000, parse)?;
    bench::measure("module.identity.new", 100_000, identify)?;

    let small = component(SMALL.as_bytes());
    let expected = manifest::parse(SMALL.as_bytes()).expect("valid manifest");
    let read = || manifest::read(black_box(&small)).expect("small manifest");
    assert_eq!(read(), expected);
    bench::measure("manifest.read.small", 10_000, read)?;

    let unsigned = || manifest::identify(black_box(&small), black_box(Signer::Unsigned)).unwrap();
    let (identity, manifest) = unsigned();
    assert_eq!(identity.id(), &id);
    assert_eq!(
        identity.owner(),
        Owner::Content(Sha256::digest(&small).into())
    );
    assert_eq!(manifest, expected);
    bench::measure("manifest.identify.unsigned.3mib", 10, unsigned)?;

    let key = SigningKey::from_bytes(&[1; 32]);
    let publisher = PublicKey(key.verifying_key().to_bytes());
    let signature = key.sign(&signed_message(&small).unwrap());
    let signed = attach(&small, publisher, &signature.to_bytes()).unwrap();
    let signer = Signer::Publisher(publisher);
    let identify = || manifest::identify(black_box(&signed), black_box(signer)).unwrap();
    let (identity, manifest) = identify();
    assert_eq!(identity.id(), &id);
    assert_eq!(identity.owner(), Owner::Publisher(publisher));
    assert_eq!(manifest, expected);
    bench::measure("manifest.identify.signed", 10_000, identify)?;

    let mut largest = SMALL.to_owned();
    let count = MAX_ITEMS / 2;
    largest.push_str("menu=[");
    for index in 0..count {
        largest.push_str(&format!("'{id}.cmd{index}',"));
    }
    largest.push_str("]\n");
    let label = "a".repeat(60);
    for index in 0..count {
        largest.push_str(&format!("[[commands]]\nid='cmd{index}'\nlabel='{label}'\n"));
    }
    let mut text = largest.into_bytes();
    text.resize(MAX_BYTES, b' ');
    let file = component(&text);
    let read = || manifest::read(black_box(&file)).expect("largest manifest");
    let manifest = read();
    assert_eq!(manifest.commands.len(), count);
    assert_eq!(manifest.menu.len(), count);
    bench::measure("manifest.read.largest", 100, read)?;

    let sections = [COMPONENT, &b"\0\x01\0".repeat(1_048_576)].concat();
    let file = manifest::embed(&sections, SMALL.as_bytes()).unwrap();
    let read = || manifest::read(black_box(&file)).expect("many sections");
    assert_eq!(read(), expected);
    bench::measure("manifest.read.sections", 10, read)
}
