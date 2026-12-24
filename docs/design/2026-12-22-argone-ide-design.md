# Argone: design

Date: 2026-12-22. Status: approved.

## Intent

A desktop shell that is very fast and small, which a **workbench** turns into a tool: a preset of modules,
plugins, settings, shortcuts and theme, picked before opening a project. The first tool is an IDE with a familiar layout and keymap: instead of one IDE per stack or one IDE with every feature (OpenIDEA), the user
picks the workbench for the work at hand. Workbenches and
plugins will later be shared through a marketplace and follow the user between devices through an account.

The first release is for one thing: working on a Rust project through the Rust workbench, at the level of a dedicated Rust IDE, and writing plugins for the IDE.

The core works as a shell. What the IDE is comes from the workbench: its modules fill the main area, menus,
toolbar and tool windows, so a workbench with other modules (a spreadsheet one, say) makes a different
application on the same core. The first release ships only the code IDE described here.

## Goals (first release, "MVP")

1. **Editor:** tabs, splits, project tree, find and replace, multiple cursors and column selection, local
   history, Search Everywhere (double Shift).
2. **Rust:** completion, diagnostics as you type, go to definition, find usages, rename, format, quick fixes,
   inlay hints (types, parameter names, mutability), through rust-analyzer.
3. **Fast feedback:** autosave after a typing pause; `cargo check` or clippy on save; both sources of
   diagnostics shown in the same places.
4. **Run and test:** run configurations, gutter run icons, output, test tree.
5. **Terminal** tool window.
6. **Debugger:** breakpoints, stepping, frames, variables, watches, through a debug adapter (CodeLLDB).
7. **Git:** changed-line markers, diff viewer, commit window, branches, pull and push, log, blame, and a
   three-pane merge conflict tool.
8. **Workbenches:** pick, customize, export and import. Two built in: Rust and Plain text.
9. **Plugins:** write one in Rust, build to WASM, install from disk.
10. **Keymap:** a default table of Argone's own (C1.3 delivers it), every shortcut configurable, shareable inside a workbench.
11. **Themes:** user's choice (Default Dark, Default Light, Argone); plugins can add themes.

## Non-goals for the MVP

- Accounts, settings sync, the marketplace.
- Languages other than Rust beyond syntax highlighting of common project files (TOML, Markdown, JSON).
- Database, HTTP client, remote development, collaboration, AI features.
- Mobile and web builds of the IDE.

## Anti-goals

The release has failed, even if every feature works, when:
- typing lags or startup is noticeably slow;
- a module cannot be removed without breaking others;
- the default shortcuts differ from the keymap table of goal 10, or the layout from the
  mockups.

## Constraints

- UI is [artic](https://github.com/wolfware-labs/artic). No web view, no Tauri.
- Rust. License Apache-2.0. Public repository `wolfware-labs/argone`.
- Linux means X11 and Wayland, with IME input and HiDPI, as artic provides them.
- One process per project window in the MVP: each has its own workbench, and the budgets are per window.
  (artic has no multiple windows yet.)
- Linux first. CI builds and tests macOS and Windows from the start.
- Code taken from OpenIDEA (Apache-2.0) keeps its license header and notices, and changed files say so.
  A `NOTICE` file lists the source. Argone uses its own name, logo and icons,
  never those of another IDE.
- Argone brand (logo, wordmark) on brand surfaces: app icon, welcome screen, site. The editor's colors come
  from the theme.

## Performance budgets

Release build, Linux, measured by benchmarks from M0. Memory excludes rust-analyzer and other child
processes, and is reported as PSS and RSS.

| Measure | Budget |
|---|---|
| Window ready to type, warm start | < 200 ms |
| Keypress to frame submitted | < 8 ms |
| Memory with a medium Rust project open (about 50,000 lines) | < 150 MB |
| Terminal: keypress to echoed frame | < 8 ms |
| Terminal: output rendered without the window freezing | at least 100 MB/s |

The targets are unmeasured. If M0 shows one is impossible (GPU driver memory is the likely case), the
evidence goes to the owner and the budget is changed by decision, not quietly.

Rules that follow: nothing blocks the UI thread; no WASM call sits on the path from keypress to frame **in the
editor**; large files (over 10 MB) are never copied whole to a module; a smaller document is copied once when opened and
then updated by changes. Every milestone after M0 checks the budgets it touches. The terminal runs in WASM, so its echo does pass
through a module; M0 measures that path and its throughput.

## Architecture: a small native core, features in WASM

A **module** is anything the core loads, native or WASM. **Argone's modules** are written and signed by
Argone. A **plugin** is a WASM module from anyone else. A rule about modules covers plugins too, unless it
says "Argone's modules".

One process. The native side is as small as it can be: the **core** (with the WASM host) and the **editor**.
Every other feature is a WASM module.

```
argone (binary)          starts the core and loads the native modules
argone-core              window, shell layout, tool windows, shared views (list, tree, table, form, popup,
                         character grid), registry, commands, keymap, settings layers, a default theme,
                         WASM host, host services
argone-abi               the stable binary interface between the core and native modules
native/editor            loadable library: text buffer, editing view, multiple cursors, syntax colors, the
                         embedded editor and diff views
features/<name>          WASM modules: project, lang-rust, run, terminal, git, debug, history, themes
sdk/argone-plugin        Rust SDK for WASM modules, plugins included
wit/                     the interface every WASM module uses, plugins included
```

With no WASM module enabled, Argone is a basic notepad.

The core knows nothing about text or code. The editor is one module that fills the main area; a workbench can
leave it out or put another module's view there. Menus, toolbar buttons and tool windows come only from
modules and from the core's own commands (open a project, switch workbench, settings). Views richer than the
shared ones, such as an editable spreadsheet grid, are added to the core after the MVP. The embedded editor and
diff views come from the editor module and the core only places them: without the editor they are unavailable,
and a module that needs them says so. A workbench switch that adds or drops a native module takes effect when
the window restarts.

| | Native module | WASM module (Argone's or a plugin) |
|---|---|---|
| Who writes it | Argone only, signed | Argone or anyone |
| Trust | Full | Sandboxed; capabilities declared in its manifest and granted by the user, or by Argone's signature; programs are always approved by the user |
| Update | On its own, applied at the next start | On its own, any time |
| Draws | With artic | Fills the core's shared views; the core draws |

Rules, each checked in CI:
- A module depends on the interfaces (`argone-abi` or `wit/`), never on another module.
- Modules talk only through declared services, commands and events. A consumer works when no provider
  exists. Without Git, the editor shows no change markers and nothing else differs.
- Every service call, command and event subscription, as well as every event publication, carries
  the verified identity of the original caller and every module it passes through, even when work
  is deferred, and has only the authority they all share. The core refuses requests that lose their origin.
  The module that declares an event owns it, and only that module may publish it.
- A test uses a plugin with no grants. The core refuses all four requests when they require file
  read access. It also refuses another module's command requiring that grant when the user clicks
  a menu item the plugin contributed for it. When a module with file read access calls the plugin,
  the core refuses the plugin's subsequent call to a service that requires that grant.
- A module receives a project document's text only with the file read grant, and edits an open document only
  with the write grant; the core checks each call. An editor over a buffer the module owns needs neither. Text of a file outside the project
  reaches a plugin only when another of its grants covers that file.
  Project search returns a plugin only what its file read grant covers.
- Modules fill named UI slots (main area view, tool window, editor tab, editor gutter, editor inlay, diagnostics, popup,
  status bar, menu, toolbar, settings page, Search Everywhere provider), the idea borrowed from
  microfrontends. A module that needs editable text (a commit message, merge panes) asks for an embedded
  editor.
- The IDE builds and its tests pass with each WASM module absent.

A module is active only when the workbench enables it; an inactive module is not loaded.

**Native modules** are loaded at start and never unloaded. The core checks the interface version and the
signature, refuses a module that does not match, and falls back to the copy shipped with the IDE.

A separately built editor has to draw into the core's window through a stable interface, and artic's types
are not one. M0 proves this can be done within budget; if it cannot, the editor ships inside the binary and
the decision comes back to the maintainer.

**WASM** uses the component model with native async (WASI 0.3) on wasmtime. Preview features are allowed when
they earn their place. Shared-memory threads are not available, so a module cannot share memory with the
core. Every WASM call runs off the UI thread with time and memory limits; a module that fails or overruns is
stopped and reported, and the IDE carries on. The interface is version 0.x in the MVP and may change.

**Host services** offered to modules, each behind a capability: files and watching, search, processes, shell
terminals (PTY), network, private storage for each module, and read-only access to toolchain and
dependency sources (a separate read grant over roots the core chooses: registry sources, Git checkouts and
the toolchain's library source; never the whole Cargo or rustup home, never a root named by project files
without your approval). A module's storage belongs to the same identity as its grants, is not handed to a
new publisher, and can be deleted at uninstall. The core provides them so that heavy or platform-specific
work stays native.

A plugin is one WASM file that carries its manifest (id, name, version, interface version and the
capabilities it asks for) in a custom section, so the file alone is enough to install it. A file with no
manifest section, more than one, or one that does not parse is refused. A publisher
signature is optional. It is one custom section, the last in the file, and covers the exact bytes of everything
before it; a second one, or one that is not last, or one that does not verify, refuses the install. A plugin is distributed as an OCI artifact and referenced by name and version or digest. The MVP installs
the same WASM file from disk; installing from and publishing to a registry comes in M9.

## Workbenches

A workbench is described by one TOML document with: id, name, version, description, icon, color, enabled
modules, plugins with versions, settings, keymap changes, theme, run configuration templates. A plugin
installed from disk is listed with the content hash of its WASM file.

The description, icon and color draw the workbench's card, which the import prompt shows too, so they are
limited, as are the name and version in its title: the name is one line of at most 60 characters, the version
is three numbers such as `1.0.0`, the description is plain text of at most 200 characters, the icon is a name
from a set the core draws, and the color is one of a fixed palette. A name or description with a control,
line-break or text-direction character, or any other value outside these limits, refuses the file. The core decides whether a
workbench is shown as built in, yours or imported, and never reads that from the file.

Settings resolve in this order, later wins:

1. built-in defaults
2. the workbench, as published
3. **your layer** for that workbench (every change you make in the IDE lands here)
4. project settings (`.argone/` in the project)

You can switch a project's workbench. A workbench update replaces layer 2 and keeps layer 3. "Export as
new workbench" merges 2 and 3 into a new one. Sync and the marketplace later move these same files, so the
format carries an id and version from the start.

An exported workbench is one `<name>.argone-workbench` file: a zip with the TOML document and the WASM files
of plugins installed from disk, since there is no marketplace to fetch them from. Its only allowed entries are
`workbench.toml` and `plugins/<sha256>.wasm` for the hashes that document lists, compared byte for byte; any
other name, a duplicate or a link refuses the whole file. Limits: 100 entries, 64 MiB for one file and 256 MiB
in all, counted while reading. Import reads the archive without extracting it. A plugin's id, version,
interface version, capabilities and publisher come from the manifest and signature inside its WASM file, and
an id or version that differs from the TOML document refuses the file. The core names the files it stores.

**Per-project state** that is yours (the chosen workbench, trust, grants, run configurations) is kept by the
core outside the project. A trusted project's `.argone/` can suggest a workbench by its id, which you accept
or not; one you do not have goes through the normal import. To change your layer a core locks the file,
rereads it, merges by key and replaces it atomically, so two windows do not overwrite each other.

## Trust and safety

**Prompts.** Only the core draws the trust, permission, program approval and import prompts, above every
module view, and no module can cover or restyle them. Permission and program approval prompts name the asking module and its publisher, or say the publisher is
unknown; trust and import prompts name the project or the workbench. Only direct user
input answers a prompt. No module can invoke a command that changes trust, grants or installed
modules. A plugin's view in the main area shows the plugin's name in a frame the core draws.

**Project trust.** A project is opened untrusted until the user says otherwise. Trust and grants belong to
the folder's path and its filesystem identity (device, file number and creation time; where the system gives no creation time, Argone asks again each time
it opens the project), so a folder deleted and recreated, or swapped for another,
asks again. A project you create in
Argone starts trusted only when Argone made its folder or the folder was empty, and no parent folder is an
untrusted project. A cloned project starts untrusted, and cloning drops any trust or grants stored for that
path. Until a project is trusted nothing starts a
process on the project's behalf: no language server, build, run configuration, terminal or git, since each
can run a program the project names (a Git config can name one too). Git information shown in an untrusted
project is read with a library that never runs configured programs. The core enforces this in its host
services, so a module cannot skip it.

**Project settings.** Until the project is trusted, `.argone/` is ignored except for inert editor settings
such as indentation. It can never set trust, grant a capability, install a module or name an executable
path, trusted or not.

**Module identity.** Argone's own modules are signed, native and WASM alike, and their ids are reserved.
Only a valid signature skips the permission prompt, never an id. It does not skip the approval of each
program a module runs. A plugin's grants belong to its id together with its publisher key or content hash, and the user is
asked again when an update wants more or the
publisher changes.

**Capabilities** are declared in the manifest and enforced by the host:

- **Running a program, or a terminal,** is full access to the user's account and is shown as exactly that.
  It is never treated as a narrow grant. The user approves the program's resolved path, outside the project;
  its hash is pinned and the user is asked again when the file changes. Programs start without a shell, and a
  module cannot set environment variables that inject code.
- **Reading and writing files** are separate grants, under the project root with symlinks resolved. Writing
  project files is shown as full access too, because build files and settings in a trusted project name code
  that later runs. Writing to `.git` or `.argone` is a grant of its own.
- **Network** grants name their hosts.

Each service, command and event declares the capabilities needed for its work and the data it reveals.
An empty declaration must be explicit. The core refuses requests missing a declaration or any required
grant. Each host operation's actual scope must fit the declaration and the grants of every module
in the chain.

The module contributing an item is the caller. Only the core's dispatch of a command from direct user
input is exempt from the caller check, and only if the core or the command's module owns the item and
no other module supplies arguments. After that dispatch, the command's module is the original caller
of any request its handler makes. Project trust and program approval still apply.

The plugin interface and host services (#29 and #30) will define how the core enforces these rules.

Importing a workbench shows what it would install and run, and asks first. A workbench never grants a
plugin capability by itself.

## Updates

Each of Argone's own modules, native or WASM, is packaged and signed on its own, and a newer one can be
installed from a file. The signature covers the module's id, version, interface version, manifest and code.
A WASM module carries it as a plugin does. A native module update is one `.argone-module` zip holding
exactly `manifest.toml`, `manifest.sig` and the library. A workbench file's limits and its refusal of other
names, duplicates and links apply: the
manifest names the platform and the library's SHA-256, and the signature covers the manifest's exact bytes.
A version that is not newer is refused unless you confirm a downgrade, for Argone's modules and plugins
alike. A native module takes effect at the
next start. Fetching updates from a server comes with the marketplace. The MVP ships as a Linux package with
its modules inside, built in CI from a
tagged commit and published with a checksum and a signature or build attestation that the install
instructions tell you to verify.

**Signing keys.** The core holds a fixed list of trusted public keys, one in use and an offline spare, and
no module or setting can add to it. A signature from any other key never counts as Argone's; a plugin's publisher key only identifies its plugin and skips no prompt. To replace or revoke a key,
a new Argone release ships a new list; Argone's modules signed by a removed key no longer load, and the copy shipped
with that release loads in their place. See [Signing WebAssembly modules](../signing.md).

## External programs

rust-analyzer, cargo, git and CodeLLDB are found on the user's machine; Argone does not bundle them in the
MVP and says what is missing and how to install it.

## Reuse from OpenIDEA

We define our module boundaries first, then bring in only what a milestone needs, trimmed and cleaned:
text buffer (moved to UTF-8 byte offsets; UTF-16 only at the LSP boundary), terminal, Git, search, file
watching, the LSP and DAP clients (without their Java and Unity parts), and the plugin host and WIT. Code
that moves into a WASM module has to compile to WASM, which is unchecked. Its UI is TypeScript and
CodeMirror, so the Argone editor and every screen are new.

## artic

artic is built in its own repository, on its own plan; Argone pins a git revision of it. Argone issues are
blocked by the artic issues they need, using GitHub's blocked-by links, and unblocked work continues meanwhile.

- **Generic controls go in artic:** tree view, split panes with drag, menu and context menu. They are
  artic [#558](https://github.com/wolfware-labs/artic/issues/558),
  [#559](https://github.com/wolfware-labs/artic/issues/559) and
  [#560](https://github.com/wolfware-labs/artic/issues/560).
- **Argone-specific drawing goes in Argone:** the code editor and the character grid are Argone elements built
  on artic's element trait and text layout.

## Screens

Mockups that follow a familiar IDE layout. They set layout and behavior, not pixels. Controls for Rust
project templates arrive in M4, and Git repository creation and cloning in M7. The Sheets workbench is a
concept for after the MVP wherever it appears, the switcher, welcome, workbench list and import screens
included. The mockup icons are placeholders from the [Lucide](https://lucide.dev) set
([license](screens/ICONS-LICENSE.txt)). Each screen names the capabilities in the [roadmap](../../ROADMAP.md)
that build what it adds; the window parts every screen shares are listed under the editor.

| Screen | File | Built by |
|---|---|---|
| Editor with completion and the Run tool window | [Main](screens/Main.png) | C1.1, C2.6, C2.7, C4.2, C4.3, C4.6, C5.1 to C5.3, C7.1, C7.4 |
| Welcome | [Welcome](screens/Welcome.png) | C3.3, C3.4, C7.7 |
| New project | [NewProject](screens/NewProject.png) | C3.3, C3.5, C4.9, C7.7 |
| Workbench switcher | [Switcher](screens/Switcher.png) | C3.4, C3.5 |
| Workbench list | [Workbenches](screens/Workbenches.png) | C3.4, C3.5 |
| Workbench import prompt | [Import](screens/Import.png) | C1.17, C3.5 |
| The same window with a spreadsheet workbench | [Sheets](screens/Sheets.png) | concept, after the MVP |
| Project trust prompt | [Trust](screens/Trust.png) | C1.11, C3.7 |
| Program approval prompt | [Permission](screens/Permission.png) | C1.17 |
| Search Everywhere | [Search](screens/Search.png) | C4.8 |
| Settings: modules and plugins | [Settings](screens/Settings.png) | C1.10, C3.4, C3.5 |
| Debugger | [Debug](screens/Debug.png) | C6.1 to C6.3 |
| Commit and diff | [Commit](screens/Commit.png) | C7.2, C7.3 |
| Terminal | [Terminal](screens/Terminal.png) | C5.4, C5.5 |
| Merge conflicts | [Merge](screens/Merge.png) | C7.6 |

## Milestones

| # | Milestone | Done when | Waits on artic |
|---|---|---|---|
| M0 | Groundwork and proof | CI on three OSes, boundary check, benchmarks; spikes for drawing code with artic, WASM call and copy cost, terminal output throughput, the native loader, and compiling reused crates to WASM | little |
| M1 | Core and module system | native loader, WASM host, interface 0.x, SDK, signing and updates from a file, permission prompts, project trust enforced, a Linux package; a sample plugin installs from disk and works | interaction, controls, lists, tree, menus, popups, text box |
| M2 | Editor | open a folder and edit comfortably: tabs, splits, project tree, find, syntax colors, multiple cursors, local history with a diff view | interaction, lists, tabs, tree, split panes |
| M3 | Workbenches | pick, customize, export, import; themes; project trust prompt | controls |
| M4 | Rust intelligence | the Rust goals 2 and 3, Search Everywhere, Rust project templates | popups, text box |
| M5 | Run, test, terminal | goals 4 and 5 | lists |
| M6 | Debugger | goal 6 | lists, popups |
| M7 | Git | goal 7, repository creation and cloning | lists, popups |

MVP = M0 to M7. Debugger and Git are last, so the editor is usable daily from about M5.
After the MVP, on the IDE side: M8 signing in and syncing settings, M9 browsing, installing and publishing
workbenches and plugins. The IDE talks to both services through public, documented interfaces that anyone can
implement.

If an M0 spike shows a WASM feature cannot meet its budget, the numbers go to the maintainer before anything is
made native.

## Approaches considered

**Sequencing with artic.** (a) Build together, Argone orders artic's controls: **picked**. (b) Finish artic
first: stable, but nothing usable for long and controls designed without a user. (c) Argone core without UI
first: safe, but nothing to type in.

**Extensions.** (a) Everything a WASM plugin, editor included: drawing and typing would cross the sandbox.
(b) Features compiled into one program, WASM only for third parties: simplest, but a feature could not be
installed or updated alone. (c) Small native core and editor as loadable modules, every other feature in
WASM: **picked**, so features install and update on their own. Its costs: a stable binary interface to
maintain between core and editor, and a plugin interface that must be good enough for Git and the debugger
from the start.

**Reuse.** (a) Copy and clean crate by crate: **picked**. (b) Depend on OpenIDEA's crates: easy upgrades,
but their coupling and design come with them. (c) Fork and strip: fast start, not plugin-first.

## Left to the builder

Crate-internal design; which crates to use for rope, terminal emulation, Git and file watching; the native
interface crate (`stabby` is one candidate); the exact WIT shapes; benchmark tooling; how "keypress to frame" is instrumented.
