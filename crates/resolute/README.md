# Resolute — the crate

This directory is the product: the Resolute binary and library, its tests, and the documents and scripts that ship with it.

| dir | what goes in it |
| --- | --- |
| `src/` | implementation |
| `tests/` | test suite |
| `docs/` | the operator manual, install, quickstart, API and release documentation |
| `ops/` | scripts local to the crate: build the dashboard bundle, build, sign and publish a release, eight container checks (including the isolated SSH transport helpers), a separate real-daemon `verify-ssh-daemon.sh` SSH check, process and tool tree capability checks in containers, setuid privilege and io_uring checks in containers, an Orchestrate container-runtime policy check on the host, and one that runs the escape ledger through those containers, two kernel-capability probes, two source sweeps, a failure-conformance walk with its detector tests, a check of installed licenses, a script to verify licenses inside a container, a source-offer measurement, the reference device, and its required tunnel-listener check |

The tree also holds these, all part of the documented install and release process rather than loose tooling:

- `install/`: the install and dependency scripts
- `packaging/`: the `.deb` and `.rpm` packaging and the systemd user units
- `Dockerfile`: the build image for building from source

`dist/` is build output and gitignored.

**`VERSION` is semver** and is bumped before every package. The packaging reads it, and a test holds it against the version `Cargo.toml` declares, so the two say the same thing.

**The workspace is the repository root, not this directory.**

- `Cargo.lock` and `target/` live there.
- `[profile.release]` lives there too. Cargo reads profiles from the workspace root only and ignores the same table here, so a copy here would look like it worked and change nothing.
- `tests/release_signing.rs` asserts both halves of that.
