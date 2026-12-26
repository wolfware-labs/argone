# Contributing to Argone

Open an issue or join an existing one to discuss the change before you start work.
Report security problems privately as described in [SECURITY.md](SECURITY.md).

## Pull requests

Link the issue in your pull request. We squash merge pull requests, so write the title as a
[Conventional Commit](https://www.conventionalcommits.org), for example `docs: clarify the roadmap`.

If your change touches a package with platform-specific Rust code, see
[Mutation testing on Linux, macOS and Windows](docs/mutation-testing.md)
to run the check locally and read a failure.

Run the [daily advisory check](docs/advisories.md) locally to see which
locked crates a new advisory affects.

## Contributor License Agreement

Every contributor signs the [Contributor License Agreement](CLA.md) once. You keep the copyright to your contribution.

When you open your first pull request, a bot comments with a link to the agreement. Reply with the sentence it asks for, and the check passes. Every author must sign before a pull request is merged.

## License

Argone is distributed under the [Apache License 2.0](LICENSE). The terms of your contribution are those of the
[Contributor License Agreement](CLA.md), which also lets Wolfware distribute it under other licenses.
