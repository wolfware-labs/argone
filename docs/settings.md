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

## Trust and approval

Argone looks up only declared keys. Each key can be declared only once.
If a batch repeats a key from an earlier batch or uses the same key twice,
Argone refuses the entire batch.

Each declaration says whether the workbench or project can set the key.
You can change any setting. The setting's effect further restricts what
those two layers can do.

| Effect | What it can change | Workbench | Project |
|---|---|---|---|
| Inert | Editor behavior that starts nothing and reaches nothing outside the editor | Allowed | Allowed even before trust |
| Ordinary | Any behavior outside the other two categories | Allowed | Requires trust |
| Access | A program, its arguments, its environment or a network host | Requires approval | Never allowed |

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

Use an absolute path under your home folder. Argone accepts a symbolic
link to the folder. The store can be a regular file or a symbolic link
to one. Argone reads through a linked store. The first update replaces
that link with a regular file and leaves the target alone.

On Linux and macOS you must own the folder. You or root must own the
file. For a link, the checks apply to its target. If the owner is
wrong, move the store to a folder you own and use your own copy of
the file. If the group or others can write to either one, run
`chmod go-w` on the folder or file named in the message.

Argone checks the folder that holds the store. It relies on you to
choose its parent folders and any link targets. It does not check
access control lists on macOS. On Windows, keep stores in your profile.
Argone relies on the profile's permissions and does not check ownership
or access control lists there.

### Saving a change

`Store::update` takes an exclusive lock on a separate `.lock` file that
stays in place. An existing lock must be a regular file. Argone refuses
a link, even if its target is missing. It rereads the document under
the lock and passes it to your callback. Change only the relevant keys
to preserve comments and unknown settings. If the reader rejects the
changed text, the update returns an error and writes nothing.

Argone removes any leftover `.new` file beside the original. If removal
fails, the update stops. Argone creates a fresh `.new` file, writes
and syncs it, then renames it over the original. On Unix it also syncs
the folder and creates both the draft and lock with mode `0600`, so
only the owner can read or write the saved store. A second window
builds on the first window's changes, including removals.

A hand edit can race with this sequence if the editor ignores the lock.
One of the edits may be lost. Updates on ReFS are untested.

### Checking for changes

Start one watch for all the window's stores before the first read. Refresh
them when the watch wakes the window and before each decision that relies
on their contents. The watch also wakes the window after two seconds with
no event, even if the system cannot watch a folder.

A refresh compares the file's identity, length and modification time.
Keeping the previous file open lets the window notice two replacements
between checks, even if the final text matches the original.
On Windows, the check uses the full 128-bit ID to distinguish files on
ReFS. If the volume cannot supply it, the check falls back to the 64-bit
ID. Detection depends on distinct IDs for files open at the same time.

An edit in place can escape detection if both length and modification
time stay the same. An update always rereads the file, even in that case.

Both a refresh and an update report whether the file had changed since
the last read. The update reports changes that preceded its own write.
A window must act on withdrawals it learns about either way.

### Missing files and errors

A missing file or folder counts as empty on refresh. Create the folder
before the first update. A failed folder or lock check before an update
leaves the window's copy alone. A failed refresh or a read error during
an update clears the copy. Treat permissions as withdrawn until the
store can be read again. An update refuses to overwrite a file it cannot
read.

The reader accepts up to 1 MiB of UTF-8 TOML per shared store, including
your settings. Each project or workbench file has a 64 KiB limit.
Invalid TOML, including a repeated key, invalidates the entire layer.
Pass an empty table for an unreadable settings layer.

A write error leaves the window's copy alone. If the folder sync failed,
the replacement may already be on disk. Refresh before relying on the
store again.
