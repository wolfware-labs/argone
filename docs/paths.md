# Project paths

When your module names a file, use the same spelling on Linux, macOS
and Windows. For example, write `src/main.rs` on all three systems.
A [project path](../crates/argone-policy/src/path.rs) is UTF-8 text
relative to the project root. Separate names with `/`. The empty
string names the root itself.

| The parser refuses | Examples |
|---|---|
| More than 4,096 bytes, including slashes | 4,097 ASCII letters |
| A backslash | `src\main.rs` |
| A control character | A tab or a line feed |
| An empty part | `/src`, `src/`, `src//main.rs` |
| A part equal to `.` or `..` | `./src`, `src/../main.rs` |

Use the exact name stored on disk. Letter case counts, so `Readme.md`
and `README.md` are different paths. Argone preserves the way accents
are encoded. A short Windows alias such as `PROGRA~1` cannot stand in
for the stored name.

## Portable names

The parser accepts `aux.c`, but that name is not portable.
`ProjectPath::is_portable` checks every name in the path. The root is
portable. The rules are the same on all three systems.

- Each name fits in 255 UTF-8 bytes.
- A name cannot contain `<`, `>`, `:`, `"`, `|`, `?` or `*`, or end in
  a dot or a space.
- Device names are reserved in any letter case, with or without
  extensions. The check ignores spaces just before the first dot.
  Both `aux.c` and `NUL .txt` fail it.

The reserved names are `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`,
and `COM` or `LPT` followed by a digit from 1 to 9 or by `¹`, `²` or `³`.
Argone also reserves `COM0` and `LPT0`, as it does for
[module IDs](manifest.md#module-ids).

Even if a name passes these checks, macOS may refuse it if its version
of Unicode does not recognize a character in the name.

A portable path can still be too long on disk. The system counts the
project folder too. A filesystem can have stricter rules, the disk can
be full, or a name can clash with one that differs only in letter case
or in how an accent is encoded.

> **Do not join a parsed path directly to a folder.** A link can lead
> outside the project. On Windows, `C:/a` or `D:x` can name another
> drive, `a:b` a stream and `aux.c` a device. Even `a.` can open `a`.
> A portable path can also reach a file under another spelling, such
> as other letter case or a short Windows name. Check access against
> the stored name of the opened file, never against the text of the path.

## Planned file access

The [module interfaces](https://github.com/wolfware-labs/argone/issues/29)
will use this form. The [file service](https://github.com/wolfware-labs/argone/issues/30)
will apply it on disk.

- A module will be able to create or rename a file or folder only if
  the whole destination is portable. Even inside an existing `aux/`
  folder, it cannot create `main.rs`.
- A module will still be able to open an existing `aux.c` on a system
  that stores that name.
- A name with invalid Unicode, a backslash or a control character has
  no project path. Folder listings will leave out such names and say
  how many they left out.
