# Resolute

Resolute is an AI agent that runs on your own Linux machine. You choose the model: a cloud provider with your own API key, or a model served on your own hardware. Resolute keeps every conversation in a log on your disk and asks before it does anything that matters.

It is built by Freedom LLM and licensed under the AGPL-3.0. It is written in Rust and ships as a single static binary.

## What it does

- **Sessions that keep running.** A background service owns every session. The terminal, the browser dashboard and your chat apps attach to it, so closing a window doesn't end the work.
- **Tools, with your permission.** The agent reads and writes files and runs commands inside a sandbox wherever the host kernel supports one (`resolute doctor` shows which protections are active). It asks before risky actions and blocks the most destructive commands outright, unless you switch on Rebel Mode yourself. You can grant permissions for one session or permanently.
- **Your model, your choice.** It works with any provider that speaks the OpenAI-compatible, Anthropic or Gemini API, or a local model server such as Ollama or vLLM. If a model is unavailable, overloaded or refuses, the session moves to the next one on your list and tells you. A bad key or a malformed request stops the turn and says so.
- **Skills, modes and agents.** Skills load only when they're needed. Deep Reasoning mode is built in. Sub-agents run as real child sessions. Packages are signature-checked when they're installed, and each one carries a trust tier. Installing an unsigned package takes an explicit flag. There's no central registry.
- **Memory.** Project memory survives across sessions, and you can prune and pin what stays in the model's context.
- **Projects.** A project is a board of goals and cards. A coordinator session works through the board, starts workers, and asks you when a decision is yours.
- **Reach it from anywhere.** There's a password-protected browser dashboard, device pairing with a short code, and Telegram, Discord and Slack.
- **Built to stay on.** Encrypted backups go to a drive you choose. Signed updates install the way you choose: off, after you approve them, or automatically. They roll back if the new version doesn't start. An optional household assistant keeps the calendar.
- **MCP.** Resolute is both an MCP client and an MCP server.

## Testing and limits

Unit and integration checks are included; results depend on the host capabilities and dependencies available. The sandbox escape ledger fails, rather than passes, when an escape attempt cannot be measured on the host, and it names the container run that can measure it.

This is a beta. Resolute has not yet had an external penetration test.

---

## Layout

```
Resolute/
├── Cargo.toml        ← the workspace, and the ONLY place cargo reads
│                       `[profile.release]` from
├── Cargo.lock        pins every dependency version
├── crates/
│   └── resolute/     ← the product: everything below except the page's source
│       ├── src/      implementation
│       ├── tests/    test suite
│       ├── docs/     the operator manual, install, quickstart, API, releasing
│       ├── assets/   the built-in skills, modes and agents, shipped as data
│       ├── install/  the install script and its dependency helper
│       ├── packaging/ the .deb and .rpm builders and their readback check
│       ├── ops/      release scripts local to the crate
│       └── VERSION   semver, bumped before every package
├── dashboard/        the page's source; build-dashboard.sh builds it into
│                       crates/resolute/assets/dashboard, which ships
├── target/           cargo's build directory, at the workspace root
├── ops/              release tooling for the workspace as a whole
│   ├── guardrails.sh integrity check, run before packaging
│   └── gen_third_party_licenses.py  regenerates THIRD-PARTY-LICENSES
├── LICENSE           the AGPL-3.0, verbatim
└── ARCHITECTURE.md   the module map and the design goals
```

**The crate is `crates/resolute`.** The workspace exists so a second component
can drop in beside the first without moving either.

## What gets published

**This tree is the publication.** There is no curated subset: the files you are reading
are the files that go out.

A release adds signed binaries to that: `crates/resolute/ops/build-release.sh`
produces the artifacts, `crates/resolute/packaging/` builds the `.deb` and
`.rpm`, `crates/resolute/ops/sign-release.sh` signs them, and
`crates/resolute/ops/publish-release.sh` publishes them as the GitHub release for the
tag. `crates/resolute/docs/releasing.md` is the procedure.

**A release is published on GitHub**, at https://github.com/Freedom-LLM/Resolute/releases.
The release scripts default to that address (an `https://` override is accepted), and
the installer in the repository fails closed until the release process fills in the
address and the signing key.

## Installing

Start with the [installation guide](crates/resolute/docs/install.md).

For a downloaded `.deb` or `.rpm`, download its matching `.minisig` and verify
it before running `dpkg -i` or `dnf install`. These packages are not signed for
apt or dnf; their installation scripts can run as root before the installed
binary has any chance to check itself. Plain `rpm -i` refuses them on RPM 6 and
later (Fedora 43 onward) because they carry no RPM signature; use `dnf install`,
which installs them with a warning.

With `minisign` installed, check the exact file you intend to install:

```sh
minisign -Vm '<package file>' -x '<package file>.minisig' -P '<trusted release public key>'
```

Replace the placeholders with the package's exact filename, its matching
signature and a release signing public key you have authenticated independently.
A key offered only by the same untrusted download location is not enough.
Stop before invoking the package manager if the signature is missing, cannot be
checked or fails verification. A later `resolute version --verify` checks the
installed binary; it does not replace this check of the package before it runs.

## Documentation

For operators, in `crates/resolute/docs/`:

- **[Quickstart](crates/resolute/docs/quickstart.md)** — nothing to a working session in
  ten commands. Every `resolute` command in its command blocks is executed by
  `crates/resolute/tests/docs_gate.rs`, so a documented command that stops working
  stops the build.
- **[User manual](crates/resolute/docs/manual.md)** — every command group, the config file,
  modes, memory, context, skills and trust tiers, agents, and what the sandbox does and
  does not promise.
- **[Integrating with Resolute](crates/resolute/docs/api.md)** — the MCP server, the event log
  format, the daemon protocol and the plugin host protocol.
- **[Installing](crates/resolute/docs/install.md)** and **[releasing](crates/resolute/docs/releasing.md)**.

## Reporting a vulnerability

Report a security vulnerability privately, as `SECURITY.md` describes: the security
mailbox, the response timeline (acknowledgment within 48 hours, assessment within 7
days, a fix within 30 days for critical and high severity), coordinated disclosure
after 90 days at most, and the safe harbor for good-faith research. Do not file one
as an ordinary issue.

## Building it

Install Rust and a musl C compiler for the bundled SQLite and cryptography dependencies,
plus Node and npm for the dashboard build and page tests. On Debian or Ubuntu,
`musl-tools` supplies the compiler; if its name is `musl-gcc`, set
`CC_x86_64_unknown_linux_musl=musl-gcc` for the musl build. The
[quickstart](crates/resolute/docs/quickstart.md#1-install) gives the compiler setup
for other distributions.

From the repository root — it is a cargo workspace, so cargo finds the crate:

```bash
(cd dashboard && npm ci --ignore-scripts)
cargo test
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
cargo test --test acceptance_gates -- --nocapture
```

- `(cd dashboard && npm ci --ignore-scripts)`: the page's dependencies, which the page gates compile with.
- `cargo test`: the full suite.
- `cargo build --release --target x86_64-unknown-linux-musl`: what ships.
- `cargo test --test acceptance_gates -- --nocapture`: the acceptance battery.

Then run it:

```bash
./target/x86_64-unknown-linux-musl/release/resolute run
```

`resolute run` is the marquee command and drives the whole interactive surface.
A turn goes out over the wire and comes back and tool calls **execute** through
the agent loop; a tool with no body is never offered. Resolute ships no default
model: the first `resolute run` at a terminal walks you through choosing one, and a
run with none configured says `No model backend is configured` and exits 3.

Every session lives in the daemon, and `resolute run` starts the daemon when none
is running:

```bash
resolute run
resolute run --detach
resolute attach
resolute sessions
resolute daemon start
```

- `resolute run`: the daemon owns the session; this terminal attaches.
- `resolute run --detach`: start it and leave; returns the session id.
- `resolute attach`: rejoin this project's session.
- `resolute sessions`: what is running.
- `resolute daemon start`: runs in the foreground and holds this terminal; or start the systemd unit setup named (resolute, or resolute-<id> for another home); with no systemd user manager there is no unit, and `daemon start` is the way.

A save in Settings that needs a restart schedules the daemon to restart automatically after five quiet seconds. Further saves that require a restart reset that delay. Restart waits for turns in progress and backups to finish; unreadable session logs keep it pending with a repair message.

Sessions survive a dropped connection: closing the terminal leaves the session in
the daemon, where `resolute attach` or the dashboard reaches it. In the terminal
that starts a session, Ctrl-C stops its running turn.

Files attached to a session are kept in `<working folder>/.resolute/attachments/<session id>/`. If the working folder cannot take them, they fall back to `sessions/<session id>/attachments/` in the data root, and the attachment notice names the saved path.

Telegram, Discord and Slack each have their own card in Settings. Allowed chats and people are edited once above the cards and saved from the page.

With `agent_runtime.multi_agent` off (the default), the install's own agent, named in General, answers configured Telegram, Discord and Slack chats in an ordinary session per chat. No installed agent package or `agent_runtime.answers_messages` setting is needed. Allowed chats and people and the platform tool restrictions still apply. Turning multi-agent on uses installed agents and the configured fallback.

For the install's own agent, group chats keep shared memory out by default, including their sub-agents and later resumes; `identity.md` still supplies the agent's identity and standing instructions. `platforms.group_chats_read_memory` can opt groups into shared memory. The Answer chat switch pauses or resumes chat answering without a restart. Optional daily and monthly chat spend limits count chat sessions, sub-agents and background calls together; unset, they impose no spending cap.

Resolute can also be driven from outside the CLI. The MCP server exposes sessions,
tools, memory, modes, events and project scoreboards to an external client:

```bash
resolute mcp server token generate
resolute mcp server start | status | clients
resolute mcp serve
```

- `resolute mcp server token generate`: shown once; only the hash is stored.
- `resolute mcp serve`: the stdio transport, for a client that spawns it.

A session started over MCP is the same session `resolute sessions` lists, and an
external `tool.call` goes through the same permission pipeline a model's tool call
does — the same grants, allowlist and classifier decide it, and where a model's call
would be put to the operator, so is this one.

Limits worth knowing, stated plainly rather than glossed. **`CodeExec` is declared
and has no body**: the model is never offered it, a direct call is refused, and the
manual says so. `Notebook execute` runs a notebook through
`jupyter` and is unavailable without it.
**Both MCP halves speak all four transports.** The client connects a
`[mcp.servers.<name>]` block over stdio, a Unix socket, SSE/HTTP or WebSocket; the
server half — the way an external client drives Resolute — runs over the same
four, and `resolute mcp server status` lists the transports configured (starting the server binds the Unix socket,
SSE/HTTP and WebSocket; `resolute mcp serve` bridges stdio to the Unix socket), and when it is not running says so. `scope =
"global"` gives a server the daemon's lifetime rather than the session's, and a
changed address, command or credential reaches the next session without a
restart. A `stdio` server that asks for it keeps the session's lifetime and says
so, because it is one local process with one stdin and cannot be shared.

`Spawn` runs blocking, async and nested child sessions, under its own mode and gates.
**Installing works for every content type** — signed skills, modes and agents install
from a directory through one signature-and-hash walk, and plugins through their own signature check and tree digest (a hand-written agent folder
installs by its manifest with `resolute agent install <path>`, and may carry a `migrate.sh` or `migrate.py`), and `resolute package` prepares a
contribution without ever touching a private key. **There is no registry.** A skill is a
directory: drop it into `~/.resolute/skills/`, a project's
`.resolute/skills/` or `/etc/resolute/skills/` and it loads with nothing to configure (an unsigned skill
a project carries is not offered to the model, and its instructions are fenced as downloaded content when you invoke it);
its file triggers arm once its trust tier lets it load on its own. A package somebody signs and hands you installs with
`resolute install <path>`, and `resolute keys add` is how you verify their signature. **An agent works**:
it is installed, activated, woken by an assigned task, and answers on a platform channel.
A skill declaring `context = "spawn"` really spawns, and file triggers
(`[triggers] paths`) really fire.

**Network egress depends on the host, and Resolute says which case you are in.** Where
the kernel allows an unprivileged network namespace, the egress bridge applies one
to every confined tool subprocess (the container runtime `Orchestrate` drives is the
named exception) and the tool reaches the network only through a door the daemon
holds — that is enforcement, and `security::bridge::posture_for` decides it from the
session's network-namespace probe, and reports enforcement only when a tool's mount tree can also be built. **Where the kernel refuses
one — Ubuntu 24.04 and later, by default — there is no namespace and the claim narrows**:
Landlock (ABI 4 or newer) lets a tool open TCP connections only to the daemon's bridge
port, and proxy variables send its clients through the bridge's hostname check. UDP, and
another host on that port, are not held, and an older kernel holds nothing; there what
stands is the Bash egress check, which catches `curl`, `wget` and `ssh` by name, plus the
permission prompt on the command itself. The `egress_allowlist` governs what tools reach; the daemon's own calls
to your model provider and your chat platforms are not held to it. `resolute doctor`'s `Network egress` row reports which layer is in force on your
machine, and Resolute states that limit out loud rather than implying the stronger one.

Resource ceilings depend on what the host delegates to the daemon's cgroup. Where a
writable cgroup v2 is available — the systemd user manager usually delegates one, so a
daemon started by the systemd user unit has it while an ssh login shell may not, and
`resolute doctor` asks the running daemon whether it does — the CPU, memory
and process-count limits are enforced by the kernel; where it is not, they are
reported as not enforced and the rlimits and the wall-time limit still apply.
`resolute doctor` says which. Namespace isolation is opportunistic in the same way and
is unavailable on hosts that restrict unprivileged user namespaces, which includes
Ubuntu 24.04 and later by default; there Landlock (ABI 3 or newer) still holds a tool's
files to the project, its grants, the session's scratch and the directories on its PATH;
a seccomp filter refuses new Unix sockets (connected stream socket pairs remain), and from Landlock ABI 6
abstract Unix sockets and signals are scoped to the tool. The namespace sandbox needs Linux 5.12 or newer,
so that read-only paths cover nested mounts; on an older kernel it is not used, tools run
under Landlock where the kernel has it or otherwise with reduced protection, and
`resolute doctor` and the installer say so.

Packaging, when a release is actually being cut:

```bash
ops/guardrails.sh
cd crates/resolute
export RESOLUTE_MINISIGN_PUBKEY='<public key>'
ops/build-release.sh
ops/sign-release.sh
packaging/build-deb.sh amd64 && packaging/build-rpm.sh x86_64
ops/sign-release.sh
```

- `ops/guardrails.sh`: integrity check.
- `export RESOLUTE_MINISIGN_PUBKEY='<public key>'`: the release key: the build embeds it, packaging checks the signature against it.
- `ops/build-release.sh`: the static musl artifacts.
- `ops/sign-release.sh`, its first run: signs the binaries.
- `packaging/build-deb.sh amd64 && packaging/build-rpm.sh x86_64`: each packages its binary only once its signature verifies against that key.
- `ops/sign-release.sh`, its second run: signs the packages, writes the checksums and fills `dist/publish/v<version>/`.

With the tag `v<version>` pushed from a repository whose history holds only the published source (pushing a tag uploads every commit it reaches), `ops/publish-release.sh` then publishes it as the GitHub release for that tag, with every file in `crates/resolute/dist/publish/v<version>/` uploaded as its assets.

`crates/resolute/docs/releasing.md` is the whole order and why it runs twice.
