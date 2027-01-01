# How Argone checks grants

[`Access::check`](../crates/argone-policy/src/access.rs) answers one question.
May every module behind this request use all the capabilities it needs?
The WASM host runs this check for [contract calls](wasm-host.md#calls-between-modules)
and events. Commands do not use it yet. There is no permission prompt.

For a contract call, the host adds the provider to the chain. Before
starting the request, it checks `requires` and `reveals` from the service
declaration. Failure returns `not-allowed` without running the function.
Before handing back the answer, the host checks `reveals` again for the
same chain. If a grant for that data was withdrawn, the caller gets `withheld` and
the work may already have taken effect.

For [events](wasm-host.md#events), the host checks the publisher's
caller chain first, then each subscriber's own chain. Both checks use
`requires` and `reveals` from the publisher's event declaration. The host
does not check grants again when it delivers a queued event.

## Who needs a grant

The core needs no module grant. Register a linked module such as the
editor with `add_built_in`. If the ID is already registered, this call
leaves its owner and capabilities unchanged. A module signed by Argone
still needs to declare each capability, and a plugin still needs grants.

For a module file, pass the checked identity and its
[declared capabilities](manifest.md#capabilities) to `add`. This call
replaces any previous owner and declarations for the same ID.

| Module | What a check requires |
|---|---|
| Built-in editor | Its registered ID and Argone as the owner |
| WASM module signed by Argone | Its registered identity and a declaration for each capability |
| Plugin | Its registered identity, a declaration and a grant for each capability |

Argone checks each ID and owner in [caller chain](spikes/C1.20.md)
order, even when the request needs no capabilities. It reports the
first unknown identity before reading the grants file. If all identities
are known, Argone reads the file when needed, then checks declarations
and grants in chain order. It reports the first missing declaration or
grant with the module and capability.

For a module's own storage or settings, pass a chain that contains
only that module.

For example, a plugin can declare both `network:api.example.org` and
`network:docs.example.org`. Granting the first leaves the second out.
If another plugin asks it to contact the first host, both plugins need
the declaration and the grant for that host.

Project file access needs a grant for that particular project. Until
the policy can identify the project, it refuses those grants for
plugins. See the [capability list](design/2026-12-22-argone-ide-design.md#module-identity-and-capabilities).

## What the file holds

Pass the absolute path of `access.toml` in the
[grants folder](settings.md#choosing-a-folder-and-file) to `Access::new`.
Each window reads the same private file. A grant belongs to the module
ID and the publisher's public key, or to the ID and the hash of the
entire unsigned plugin file.

```toml
[[grants]]
module = "dev.example.hello"
owner = "key:0101010101010101010101010101010101010101010101010101010101010101"
capabilities = ["network:api.example.org"]
```

The prefix is `key:` for a public key and `file:` for a SHA-256 hash.
Both use 64 lowercase hexadecimal digits. A different publisher or a
change to an unsigned file starts with no grants from the old identity.

Only tables in `[[grants]]` with exactly these three keys count. Matching
lists add up. Unknown names and project capabilities give no access.
`grant` adds names to the first matching table and keeps unfamiliar
names. It refuses a capability the module did not declare. Dropping a
declaration blocks access immediately but leaves the stored grant in
place. An update must withdraw dropped grants to prevent a later
declaration from using them again.

## When a change takes effect

After checking all identities, Argone refreshes the
[shared store](settings.md#checking-for-changes) once for the whole
chain if a plugin needs a capability. A missing file gives no grants.
A read error, invalid TOML or a file over 1 MiB blocks the request.
A check of Argone's modules alone reads no file.

`withdraw` removes one capability from every entry for that identity.
It also reaches tables with extra keys. It deletes a matching entry
if its list becomes empty or if it has no readable list. `remove_grants`
clears every entry for an ID, including those of earlier owners.
The module stays registered in this workbench.

The next check in each window sees the change. A withdrawal does not
yet stop work in progress. If a write fails, tell the user that the
grant may still be in effect.
