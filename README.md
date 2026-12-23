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

See [Contributing](CONTRIBUTING.md) for how to sign the [Contributor License Agreement](CLA.md).

Apache License 2.0 ([LICENSE](LICENSE), [NOTICE](NOTICE)). Unless you explicitly state otherwise, a
contribution you submit is licensed the same way.

The Argone name and logo are not covered by the license.
