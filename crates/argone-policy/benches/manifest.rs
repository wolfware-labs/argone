//! Measure module IDs, manifests and identities.

use std::fs;
use std::hint::black_box;
use std::io;
use std::path::Path;

use argone_policy::capability::Capability;
use argone_policy::contract::ContractName;
use argone_policy::manifest::{self, ExportError, MAX_BYTES, MAX_ITEMS};
use argone_policy::module::{Identity, ModuleId, Owner};
use argone_policy::module_file::{FileError, ModuleFile};
use argone_policy::signature::{PublicKey, attach, signed_message};
use argone_policy::signer::{Signer, TrustedKeys};
use argone_policy::text::shorten;
use ed25519_dalek::{Signer as _, SigningKey};
use sha2::{Digest, Sha256};

#[path = "../../../tools/bench/mod.rs"]
mod bench;
#[path = "../tests/support/mod.rs"]
mod support;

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

fn refused(dir: &Path, id: &ModuleId, signed: &[u8]) -> io::Result<()> {
    let keys = TrustedKeys::built_in();
    let missing = dir.join("missing.wasm");
    let damaged = dir.join("damaged.wasm");
    let empty = dir.join("empty.wasm");
    let other = dir.join("other.wasm");
    let newer = dir.join("newer.wasm");
    let mut bytes = signed.to_vec();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&damaged, bytes)?;
    fs::write(&empty, COMPONENT)?;
    for (path, text) in [
        (&other, SMALL.replace("hello", "other")),
        (&newer, SMALL.replace("0.1.0", "0.2.0")),
    ] {
        fs::write(path, manifest::embed(COMPONENT, text.as_bytes()).unwrap())?;
    }

    let check = || {
        let read = |path: &Path, limit| {
            ModuleFile::read(black_box(path.to_owned()), id, &keys, limit).unwrap_err()
        };
        [
            read(&missing, 64 << 20),
            read(&damaged, 1),
            read(&damaged, 64 << 20),
            read(&empty, 64 << 20),
            read(&other, 64 << 20),
            read(&newer, 64 << 20),
        ]
    };
    assert!(matches!(
        check(),
        [
            FileError::Io(_),
            FileError::TooLarge,
            FileError::Signature(_),
            FileError::Manifest(_),
            FileError::WrongId { .. },
            FileError::Interface(_),
        ]
    ));
    bench::measure("module_file.refused", 10, || {
        check().map(|error| error.to_string())
    })
}

fn contracts() -> io::Result<()> {
    let short = ["argone:text/changes@0.1", "argone:text/changes@1"];
    let parse = || black_box(short).map(|text| text.parse::<ContractName>().unwrap());
    assert_eq!(parse().each_ref().map(ContractName::as_str), short);
    bench::measure("contract.parse", 100_000, parse)?;

    let full = ["argone:text/changes@0.1.3", "argone:text/changes@1.2.3"];
    let convert = || black_box(full).map(|text| ContractName::from_interface(text).unwrap());
    assert_eq!(convert(), parse());
    bench::measure("contract.from_interface", 100_000, convert)?;

    let invalid = [
        full[0],
        "argone:text/changes@1.2.3-rc",
        "other:text/changes@1",
        "argone:core/window@0.1",
    ];
    let refuse =
        || black_box(invalid).map(|text| text.parse::<ContractName>().unwrap_err().to_string());
    let messages = refuse();
    assert!(messages[0].contains(short[0]));
    assert_eq!(messages[1], "invalid contract name");
    assert_eq!(messages[2], "invalid contract name");
    assert_eq!(messages[3], "invalid contract name");
    bench::measure("contract.refused", 100_000, refuse)
}

fn exports() -> io::Result<()> {
    let callers = || {
        black_box([
            "argone:core/callers@0.1.3",
            "argone:core/callers@0.2.0",
            "argone:core/callers@0.1",
            "argone:test/callers@0.1.0",
        ])
        .map(manifest::is_callers)
    };
    assert_eq!(callers(), [true, false, false, false]);
    bench::measure("manifest.callers", 100_000, callers)?;

    let mut text =
        format!("{SMALL}[[commands]]\nid='greet'\nlabel='Hello'\nrequires=[]\nreveals=[]\n");
    let commands = manifest::parse(text.as_bytes()).unwrap();
    let interface = "argone:core/commands@0.1.0";
    let mut names = Vec::with_capacity(MAX_ITEMS + 1);
    names.push(interface.to_owned());
    names.push("argone:core/lifecycle@0.1.0".to_owned());
    for index in 0..MAX_ITEMS - 1 {
        let name = format!("argone:test/s{index}@0.1");
        text.push_str(&format!(
            "[[services]]\nname='{name}'\nrequires=[]\nreveals=[]\n"
        ));
        names.push(format!("{name}.0"));
    }
    let provider = manifest::parse(text.as_bytes()).unwrap();
    assert_eq!(provider.services.len(), MAX_ITEMS - 1);
    assert_eq!(provider.commands.len(), 1);
    let check = || {
        black_box(&provider)
            .check_exports(black_box(&names).iter().map(String::as_str))
            .unwrap()
    };
    check();
    bench::measure("manifest.exports", 1_000, check)?;

    let text = format!("{SMALL}subscriptions=['argone:test/changed@0.1']");
    let listener = manifest::parse(text.as_bytes()).unwrap();
    let refuse = || {
        let listener = black_box(&listener);
        [
            listener.check_exports(["argone:test/ping"]).unwrap_err(),
            listener
                .check_exports(["argone:test/ping@0.1.0", "argone:test/ping@0.1.3"])
                .unwrap_err(),
            black_box(&provider).check_exports([]).unwrap_err(),
            listener
                .check_exports(["argone:test/changed@0.1.0", "argone:test/ping@0.1.0"])
                .unwrap_err(),
            black_box(&commands).check_exports([]).unwrap_err(),
            listener.check_exports([interface]).unwrap_err(),
        ]
    };
    assert!(matches!(
        refuse(),
        [
            ExportError::Name(_),
            ExportError::Repeated { .. },
            ExportError::Missing(_),
            ExportError::Undeclared(_),
            ExportError::MissingCommands,
            ExportError::UndeclaredCommands(_),
        ]
    ));
    bench::measure("manifest.exports.refused", 10_000, || {
        refuse().map(|error| error.to_string())
    })
}

fn main() -> io::Result<()> {
    contracts()?;
    exports()?;
    let longer = format!("\n{}\0", "x".repeat(59));
    let large = "a".repeat(1 << 20);
    let titles = || black_box(["main.rs", &longer, &large]).map(shorten);
    assert_eq!(
        titles(),
        [
            "main.rs".to_owned(),
            format!(" {}…{} ", "x".repeat(29), "x".repeat(28)),
            format!("{}…{}", "a".repeat(30), "a".repeat(29)),
        ]
    );
    bench::measure("label.shorten", 10_000, titles)?;
    let label = "a".repeat(63);
    let host = format!("{label}.{label}.{label}.{}", "b".repeat(61));
    assert_eq!(host.len(), 253);
    let network = format!("network:{host}");
    let parse =
        || black_box(["read-files", &network]).map(|name| name.parse::<Capability>().unwrap());
    assert_eq!(parse(), [Capability::ReadFiles, Capability::Network(host)]);
    bench::measure("capability.parse", 100_000, parse)?;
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

    let malformed = format!("{SMALL}\"{}\" = 1", "a".repeat(60_000));
    let refuse = || manifest::parse(black_box(malformed.as_bytes())).unwrap_err();
    let manifest::ManifestError::Malformed(reason) = refuse() else {
        panic!("expected an unknown field");
    };
    assert_eq!(reason.chars().count(), 403);
    assert!(reason.ends_with("..."));
    bench::measure("manifest.parse.refused", 100, refuse)?;

    let mut overlap = format!("{SMALL}subscriptions=[");
    let mut services = String::from("services=[");
    for i in 0..MAX_ITEMS / 2 - 1 {
        overlap.push_str(&format!("'argone:test/e{i}@1',"));
        services.push_str(&format!(
            "{{name='argone:test/s{i}@1',requires=[],reveals=[]}},"
        ));
    }
    overlap.push_str("'argone:test/shared@1']\n");
    overlap.push_str(&services);
    overlap.push_str("{name='argone:test/shared@1',requires=[],reveals=[]}]");
    let refuse = || manifest::parse(black_box(overlap.as_bytes())).unwrap_err();
    assert_eq!(refuse(), manifest::ManifestError::Invalid("subscriptions"));
    bench::measure("manifest.parse.overlap", 100, refuse)?;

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

    let dir = support::directory(Path::new(env!("CARGO_TARGET_TMPDIR")), "module-file-bench");
    let path = dir.join("module.wasm");
    let keys = TrustedKeys::built_in();
    let limit = 64 << 20;
    let open = || ModuleFile::read(black_box(path.clone()), black_box(&id), &keys, limit).unwrap();
    fs::write(&path, &small)?;
    let file = open();
    assert_eq!(file.manifest(), &expected);
    assert_eq!(file.read_again(limit).unwrap(), small);
    bench::measure("module_file.unsigned.3mib", 10, open)?;

    fs::write(&path, &signed)?;
    let file = open();
    assert_eq!(file.identity(), &identity);
    assert_eq!(file.manifest(), &expected);
    bench::measure("module_file.read.3mib", 10, open)?;

    let again = || black_box(&file).read_again(limit).unwrap();
    assert_eq!(again(), signed);
    bench::measure("module_file.again.3mib", 10, again)?;
    refused(&dir, &id, &signed)?;
    fs::remove_dir_all(dir)?;

    largest_manifest(&id)?;

    let sections = [COMPONENT, &b"\0\x01\0".repeat(1_048_576)].concat();
    let file = manifest::embed(&sections, SMALL.as_bytes()).unwrap();
    let read = || manifest::read(black_box(&file)).expect("many sections");
    assert_eq!(read(), expected);
    bench::measure("manifest.read.sections", 10, read)
}

fn largest_manifest(id: &ModuleId) -> io::Result<()> {
    let mut largest = format!(
        "{SMALL}\
        capabilities=['read-files','network:example.org','storage']\n\
        services=[{{name='argone:text/changes@0.1',requires=['read-files'],reveals=[]}}]\n\
        events=[{{name='argone:text/changed@0.1',requires=[],reveals=['read-files']}}]\n\
        subscriptions=['argone:text/saved@0.1']\n\
        settings=[\
          {{name='max',label='Max',effect='inert',default=1,min=0,max=2,project=true}},\
          {{name='host',label='Host',effect='access',default='example.org',workbench=true}},\
          {{name='enabled',label='Enabled',effect='ordinary',default=true,readable=true}},\
          {{name='tone',label='Tone',effect='ordinary',default='dry',choices=['warm','dry']}}]\n\
        tool-windows=[{{id='log',label='Log'}}]\n\
        views=[{{id='table',label='Table',file-types=['.csv','.tsv']}},\
               {{id='build',label='Build',file-types=['makefile']}}]\n\
        toolbar=['{id}.cmd0']\n"
    );
    let count = (MAX_ITEMS - 14) / 2;
    largest.push_str("menu=[");
    for index in 0..count {
        largest.push_str(&format!("'{id}.cmd{index}',"));
    }
    largest.push_str("]\n");
    let label = "a".repeat(60);
    for index in 0..count {
        largest.push_str(&format!(
            "[[commands]]\nid='cmd{index}'\nlabel='{label}'\n\
             requires=['network:example.org']\nreveals=[]\n"
        ));
    }
    let mut text = largest.into_bytes();
    assert!(text.len() <= MAX_BYTES);
    text.resize(MAX_BYTES, b' ');
    let file = component(&text);
    let read = || manifest::read(black_box(&file)).expect("largest manifest");
    let manifest = read();
    assert_eq!(manifest.commands.len(), count);
    assert_eq!(manifest.menu.len(), count);
    assert_eq!(
        manifest.capabilities.len()
            + manifest.services.len()
            + manifest.events.len()
            + manifest.subscriptions.len()
            + manifest.commands.len()
            + manifest.settings.len()
            + manifest.views.len()
            + manifest.tool_windows.len()
            + manifest.menu.len()
            + manifest.toolbar.len(),
        MAX_ITEMS
    );
    bench::measure("manifest.read.largest", 100, read)
}
