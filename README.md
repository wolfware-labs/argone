# Argone

A fast, small desktop IDE that feels familiar to a JetBrains user, built on the
[artic](https://github.com/wolfware-labs/artic) UI framework.

You pick a **workbench** before you open a project: a preset of modules, plugins, settings, shortcuts and
theme for one kind of work. The first one is for Rust.

The native side is a small core and the editor. Everything else (Rust language support, run and test, the
terminal, Git, the debugger) is a WebAssembly module that installs and updates on its own.

## Status

Design stage. There is nothing to run yet.

- [Design](docs/design/2026-12-22-argone-ide-design.md)
- [Roadmap](ROADMAP.md)
- [Screen mockups](docs/design/screens/)

![Editor mockup with a completion popup and test results](docs/design/screens/Main.png)

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

The Argone name and logo are not covered by these licenses.
