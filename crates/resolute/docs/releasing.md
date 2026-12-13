# Releasing Resolute

This page is for maintainers. It covers release signing, publishing and reproducible builds.

## The short version

Run these from the crate directory. Paths below are relative to the crate after changing directory.

1. Build the static musl binaries: x86-64 is required, and ARM64 is best-effort (the build says when it was skipped). The build embeds the release key in the binaries and checks that it is there; packaging verifies each binary's signature against it.
2. Sign the binaries.
3. Build the trusted verifier.
4. Package each binary with its signature. The block below packages x86-64; when the ARM64 binary was built, also run `packaging/build-deb.sh arm64` and `packaging/build-rpm.sh aarch64`.
5. Sign the packages.
6. Push the tag naming the matching source to the public release repository, then publish its assets.

**Push the tag only from a repository whose history holds only the published source.** Pushing a tag uploads every commit it reaches.

```sh
cd crates/resolute
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export RESOLUTE_MINISIGN_PUBKEY='<public key>'
ops/build-release.sh
ops/sign-release.sh
cargo build --bin resolute-release-verifier
packaging/build-deb.sh amd64
packaging/build-rpm.sh x86_64
ops/sign-release.sh
git push origin v<version>
RESOLUTE_GITHUB_TOKEN_FILE=<root-only token file> ops/publish-release.sh
```

### Why signing runs twice

A package carries the binary's signature. So the binary is signed first, the packages are made around it, and then the packages are signed.

- The second run keeps every signature that still verifies. The signature a package installs beside `/usr/bin/resolute` is therefore the one published beside the binary.
- A packager refuses a binary with no signature beside it. It also refuses one the trusted release verifier does not accept against the release key set, including a signature from a revoked key.

### What is published

Everything lands in `dist/`. The last signing run lays it out in `dist/publish/v<version>/`, one flat folder holding:

- every artifact, with its `.sha256` and `.minisig` beside it
- `latest.txt`, naming this version
- the rendered installer

A GitHub release's assets are a flat list with no folders, and this folder is that list.

**Publishing is one step:** create the GitHub release for tag `v<version>` at https://github.com/Freedom-LLM/Resolute/releases and upload every file in `dist/publish/v<version>/` as its assets. No separately managed download host is required. GitHub may redirect downloads to its asset-serving hosts.

### The publish script

`crates/resolute/ops/publish-release.sh` is that step. Through GitHub's REST API it:

1. creates the release for the tag as a draft (`POST /repos/{owner}/{repo}/releases`)
2. uploads every file in the folder to the upload address GitHub returns, `latest.txt` last
3. only then publishes it (`PATCH /repos/{owner}/{repo}/releases/{id}`)
4. prints the release's address

A draft is invisible to `latest/download/` and to every installer and update check. Until the last call, the latest release stays the one before it, so a release is never seen with some of its assets missing.

**When something fails:**

- If an upload fails, the script deletes the draft, so nothing is published.
- If the draft cannot be deleted, the script says so. The next run refuses until the draft is removed from the releases page.
- An asset GitHub stores under another name than the one uploaded stops the publish and deletes the draft.

**Which release is latest:**

- A release without `latest.txt` is published without being marked latest.
- So is one older than a release already published (a backport). The newer one stays the latest, and the script says which.

**What the script refuses:**

- A folder with an artifact that has no `.minisig` or `.sha256` beside it.
- A tag that has not been pushed. GitHub would otherwise make the tag itself from the default branch, at whatever commit that branch is on.
- A tag whose release is already published, unless it is run with `--replace-assets`.

It does not check that the pushed tag names the commit the binaries were built from. That is the release procedure's to keep.

**Replacing the assets of a published release:**

- `--replace-assets` uploads each file under a temporary name (`<file>.replacing`), then removes the old asset and renames the new one, `latest.txt` last.
- A published release is without one of its files only between those two calls, for each file in turn. The window is one request rather than the whole upload.
- If GitHub stores a `.replacing` upload under another name, the script deletes that asset again and stops. When GitHub refuses the deletion, the script names the asset to delete by hand. Run it again with `--replace-assets` to finish.

**For testing only:** `RESOLUTE_GITHUB_API` replaces the address of GitHub's API (https://api.github.com), and the token is sent to whatever it names. It exists so the script's gate can stand in for GitHub. Never set it when publishing.

### The GitHub token

- The token is the repository owner's: a fine-grained GitHub token with contents:write on the repository, and nothing else.
- The repository's deploy key cannot create releases, so this token is the one credential publishing needs beyond the signing key.
- Keep it as the signing key is kept, in a file readable by its owner alone. The script refuses one other users can read.
- Hand it over as `RESOLUTE_GITHUB_TOKEN_FILE`, or as `RESOLUTE_GITHUB_TOKEN` in the environment.
- The script never takes it as an argument, where every user on the machine could read it while the script runs. It sends it to GitHub in a header read from a file, not on curl's command line.

### How a release is found

- GitHub answers `<base>/download/v<version>/<file>` for a named version and `<base>/latest/download/<file>` for the latest release, each with a redirect to the host holding the file. The latest release skips drafts and pre-releases.
- The installer and `resolute update` both read `latest` from `<base>/latest/download/latest.txt`. `resolute update` allows that read 20 seconds before it reports the check as failed.
- The one-command install fetches `<base>/latest/download/install.sh`.

### The release location

**The release location** is https://github.com/Freedom-LLM/Resolute/releases.

- `crates/resolute/ops/build-release.sh` builds it into the binary, because `resolute update` asks that address for newer releases.
- `crates/resolute/ops/sign-release.sh` writes it into the installer and refuses a binary built with a different one.
- Both read it from `RESOLUTE_RELEASE_BASE_URL` and default to that address when it is unset.
- An override is for a build hosted elsewhere. Both scripts refuse one that is not an `https://` address, failing closed as they do without the signing key. The installer and the updater download only over HTTPS and refuse every other address, so a release built for one could never be installed or updated from.

### How an update stays consistent

- Every binary is signed with the trusted comment `Resolute <artifact name>`, which `resolute update` checks. A real release cannot be offered under another version's name.
- If an update stops between placing the new binary and placing its signature, the next daemon start or update first restores a matching pair.
- If an update stops before the new daemon is confirmed, it leaves a `<binary>.unconfirmed` record. The next daemon start, `resolute update` or `resolute update check` then puts the previous binary back.

## Signing

Resolute signs releases with **minisign**. One key signs everything Freedom LLM publishes: release binaries, skill packages and agent packages. A harness that verifies the signature on a skill but not on its own binary is an incoherent trust story.

### The signing key

The key is generated once (`minisign -G -s <the root-only key file>`) and kept passphrase-protected in a root-only directory, never in this repository. `crates/resolute/ops/sign-release.sh` reads it from `RESOLUTE_SECRET_KEY` (default `~/.minisign/resolute.key`). The signing step is run by the key's owner, who types the passphrase:

```sh
RESOLUTE_SECRET_KEY=<the root-only key file> ops/sign-release.sh
```

### The public key in the binary

- The binary carries the public half. `resolute version --verify` checks the binary's own signature against it, and a skill or agent package signed with it reads as core-verified.
- So `ops/build-release.sh` refuses to build without `RESOLUTE_MINISIGN_PUBKEY` set to that key, which is the second line of the `.pub` file `minisign -G` wrote. It also refuses a binary that does not carry it.
- `packaging/build-deb.sh` and `packaging/build-rpm.sh` verify each binary with the `resolute-release-verifier` helper built from the trusted checkout.
- The helper accepts a binary only when the `.minisig` beside it is from an unrevoked key of the release key set: `RESOLUTE_MINISIGN_PREVIOUS_PUBKEYS`, `RESOLUTE_MINISIGN_PUBKEY` and `RESOLUTE_MINISIGN_NEXT_PUBKEY`. A binary swapped after signing, or signed by a revoked or untrusted key, does not ship. See "Signing-key overlap and revocation".

### What the signing script does

`crates/resolute/ops/sign-release.sh` then takes these steps for every artifact in `dist/`:

1. It refuses an artifact that is not of the version in `VERSION`, one with no `.sha256` beside it, and one that no longer matches the `.sha256` its build wrote. Then it regenerates the `.sha256`.
2. It writes a detached `.minisig`, or keeps the one already there when it verifies with this key over the artifact as it is now.
3. It **verifies the signature it just wrote**, and refuses to continue if it does not check out. A binary must also carry the key signing it, and one built for this machine must verify itself with `version --verify`.
4. It renders `dist/install.sh` from `crates/resolute/install/install.sh` with the public key **and the release location** substituted in. It checks each one both ways, gone from the placeholder and present as the value, and asserts the fail-closed guard keeps its own literal placeholder.
5. It writes `dist/latest.txt`, the version the installer resolves `latest` to, only when the x86-64 musl artifact it points installers at was signed here. Otherwise it writes none and says so. Publish that release as a pre-release, or with "Set as the latest release" cleared, so the latest release stays the one before it.
6. It lays out `dist/publish/v<version>/` and names the publish step.

Step 4 matters. The installer in the repository has placeholders where the key and the release location go, and it **fails closed** on both: it refuses to install rather than skip verification or fetch from nowhere. The published installer is the rendered one.

`latest.txt` is a plain text file rather than a redirect the installer parses. The installer follows GitHub's redirect to the latest release's copy of it and reads the version from the file. Its floor refuses a `latest` older than the release it came with, or older than the copy already installed, and so compares one plain version wherever the file was served from.

## What the operator gets

| Install method | Integrity mechanism |
| --- | --- |
| Package manager | No package signature. The `.deb` and `.rpm` are not GPG-signed and no repository key is published, so apt and dnf verify nothing. Like every artifact in `dist/`, each package gets a `.minisig` and a SHA256 file from `ops/sign-release.sh`; check those by hand before `dpkg -i` or `dnf install` |
| Curl install script | HTTPS, then minisign signature, then SHA256 checksum |
| Manual download | HTTPS, with `.minisig` and SHA256 published for manual verification |

- The curl script has **no override flag**. If either check fails, it aborts. Re-download a corrupted download rather than bypass the check.
- Sigstore and cosign are not shipped. Minisign is the whole mechanism.

## Reproducible builds are not claimed

**Rust binaries are not guaranteed reproducible. Build paths, timestamps, and
linker behavior can vary between machines. The build environment is documented for
transparency, not for byte-identical verification. Authenticate a release with its
minisign signature and a release signing public key you authenticated independently.
Compare its SHA256 checksum as an additional byte-integrity check. A checksum from the
download location alone does not authenticate a release.**

What narrows the variables:

- **`Cargo.lock`, committed.** It pins every dependency version. `crates/resolute/ops/build-release.sh` passes `--locked`, so a build that would change the lockfile fails instead.
- **A selected build environment** (`crates/resolute/Dockerfile`). It names a Rust major/minor line and Debian family.
  - The image tag and apt packages are not pinned by digest or exact package version.
  - `crates/resolute/ops/build-release.sh` does not run in that image; the host check compares Rust major/minor, not the compiler's patch version.
  - Record the actual compiler and package versions used. This check does not establish exact toolchain identity.
- **Documented build command**: `cargo build --release --locked --target x86_64-unknown-linux-musl --bin resolute`, with the `--remap-path-prefix` flags that `crates/resolute/ops/build-release.sh` adds.
- **Source released under AGPL-3.0.** Anyone can build from source.

`crates/resolute/Dockerfile` is for building from source, not for verifying releases. Its output may not be byte-identical to a release binary.

**Authenticity comes from the trusted signing key.** Verify the detached minisign signature with an independently trusted public key, then compare the published SHA256 checksum. A checksum served beside a substituted binary can be substituted too. It does not establish who published those bytes.

## Checklist

Commit the intended changes and verify a clean checkout before building.

- The build refuses tracked changes before archiving HEAD, including a rebuilt dashboard bundle that differs from the committed one.
- It creates the source archive from that commit and then compiles the working tree. Keep the checkout unchanged through the build, and verify that the public tag names the intended source.

The sandbox drive has these prerequisites:

- Podman with the systemd cgroup manager, a systemd user session, and delegated cpu, memory and pids controllers.
- A helper that can build a namespace/tool tree, and run git and node as well as the shell, Python, netcat and minisign controls.

A preflight refusal is not a measured enforcement pass. Use the unmodified drive and retain its real row verdicts. A diagnostic run with relaxed prerequisites does not establish the missing coverage.

- [ ] `crates/resolute/VERSION` bumped
- [ ] `ops/guardrails.sh` clean, from the repository root
- [ ] `cargo test` green, `cargo clippy --all-targets -- -D warnings` clean
- [ ] `RESOLUTE_REQUIRE_BUILD_IMAGE=1 cargo test --test build_image_gate`: the
      build image selected by the release documentation actually builds the product,
      and the binary it produces starts. Every other check in the tree reads the
      Dockerfile as text, so without this one a release ships a build image
      nobody has run
- [ ] `crates/resolute/ops/verify-sandbox-in-container.sh`,
      `verify-plugin-egress-in-container.sh` and
      `verify-egress-bridge-in-container.sh`: the enforcement layer measured on
      a host that grants namespaces.
      - A machine that restricts unprivileged user namespaces stands these
        suites down, and `cargo test` is green either way. A release cut
        without this step ships an enforcement layer nothing ran.
      - The sandbox script first prepares its image with the programs its rows
        run (`netcat-openbsd`, `python3`, `minisign`, `git`, `nodejs`, `make`,
        `curl`, `wget`, `parallel` and `perl`). The egress-bridge script prepares its image with `git`,
        using the host's network.
      - The plugin-egress script uses its selected Python image directly. Before
        the container starts, the host fetches the MCP Python SDK wheels pinned in
        `ops/plugin-sdk-wheels.txt` and checks each against its pinned sha256. The
        container installs them with no package index for the confined-plugin
        row. The host needs access to `files.pythonhosted.org`. A wheel that
        cannot be fetched, or does not match its pin, stops the drive before
        anything is measured.
      - These scripts run their suites in privileged containers. A container
        without privileges refuses a mount inside a user namespace, and the
        suites fail saying so rather than standing down.
      - The containment ledger in `verify-sandbox-in-container.sh` also needs
        podman under the systemd cgroup manager. For rootless podman that means
        a systemd user session that outlives the login
        (`loginctl enable-linger <user>` as root), and the cpu, memory and pids
        controllers delegated to the container. Without them it refuses before
        measuring rather than leave the resource rows unmeasured
- [ ] `crates/resolute/ops/verify-daemon-crash-recovery-in-container.sh`: the recovery
      of a dead daemon's tools, measured in a writable cgroup. A host that delegates
      none stands that half of the gate down, and `cargo test` is green either way
- [ ] `cargo test --test config_key_readers_gate`: every declared config key
      and section survives the loader. **A key with no row in
      `config/schema.rs` is stripped silently and every reader downstream then
      finds nothing.** That includes `[secrets]`, whose loss leaves the
      redaction layer with no value to redact
- [ ] `crates/resolute/ops/build-release.sh`: musl artifacts are statically linked (the script
      refuses otherwise)
- [ ] `ops/sign-release.sh` over the binaries, before any package is made
- [ ] packages built for each architecture that was built, each carrying its binary's `.minisig`
- [ ] `RESOLUTE_REQUIRE_PACKAGES=1 cargo test --test package_install_gate` with
      the packages in `dist/`, so the install-and-read-back runs rather than
      standing down. A package that has not been installed on a receiving system
      has not been checked: the tool that built it cannot see what that system's
      policy does to it. Without the variable, the gate reports green over
      tests that returned before their first assertion
- [ ] `ops/sign-release.sh` again: every artifact signed, every signature verified
- [ ] `RESOLUTE_RELEASE_BASE_URL` unset, or set to where this release is actually published if that is not https://github.com/Freedom-LLM/Resolute/releases
- [ ] the tag `v<version>` naming the matching source pushed to the public release
      repository, only from a repository whose history holds only the published
      source (pushing a tag uploads every commit it reaches)
- [ ] `ops/publish-release.sh` run: the GitHub release for the tag created, every
      file in `dist/publish/v<version>/` uploaded as its assets, and the address it
      prints opened to check it
- [ ] **a pre-release version reaches the packages as `~`, not `-`.** Both
      packagers convert it, and neither takes `VERSION` literally.
      - `dpkg` reads `0.8.2-RC1` as upstream `0.8.2` with revision `RC1`, and a
        revision starting with a letter sorts *above* one starting with a digit.
        A candidate installed from a `.deb` named that way compares newer than
        the release it precedes, and the operator is never offered the final
        version.
      - `~` is the one character that sorts below everything, including the
        empty string. Check it with `dpkg --compare-versions <candidate> lt <final>`
        rather than by reading the version.
      - The package *file* names carry `.` where the version carries `~`,
        because GitHub rewrites `~` in an asset's name. `ops/publish-release.sh`
        stops and deletes the draft if GitHub stores any asset under a name
        other than the one uploaded
- [ ] **both packages carry the license and the third-party notices.** The
      binary is compiled from the permissive-licensed crates
      `THIRD-PARTY-LICENSES` lists. Their notices must accompany what is
      distributed, and the AGPL alone does not cover them. Both packagers
      refuse without `LICENSE` and `THIRD-PARTY-LICENSES`. Check with
      `dpkg-deb -c` and `rpm -qpL` on the finished package, not on the tree
- [ ] **neither package names the build machine.** `rpmbuild` stamps the build
      host into the header, and `rpm -qip` prints it beside the license. The
      packagers override it, then read the finished package back and delete
      any package that still carries it, so nothing is left for the signer to
      find. Nothing earlier in the pipeline can see this: the value is added
      after the binary readback has already run
- [ ] `dist/install.sh` contains the real public key and the real release
      location, neither still a placeholder
- [ ] **the notes for this release name the address a bug report goes to.**
      `CONTRIBUTING.md` sends a reporter to the notes rather than carrying an
      address itself. A file in the repository outlives the channel it names,
      and a report sent somewhere nobody reads is worse than one nobody wrote.
      The notes are written per release and can carry the channel that is open
      now, so this is the one place the address belongs
- [ ] a SHA256 is published beside every artifact

## Signing-key overlap and revocation

### The embedded key set

- Build the current public key with `RESOLUTE_MINISIGN_PUBKEY` and the distinct next public key with `RESOLUTE_MINISIGN_NEXT_PUBKEY`. Both are embedded at build time. Runtime environment variables cannot replace them.
- Each successful binary, update or core-package verification reports the public key that verified it.
- Set `RESOLUTE_MINISIGN_PREVIOUS_PUBKEYS` to whitespace-separated historical public keys, ordered oldest first, when records still need them. Those keys precede the current and next keys in the embedded order, which runs from oldest to newest.
- Keep historical public keys in their original order when retained. Previous keys are listed oldest first because that order decides which key may revoke which.
- A retained historical key remains trusted until authenticated metadata revokes it. Retaining public history does not replace revocation.
- Only a newer, unrevoked key may revoke an older embedded key. The current key cannot revoke its next replacement.
- Removing a signer from the embedded set does not restore the known targets of its saved revocations.
- Saved revocations are kept in the data root (`release-revocations.json`), and a fresh data root starts with none. So drop a revoked key from `RESOLUTE_MINISIGN_PREVIOUS_PUBKEYS` in the next build.

### The revocation record

- A signature asset can carry one `release-revocations: ` line after its four standard minisign lines.
- The remainder of that line is JSON with exactly two fields: the string `body`, and either the string `signature` or a nonempty `signatures` array of signature strings.
- The body is the exact signed JSON text, containing only `revoked`, an array of public-key base64 strings.
- Every still-trusted embedded key must sign the same revocation body. Supply either `signature` for one proof or `signatures` for the complete proof list beside `body`.
- Sign those exact bytes with an embedded key that is absent from the effective revoked list. A list signed only by a key it revokes, or by a key older than a target, is refused.
- Use `minisign -S -s <the surviving key file> -m <the body file>` to produce that signature, then put the body text and signature text into the record.
- A signature carries no other metadata line. A build refuses a signature with a trailing line it does not know, so a release's signature never carries a metadata line an older build does not know, or that build refuses to verify the release.

### Attaching the record

- Set `RESOLUTE_REVOCATIONS_FILE` to that record's path when running `ops/sign-release.sh`. It attaches the record to each artifact's signature metadata.
- The signing script verifies each unrevoked key's proof before attaching the metadata.
- When signing an artifact for this machine, the script also runs that binary's verification. If no native artifact is signed, that native verification is not measured by this script. Verify the release on its intended architecture before relying on that path.

### How an installation learns a revocation

- The updater authenticates newly received records and saves them as `release-revocations.json` in the operator's data root, at owner-only mode, before it verifies or installs a release.
- A current build authenticates and saves metadata from the signature beside the installed executable into the data root before checking later releases.
- Saved revocations accumulate: omitted metadata cannot restore a previously revoked key.
- `version --verify` and core-package verification apply the same records.
- Malformed, unreadable, oversized or unauthenticated known-key records fail verification.
- A release signed by a revoked key must be re-signed with an unrevoked embedded key.
- Back up the revocation file with the data root and keep it through rollback.
- The installation directory's permissions and contents are not changed when revocations are saved.
- Each operator's data root retains its own learned revocations. Removing that file discards the installation's learned revocations. It is not a supported way to repair a failed verification.
- Older installations ignore newly offered records with unknown signers or targets. They retain revocations already saved.

**Delivery has limits.** Revocation delivery requires the signed metadata to reach the installation. An installation that has never received a revocation cannot know it occurred, and older binaries that ignore this metadata must be replaced through a trusted channel. The signing mechanism supports overlap; the release maintainer sets and enforces the six-month overlap schedule.

### The packagers' verifier

- Before packaging, build `cargo build --bin resolute-release-verifier` from the trusted checkout.
- The packagers use that helper from the Cargo target directory. Set `RESOLUTE_PACKAGE_VERIFIER` when it is installed elsewhere.
- They never execute the candidate artifact before verifying it.
- The helper uses the same revocation policy as the updater and `version --verify`, including saved revocations in the operator's data root and the ordered previous, current and next release key set.
