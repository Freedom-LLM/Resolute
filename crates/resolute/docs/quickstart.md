# Resolute quickstart

From nothing to a working agent session. Ten commands, most of the time in the
build.

You need:

- a Linux machine on `x86_64` (Linux 5.12 or newer for the full sandbox)
- an API key for a model provider, or a local model server such as Ollama or vLLM, in which case you need no key at all

ARM64 is a best-effort build target: it is built when the target is installed, but
not run on an ARM64 machine as part of a release. There is no runtime parity guarantee.

> **Every `resolute` command in a fenced block in this file is executed by the test suite.**
> `crates/resolute/tests/docs_gate.rs` extracts them and runs them against a real
> binary in a fresh home, against a stand-in model provider. A command that stops working stops the build. The
> four build commands are not run, because a release build inside the suite
> would take longer than the suite does. If a
> command does not do what it says, that is a bug in Resolute, not in the
> document.

---

## 1. Install

> **Installing a release is one command,** given in
> [install.md, method 1](install.md#1-one-command-recommended): it fetches the
> installer of the latest release from https://github.com/Freedom-LLM/Resolute/releases,
> verifies the download and runs `resolute setup`. If you used it, skip to the next
> section. The path below builds from source.

Build it and put it on your PATH. Run these from the root of the Resolute source, the folder that holds `Cargo.toml`
and `crates/`. That is a checkout, or the `resolute-<version>-source.tar.gz` each release
publishes beside its binaries, unpacked. It is a cargo workspace, so the binary lands
in that folder's `target/`.

The build compiles C (the bundled SQLite and `ring`) for musl, so it needs a musl C
compiler as well as Rust: `musl-tools` on Debian and Ubuntu, `musl-gcc` on Fedora,
`musl-dev` and `gcc` on Alpine. Where the compiler is installed as `musl-gcc` and not
as `x86_64-linux-musl-gcc`, set `CC_x86_64_unknown_linux_musl=musl-gcc` for the build,
as the project's own build image does.

```console
$ rustup target add x86_64-unknown-linux-musl
$ cargo build --release --target x86_64-unknown-linux-musl
$ mkdir -p ~/.local/bin
$ install -m 755 target/x86_64-unknown-linux-musl/release/resolute ~/.local/bin/resolute
```

On ARM64, substitute `aarch64-unknown-linux-musl` in all three places, and
`aarch64` for `x86_64` in the compiler's name.

`~/.local/bin` has to be on your PATH:

- Fedora, Rocky and Alma put it there already.
- Ubuntu and Debian put it there from your next login, so log out and back in, or open a new login shell.
- Elsewhere, Alpine among them, add the line `export PATH="$HOME/.local/bin:$PATH"` to `~/.profile` and open a new login shell.

The published installer replaces those commands with one:

- It downloads the binary, **verifies its minisign signature against a key embedded in the installer itself**, and refuses to install anything it cannot verify.
- An installer whose download location was never filled in stops before it fetches anything. One whose signing key was never filled in stops when it comes to verify, which is after the download.
- It installs to `~/.local/bin/resolute` and needs no root.
- On a first install, it starts `resolute setup` for you.

Check it landed:

```console
$ resolute version
```

## 2. Configure a model

Resolute ships **no default model**. That is deliberate: nothing is sent anywhere
you did not choose.

```console
$ resolute setup model
```

The wizard asks which provider, takes the URL and key, and lists the models the
provider actually serves. It offers to send a real test message, so you find out it
works now rather than mid-task.

The full `resolute setup` then asks about the rest:

- **Starting at login.** It asks whether to **start Resolute at login** (*Run a task* below says what that writes).
- **The user password.** If no user password is set, it reminds you to
  select your user password when the launch link opens the dashboard (at least 12
  characters). The password unlocks the dashboard, approves the few destructive commands
  that ask for it, protects backups and lifts a lockdown. `resolute setup credentials` sets it from the terminal at any time.
- **Updates.** Then it sets how updates are taken. A binary you built, as on this page, has no
  release location, so setup leaves update.mode unset and says so ("Updates: not chosen. This build
  has no release location. ..."). There is nothing to choose. A released
  binary asks instead: **Off**, **Automatic** (installed when no turn is working, and
  put back if the new one is not running within a minute) or **Prompted** (the page
  asks first). Nothing is chosen for you there; `resolute setup updates` asks again.
- **The dashboard.** Then it asks whether to open the dashboard to your home network, as
  [Open the dashboard](#4-open-the-dashboard) describes.
- **Optional programs.** Last, if a tool needs a program this machine lacks, it shows the install
  command and asks before running it (some run with sudo). Nothing is installed unless you say yes;
  `resolute setup programs` offers them again.

**On Ubuntu 24.04 and later**, which refuse unprivileged user namespaces by default, setup may offer an AppArmor user-namespace allowance:

- It checks only if namespace isolation is unavailable and AppArmor still restricts it.
- It then checks whether the binary and its parent directories are root-owned and cannot be replaced without root. Only for that installation does it ask, before the password reminder, whether to install the allowance.
- Yes runs sudo once to install it. Declining keeps the fallback that `resolute doctor` reports.
- A binary installed in a user-writable directory is not offered the profile.
- Linux `.deb` and `.rpm` packages install the profile automatically when AppArmor is enabled and attempt to load it during package installation; see the [installation guide](install.md) for load failures.
- The unconfined profile grants `userns`; Resolute's sandbox supplies tool confinement.

If you keep the key in an environment variable and let setup start Resolute at
login, the daemon systemd starts does not see your shell's variables. Setup checks
the login environment and says how to give it the variable, or keep the key in the
secrets file instead.

To see what you ended up with:

```console
$ resolute config show
```

Secrets are shown as references, never as values.

## 3. Run a task

Go to the folder the work lives in first. A session works in the folder it is
started in and keeps the agent to it. With the default sandbox, Resolute will not
start one in your home folder itself, which holds its own data in `~/.resolute`.
To try it in a new folder:

```console
$ mkdir -p ~/my-project && cd ~/my-project
```

```console
$ resolute run "what is this project called?"
```

The first `resolute run` at a terminal finishes the setup walkthrough first if
it has not been completed.

- Unanswered steps include starting at login, the sandbox offer where applicable, the user-password reminder, updates, dashboard access, the offer of optional programs and the quick check.
- `resolute setup model` alone does not complete that walkthrough; `--no-setup`
  skips its prompts for a run.

After that, you are in a session. Type to talk to it. The agent can read files, run
commands and edit code under its permission checks, asking when another approval is needed.
Existing session or standing grants can permit a call without another question.
Rebel Mode can suppress ordinary permission questions; review its limits in the
[manual](manual.md#the-seven-hard-blocks-and-what-rebel-mode-may-do-about-them) before enabling it.

Useful things from inside a session:

| Command | What it does |
|---|---|
| `/model` | Switch the serving model without leaving |
| `/mode` | Turn a mode on; `/mode deep-reasoning` turns the five-gate discipline mode on, and `/mode off <name>` turns it off |
| `/context` | What is in the window and what pruning has saved |
| `/memory` | What the agent has remembered about this project |
| `/skills` | What skills are installed |
| `/end` | Finish the task and close the session |

### Leaving and coming back

- Leaving the terminal leaves the session running in the daemon rather than ended.
  `resolute attach <id>` rejoins it and `resolute end <id>` finishes it.
- `resolute run --detach` prints the session id and hands you back the shell.

### Starting the daemon at login

- `resolute run` starts the daemon when none is running.
- To have it start from login, run `resolute setup systemd` and answer yes. That writes its systemd units to `~/.config/systemd/user` and switches the socket and the service on, starting the daemon now. For a home other than `~/.resolute`, it uses the `resolute-` units it names.
- The daemon then starts at every login with no command typed, so the dashboard is there when the machine is.
- A daemon already running from a terminal is left running, and setup says how to hand it to systemd.
- That starts it at login only. Unless lingering is on for your account, the daemon stops when you log out and does not start at boot. Setup says which, names `loginctl enable-linger <account>` and offers to run it. `resolute doctor` reports it under Starts at boot.
- A `.deb` or `.rpm` installs units in `/usr/lib/systemd/user` and switches nothing on. If you switched those on yourself, setup sees it and Enter keeps it.
- Answering no where something starts Resolute at login switches off the socket and the service of that name, wherever their unit files are.
- On a host with no systemd user manager, setup writes no unit and says so. Start the daemon with `resolute daemon start`.

## 4. Open the dashboard

`resolute dashboard` prints the address the daemon's web dashboard is serving on,
with a one-time link to open it. On a desktop it binds loopback, `127.0.0.1`, so only
this machine reaches it.

**On a machine you reach over ssh** (a box you log in to with PuTTY or `ssh`, with no
display of its own), `resolute setup` asks "Open the dashboard to your home network?"
and Enter answers yes. On a desktop, or on a cloud server whose cloud-init or firmware
names its provider, Enter answers no. `resolute setup dashboard` asks again.

Yes writes `dashboard.bind = "home"`. At every start the daemon then finds the address
of the interface that carries the machine's default route. When that is a private home-network
address (10.x, 172.16 to 172.31, 192.168.x) and not a tunnel, point-to-point link or container bridge, the daemon listens
there as well as on loopback.

- Setup shows the address it found. It says whether an active ufw, firewalld or nftables rule set drops the dashboard port, and names the one command that opens it. Setup never changes the firewall.
- Then run `resolute daemon restart` and, in the same ssh session, `resolute dashboard`. Its first link names the address your ssh session reached the machine at, when the daemon listens there, or else the home-network address, so it opens in the browser on your own computer. The second link opens it on the machine itself.
- A page opened from your computer on the home network may pair as a device. The [manual's dashboard section](manual.md#the-web-dashboard) covers the address, the names it answers to and pairing a device.
- If no home-network address is found, the dashboard stays on loopback, and the daemon log, `resolute dashboard` and `resolute doctor` say why and what to set.
- To choose the address yourself, set `bind` under `[dashboard]` (`dashboard.bind`) to it and run `resolute daemon restart`.
- Plain HTTP exposes page contents and passwords. Use HTTPS or the encrypted tunnel described below.

**On a server with no home network** (a cloud machine), keep `dashboard.bind` on loopback and carry it to your browser with `ssh -L 1776:127.0.0.1:1776 <you>@<server>`. Run `resolute dashboard` in that ssh session and open its loopback launch link. Forward the same port the printed link names so it opens unchanged. Select the user password on first use, then enter it on every open or refresh. The launch link works once; the browser's retained sign-in key still needs the user password on refresh. `dashboard.behind_a_proxy` classifies a page as away for lockdown; it does not change an approved browser's full access after password unlock.

**Over a tailnet** instead, set `dashboard.bind` to the server's tailnet address and restart the daemon. Open the dashboard address, show a short code and approve it from an already signed-in dashboard, then enter the user password. There are no device levels or PINs. The loopback tunnel above requires a loopback listener; if the dashboard listens only on the tailnet address, first set `dashboard.bind` back to `127.0.0.1` and restart the daemon before using that ssh tunnel.

## 5. Check the machine

```console
$ resolute doctor
```

`doctor` reports what this host actually gives you: whether the sandbox has
kernel namespaces, whether seccomp is active, and whether the daemon is running. It
says plainly what you lose where something is missing. Nothing degrades silently.

`resolute doctor --fix` repairs what it can repair on its own.

---

## Where to go next

- **Build a plugin with the agent.** Ask for the tool you want. The built-in
  `resolute manual plugin quickstart` and the [plugin quickstart](manual.md#plugin-quickstart-build-a-plugin)
  give the complete files, the test the agent can run and the install line for you.
- **Build a skill with the agent.** Ask for a repeatable procedure. The built-in
  `resolute manual skill quickstart` and the [skill quickstart](manual.md#skill-quickstart-build-a-skill)
  give the complete files and the test and install lines for your terminal.
- **[The user manual](manual.md)**: every command, the config file, modes,
  memory, skills, agents, and what the sandbox does and does not promise.
- **[Integrating with Resolute](api.md)**: the MCP server, the daemon protocol,
  the plugin host protocol, and the event log format.
- `resolute <command> --help` for any command.

## If something went wrong

| Symptom | What it means |
|---|---|
| `Error: ... No model backend is configured` | Step 2 has not been done. `resolute setup model`. Exit code 3. |
| `Authentication failed for <provider>` | The API key is wrong. Resolute deliberately does **not** fall back to another model on an auth error, because that would hide a one-line fix. |
| `Sandbox: partial. ...` or `Sandbox: Landlock confines ...` | The host restricts unprivileged user namespaces. The session still works; the message names exactly what protection you do not have. |
| The model server cannot be reached by its `.local` name | The default release uses musl and resolves names from `/etc/hosts` and DNS, without mDNS. Use the server's IP address, or add its name and address to `/etc/hosts`; see [install.md](install.md#about-musl). |
| The installer says the signature failed | Do not work around it. The download did not arrive intact from the trusted publisher. |
