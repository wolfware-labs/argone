# Roadmap

The [design](docs/design/2026-12-22-argone-ide-design.md) says what Argone is and owns its rules. This file
orders the work. Each issue holds the checks that close it, and links to a rule instead of repeating it.
The core is a shell and knows nothing about text or code: the IDE is the first thing a workbench makes of it.
Each capability has an ID used by issues and commits. Every milestone after M0 measures the performance
figures it touches and publishes them as they are.

| Release line | Milestones | Meaning |
|---|---|---|
| MVP | M0 to M7 | Daily Rust work through the Rust workbench, and plugins you can write |
| After the MVP | M8, M9 | Settings that follow you, and shared workbenches and plugins |

At the MVP, Argone ships as a Linux package. On macOS and Windows it builds from source and passes its tests, with no
package yet. Packages for them come in a later milestone.

## M0: Groundwork and proof

Done when: CI on Linux, macOS and Windows, the module boundary check and benchmarks exist, and each spike has a written result with numbers.

- [x] **C0.1 Workspace and repository layout:** the crates of the design exist and build.
- [x] **C0.2 CI on three platforms:** format, lint, tests and build run on every pull request.
- [x] **C0.3 Module boundary check:** CI fails when a module depends on another module.
- [x] **C0.4 Benchmark harness:** a shared timer and a Linux memory probe write records in one format, and the result tables are generated from them. C2.2 measures startup and C2.7 measures memory.
- [ ] **C0.5 Spike: drawing code with artic:** a 10,000-line file scrolls and accepts typing; keypress-to-frame and memory are reported.
- [x] **C0.6 Spike: WASM call and copy cost:** the latency of component calls, streams and passing large text is reported.
- [ ] **C0.7 Spike: terminal output through WASM:** throughput and echo latency of a terminal running as a module are reported.
- [x] **C0.9 Spike: reused crates on WASM:** we know which OpenIDEA crates compile to WASM and what each needs from the host.
- [x] **C0.10 Decision: contribution terms:** outside contributions need the [Contributor License Agreement](CLA.md).

## M1: Core and module system

Done when: A sample plugin written with the SDK installs from disk and works after you approve what it
asks for, a signed update file replaces one of Argone's WASM modules, an untrusted project starts no
process, the IDE builds and passes with each WASM module left out, a sample module fills the main area
without the editor, and the Linux package installs. Argone's first real WASM modules come in M2, so until
then the minimal module (`features/minimal`) takes their place in these checks.

- [ ] **C1.1 Window and shell layout:** menus, toolbar, tool window stripes, main area and status bar, filled by modules through named slots; the editor is one module among them. A plugin's view shows the plugin's name in a frame the core draws. The shell draws module menus and buttons from manifests and provides tabs and the dialog for [C1.22](docs/design/2026-12-22-argone-ide-design.md#lifecycle-hook).
- [x] **C1.2 Module registry and activation:** a workbench decides which modules are enabled; a module that is not enabled never runs, and a WASM one is not loaded.
- [x] **C1.19 Policy crate:** the module registry and signature checks, and later settings layers, trust, grants, manifests and archives, live in a crate with no UI, no WASM runtime and no unsafe code. It comes right after C1.2.
- [x] **C1.20 Caller chain:** the core issues the handle that carries a request's chain of callers and refuses a request without one; a module asks for its own handle for work it starts itself. A prototype covers a direct call, a deferred call, a timer and a request without a handle. It comes before C1.3, C1.7 and C1.8.
- [x] **C1.21 Module manifest:** a module's file carries its ID, version and interface version in one section, with one reader, set limits and a tool that writes it before signing. It comes before C1.6, C1.7 and C1.8.
- [ ] **C1.3 Commands and keymap:** every action is a command; the defaults are Argone's own table, delivered here, and each can be changed.
- [x] **C1.4 Layered settings:** defaults, workbench, your changes and project settings resolve in that order; each setting declares which layers may set it; an untrusted project sets only inert editor settings, and no project sets a program, its arguments, its environment or a network host. Every store that windows share follows the design's one rule for changing it.
- [x] **C1.23 Settings store folder on Windows:** the policy crate picks the settings folder on each system. Every store that windows share refuses a folder other users can open, including through Windows permissions or a macOS access list, and missing folders are created private.
- [ ] **C1.6 WASM host:** modules run off the UI thread with time and memory limits, and a failing one is stopped and reported.
- [ ] **C1.7 Plugin interface and SDK:** version 0.x of the WIT files, with a core package and one package per contract between modules, and the Rust SDK, which builds a plugin as one WASM file with an optional publisher signature. The manifest inside declares the plugin's capabilities, what it adds and the events it subscribes to.
- [ ] **C1.8 Host services and capabilities:** files, search, processes, terminals and network, each behind a declared and granted capability. Implement the file dialog, document handles and the [access rules](docs/design/2026-12-22-argone-ide-design.md#access-rules), including search and withdrawal. The design's access test, with a plugin that has no grants, passes.
- [ ] **C1.22 Lifecycle hook:** implement the [lifecycle hook](docs/design/2026-12-22-argone-ide-design.md#lifecycle-hook) for changes and exits.
- [ ] **C1.9 Shared views:** list, tree, table, form and popup views that modules fill and the core draws.
- [ ] **C1.10 Plugin install from disk:** a sample plugin installs, updates and uninstalls; an update that wants more asks again. An invalid publisher signature refuses the install, and a version that is not newer is refused unless confirmed. Use [C1.22](docs/design/2026-12-22-argone-ide-design.md#lifecycle-hook) for replacement and the [access rules](docs/design/2026-12-22-argone-ide-design.md#access-rules) for removal.
- [ ] **C1.11 Project trust enforcement:** the host services start no process for an untrusted project. Trust belongs to a folder's path and filesystem identity, and a replaced folder asks again.
- [ ] **C1.12 Module signing:** signatures on Argone's WASM modules cover id, version, interface version, manifest and code; the core holds the list of trusted keys, a key is replaced or revoked by a new release, and where the private keys live is decided.
- [ ] **C1.13 Module packaging:** each of Argone's WASM modules builds into its own signed file, starting with the minimal module.
- [ ] **C1.14 Module updates from a file:** install a newer version of one of Argone's WASM modules; a version that is not newer is refused unless confirmed; a damaged one, one signed by an unlisted key, or one with an interface version the core does not support falls back to the shipped copy. A newer shipped copy replaces an installed one, unless you confirmed keeping the older one. Use [C1.22](docs/design/2026-12-22-argone-ide-design.md#lifecycle-hook) for replacement.
- [ ] **C1.15 Module storage and toolchain sources:** private storage bound to the module's identity, and a read grant over toolchain and dependency sources limited to roots the core chooses.
- [ ] **C1.16 Absent-module tests:** CI builds and tests with each WASM module left out, and each new module joins.
- [ ] **C1.17 Permission prompts:** grant a plugin's capabilities (Argone's signed modules skip this), and approve each program, pinned by hash, for plugins and Argone's modules. Only the core draws these prompts and only your input answers them; a test shows a module cannot cover or answer one. Apply the same safeguards to the file dialog.
- [ ] **C1.18 Linux package:** a downloadable Argone with its modules inside, built in CI from a tag, with a checksum and a signature or attestation to verify.
- [ ] **C1.24 Module activity list:** a list shows each running module's CPU use, computing time, unanswered requests and memory, and you can stop a module from it.

## M2: Editor

Done when: You can open a folder and edit its files comfortably.

- [x] **C2.1 Text buffer:** a rope with byte offsets, undo and redo, and a limit on the undo history that its caller sets.
- [ ] **C2.2 Editing view:** cursor, selection, clipboard, input methods and scrolling; typing is grouped into undo steps, and the undo history limit comes from the settings. The program links the editor in through `argone-abi`, and still runs when a workbench leaves it out. Warm startup and the time from keypress to frame are measured and published.
- [ ] **C2.3 Multiple cursors and column selection:** Alt+J adds the next occurrence to the selection, and column mode selects a rectangle.
- [ ] **C2.4 Syntax highlighting:** Rust, TOML, Markdown and JSON.
- [ ] **C2.5 Open, save and autosave:** files save after a typing pause and external changes are picked up. The [`files` module](docs/design/2026-12-22-argone-ide-design.md#files-and-views) uses the C1.8 dialog to open and save files inside and outside the project.
- [ ] **C2.6 Tabs and splits:** open files in the shell's tabs, reorder and close tabs and split the main area.
- [ ] **C2.7 Project tool window:** the file tree with create, rename, move and delete. Memory with a medium Rust project open is measured and published.
- [ ] **C2.8 Find and replace:** in the file, by the editor, and across the project, by the `search` module.
- [ ] **C2.9 Local history:** earlier versions of a file can be compared and restored without Git. Use the [`files` module](docs/design/2026-12-22-argone-ide-design.md#files-and-views).
- [ ] **C2.10 Diff view and embedded editor:** views from the editor module that another module can use to compare and to edit text under the [access rules](docs/design/2026-12-22-argone-ide-design.md#access-rules).
- [ ] **C2.11 Editor slots:** gutter, inlay and diagnostics that modules fill, and popups placed at a position in the text. The editor publishes text edits under the [access rules](docs/design/2026-12-22-argone-ide-design.md#access-rules).

## M3: Workbenches

Done when: You can pick, customize, export and import a workbench.

- [ ] **C3.1 Workbench file format:** the `.argone-workbench` zip is specified, with its entry names, limits, manifest checks and refusals, and the card's description, icon and color.
- [ ] **C3.2 Built-in Rust and Plain text workbenches:** both ship with the IDE and enable the [`files` module](docs/design/2026-12-22-argone-ide-design.md#files-and-views).
- [ ] **C3.3 Welcome and new project screens:** recent projects; open or create a folder with a chosen workbench; a created folder that was not empty is not trusted.
- [ ] **C3.4 Workbench switcher and settings page:** switch workbenches, turn modules and plugins on or off, reset your changes to a workbench after confirming, and list your workbenches on one page. A list shows the grants and program approvals you gave, and you can withdraw each one. Use [C1.22](docs/design/2026-12-22-argone-ide-design.md#lifecycle-hook) for switches, updates and turning off modules.
- [ ] **C3.5 Export and import:** your changes merge into a new workbench file; import shows what it installs and asks; tests use hostile archives.
- [ ] **C3.6 Themes:** Default Dark, Default Light and Argone, and modules can add more.
- [ ] **C3.7 Project trust prompt:** trust a project, keep it untrusted, or withdraw its trust later.

## M4: Rust intelligence

Done when: Writing Rust gives completion, errors, navigation and refactoring through rust-analyzer.

- [ ] **C4.1 Language server client:** the Rust module runs rust-analyzer and keeps it in sync.
- [ ] **C4.2 Diagnostics:** errors and warnings in the editor, the inspection widget and a problems list.
- [ ] **C4.3 Completion:** a popup with types and documentation.
- [ ] **C4.4 Navigation:** go to definition and find usages.
- [ ] **C4.5 Rename, format and quick fixes:** with a preview for rename.
- [ ] **C4.6 Inlay hints:** types, parameter names and mutability.
- [ ] **C4.7 Check and clippy on save:** their results appear beside rust-analyzer's. Use the saved event from the [`files` module](docs/design/2026-12-22-argone-ide-design.md#files-and-views).
- [ ] **C4.8 Search Everywhere:** double Shift opens a window of the core that searches files, symbols, actions and settings; modules provide the results.
- [ ] **C4.9 Rust project templates:** create a binary or library project from the new project screen.

## M5: Run, test, terminal

Done when: You can run, test and use a shell without leaving the IDE.

- [ ] **C5.1 Run configurations:** create, edit and pick them from the toolbar.
- [ ] **C5.2 Gutter run icons and Run tool window:** run a main function or a test from the editor and read its output.
- [ ] **C5.3 Test tree:** test results with rerun of failed tests.
- [ ] **C5.4 Character grid view:** the core draws a terminal grid that a module fills.
- [ ] **C5.5 Terminal module:** shells in a tool window, one per tab; echo time and output rate are measured and published.

## M6: Debugger

Done when: You can stop at a breakpoint in a Rust program and inspect it.

- [ ] **C6.1 Debug adapter client:** the debug module runs CodeLLDB.
- [ ] **C6.2 Breakpoints and stepping:** set breakpoints in the gutter and step through code.
- [ ] **C6.3 Frames, variables and watches:** inspect the stopped program and evaluate expressions.

## M7: Git

Done when: Daily Git work happens inside the IDE.

- [ ] **C7.1 Change markers:** changed lines in the gutter and changed files in the tree. In an untrusted project they come from a library that runs no configured program, and a test with a hostile Git config proves it.
- [ ] **C7.2 Commit window:** choose files, write a message, commit, amend and push.
- [ ] **C7.3 Diff viewer:** Git diffs, side by side and unified, on the shared diff view.
- [ ] **C7.4 Branches, pull and push:** create, switch and sync branches.
- [ ] **C7.5 Log and blame:** history of the repository and authors per line.
- [ ] **C7.6 Merge conflict tool:** three panes to resolve conflicts.
- [ ] **C7.7 Create a repository and clone:** from the new project and welcome screens; a clone runs only the approved git, with hooks off, and starts untrusted.

## M8: Sign-in and settings sync

Sign in from the IDE and have settings, keymap and workbench changes follow you between devices.
Capabilities are written when the MVP is close.

## M9: Sharing workbenches and plugins

Browse, install and publish workbenches and plugins from the IDE, through a public, documented interface.
Capabilities are written when the MVP is close.

## Deferred

The editor is linked into the program for the MVP. These wait for a second native module, or a server to fetch updates from.

- **C0.8 Spike: separately built editor library:** an editor built on its own draws into the core's window through a stable interface.
- **C1.5 Native module loader:** a module with a matching interface version and signature loads; otherwise the shipped copy does.
