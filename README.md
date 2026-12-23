# Argone

A fast, small desktop shell for tools, built on the [artic](https://github.com/wolfware-labs/artic) UI
framework. What it is comes from the **workbench** you pick. The first one makes it an IDE with a familiar layout and
keymap.

A workbench is a preset of modules, plugins, settings, shortcuts and theme for one kind of work, picked before
you open a project. It can change the application completely: the editor is one module, and a workbench with
other modules (a spreadsheet, say) makes a different application on the same core. The first release ships the
code IDE only, with two workbenches: Rust and
Plain text.

The native side is one program: a small core, which knows nothing about text or code, and the editor.
Everything else (Rust language support, run and test, the
terminal, Git, the debugger) is a WebAssembly module that installs and updates on its own.

## Status

Design stage. There is nothing to run yet.

- [Design](docs/design/2026-12-22-argone-ide-design.md)
- [Roadmap](ROADMAP.md)
- [Workspace layout and build commands](docs/layout.md)
- [Screen mockups](docs/design/screens/)

![Editor mockup with a completion popup and test results](docs/design/screens/Main.png)

## License

Apache License 2.0 ([LICENSE](LICENSE), [NOTICE](NOTICE)). Contributions are made under the
[Contributor License Agreement](CLA.md); [Contributing](CONTRIBUTING.md) says how to sign it.

The Argone name and logo are not covered by the license.
