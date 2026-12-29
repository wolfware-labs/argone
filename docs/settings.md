# Settings and shared stores

The [policy crate](../crates/argone-policy/src/settings.rs) resolves settings.
The editor and the settings page will use the result in later milestones.

## Which value wins

Each setting starts with its default. The workbench can override that value,
your changes can override the workbench, and the project can override your
changes. Argone skips any layer that cannot set the key or supplies a value
of the wrong type.

The editor's undo limit is the first setting. For example, a workbench can
request 64 MiB of undo history per open document.

```toml
[editor]
undo-limit-mib = 64
```

The default is **16 MiB per document**. You, the workbench and the project
can each set `editor.undo-limit-mib` to an integer. A value below 1 becomes
1 MiB so a project cannot choose a tiny limit that leaves room for just
one small edit. A value above 256 becomes 256 MiB to cap how much memory
your edits can fill. With these bounds the setting is inert, so even an
untrusted project may set it.

If you change that workbench's limit to 32 and a project sets it to 80,
the result is 80 MiB. If the project supplies `"80"` instead, the string
is skipped and your 32 MiB wins.

Each module has one table. For example, if a plugin with the ID
`dev.example.hello` declares a setting named `color`, use this table.

```toml
['dev.example.hello']
color = 'blue'
```

The quotes are required because the ID contains dots. Without them,
TOML creates a nested table that has no effect on this setting.

## Declaring settings

A key consists of the module ID, a dot and the setting name. The name
starts with a lowercase ASCII letter. The rest may contain lowercase
ASCII letters, digits or hyphens. The whole name can be at most 64 bytes.
All four constructors reject any other name, including one with dots.
A [manifest](manifest.md#settings) also gives each setting a display label.

- `Setting::limit` checks that the default falls between the inclusive
  bounds. It rejects reversed bounds. Only values from the workbench,
  your changes and the project are clamped.
- `Setting::text` rejects an inert declaration because free text could
  name a program or a host.
- `Setting::switch` takes a boolean default.
- `Setting::choice` takes distinct strings that each follow the setting
  name rules. The default must appear in the list. Argone skips a layer
  value outside the list just as it skips a value of the wrong type.

Pass the module's [identity](manifest.md#loading-order) to
`Declarations::add` once per batch. `Declarations::can_read` lets the
declaring module read its own keys. A reader with the same ID but a
different owner needs `readable = true`, just like any other module.
An unknown key always returns `false`.

Argone looks up only declared keys. Each key can be declared only once.
If a batch repeats a key from an earlier batch or uses the same key twice,
`Declarations::add` refuses the entire batch.

## Trust and approval

Each declaration says whether the workbench or project can set the key.
You can change any setting. The setting's effect further restricts what
those two layers can do.

| Effect | What it can change | Workbench | Project |
|---|---|---|---|
| Inert | A limit, switch or choice that starts nothing and affects only the editor | Allowed | Allowed even before trust |
| Ordinary | Any behavior outside the other two categories | Allowed | Requires trust |
| Access | A program, its arguments, its environment or a network host | Requires approval | Never allowed |

For both signed and unsigned plugins, `Declarations::add` treats free
text as Access. It raises an inert limit, switch or choice to Ordinary
and keeps any stricter effect. For example, a plugin cannot let an
untrusted project set a limit by calling it inert.

Argone compares the workbench value with your approval before applying bounds.
If an update changes that value, it needs your approval again. Approval
alone sets nothing. Even in a trusted project, `.argone/` settings cannot
set trust, grants, modules, a program, its arguments, its environment or
a network host.

## Files shared by windows

A [store](../crates/argone-policy/src/store.rs) holds one TOML file in a
private folder outside the project. Each window runs in a separate process
and keeps its own copy. Read and update stores off the UI thread.

### Choosing a folder and file

Use [`argone_policy::folder::settings()`](../crates/argone-policy/src/folder.rs)
to get the folder for your settings. Use `argone_policy::folder::access()`
for the folder that holds [grants](access.md) in `access.toml`. On Linux,
it is `$XDG_STATE_HOME/argone` if the variable names an absolute path,
otherwise `~/.local/state/argone`. This keeps grants local when you copy
your configuration. On macOS and Windows, grants and settings share
the folder in the table below.

Trust and program approvals have no assigned locations yet. The caller
chooses a separate folder for [compiled modules](wasm-host.md#compiled-code).
It passes the same checks as the settings folder.

| System | Settings folder | What Argone checks for every store |
|---|---|---|
| Linux | `$XDG_CONFIG_HOME/argone` if absolute, otherwise `~/.config/argone` | You must own the folder. The group and other users must have no permissions. |
| macOS | `~/Library/Application Support/argone` | The Linux rules apply. If the folder has an access list, every entry must deny access. |
| Windows | `%LOCALAPPDATA%\argone` | Only you, SYSTEM or Administrators may own the folder or have access. |

If no absolute path is available, the lookup returns an error.
On Windows, Argone refuses a folder with no access list or an entry
it cannot interpret. It accepts the special CREATOR OWNER and
OWNER RIGHTS entries for the owner.

On macOS, Argone refuses a folder on a disk that ignores file ownership.

New folders inherit no access for other users from the parent folder.
System administrators can still read the folder on all three systems.

- On Linux and macOS, Argone requests mode `0700`. On macOS it also
  clears the inherited access list if the volume supports access lists.
- On Windows, Argone blocks inheritance and grants full access to
  you, SYSTEM and Administrators.

> If Argone says you must own the folder and you started Argone with
> `sudo`, restart it without `sudo`. For any other refusal about the
> folder's owner or permissions, move the folder aside. Let Argone
> create a new one and copy back only files you have checked. If the
> disk ignores file ownership, move the folder before turning ownership
> on or choosing another disk.
> For compiled modules, delete the exposed folder instead of moving it.
> Never copy back compiled code.

Restricting access to the folder is not enough. Changing permissions
leaves any files others put there in place. Anyone who already opened
a file for writing can still write to it.

If the folder is a link, Argone checks the target folder. On Linux
and macOS, if the store file is a link, Argone reads through it.
The first update replaces the link and leaves its target alone.

Choose parent folders and link targets you trust. The folder check
cannot protect against programs running as you.

### Saving a change

`Store::update` creates the folder if missing, then takes an exclusive
lock on a separate `.lock` file that stays in place. It rereads the
document under the lock and passes it to your callback. Change only
the relevant keys to preserve comments and unknown settings. If the
reader rejects the changed text, the update returns an error and
writes nothing to the store.

Argone removes any leftover `.new` file beside the original. If removal
fails, the update stops. Argone creates a fresh `.new` file, writes
and syncs it, then renames it over the original. On Unix it creates
the draft with mode `0600` and syncs the folder after the rename.
A second window builds on the first window's changes, including
removals.

A hand edit can race with this sequence if the editor ignores the lock.
One of the edits may be lost.

### Checking for changes

Start one watch for all the window's stores before the first read. Refresh
them when the watch wakes the window and before each decision that relies
on their contents. After two seconds without an event, the timer wakes
the window. A watch started before the folder exists relies on this timer.

Each refresh reads the file and compares its text with the window's copy.
It skips parsing if the text matches. Every check uses the current text,
even after two quick replacements. If someone undoes a change between
checks, the window sees no change.

An update reports whether the text had changed before its own write.
A window must act on withdrawals it learns about from either a refresh
or an update.

### Missing files and errors

A missing file or folder counts as empty on refresh. The first update
creates any missing folders. A failed folder or lock check before an
update leaves the window's copy alone. A failed refresh or a read error
during an update clears the copy. Treat permissions as withdrawn until
the store can be read again. An update refuses to overwrite a file it
cannot read.

The reader accepts up to 1 MiB of UTF-8 TOML per shared store, including
your settings. Each project or workbench file has a 64 KiB limit.
Invalid TOML, including a repeated key, invalidates the entire layer.
Pass an empty table for an unreadable settings layer.

A write error leaves the window's copy alone. If the folder sync failed,
the replacement may already be on disk. Refresh before relying on the
store again.
