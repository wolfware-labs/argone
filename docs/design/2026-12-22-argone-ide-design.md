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

1. **Editing workspace:** tabs, splits, project tree, find and replace, multiple cursors and column selection,
   local history, Search Everywhere (double Shift).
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
- Linux first. CI builds and tests macOS and Windows from the start.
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

One process. The native side is as small as it can be: the **core** (with the WASM host) and the **editor**,
linked into one program. Every other feature is a WASM module.

```
argone (binary)          links the editor in and starts the core
argone-core              window, shell layout, tool windows, shared views (list, tree, table, form, popup,
                         character grid), commands, keymap, a default theme, the Search Everywhere window,
                         tabs, lifecycle hook, WASM host, host services
argone-policy            rules and file formats: module registry, settings layers, trust, grants, manifests,
                         signatures, archives, and the files that windows share
argone-abi               the Rust interface between the core and native modules
native/editor            the editor: text buffer, editing view, multiple cursors, syntax colors, the embedded
                         editor and diff views
features/files           WASM module for opening and saving documents and keeping local history
features/<name>          other WASM modules: project, search, lang-rust, run, terminal, git, debug, themes
sdk/argone-plugin        Rust SDK for WASM modules, plugins included
wit/                     the interfaces every WASM module uses, plugins included: a core package, and one
                         package for each contract between modules
```

`argone-core` depends on `argone-policy`, which uses neither artic nor wasmtime and forbids unsafe code. The
code that reads files from outside, and decides what a module may do, is tested without a window or a WASM
runtime.

The Rust and Plain text workbenches both enable `files`. A workbench can leave it out. The editor can
still edit a buffer in memory, but the shell supplies no Open, Save or local history of its own.

The core knows nothing about text or code. The editor is one module that fills the main area; a workbench can
leave it out or put another module's view there. Menus, toolbar buttons and tool windows come only from
modules and from the core's own commands (open a project, switch workbench, settings). Views richer than the
shared ones, such as an editable spreadsheet grid, are added to the core after the MVP. The embedded editor and
diff views come from the editor module and the core only places them: without the editor they are unavailable,
and a module that needs them says so.

| | Native module | WASM module (Argone's or a plugin) |
|---|---|---|
| Who writes it | Argone only, built into the program | Argone or anyone |
| Trust | Full | Sandboxed; capabilities declared in its manifest and granted by the user, or by Argone's signature; programs are always approved by the user |
| Update | With Argone itself | On its own, any time |
| Draws | With artic | Fills the core's shared views; the core draws |

Rules, each checked in CI once the part it covers is built:
- A module depends on the interfaces (`argone-abi` or `wit/`), never on another module.
- Modules talk only through declared services, commands and events. A consumer works when no provider
  exists. Without Git, the editor shows no change markers and nothing else differs.
- The types of a contract between modules live in a `wit/` package of their own, owned by the module that
  provides the contract. The editor's contract is the first. The `wit/` core package holds what the core provides:
  window slots including tabs, the lifecycle hook, commands, settings and host services.
  The core passes contract calls on and checks their grants without knowing the contract's types.
  #29 proves this with a prototype. In version 0.x a plugin
  cannot define a new contract: the services it provides and the events it publishes are ones an existing
  contract defines. Its commands are its own and need no contract, because the core package defines what a
  command is.
- The core checks every message between modules against the [access rules](#access-rules).
- Modules fill named UI slots, an idea borrowed from microfrontends. The core provides the main area view, tool
  window, popup, status bar, menu, toolbar, settings page and Search Everywhere provider. Any module can fill
  a tab in the shell. A tab has a title, a changed mark and a close button. It need not represent a file.
  The editor's contract provides the gutter, inlays and diagnostics. The core draws every popup. The editor's
  contract lets a module place one at a position in the text. A module that needs editable text (a commit
  message, merge panes) asks for an embedded editor.
- The IDE builds and its tests pass with each WASM module absent.

A module is **enabled** when the workbench turns it on. A module that is not enabled never runs: a WASM module is
not loaded, and the editor, which is part of the program, is not started. Turning off a running module stops
it after the [lifecycle hook](#lifecycle-hook). An enabled WASM module starts on first use and is then
**running**. Until then the core draws its menus, toolbar buttons and tool window buttons from its manifest.
First use is opening one of its views, running one of its commands, calling one of its services, or an event
it subscribes to. A module receives only the events its manifest lists.

A service has a provider when an enabled module's manifest declares it, unless that module failed to start
or the core stopped it. The module does not need to be running: the first call starts it and waits. A module
that failed or was stopped provides nothing until it is started again; #28 settles when that happens.

**Native modules** are part of the program. The editor is the only one. It stays in its own crate, meets the
core only through `argone-abi`, and is linked into the binary; a workbench can still leave it out. Loading
native modules from files of their own needs a stable binary interface, a loader and a package format. That is
deferred until there is a second native module, or a server to fetch updates from.

**WASM** uses the component model with native async (WASI 0.3) on wasmtime. Preview features are allowed when
they earn their place. Shared-memory threads are not available, so a module cannot share memory with the
core. Every WASM call runs off the UI thread with time and memory limits. The core stops and reports a
module that fails or overruns, and the IDE carries on. The [lifecycle hook](#lifecycle-hook) has a different
rule for a slow answer. The interface is version 0.x in the MVP and may change.

**Host services** offered to modules, each behind a capability: files and watching, search, processes, shell
terminals (PTY), network, private storage for each module, and read-only access to toolchain and
dependency sources (a separate read grant over roots the core chooses: registry sources, Git checkouts and
the toolchain's library source; never the whole Cargo or rustup home, never a root named by project files
without your approval). A module's storage belongs to the same identity as its grants, is not handed to a
new publisher, and can be deleted at uninstall. The core provides them so that heavy or platform-specific
work stays native.

A plugin is one WASM file that carries its manifest in a custom section, so the file alone is enough to
install it. The manifest holds the id, name, version, interface version and the capabilities the plugin
asks for. It also declares what the plugin adds: its services, commands and events, each with the
capabilities it needs and the data it reveals, the events it subscribes to, the slots it fills, the file
types its views open, its settings and its themes. A theme is data, so using one starts no module.
Text the core draws from a manifest follows the rules of a workbench's name or description.
A name or label is one line of at most 60 characters. A description is plain text of at most 200
characters. Neither may contain a control, line-break or
text-direction character. A manifest also has a maximum size and number of items. A file outside these
limits is refused. #29 sets those two maximums and the remaining details, with the start costs
measured in M0. A file with no
manifest section, more than one, or one that does not parse is refused. A publisher signature is optional.
It is one custom section, the last in the file, and covers the exact bytes of everything before it; a
second one, or one that is not last, or one that does not verify, refuses the install. A plugin is
distributed as an OCI artifact and referenced by name and version or digest. The MVP installs the same WASM
file from disk; installing from and publishing to a registry comes in M9.

### Files and views

The `files` module decides when to open a file, save it and keep a version in local history. It handles
autosave after a pause in typing and responds to changes on disk. Local history starts with the first save.
`files` owns a separate `wit/` package for its contract. Any view can implement the document view service
in that contract. The view opens content, supplies the current content for saving and reports whether
it has changed. Its module declares the file types the view opens in its manifest.
The core supplies the file type so `files` can propose a view. You can change that choice in the core's
file dialog before the view gets access. How to rank matching views is open.

Whether you open a document from the project or the file dialog, the core resolves its path once
and keeps the resolved path. It gives `files` and the chosen view a handle to the open
document, the file name and type, and notices of changes on disk. The core does every read and write
under the [access rules](#access-rules). It transfers content directly between the file and the view.
The `files` module directs the transfer through the handle without receiving the bytes.

When the core renames or moves an open file, it updates the path it keeps for that document.
If another program changes or replaces the file at that path, `files` reloads it unless you have
unsaved edits. In that case it asks you first. If the file is gone, `files` asks you before saving.

On Linux, macOS and Windows the service replaces a file atomically and keeps its original permissions.
Even while writing, it never gives anyone more access to the replacement than to the original.
It writes each history version atomically under a new name. Only your account can read local history,
including its index and any temporary copies.
If the service cannot meet these rules, it refuses the write. A failed save leaves the work marked as
changed. The [shared store rule](#workbenches) applies to the history index. The service never copies
a file over 10 MB whole to a module. A view can work on parts of it.

For example, a spreadsheet plugin can declare a file type and fill a tab without the text editor. In
the file dialog you can choose that view for a sheet. After you edit a cell the view reports a change.
If the view has write access, `files` asks the service to save the sheet and keep a history version.
If you switch workbenches after another edit, `files` tries to save it while the view is still
running. If the save fails, you see the sheet's name and can cancel the switch.

### Lifecycle hook

Before switching workbenches, closing a window, quitting or turning off a module, the core tells **every
running module** in the affected window what is about to close or stop. The same hook runs for a workbench
update and when a new module version replaces a running one. Staging an update file leaves the running
version alone. The core starts no module just to ask. It pauses input to views, keeps the modules available
to each other and asks them whether they are ready.

Each module saves what it can and replies ready or lists its unsaved items. The core fills in file
names in the dialog from its record of each open document. Modules supply names for other items.
Listing an item gives no access and never restores a withdrawn grant.

While `files` is running, it answers for documents backed by files, even when only their view is stopping.
If `files` is not running, each view's module lists its unsaved files instead. When `files` restarts,
the core restores its handles for documents that are still open and accessible. The `files` module
asks each view which documents it holds and which have changed. The creator answers for private
drafts, such as a commit message. Each item appears once.

When you close one tab, the core asks only that tab's module and uses the same dialog as for a window
close. For a document backed by a file, the tab's module gets the answer from `files` if it is running.
Otherwise the tab's module reports unsaved changes itself.

If work changes after a reply, the module tells the core and the core asks again. The core limits the
number of repeat rounds for the entire action. #28 sets and tests that limit. At the limit the core
treats any module whose work still changes as unresponsive. Your choice to cancel or continue is final.
No later change or reply starts another round for that action.

The core stops nothing until it has all the replies or reports of failure and any decision from you.
It proceeds without asking you only if everyone is ready and no module is unresponsive. Otherwise
it shows one dialog listing unsaved items by module and naming any module that crashed, took too
long, gave an unreadable answer or kept changing work at the limit.
That includes a module that crashed earlier and has not restarted. The core treats these modules as
unresponsive. A module that times out during the hook, even during a save, keeps running.
You can keep waiting for a slow answer, cancel, or continue and lose unsaved work.
Only that last choice lets the core stop an unresponsive module. Cancel leaves the
current window, tabs and workbench in place and tells the modules to resume. It does not undo completed saves.

The core shows tab titles and item names as one line of plain text. It shortens long names and titles and
replaces control, line-break and text-direction characters. It supplies the module name itself from the
identity it knows. The dialog limits the list and says how many more items there are. #29 sets the limits.
Only you can answer the dialog.

While removal is pending, no window can start the plugin. Every window using it runs the hook.
The dialog lists any window that fails to answer as unresponsive. Removal waits until all affected
windows are ready or you choose to discard unsaved work. Cancel keeps the plugin installed, lets it
start again and tells all affected windows to resume. Withdrawing trust, a grant or an approval
never waits for this hook.

The same rules apply on Linux, macOS and Windows. Argone needs artic to deliver a close request before the
runner closes the window. On macOS it also needs a way to replace or intercept the default Quit command,
including Command+Q, so quitting runs the hook. Both changes in artic are still open. For each system we
also need to find out whether Argone can get advance notice of logout or shutdown and delay or refuse it.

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

A workbench can set any setting that allows it. Each setting declares which layers may set it, whether it is
inert, whether other modules may read it, and its lowest and highest values when it is a limit. A setting
belongs to the one module that declares it. Its name is that module's id, a dot and a last part that has no dot.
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

**Per-project state** that is yours (the chosen workbench, trust, stored grants, run configurations) is kept by
the core outside the project. A trusted project's `.argone/` can suggest a workbench by its id, which you accept
or not. One you do not have goes through the normal import.

**Stores that windows share.** Each window is its own process, so every store kept outside the project follows
one rule: your layers, imported workbenches, the workbench chosen for each project, trust, grants, approvals,
run configurations, module storage, installed plugins, module updates and local history. To change settings or an
index, the core locks a separate lock file that is never replaced, rereads the store, changes only the keys that
this change is about, and replaces the store atomically. Removing a key is such a change, so an older copy in
another window never brings the key back. Larger content, such as a plugin's WASM file or an earlier version of a
file, is written once under a new name and never changed, so an install does not alter a file another
window is using.

## Trust and safety

**Prompts.** Only the core draws the trust, permission, program approval and import prompts. Only the
core opens the file dialog, which can use the system picker. All stay above module views. No module
can cover, restyle or answer them. Only direct user input counts. Permission and program approval
prompts and the file dialog name any module that asked and its publisher, or say the publisher is
unknown. Trust and import prompts name the project or workbench. A module cannot invoke a command
that changes trust, grants, approvals or installed modules. A plugin's view in the main area shows
the plugin's name in a frame the core draws.

**Project trust.** A project opens untrusted until you say otherwise. Trust and project grants belong to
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

**Module identity.** Argone's own WASM modules are signed. The editor is part of the program, which has its own
signature or attestation. The ids of all of them are reserved.
Only a valid signature skips the permission prompt, never an id. It does not skip the approval of each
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
- **Reading and writing files** are separate grants. Project grants cover only paths under the project root
  with symlinks resolved. The [access rules](#access-rules) cover open documents inside and outside it.
  Writing files is shown as full access too, because settings and build files can name code that runs
  later. Writing to `.git` or `.argone` is a grant of its own.
- **Network** grants name their hosts.

Importing a workbench shows what it would install and run, with every setting and run configuration template
that names a program, its arguments, its environment or a network host, and asks first. An update to a workbench
that adds or changes a plugin, such a setting or such a template shows the change and asks again; until you
approve, the change has no effect. A workbench never sets trust, grants a capability, approves a program or adds
a trusted key.

### Access rules

These rules say what a module may do, on its own and through another module, and what it may see. The core applies
them to every module.

**Access.** A plugin has the access you granted it. Argone's WASM modules have what their manifest declares,
by their signature. The core and editor are part of the program and need no module grants. The limits
on picked files and Argone's stores still apply when the editor is the view. Starting a process
also needs an approved program and a trusted project, whoever asks; only a clone that you start needs no trusted
project ("Project trust").

**Who is asking.** A service call, a command, an event subscription and an event publication are requests.
Each carries a caller chain handle that the core issued to the module making it. The core verifies the
chain, from the module that began the work through every module it has passed through since. It refuses
a request without that handle or with one it issued to another module. A chain begins in one of four ways:

- A module starts work itself: when it is loaded, on a timer, on a file change or on output from a language
  server. It asks the core for a handle of its own, and the chain begins with that module. An event subscription
  listed in its manifest is such work too: the core makes it for the module, running or not, in a chain of that
  module alone.
- The core asks a module for search results, view content or a lifecycle reply. The chain begins with
  the module it asks. A hook gives the module no extra access.
- You use a module's view. The chain begins with that module.
- You run a command from a menu, shortcut or list. A shortcut set by you, the workbench or the default
  keymap counts as a core contribution. If only the core or the command's own module contributed the item
  and no other module supplied arguments, the core runs it without checking a caller. The next chain
  begins with the command's module. Otherwise the chain includes **every module that contributed the
  item and every module that supplied arguments**. The core checks the entire chain before passing the
  call to the command's module.

Work a module does for a request, now or later, passes on the handle it received; the SDK does this by default. The
core cannot tell when a module presents a caller's work as its own, so a module you trust with a grant could use
it for a caller that lacks it.

**What is checked.** Each service, command and event declares the capabilities its work needs and the data it
reveals; an empty declaration must be explicit. A request has only the access that every module in its chain
shares. The core refuses it when the declaration is missing or any of those modules lacks something it needs, and
does so before it starts a module to answer. What a host service then touches must also fit the declaration and
the grants of every module in the chain. A module's own storage and settings are the exception: they are checked
against that module alone, because no other module can hold a grant for them. The rules on declarations and content still apply to
what a module answers a caller with. Beyond them, what it reveals from its own storage or settings is its own
choice: the core cannot tell when a module repeats what it has read.

**Events.** A module publishes only the events its own manifest declares. The core marks each one with the id of
the module that published it, so a subscriber always sees whose event it received. The core checks an event's
declaration against the chain that publishes it and against the chain that subscribed. When a subscriber acts
on an event, the core adds that subscriber to the publisher's chain for the action, so the subscriber never
gains access it lacks. After the original request passes its checks, `files` announces that the document
opened, changed, was saved or closed. After a rename or move, `files` tells subscribers with read
access that the path changed so they can look up the new project path. Each of these chains begins
with `files`. Its change event carries no text.
Before starting or notifying a subscriber for any document event, the core checks that subscriber
against the document owner, even for an event without content. A missing owner or missing read access
prevents delivery. The editor publishes text edits through its own contract, with the same checks, so
a language client can follow the changes. Both kinds of event identify the document without a path.

**Content.** Content includes a file's path and what a file or a document holds, whole or in part.
The core records an owner for each piece of content in a message, either a file or the module that
created the document. A message is a request, its answer, an event or one item of a stream. A draft
belongs to its creator. For example, a commit message belongs to the Git module even in an embedded
editor. Only its creator answers for it during the hook.

For a first save, choose a file in the core's file dialog. Once the core checks the destination and
the required grants, the file becomes the content owner. Only then can `files` direct the save
through the document handle. An earlier version of a file counts as that file.

Each contract and host service says which parts of its messages are content. Each such part names its file
or document in a field the core defines and reads. The core checks the sender, the receiver and every
module in the chain against the owner.

- For a file, each needs a grant that covers it: the read grant to receive content or pass it on, the write grant
  to change it. The project's file grants do not cover a file outside the project. Project search returns a module
  only what its read grant covers.
- For a document that belongs to a module, each must be that module.

The core refuses the message when any module fails this check, or when content names no owner.

**Picking a file.** On Linux, macOS and Windows you can pick a file to open or save in the core's
dialog. The picker returns a path to the core without writing. The core resolves the pick once
and shows you the resolved path if it differs. For a new file it resolves the parent and checks the
proposed name. The dialog names the proposed view and its publisher, says when the publisher is unknown
and lets you choose another view before you confirm. The core keeps the resolved path for the open
document, so saving through a symbolic link leaves the link intact.

**Protecting Argone's stores.** Neither a project grant nor a file pick can reach any of Argone's
[stores](#workbenches), even inside a project. On every pick, open, read and write the core checks
the path. For an existing file it also compares the file's identity with each store file's identity.
It uses the device and inode on Linux and macOS and the volume and file ID on Windows. A match
blocks the operation even when a hard link gives the store file a different path.
The check covers current store files. After Argone replaces a file, a hard link made earlier still
points to the old copy, which the check no longer covers.
The core's file service offers plugins no operation to create a hard link.

**Open documents.** A document handle identifies one open document in one window. Closing the
document invalidates the handle. On each use the core checks the holder and the rights on the
handle. Read and write are separate rights. A request still needs its own caller chain handle
and must pass the checks above. The `files` module can direct only operations the view is allowed
to perform. Requesting the dialog or embedding the view gives no access.

For a project file, the handle carries only the rights the existing project grants allow. The core
checks those grants on each use. Closing the document leaves the project grants in place.
A module can ask the core for the path of an open project document or for the open document at a
project path. Both lookups require a read grant covering that file. The core refuses both for a
file picked outside the project and never gives a module its path.

Outside the project, the handle itself is the grant. Only `files` and the chosen view get it. It gives
no access to the folder or neighboring files. Argone's editor gets read and write access. A plugin
view gets read access on open. Writing requires a separate yes for that plugin, shown as **full access**.
Without it, the core refuses every write, including a first save or autosave through `files`.

The core lists this grant with your other grants and lets you withdraw it. It keeps the handle
only in memory in that window. Closing the document ends the grant and anything that depends on it.
Reopening requires a new pick.

On every read and write of an open document, the core opens the path it kept without following
links. It refuses the operation if any part of that path, including the file itself, is now a symbolic
link. The store checks above also apply, inside and outside the project.

**Withdrawing access.** You can withdraw trust, a grant or an approval. Every window
applies the change. Withdrawing access to a picked file outside the project invalidates its handle
immediately in its window. Before relying on a stored decision, a window checks for a change to the store and
rereads it if it changed. If the window cannot read the store, it refuses access. Every check after replacement
sees the withdrawal. Each window also watches these stores, and rereads them at a fixed interval in case the watch
misses a change. When it sees a withdrawal, it ends what relied on it, anywhere in a chain, without waiting for
another call: event subscriptions, streams, file watches, terminals and processes.

After the [lifecycle hook](#lifecycle-hook), removing a plugin deletes its stored grants and program
approvals. Every window checks and watches the installed plugin store as it does for a withdrawal.
Each refuses the removed plugin, even if it never used it, and stops it if running. If you continue
when a window is unresponsive, that window stops the plugin the next time it reads the store.

**The test.** A test uses a plugin with no grants. The core refuses its service call, command, event subscription
and event publication when each requires file read access. It also refuses another module's command requiring that
grant when you click a menu item the plugin contributed for it. When a module with file read access calls the
plugin, the core refuses the plugin's own call to a service that requires that grant.

C1.20 builds the chain and its handles, C1.7 the declarations and the contracts' part of a message, and
C1.8 the file dialog, document handles, checks, withdrawal and access test.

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
module has to compile to WASM, which is unchecked. Its UI is TypeScript and CodeMirror, so the Argone
editor and every screen are new.

## artic

artic is built in its own repository, on its own plan; Argone pins a git revision of it. Argone issues are
blocked by the artic issues they need, using GitHub's blocked-by links, and unblocked work continues meanwhile.

- **Generic controls go in artic:** tree view, split panes with drag, menu and context menu. They are
  artic [#558](https://github.com/wolfware-labs/artic/issues/558),
  [#559](https://github.com/wolfware-labs/artic/issues/559) and
  [#560](https://github.com/wolfware-labs/artic/issues/560).
- **M1 needs tabs and file dialogs.** C1.1 uses [artic #136](https://github.com/wolfware-labs/artic/issues/136)
  for the tab strip. The shell adds the close button and C2.6 adds reordering. C1.8 needs the desktop
  dialogs in [artic #172](https://github.com/wolfware-labs/artic/issues/172) and a way to pick a save
  path without writing any bytes.
- **M1 also needs close and Quit requests.** C1.6 needs time to answer a close request before artic
  closes a window on each system. On macOS the application must be able to intercept or replace Quit,
  including Command+Q, before termination.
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
| M1 | Core and module system | WASM host, interface 0.x, SDK, signing and updates of WASM modules from a file, permission prompts, project trust enforced, a Linux package and a working sample plugin installed from disk | interaction, controls, lists, tree, menus, popups, text box, tabs, file dialogs, close requests and Quit |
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
