# Argone: design

Date: 2026-12-22. Updated: 2026-12-24. Status: approved.

This document describes Argone as the MVP will be, in the present tense. The ticked items of the
[roadmap](../../ROADMAP.md) say what exists today.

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

1. **Editing workspace:** tabs, splits, project tree, find and replace, multiple cursors and column selection, local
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
- One process per project window in the MVP: each has its own workbench, and the performance figures are per window.
  (artic has no multiple windows yet.)
- Linux first. CI builds and tests macOS and Windows from the start. At the MVP they build from source and have no package.
- Code taken from OpenIDEA (Apache-2.0) keeps its license header and notices, and changed files say so.
  A `NOTICE` file lists the source. Argone uses its own name, logo and icons,
  never those of another IDE.
- Argone brand (logo, wordmark) on brand surfaces: app icon, welcome screen, site. The editor's colors come
  from the theme.

## Performance aims

Release build, Linux, measured by benchmarks from M0. Memory excludes rust-analyzer and other child
processes, and is reported as PSS and RSS.

We aim for the smallest memory and times and the highest throughput we can reach, and we publish what we measure as it is. No figure here is a
pass or fail limit, and a large project costs what it costs. The table gives the reference points we started
from; none of them had been measured when it was written.

| Measure | Reference point |
|---|---|
| Window ready to type, warm start | 200 ms |
| Keypress to frame submitted | 8 ms |
| Memory with a medium Rust project open (about 50,000 lines) | 150 MB |
| Terminal: keypress to echoed frame | 8 ms |
| Terminal: output rendered without the window freezing | 100 MB/s |

Every milestone after M0 measures the figures it touches. When one is clearly worse than the last published
result, the new result says why.

Some rules hold whatever the figures are: nothing blocks the UI thread; no WASM call sits on the path from
keypress to frame **in the editor**; large files (over 10 MB) are never copied whole to a module; a smaller
document is copied once when opened and then updated by changes. The terminal runs in WASM, so its echo does
pass through a module; M0 measures that path and its throughput.

## Architecture: a small native core, features in WASM

A **module** is a part the core runs: native, built into the program, or WASM, loaded from a file.
**Argone's modules** are written by Argone, and its WASM ones are signed. A **plugin** is a WASM module
from anyone else. A rule about modules covers plugins too, unless it says "Argone's modules".

A module's ID has one or more parts separated by dots, at most 64 bytes in all. Each part starts with a
lowercase ASCII letter and continues with lowercase ASCII letters, digits or hyphens. The first part
cannot be `core` or a [Windows device name](../manifest.md#module-ids). Only Argone can use IDs without a dot.

A module's identity pairs its ID with its owner. Argone owns linked modules and modules signed by
Argone. A signed plugin's owner is its publisher's public key. An unsigned plugin's owner is the
SHA-256 digest of the whole file.

One process. The native side is as small as it can be: the **core** (with the WASM host) and the **editor**,
linked into one program. Every other feature is a WASM module.

```
argone (binary)          links the editor in and starts the core
argone-core              window, shell layout, tool windows, shared views (list, tree, table, form, popup,
                         character grid), commands, keymap, a default theme, the Search Everywhere window,
                         WASM host, host services
argone-policy            rules and file formats: module registry, settings layers, trust, grants, manifests,
                         signatures, archives, and the files that windows share
argone-os                safe wrappers for system calls that have no safe interface in Rust's standard library
argone-abi               the Rust interface between the core and native modules
argone-message-size      the size rule for messages, shared by the core and the SDK
native/editor            the editor: text buffer, editing view, multiple cursors, syntax colors, the embedded
                         editor and diff views
features/<name>          WASM modules: project, search, lang-rust, run, terminal, git, debug, files, themes
sdk/argone-plugin        Rust SDK for WASM modules, plugins included
sdk/argone-plugin/wit/   the interfaces every WASM module uses, plugins included: a core package, and one
                         package for each contract between modules
```

`argone-core` depends on `argone-policy`, which uses neither artic nor wasmtime and forbids unsafe code. The
code that reads files from outside, and decides what a module may do, is tested without a window or a WASM
runtime. `argone-policy` depends on `argone-os` to check folder permissions and create private folders.

With no WASM module enabled, Argone is a basic notepad. You can edit a buffer in memory.
Open, Save and local history belong to the [files module](#files-and-views).

The core knows nothing about text or code. The editor is one module that fills the main area; a workbench can
leave it out or put another module's view there. Menus, toolbar buttons and tool windows come only from
modules and from the core's own commands (open a project, switch workbench, settings). Views richer than the
shared ones, such as an editable spreadsheet grid, are added to the core after the MVP. The embedded editor and
diff views come from the editor module and the core only places them: without the editor they are unavailable,
and a module that needs them says so.

| | Native module | WASM module (Argone's or a plugin) |
|---|---|---|
| Who writes it | Argone only, built into the program | Argone or anyone |
| Trust | Built in, subject to the [access rules](#access-rules) | Sandboxed; capabilities declared in its manifest and granted by the user, or by Argone's signature; programs are always approved by the user |
| Update | With Argone itself | On its own, any time |
| Draws | With artic | Fills the core's shared views; the core draws |

Rules, each checked in CI once the part it covers is built:
- A module depends on the interfaces (`argone-abi` or `sdk/argone-plugin/wit/`), never on another module.
- Modules talk only through declared services, commands and events. A consumer works when no provider
  exists. Without Git, the editor shows no change markers and nothing else differs.
- The types of a contract between modules live in a `wit/` package of their own, owned by the module that
  provides the contract. The editor's contract is the first. The `wit/` core package holds what the core provides:
  window slots, commands, settings, host services and the [lifecycle hook](#lifecycle-hook).
  The core passes contract calls on and checks their grants without knowing the contract's types;
  #29 proves this with a prototype. In version 0.x a plugin
  cannot define a new contract: the services it provides and the events it publishes are ones an existing
  contract defines. Its commands are its own and need no contract, because the core package defines what a
  command is.
- The core checks every message between modules against the [access rules](#access-rules).
- Modules fill named UI slots, an idea borrowed from microfrontends. The core provides the main area view, tool
  window, popup, status bar, menu, toolbar, settings page and Search Everywhere provider. Any module can
  fill a tab in the shell. A tab has a title, a changed mark and a close button. The editor's contract
  provides the gutter, inlay and diagnostics. The core draws every popup; the editor's
  contract lets a module place one at a position in the text. A module that needs editable text (a commit
  message, merge panes) asks for an embedded editor.
- The core shows tab titles and unsaved item names on one line. It replaces each control, line-break
  or text-direction character with a space. It keeps up to 60 Unicode scalar values. A longer line
  keeps the first 30, an ellipsis and the last 29. The list shows the first 100 names and counts the rest.
- The IDE builds and its tests pass with each WASM module absent.

A module is **enabled** when the workbench turns it on. A module that is not enabled never runs: a WASM module is
not loaded, and the editor, which is part of the program, is not started. When the workbench turns off a module
that is running, the core stops it after the [lifecycle hook](#lifecycle-hook). An enabled
WASM module starts on first use, and from then on it is **running**. Until then the shell (#23) draws
its menus, toolbar buttons and tool window buttons from its manifest. First use is opening one of its
views, running one of its commands, calling one of its services, or an event it subscribes to.
A module receives only the events its manifest lists.

A service has a provider when an enabled module's manifest declares it, unless that module failed to start
or the core stopped it. The module does not need to be running: the first call starts it and waits. A module
that failed or was stopped provides nothing. It starts again when you open its view, run its command
or restart it.

**Native modules** are part of the program. The editor is the only one. It stays in its own crate, meets the
core only through `argone-abi`, and is linked into the binary; a workbench can still leave it out. Loading
native modules from files of their own needs a stable binary interface, a loader and a package format. That is
deferred until there is a second native module, or a server to fetch updates from.

**WASM** uses the component model with native async (WASI 0.3) on wasmtime. Preview features are allowed when
they earn their place. Shared-memory threads are not available, so a module cannot share memory with the
core. Every WASM call runs off the UI thread with time and memory limits; a module that fails or overruns is
stopped and reported, and the IDE carries on. When a module leaves a request unanswered or keeps
computing for a long time, the core tells you and you choose to wait or restart it. The interface is version
0.x in the MVP and may change.

**System interfaces.** Rust's standard library expects some WASI interfaces even in a module that never touches a file.
The core supplies a short list, the same on Linux, macOS and Windows: clocks, random numbers, an empty environment, an
empty input, and output and error text that goes to a log with a size limit. The core also supplies the exit call
and the terminal queries, which always answer that there is no terminal. Modules use WASI 0.3. One built for
an older version does not load. Exiting stops only that module. The core supplies no WASI files, sockets or
processes, because those calls would carry no caller chain. A module uses the
[host services](#host-services-and-manifests) for them.
A module that imports any other WASI interface does not load, and the report names the import.

Each contract function takes an owned caller handle first and returns a `result` whose error can carry a
refusal from the core. The [routing prototype](../spikes/C1.7.md) checked grants and passed plain values
and an opaque caller handle to a native provider, which decoded its own contract and streamed bytes back.
Streams between modules carry bytes or items the core defines, so a contract returns its own records in batches.
Each stream comes with a final result so a reader can tell a cut stream from a complete one.

### Host services and manifests

**Host services** offered to modules, each behind a capability: files and watching, search, processes, shell
terminals (PTY), network, private storage for each module, and read-only access to toolchain and
dependency sources (a separate read grant over roots the core chooses: registry sources, Git checkouts and
the toolchain's library source; never the whole Cargo or rustup home, never a root named by project files
without your approval). A module's storage belongs to the same identity as its grants, is not handed to a
new publisher, and can be deleted at uninstall. The core provides them so that heavy or platform-specific
work stays native.

A project path has [one form](../paths.md) on all three systems: relative to the project root, with `/` between its parts and
the exact stored name of each. Modules can create or rename files and folders only to paths whose names follow the
[portable name rules](../paths.md#portable-names) for Linux, macOS and Windows.

A plugin is one WASM file that carries its manifest in a custom section, so the file alone is enough to
install it. The manifest holds the id, name, version, interface version and the capabilities the plugin
asks for. Each service, command and published event lists the capabilities its work needs in
`requires` and those a receiver needs for the result or event in `reveals`. Both lists are required
even when empty. Services, events and subscriptions use [short contract names](../manifest.md#contract-names).
The manifest also lists the slots the plugin fills, its views, settings and themes. Each view
lists the file name endings or whole file names it accepts. A theme is data, so using one starts no module.
Every text the core draws from a manifest follows the rules of a workbench's name or description.
A name or label is one line of at most 60 characters and also needs at least one letter or digit.
A description is plain text of at most 200 characters. Neither has a control, line-break or
text-direction character. The [manifest](../manifest.md) holds at most 64 KiB of TOML and 256 items
across its top-level lists. A file outside these limits is refused. #29 sets the remaining details,
with the start costs measured in M0. A file with no manifest section, more than one, or one
that does not parse is refused. A publisher signature is optional.
It is one custom section, the last in the file, and covers the exact bytes of everything before it; a
second one, or one that is not last, or one that does not verify, refuses the install. A plugin is
distributed as an OCI artifact and referenced by name and version or digest. The MVP installs the same WASM
file from disk; installing from and publishing to a registry comes in M9.

### Files and views

The `files` module directs opening, saving, autosave and local history. It keeps versions
from the first save, even if you never open the history view.

Any view can implement the document view service in the `files` contract. The view opens content,
reports changes and supplies the current content for saving. The core's file service transfers
content directly between the file and the view under the [access rules](#access-rules). It saves
atomically and preserves file permissions. A failed save leaves the document marked as changed.

The `files` module proposes a view by file type. With a spreadsheet plugin, for example, you can edit
a cell, save a version and switch workbenches without starting the text editor. How to rank
matching views is open.

### Lifecycle hook

Argone asks each running module in the affected window what unsaved work it holds and never stops
a module just for waiting on disk or the network. Closing one tab asks only its module.

Before a workbench change closes open documents, Argone saves the files it can. It then asks you
about each document that was never saved, a commit message included, and about each file it could
not save.

When Argone itself closes a tab or window, quits, switches or updates a workbench, or turns off
or replaces a running module, it never discards unsaved work without showing you what is at risk
and letting you choose. You can wait, cancel or continue. Cancel keeps the window, tabs and
workbench in place.

You can still lose unsaved work if a module crashes or Argone stops it for computing without pause
(Argone names the module in either case), or if the operating system ends Argone.
C1.22 defines the hook on Linux, macOS and Windows.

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

A workbench can set any setting that allows it. A setting has a label, a default and one of four
kinds (bounded number, free text, switch or choice). It declares which layers may set it, its
[effect](../settings.md#trust-and-approval) and whether other modules may read it. A number needs
both bounds and a choice needs a list of allowed values. For signed and unsigned plugins, free
text counts as `access` and the other kinds count as at least `ordinary`. A setting
belongs to the one module that declares it. Its key is the module's ID, a dot and the setting's name.
The name is one ID part of at most 64 bytes. It starts with a lowercase ASCII letter and continues
with lowercase ASCII letters, digits or hyphens. A settings file has one table for each module, named
by its whole ID. [Quote an ID with dots](../settings.md#which-value-wins) so it names a single table.
The core's own settings start with `core.`, and no module's id is `core` or starts with `core.`. A manifest that
declares a setting under any other id than its own is refused.
For example, the editor keeps up to 16 MiB of undo history
for each open document. A workbench, your layer and a project can each change that, from 1 MiB to 256 MiB.
A value outside this range becomes the nearest bound. A setting that names a program, its arguments, its
environment or a network host is never inert, and takes effect from a workbench only after you approve it
("Trust and safety"). A module can read the settings its own manifest declares and those that another module, or
the core, marks as readable by others. It can change only the settings its own manifest declares, and never one
that names a program, its arguments, its environment or a network host. Its changes go to your layer. A run
configuration names a program too, so a module can only fill in a form that the core draws, and the core keeps
the configuration once you confirm it.

**Shortcuts and settings on each system.** A workbench moves between systems, so a shortcut can name one main key: Control
on Linux and Windows, Command on macOS. The default keymap uses it. When that is not enough, an optional table for Linux, macOS or
Windows overrides single shortcuts and settings. A setting in such a table follows the same rules as any other in the
workbench, and the import prompt covers the tables of all three systems, not only the one you import on.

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
or not; one you do not have goes through the normal import.

**Stores that windows share.** Each window is its own process, so every store kept outside the project follows
one rule: your layers, imported workbenches, the workbench chosen for each project, trust, grants, approvals,
run configurations, module storage, installed plugins, module updates, compiled modules and local history.

To change settings or an index, the core locks a separate lock file that is never replaced, rereads the store,
changes only the keys that this change is about, and replaces the store atomically. Removing a key is such a
change, so an older copy in another window never brings the key back. Larger content, such as a plugin's WASM
file or an earlier version of a file, is written once under a new name and never changed, so an install does
not alter a file another window is using.

Only the core writes [compiled modules](../wasm-host.md#compiled-code). No file grant reaches them.
The module file and build determine each entry's name. A window locks a separate file before saving
and skips the save if another window holds the lock. Readers need no lock because the writer renames
a complete draft over the old entry.

Before reading or updating a store, Argone checks that the
[store folder](../settings.md#choosing-a-folder-and-file) keeps other users out, except for system administrators.

## Trust and safety

**Prompts.** Only the core draws the trust, permission, program approval and import prompts, above every
module view, and no module can cover or restyle them. Permission and program approval prompts name the asking module and its publisher, or say the publisher is
unknown; trust and import prompts name the project or the workbench. Only direct user
input answers a prompt. No module can invoke a command that changes trust, grants, approvals or installed
modules. A plugin's view in the main area shows the plugin's name in a frame the core draws.
Only the core opens the file dialog. The same prompt rules apply. It names any requesting module,
the proposed view and their publishers, says when a publisher is unknown and lets you change the
view before confirming. See [Access rules](#access-rules).

### Project trust and settings

**Project trust.** A project is opened untrusted until the user says otherwise. Trust and project grants belong to
the folder's path and its filesystem identity (device, file number and creation time; where the system gives no creation time, Argone asks again each time
it opens the project), so a folder deleted and recreated, or swapped for another,
asks again. A project you create in
Argone starts trusted only when Argone made its folder or the folder was empty, and no parent folder is an
untrusted project. A cloned project starts untrusted, and cloning drops any trust or grants stored for that
path. A clone that you start yourself may run the approved git without a trusted project, whether or not a
project is open. The core allows it only to clone into a new or empty folder, with hooks off and without running
any program that the repository configures. A module cannot change these limits.
Until a project is trusted nothing starts a
process on the project's behalf: no language server, build, run configuration, terminal or git, since each
can run a program the project names (a Git config can name one too). Git information shown in an untrusted
project is read with a library that never runs configured programs. The core enforces this in its host
services, so a module cannot skip it.

**Project settings.** Until the project is trusted, `.argone/` is ignored except for inert editor settings
such as indentation. Trusted or not, it can never set trust, grant a capability, approve a program, install a
module, or set a program, its arguments, its environment or a network host. Program flags for one project go in
your run configurations, which Argone keeps outside the project.

### Module identity and capabilities

**Module identity.** Argone's own WASM modules are signed. The editor is part of the program, which has its own
signature or attestation. The ids of all of them are reserved.
Only a valid Argone signature skips the permission prompt, never an id. It does not skip the approval of each
program a module runs. A plugin's grants belong to its id together with its publisher key or content hash, and the user is
asked again when an update wants more or the
publisher changes.

**Capabilities** are declared in the manifest and enforced by the host:

- **Running a program, or a terminal,** is full access to the user's account and is shown as exactly that.
  It is never treated as a narrow grant. The user approves the program's resolved path, outside the project; its
  hash is pinned and the user is asked again when the file changes. At each start the core checks the hash, and
  that the resolved path is outside the open project. An approval belongs to the module that asked: a plugin has
  the same identity here as for its grants, so a changed publisher asks again, and one of Argone's modules is
  known by its signed id. The approval is for that path and hash, and holds in every trusted project and for a
  clone ("Project trust"). Programs start without a shell,
  and a module cannot set environment variables that inject code.
- **Reading and writing files** are separate grants, under the project root with symlinks resolved. Writing
  project files is shown as full access too, because build files and settings in a trusted project name code
  that later runs. Writes to `.git` and `.argone` need separate grants,
  `write-git` and `write-argone` respectively.
- **Network** grants name one host each with `network:<host>`.
- **Storage** belongs to the module alone. It can request `storage` in its manifest but cannot
  list it in `requires` or `reveals`.

Grants for `read-files`, `write-files`, `write-git`, `write-argone`, `watch-files` and `search` belong to one
project. Grants for `network:<host>`, `run-programs`, `terminal`, `read-sources` and `storage` apply across projects.
Running a program or opening a terminal still requires trust in the project and approval of the program.

Importing a workbench shows what it would install and run, with every setting and run configuration template
that names a program, its arguments, its environment or a network host, and asks first. An update to a workbench
that adds or changes a plugin, such a setting or such a template shows the change and asks again; until you
approve, the change has no effect. A workbench never sets trust, grants a capability, approves a program or adds
a trusted key.

### Access rules

These rules say what a module may do, on its own and through another module, and what it may see. The core applies
them to every module.

The core owns document paths. A document handle identifies one open document in one window.
It is separate from the caller chain handle on a request.

- No module gets access beyond its grants or built-in rights.
- A request has only the access that every module in its chain shares, with a module's
  [own storage and settings](#requests-and-caller-chains) checked against that module alone.
- Picking a file outside the project gives only `files` and the view you choose access to that one
  file without revealing its path. The grant applies only in this window until you close the
  document or withdraw access. If you choose Argone's editor, it can read and write. A plugin view can only
  read until you separately approve writing, shown as **full access**.
- No file grant, pick or document handle reaches Argone's stores or their current files, even through links.
- Every check made after a withdrawal sees it, each window ends what relied on it as soon as it
  sees the change, and the [lifecycle hook](#lifecycle-hook) never delays either.

**Access.** A plugin has the access you granted it. Argone's WASM modules have what their manifest declares, by
their signature. The core and the editor are part of the program and pass module grant checks.
The editor still needs to be the chosen view for an outside pick, and the file service excludes
Argone's stores for everyone. Starting a process also needs an approved program and a trusted
project, whoever asks. Only a clone that you start needs no trusted project ("Project trust").

#### Requests and caller chains

**Who is asking.** A service call, a command, an event subscription and an event publication are requests. Each
carries a caller chain handle that the core issued to the module making it. The handle stands for a chain the core has
verified: the module that began the work, and every module it has passed through since. The core refuses a request
without a handle, or with one it issued to another module. A chain begins in one of four ways:

- A module starts work itself: when it is loaded, on a timer, on a file change or on output from a language
  server. It asks the core for a handle of its own, and the chain begins with that module. An event subscription
  listed in its manifest is such work too: the core makes it for the module, running or not, in a chain of that
  module alone.
- The core asks a module for something itself, such as results for Search Everywhere, the content of
  a view or a [lifecycle reply](#lifecycle-hook). The chain begins with the module it asks.
- You use a module's view. The chain begins with that module.
- You run a command, from a menu, a shortcut or a list. A shortcut set by you, the workbench or the default
  keymap counts as contributed by the core. When only the core or the command's own module contributed the
  item and no other module supplies arguments, the core runs the command without checking a caller, and the chain
  of whatever the command does next begins with the command's module. Otherwise the chain includes every
  module that contributed the item and every module that supplied arguments.

Work a module does for a request, now or later, passes on the handle it received; the SDK does this by default. The
core cannot tell when a module presents a caller's work as its own, so a module you trust with a grant could use
it for a caller that lacks it.

**What is checked.** Each service, command and event declares the capabilities its work needs and the data it
reveals; an empty declaration must be explicit. A request has only the access that every module in its chain
shares. The core refuses it when the declaration is missing or any of those modules lacks something it needs, and
does so before it starts a module to answer. For a contract call, the core adds the chosen provider to the chain
and checks both `requires` and `reveals` for everyone in it. Before handing back the answer it checks `reveals`
again for the same chain. A failed second check withholds the answer. It cannot undo the work.
What a host service then touches must also fit the declaration and
the grants of every module in the chain. A module's own storage and settings are the exception: they are checked
against that module alone, because no other module can hold a grant for them. The rules on declarations and content still apply to
what a module answers a caller with. Beyond them, what it reveals from its own storage or settings is its own
choice: the core cannot tell when a module repeats what it has read.

#### Events and content

**Events.** A module publishes only the events its own manifest declares.
The publisher imports and each subscriber exports the same contract interface, whose functions take
no byte stream and return no success value. The core marks each event with the id of the module
that published it. A WebAssembly subscriber cannot read the publisher's id yet.

The core checks an event's declaration against the chain that publishes it and against the chain
that subscribed. When a subscriber acts on an event, the core adds that subscriber to the publisher's
chain for the action, so the subscriber never gains access it lacks.

The [files module](#files-and-views) announces that a document was opened,
changed, saved or closed as its own work, because the request behind it was checked when it was made.
That chain begins with `files`. Its change event carries no text. The editor publishes text edits
separately. Neither kind of event carries a path. Before starting or notifying a subscriber, the
core checks it against the document owner even when the event carries no content. A missing
owner or missing read access prevents delivery.

**Content.** Content includes a file's path and what a file or a document holds, whole or in part.
Every piece of content in a message has an owner that the core records: a file, or the module that
created the document. A message is a request, its answer, an event or one item of a stream.
A new document that you open in the editor belongs to the editor as a private draft. One that a module
creates, such as a commit message, belongs to that module. Once the core checks the destination
you picked and the required grants, the file becomes the owner before `files` directs the first save.
Content written to a file belongs to that file from then on, and an earlier version of a file counts
as that file. Each contract and host service says which parts of its messages are content, and each of
those names its file or document in a part the core defines and reads. The core checks every module
involved, the sender, the receiver and each module in the chain, against the owner:

- For a file, each needs a grant that covers it: the read grant to receive content or pass it on, the write grant
  to change it. The project's file grants do not cover a file outside the project. Project search returns a module
  only what its read grant covers.
- For a document that belongs to a module, each must be that module.

The core refuses the message when any module fails this check, or when content names no owner.

#### Withdrawal and removal

**Withdrawing access.** You can withdraw trust, a grant or an approval, or remove a plugin, and every window
applies it. A [lifecycle request](#lifecycle-hook) gives no extra access and never delays withdrawal.
Before each check that relies on a stored decision, a window looks whether the store has changed and
rereads it if so; when it cannot read the store, it refuses. So every check made after the store is replaced
sees the withdrawal. Each window also watches these stores, and rereads them at a fixed interval in case the watch
misses a change. When it sees a withdrawal, it ends what relied on it, anywhere in a chain, without waiting for
another call: event subscriptions, streams, file watches, terminals and processes.

**Plugin removal.** No window starts the plugin while removal is pending. Removal uses the
[lifecycle hook](#lifecycle-hook) in every window using the plugin. Once removed, the plugin
stops in every window, loses its grants and program approvals and cannot start in any window.

**The test.** A test uses a plugin with no grants. The core refuses its service call, command, event subscription
and event publication when each requires file read access. It also refuses another module's command requiring that
grant when you click a menu item the plugin contributed for it. When a module with file read access calls the
plugin, the core refuses the plugin's own call to a service that requires that grant.

C1.20 builds the chain and its handles, C1.7 the declarations and the contracts' part of a message, and C1.8 the
file dialog, document handles, checks, withdrawal and test.

## Updates

Each of Argone's own WASM modules is signed on its own, and a newer one can be installed from a file. The
signature covers the module's id, version, interface version, manifest and code, and the file carries it as
a plugin does. The editor updates with Argone itself. A version that is not newer is refused unless you
confirm a downgrade, for Argone's modules and plugins alike. Before the core loads one of Argone's WASM
modules, it checks the signature and the interface version. When either does not match, it does not load
that file and uses the copy shipped with the running release. An installed module that passes both checks
loads only when it is newer than the shipped copy, or when you confirmed keeping it instead of that shipped
version. Otherwise the shipped copy loads. A plugin has no shipped copy: when the running release does not
support its interface version, the core treats the plugin as not enabled and says so, and its grants, approvals,
settings and storage stay. Fetching updates from a server comes with the
marketplace. The MVP ships as a Linux package with its modules inside, built in CI from a tagged commit and
published with a checksum and a signature or build attestation that the install instructions tell you to
verify.

**Signing keys.** The core holds a fixed list of trusted public keys, one in use and an offline spare, and
no module or setting can add to it. A signature from any other key never counts as Argone's; a plugin's publisher key only identifies its plugin and skips no prompt. To replace or revoke a key,
a new Argone release ships a new list; Argone's modules signed by a removed key no longer load, and the copy shipped
with that release loads in their place. See [Signing WebAssembly modules](../signing.md).

## External programs

rust-analyzer, cargo, git and CodeLLDB are found on the user's machine; Argone does not bundle them in the
MVP and says what is missing and how to install it.

## Reuse from OpenIDEA

We define our module boundaries first, then bring in only what a milestone needs, trimmed and cleaned:
terminal, Git, search, file watching, the LSP and DAP clients (without their Java and Unity parts), and the
plugin host and WIT. The text buffer is new, because OpenIDEA's works in UTF-16 and has no undo. Text
offsets in Argone are UTF-8 bytes; UTF-16 appears only at the LSP boundary. Code that moves into a WASM
module has to compile to WASM; see [what C0.9 found](../spikes/C0.9.md). Its UI is TypeScript and
CodeMirror, so the Argone editor and every screen are new.

## artic

artic is built in its own repository, on its own plan; Argone pins a git revision of it. Argone issues are
blocked by the artic issues they need, using GitHub's blocked-by links, and unblocked work continues meanwhile.

- **Generic controls go in artic:** tree view, split panes with drag, menu and context menu. They are
  artic [#558](https://github.com/wolfware-labs/artic/issues/558),
  [#559](https://github.com/wolfware-labs/artic/issues/559) and
  [#560](https://github.com/wolfware-labs/artic/issues/560).
- **M1** needs the tab strip in [artic #136](https://github.com/wolfware-labs/artic/issues/136)
  and desktop file dialogs in [artic #172](https://github.com/wolfware-labs/artic/issues/172).
  The [lifecycle hook](#lifecycle-hook) needs a cancelable close request on all three systems and
  control of Quit on macOS. Whether Argone can delay or refuse logout or shutdown is open on each system.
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
| M0 | Groundwork and proof | CI on three OSes, boundary check, benchmarks; spikes for drawing code with artic, WASM call and copy cost, terminal output throughput, and compiling reused crates to WASM | little |
| M1 | Core and module system | WASM host, interface 0.x, SDK, signing and updates of WASM modules from a file, permission prompts, project trust enforced, a Linux package; a sample plugin installs from disk and works | interaction, controls, lists, tree, menus, popups, text box, tabs, file dialogs, close requests and Quit |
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

If a spike shows that a feature is far slower or larger as a WASM module than it needs to be, the numbers go to
the maintainer before anything is made native.

## Approaches considered

**Sequencing with artic.** (a) Build together, Argone orders artic's controls: **picked**. (b) Finish artic
first: stable, but nothing usable for long and controls designed without a user. (c) Argone core without UI
first: safe, but nothing to type in.

**Extensions.** (a) Everything a WASM plugin, editor included: drawing and typing would cross the sandbox.
(b) Features compiled into one program, WASM only for third parties: simplest, but a feature could not be
installed or updated alone. (c) Small native core and editor, every other feature in WASM: **picked**, so
features install and update on their own. Its cost is a plugin interface that must be good enough for Git
and the debugger from the start. The editor was first planned as a separately loaded library. It is linked
in for the MVP, because one native module does not repay a stable binary interface, a loader and a package
format.

**Reuse.** (a) Copy and clean crate by crate: **picked**. (b) Depend on OpenIDEA's crates: easy upgrades,
but their coupling and design come with them. (c) Fork and strip: fast start, not plugin-first.

## Left to the builder

Crate-internal design; which crates to use for rope, terminal emulation, Git and file watching; the exact
WIT shapes; benchmark tooling; how "keypress to frame" is instrumented.
