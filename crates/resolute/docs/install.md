# Installing Resolute

Resolute is a single static binary. There are three ways to install it, and all of them lead to the same binary and the same first run.

Whichever method you use, the last step is the same: `resolute setup` configures the daemon. Setup lives in the binary, not in any install script, so nobody gets a different first-run experience because of how they installed.

---

## 1. One command (recommended)

**The one command works once a release is published at https://github.com/Freedom-LLM/Resolute/releases. Before a release is published, the latest installer asset may return 404; building from source (method 3) is the way in.**

```sh
curl -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 https://github.com/Freedom-LLM/Resolute/releases/latest/download/install.sh | sh
```

**If that prints a single `curl:` line and nothing else**, the installer never ran. None of its own messages could explain the failure, and the shell may still report success.

- `curl: (22) The requested URL returned error: 404` means no release is published at that address yet, or the address was mistyped.
- `curl: (1) Protocol "http"` followed by "disabled" or "not supported" (the wording varies with the curl version) means the release location redirected the download off HTTPS, and curl refused to follow it.

To see what the installer itself says, download it, read it, then run it. Reading it first is supported, not merely tolerated:

```sh
curl -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 -o install.sh https://github.com/Freedom-LLM/Resolute/releases/latest/download/install.sh
less install.sh
sh install.sh
```

### What the command does

- Resolute is released on GitHub, at https://github.com/Freedom-LLM/Resolute/releases. That page is also where every file of a release can be downloaded by hand.
- The command fetches the installer of the latest release. It installs to `~/.local/bin/resolute`.
- On a first install, it runs `resolute setup`. An update leaves your setup as it was.

### Updating with it

- Stop the daemon first. While one runs, the installer refuses and names the command that stops it. For a data root other than `~/.resolute`, that is the root's own `resolute-<8 hex digits>` units.
- After the update, the installer restarts the unit it found enabled.
- `resolute update` updates in place and restarts the daemon itself. Its restart waits while a session is in a turn, a session log cannot be read, or a backup is running.

### Where it downloads from

- The installer a release publishes carries the release location, the signing key and the release it came with.
- The template in `crates/resolute/install/install.sh` fails closed. With no download location and no signing key filled in, it refuses to run rather than fetch from somewhere nobody chose.
- `RESOLUTE_BASE_URL` points it at a location you choose, such as a mirror of the release files. What it serves must still verify against the release key the installer carries; a build you sign yourself needs its own installer, made by `ops/sign-release.sh`.

**Every download is over HTTPS.**

- The installer tests the scheme before it fetches, and names the address it will not use.
- GitHub answers every download with a redirect to the host that holds the file. The installer follows redirects, at most five, and only to `https://` addresses.
  - curl is told so with `--proto-redir '=https'`.
  - With wget, the installer follows each redirect itself, because wget's own `--https-only` covers only recursive downloads.
- A redirect to anything else is abandoned, and the refusal names the address it would not follow.
- The host that serves the bytes may change. What binds them is the signature and the published SHA256, checked after the last redirect.

### What it checks

- The script downloads the binary for your architecture and verifies its minisign signature against Freedom LLM's public key, which the release process fills into the script.
- It checks the published SHA256, then installs.
- The signature is kept beside the binary, so `resolute version --verify` can check it again later.

**What the signature does and does not prove about the version.**

- The signature's trusted comment names the file it was made for. The installer refuses a genuine signature made for another file.
- The installer also carries the release it came with. It refuses a `latest` older than that release, or older than a copy already in the install directory. That stops a stale or altered `latest.txt` served beside a current installer.
- It does not stop a download host that is itself compromised and serves an older installer with an older `latest.txt`. The older installer carries an older floor, and the older release's signatures are genuine.
- On a machine with nothing installed, nothing records which release is current, so that downgrade goes through. If that matters to you, pin the release you expect with `RESOLUTE_VERSION` and compare the version `resolute version` reports with the release notes.

**`minisign` is required.**

- Without it on your PATH, the installer stops and tells you to install it or to verify by hand. The signature is the check that cannot be skipped, and there is no override flag.
- The SHA256 check is required as well. On a machine with neither `sha256sum` nor `shasum`, the installer stops before it downloads anything and tells you to install coreutils (for `sha256sum`) or perl (for `shasum`).
- **A failed check of either kind aborts.** Re-download a corrupted download rather than bypass the check.

### Environment variables

Environment variables it honors:

| Variable | Default | What it does |
| --- | --- | --- |
| `RESOLUTE_VERSION` | `latest` | Install a specific release tag |
| `RESOLUTE_INSTALL_DIR` | `~/.local/bin` | Where the binary goes. If a `resolute` is already on your PATH somewhere else, the installer asks on your terminal whether to update that copy instead. With no terminal to ask on (a pipe with no tty), it updates that copy and says so, unless this variable is set |
| `RESOLUTE_LIBC` | `musl` | Set to `gnu` for the glibc build, which a release publishes only when it was built with `build-release.sh --with-glibc`. A default release publishes the musl build alone |
| `RESOLUTE_BASE_URL` | `https://github.com/Freedom-LLM/Resolute/releases` | Where to fetch from, if you mirror the release files. It must be an `https://` address laid out as GitHub lays out releases (`<base>/latest/download/<file>` and `<base>/download/v<version>/<file>`). An address that is not `https://` is refused; one laid out differently fails at the download |
| `RESOLUTE_HOME` | `~/.resolute` | The data root. The installer reads it to find a running daemon; the binary reads it for everything |
| `RESOLUTE_INSTALL_DIR_SHARED` | unset | Set to `1` to install into a directory other accounts can write, after a warning. Without it, the installer refuses a destination directory (checked after following a link to it) that belongs to an account other than you or root, or that others can write without the sticky bit. Choose a directory only you can write, or set this only when the directory is shared on purpose and you trust every account that can write it. With a piped install, set it on the `sh` side of the pipe |

## 2. Package manager

At release there is a `.deb` for Debian and Ubuntu and an `.rpm` for Fedora and RHEL. The binary installs system-wide to `/usr/bin/resolute`, and the package owns it from then on: updates and removal go through apt or dnf.

### Verify the package before installing it

These packages are not signed for apt or dnf, and their installation scripts can run as root before the installed binary has any chance to check itself. So for a downloaded `.deb` or `.rpm`, download its matching `.minisig` and verify it before running `dpkg -i` or `dnf install`. Plain `rpm -i` refuses them on RPM 6 and later (Fedora 43 onward) because they carry no RPM signature; use `dnf install`, which installs them with a warning.

With `minisign` installed, check the exact file you intend to install:

```sh
minisign -Vm '<package file>' -x '<package file>.minisig' -P '<trusted release public key>'
```

- Replace the placeholders with the package's exact filename, its matching signature and a release signing public key you have authenticated independently. A key offered only by the same untrusted download location is not enough.
- Stop before invoking the package manager if the signature is missing, cannot be checked or fails verification.
- A later `resolute version --verify` checks the installed binary. It does not replace this check of the package before it runs.

### Install it

For RPM packages use `sudo dnf install resolute-<version>-1*.x86_64.rpm`. During setup, answer yes to starting at login if you want it; its default is no.

```sh
sudo dpkg -i resolute_<version>-1_amd64.deb
resolute setup
```

For a prerelease, the `-` in the version is a `.` in the package file name, and the `.deb` spells it in lowercase. Version `1.4.0-RC2` ships as `resolute_1.4.0.rc2-1_amd64.deb` and `resolute-1.4.0.RC2-1<dist>.x86_64.rpm`, where `<dist>` is the build host's tag (such as `.fc41`) or empty.

### Starting at login

- The package puts `resolute.service` and `resolute.socket` in `/usr/lib/systemd/user` and switches neither on.
- Answering yes in setup writes the service and socket units to `~/.config/systemd/user`, which systemd reads ahead of the packaged ones of the same name. Setup then switches both on and starts them (`systemctl --user enable --now` on the socket and the service).
- The daemon then runs now and starts at every login without anyone typing a command, and the dashboard and paired devices reach it.
- Where a daemon started in a terminal is already running on that home, setup switches both on without starting them, since a second daemon would refuse to start. It says how to hand the running one to systemd: `resolute daemon stop`, then `systemctl --user start
  resolute.service`.

#### Lingering

- A user service runs only while the account has a session, unless lingering is on. Setup reads this setting.
- With lingering off, setup says the daemon stops when you log out and does not start at boot. It names `loginctl enable-linger <account>` (or `sudo loginctl
  enable-linger <account>` where the system asks for an administrator), and offers to run it for you.
- A machine that stays on, such as a household hub, needs lingering on.
- `resolute doctor` reports the same under Starts at boot. It reports it yellow where only the socket is enabled, because then the daemon waits for the first command after boot and nothing listens on the dashboard port. Running `resolute setup systemd` again and answering yes switches the service on.

#### Without systemd, or answering no

- If no systemd user manager is available, no unit is written. The explicit `resolute setup systemd` step explains this. `resolute daemon start` runs the daemon in the terminal.
- If you switched the packaged units on yourself (`systemctl --user enable --now
  resolute`), setup sees that. The question defaults to yes and Enter keeps it. Answering no switches off the socket and the service of that name, wherever their unit files are.
- Answering no when nothing starts Resolute at login leaves it that way. `resolute run` starts the daemon when none is running, and `resolute daemon start` starts one in the terminal.

### AppArmor

- On a system with AppArmor enabled, package installation automatically installs and attempts to load a profile for `/usr/bin/resolute`.
- Its `flags=(unconfined)` profile grants `userns`. Resolute's sandbox layers provide tool confinement.
- If the profile cannot be loaded (AppArmor older than 4.0, or no AppArmor kernel interface, as inside a container), it is removed again and the install says which. Remaining filesystem protection depends on the active sandbox layer and kernel support; check `resolute doctor`.
- Where `apparmor_parser` is not installed, the profile is left in /etc/apparmor.d unloaded, and the install says how to load it.
- Removing the package unloads the profile and removes what it added.

### A user service, not a system service

**The service is a systemd _user_ service, not a system service.** That is deliberate. Whatever the install method, the daemon runs per-user, and config and data live together in `~/.resolute/`, or where `RESOLUTE_HOME` or a `data_root` in `/etc/resolute/config.toml` puts them.

- Run `systemctl --user`, not `systemctl`.
- The service and socket units for `~/.resolute` are named `resolute`. Another data root set up on the same account gets its own, named `resolute-` and eight hex digits naming that root, so two homes do not overwrite each other's.

Homebrew, AUR and third-party repositories are not targeted. Anyone may package it for them under the license.

## 3. Manual binary

For unusual distributions, containers and air-gapped machines. **Until a release is published at https://github.com/Freedom-LLM/Resolute/releases, building from source here is the way in.**

### Building from source

Build it, put it on your PATH, run it. The binary it produces is statically linked, so it needs no libraries from the machine. The Bash tool needs a `bash` on the PATH, and the user service needs systemd.

Building needs:

- a Rust toolchain no older than the `rust-version` in `crates/resolute/Cargo.toml`
- the musl target, which `rustup` does not add by default
- a musl C compiler as well as Rust, because the build compiles C (the bundled SQLite and `ring`) for musl: `musl-tools` on Debian and Ubuntu, `musl-gcc` on Fedora, `musl-dev` and `gcc` on Alpine

Where the compiler is installed as `musl-gcc` and not as `x86_64-linux-musl-gcc`, set `CC_x86_64_unknown_linux_musl=musl-gcc` for the build, as the project's own build image does.

Run these from the root of the Resolute source, the folder that holds `Cargo.toml` and `crates/`. That is a checkout, or the `resolute-<version>-source.tar.gz` each release publishes beside its binaries, unpacked. It is a cargo workspace, so the binary lands in that folder's `target/`.

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
mkdir -p ~/.local/bin
install -m 755 target/x86_64-unknown-linux-musl/release/resolute ~/.local/bin/resolute
```

`~/.local/bin` has to be on your PATH:

- Fedora, Rocky and Alma put it there already.
- Ubuntu and Debian put it there from your next login, so in the shell that installed it `resolute` is not found yet. Open a new login shell, or run `~/.local/bin/resolute
  setup` by its full path.
- Elsewhere, Alpine among them, add `export PATH="$HOME/.local/bin:$PATH"` to `~/.profile` and open a new login shell.

### Installing a downloaded binary

At release the same binary is downloadable from the releases page, with a SHA256 and a detached `.minisig` beside every artifact. Verify it, then install it with its signature beside it, as the install script does, so `resolute version --verify` can check it again later:

```sh
minisign -Vm resolute-v<version>-x86_64-linux-musl -P '<trusted release public key>'
sha256sum resolute-v<version>-x86_64-linux-musl
install -m 755 resolute-v<version>-x86_64-linux-musl ~/.local/bin/resolute
install -m 644 resolute-v<version>-x86_64-linux-musl.minisig ~/.local/bin/resolute.minisig
```

---

## Architectures

- **x86-64**: primary and fully supported. SSE4.2 is expected (any processor from roughly 2008 onward); `resolute setup` warns where the CPU does not report it.
- **ARM64 (aarch64)**: experimental and best-effort. The release build makes one when the target is installed and does not fail without it. It is not run on an ARM64 machine as part of the release, so parity with x86-64 is not guaranteed. Covers Raspberry Pi, ARM servers, and Apple Silicon under Linux.
- **No 32-bit support.**

## About musl

The binary is statically linked against musl, which is what makes "zero runtime dependencies" true: no glibc, no libssl, no libsqlite, nothing.

### The cost

**musl-linked binaries can perform differently from glibc-linked ones on some workloads**, and SQLite in particular can behave differently under musl. If musl causes a problem for your workload, a glibc build can be made as an alternative (`build-release.sh --with-glibc`). The default release does not make one.

### Name resolution

- Names are resolved the way musl resolves them: from `/etc/hosts` and the DNS servers in `/etc/resolv.conf`, and nothing else.
- A model server the rest of the machine finds as `gpu-box.local` through mDNS (avahi's nss-mdns) or another NSS module is not found by Resolute. Give its address instead (`http://<its address>:11434`), or add a line for it to `/etc/hosts`.
- musl also asks every `nameserver` in `/etc/resolv.conf` at once and uses the first answer, "no such name" included. glibc asks them in order.
- If your nameservers disagree, as they do when a VPN adds its own resolver beside the network's, a name only the VPN's resolver knows is found some of the time and not the rest. Point `/etc/resolv.conf` at one resolver that knows every name (systemd-resolved's `127.0.0.53`, or the VPN's), or give Resolute the server's address.

## System requirements

These cover Resolute itself. Running a model locally is a separate question, below.

| Tier | RAM | Disk | CPU | Concurrent sessions |
| --- | --- | --- | --- | --- |
| Minimum | 4GB | 20GB | x86-64 (SSE4.2) or ARM64 v8.0+ | 1 only |
| Recommended | 16GB | 50GB | 4+ cores | Multiple |
| Power user | 32GB+ | 100GB+ | 8+ cores | Many |

The sessions column is what each tier holds comfortably, not a limit the daemon keeps.
The daemon admits `daemon.max_concurrent_sessions` sessions, or fewer when `daemon.total_memory_budget_mb` divided by `daemon.session_memory_budget_mb` is smaller (eight with the default budgets). Setup and the daemon say so when that is more than this machine's memory holds.

### Local models

Model memory figures are planning estimates, not enforced requirements or measured capacity guarantees. Actual use depends on the model, quantization, context and backend. A dedicated GPU is not a Resolute requirement.

| Model size | RAM/VRAM |
| --- | --- |
| 1–2B (Q4_K_M) | 2GB |
| 7B (Q4_K_M) | 6–8GB RAM or VRAM |
| 13B+ | 12GB+ RAM or VRAM as a planning estimate; check the chosen backend |

### Under-spec hardware

**Under-spec hardware warns, it does not block.** The installer and `resolute setup` tell you what is short and let you proceed.

- The installer warns about free disk under the 20GB minimum like anything else. It measures the filesystem that holds the data root (`RESOLUTE_HOME`, the system layer's `data_root`, or `~/.resolute`), where sessions, stores and backups grow, and names it.
- `resolute setup` and `resolute doctor` mark low disk as a failure rather than a warning, because a full disk stops sessions. Setup still lets you go on.
- The daemon does not refuse to run on a small machine. That is your call to make.

## Kernel

Linux 5.12 or newer, with user, mount, network and PID namespaces plus seccomp, for the whole namespace sandbox. Recursive read-only mounts require `mount_setattr`.

- On an older kernel the namespace sandbox is not used. Tools run under Landlock where the kernel has it, or otherwise with reduced protection, and `resolute doctor` says which.
- A launch that cannot enforce recursive read-only mounts on a host that offered them is refused, and the refusal names the kernel found and the 5.12 requirement.
- Ubuntu 24.04 and later refuse unprivileged user namespaces by default. There, Landlock ABI 3 (Linux 6.2 or newer) confines what tools reach on disk instead, and ABI 4 (Linux 6.7 or newer) restricts TCP connects to the bridge's port. UDP and connections to another host on that port remain unheld.

The installer checks and warns if namespace support is missing, in these words:

> Namespaces unavailable: this kernel does not allow unprivileged user
> namespaces, so tool processes cannot run in namespaces of their own. Where the
> kernel offers Landlock ABI 3 or newer (Linux 6.2 onward), Resolute confines
> them with it instead; elsewhere the permission prompts, the classifier and the
> tool budget stand in for it. `resolute setup` says whether namespaces can be
> enabled for Resolute on this machine; then run `resolute doctor` to confirm
> it.

The daemon says the same thing in its own words at session start, and `resolute
doctor` says which parts of the sandbox hold on this machine.

## Network

Outbound HTTPS (port 443) for API backends, model downloads, and web tools.

**Air-gapped operation is supported**: pre-download the model, use a local backend such as llama.cpp, and disable the web tools.

- Nothing has to be reachable from outside the machine. The Unix socket is local-only, and the dashboard the daemon serves binds loopback until `dashboard.bind` says otherwise.
- Setting `dashboard.enabled = false` in the configuration closes the dashboard entirely.

### The dashboard on a home network

- On a machine you reach over ssh, `resolute setup` offers to open the dashboard to your home network (`dashboard.bind = "home"`). The default answer is no on a machine whose cloud-init or firmware names a public cloud.
- With it on, the daemon also listens on the private address of the interface that carries the default route, found again at every start.
- Setup and `resolute doctor` say whether an active ufw, firewalld or nftables rule set drops its port, and the one command that opens it. Nothing changes the firewall for you.
- On a server with no browser, no home network and no local model, reach the dashboard through an ssh tunnel or a tailnet, as [the quickstart's dashboard section](quickstart.md#4-open-the-dashboard) describes. Do what needs Admin with the `resolute` commands over ssh.

---

## Optional dependencies

**Resolute needs none of these.** The binary is statically linked. The daemon, the agent loop, sessions, the model gateway, the sandbox, plugins, skills, modes, memory and context management all work with nothing else installed. So do most tools: AskUser, Canary, Diff, Edit, FindTools, Glob, Grep, Offer, Patch, Process, Project, Read, Report, Retrieve, Schedule, SendMessage, Snapshot, Spawn, Todo, Tree, WebFetch, WebSearch, Write and memory.

- Process runs the `bash` that almost every Linux system has. Alpine is the common exception, and Bash, in the table below, needs it too.
- This list is the tools that ship implemented and need nothing installed. A tool declared without an implementation is not listed here and is not offered to the model. The binary keeps one list for both, so the manual cannot describe something you cannot call.
- WebFetch and WebSearch use the daemon's own HTTP client, compiled into the binary. **You do not need system `curl` or `wget` for them.**

Six tools do more when a dependency is present, and say so plainly when it is not:

| Dependency | Tool | Without it |
| --- | --- | --- |
| `bash` | Bash | Unavailable; Alpine and other minimal systems ship without it (`apk add bash` on Alpine) |
| `git` | Git | Unavailable, and so is `git` under Bash, because the program is what is missing |
| `docker` or `podman` | Orchestrate | Unavailable; the tool says which runtime is missing rather than failing obscurely |
| `jupyter` | Notebook | Read and edit work without it; executing a notebook is unavailable |
| `pandoc`, `ffmpeg`, ImageMagick, LibreOffice | Convert | Each format route is unavailable on its own; Convert names the missing binary and where to get it |
| `ruff`, `mypy`, `eslint`, `cargo` and the rest | Scan | Each linter is unavailable on its own; the checks that need no program still run |

### What else uses them

- Sharing a project (`resolute project share`) needs `git` and `git-lfs`. Media and large files go into its history through git-lfs, and without it the share refuses and names the command that installs it.
- Every session tells the agent which of these this machine lacks and the one command that installs each (for example `sudo apt install podman` for Orchestrate). So the agent says so and hands you the command instead of calling a tool that cannot work.
- `resolute doctor` lists the same lines with the same commands.

### The editor

- **`$EDITOR` is used by `resolute prompt new` and `resolute prompt edit`**, falling back to `vi`.
- With neither available, they tell you to set `$EDITOR` or to pass `--body <text>`.
- `/prompt` in a session takes the prompt body on one line, because the session runs in the daemon, where an editor would have no terminal of yours.
- Resolute does not install an editor for you. The library stores to `prompts/library.db` under your data root.

### The dependency script

The optional dependencies install from your own distribution's repositories, and the script that does it is `crates/resolute/install/deps.sh` in the source tree. **Read it there.** You then read the same file that runs, rather than trusting that a published copy matches it:

```sh
less crates/resolute/install/deps.sh
sh crates/resolute/install/deps.sh
```

A release does not publish it as an asset: it travels in the source tree, so read and run it from a checkout (method 3).

- It detects your package manager (apt, dnf, pacman, zypper), installs `git`, `git-lfs` and `jupyter`, **verifies each one actually landed on PATH**, and prints a summary.
- For the Notebook tool it installs what running a notebook takes, nbconvert and a Python kernel, under each distribution's own names:
  - Debian, Ubuntu and openSUSE: `jupyter-nbconvert` and `python3-ipykernel`
  - Fedora: `python3-nbconvert` and `python3-ipykernel`
  - Arch: `jupyter-nbconvert` and `python-ipykernel`
- It warns when the git your repositories provide is older than 2.20, and ends by telling you to run `resolute doctor`.
- It installs nothing else. Convert's format programs and Scan's linters are per-format and per-language, and the table above is where they are named.
- It needs sudo or root for system packages, and says so if it has neither.
- It does not install a container runtime unasked. That is a larger change to your machine than the rest, so it tells you the command and leaves the choice with you.

## Verifying a download

**Rust binaries are not guaranteed reproducible. Build paths, timestamps, and
linker behavior can vary between machines. The build environment is documented for
transparency, not for byte-identical verification. Authenticate a release with its
minisign signature and a release signing public key you authenticated independently.
Compare its SHA256 checksum as an additional byte-integrity check. A checksum from the
download location alone does not authenticate a release.**

Building from source with `crates/resolute/Dockerfile` will not necessarily give you a binary identical to the published one. The minisign signature is the trust mechanism. The checksum detects a byte mismatch, while the signature authenticates the release.

Compare the checksum below with the published checksum and verify the signature:

```sh
sha256sum resolute-v<version>-x86_64-linux-musl
minisign -Vm resolute-v<version>-x86_64-linux-musl -P '<trusted release public key>'
```

At release the installer does both of these for you, and aborts if either fails.

## Building the release artifacts

For maintainers. `docs/releasing.md` is the whole order; this is the outline.

- `crates/resolute/ops/build-release.sh` produces the static binaries into `crates/resolute/dist/`.
- `ops/sign-release.sh` signs them.
- The packaging scripts turn them into distro packages that carry each binary's signature.

After changing directory, paths below are relative to the crate. Build both static musl architectures, optionally the glibc alternatives, then sign the binaries before packaging and sign the finished packages.

```sh
cd crates/resolute
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export RESOLUTE_MINISIGN_PUBKEY='<public key>'
cargo build --bin resolute-release-verifier
ops/build-release.sh
ops/build-release.sh --with-glibc
ops/sign-release.sh
packaging/build-deb.sh amd64
packaging/build-rpm.sh x86_64
ops/sign-release.sh
```

- The build refuses to emit a musl artifact that is not statically linked.
- It refuses to start without `RESOLUTE_MINISIGN_PUBKEY` set to the public key the release will be signed with: the binary carries that key to verify itself.
- Both the build and the signer take the release location from `RESOLUTE_RELEASE_BASE_URL`, or `https://github.com/Freedom-LLM/Resolute/releases` when it is unset. The binary asks it for updates, and the published installer downloads from it. Both scripts refuse an override that is not an `https://` address.
- A packager refuses a binary that has not been signed yet, or whose signature does not verify against the release key set.
- The packagers use the trusted `resolute-release-verifier` helper, not the `minisign` command. Build that helper from the trusted checkout after setting the release keys, in the same explicit `CARGO_TARGET_DIR` the recipes use. Set `RESOLUTE_PACKAGE_VERIFIER` to its executable when it lives elsewhere.
