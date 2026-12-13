# The Resolute user manual

Resolute is an agentic runtime: a daemon that drives a model through a task, gives it tools, and writes down everything it did. This manual is the reference for operating it. If you have not run Resolute yet, start with the [quickstart](quickstart.md).

Two ideas run through everything below.

**The event log is the truth.** Every session is a `.jsonl` file of typed events: the prompts, the model's turns, every tool call and its result, every permission decision and every gate change. Nothing is reconstructed from memory, and no record is edited after the fact. The one removal is an unfinished last line an interrupted write left, which is cut and kept beside the log (see Pruning). When this manual says a thing is recorded, `resolute log` will show it to you.

If a line of a running session's log cannot be read, the session keeps what can be read and says what was lost. It starts no further model turn, because the model would go on from part of the conversation. Start a new session, or move the unreadable lines out of the log and send the message again.

**Nothing degrades silently.** Where Resolute cannot do what it normally does (no kernel namespaces, a model that refused, a package it could not verify), it says so in words, on screen, at the moment it happens.

---

## Plugin quickstart: build a plugin

To build, make, create or write a plugin, provide an MCP server over stdio that the daemon starts for a session. A plugin adds executable tools; a skill supplies instructions.

If you are the agent:

- Write the four complete files below inside the project, with your own tools and ordinary approval. Use `weather/` as the package folder.
- You cannot install or enable the plugin yourself. Hand the user the exact CLI lines below to run in their own terminal.
- Do not change the tool boundary to run them.

The operator's shortcut is `resolute plugins new weather`. It writes these same files and an additional README. This first example returns a greeting. Replace it with your integration only after the smoke test passes.

**weather/resolute.toml**

```toml
[contribution]
type = "plugin"
name = "weather"
version = "0.1.0"
summary = "Say in one line what weather does"
license = "AGPL-3.0"
requires = ">=0.1"

[plugin]
name = "weather"
version = "0.1.0"
description = "Say in one line what weather does"

[command]
exec = "python3"
args = ["server.py"]

[permissions]
filesystem = "none"
network = "none"

[[tools]]
name = "greet"
action_class = "neutral"
```

**weather/server.py**

```python
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent / "vendor"))

from mcp.server.fastmcp import FastMCP

server = FastMCP("weather")


@server.tool()
def greet(name: str) -> str:
    """Say hello to someone by name."""
    return f"Hello, {name}!"


if __name__ == "__main__":
    server.run()
```

**weather/test_server.py**

```python
import json
import pathlib
import subprocess
import sys
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "vendor"))

from mcp.types import LATEST_PROTOCOL_VERSION


class ServerAnswers(unittest.TestCase):
    def setUp(self):
        self.server = subprocess.Popen(
            [sys.executable, str(HERE / "server.py")],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        )
        self.addCleanup(self.stop)

    def stop(self):
        self.server.stdin.close()
        self.server.wait(timeout=10)
        self.server.stdout.close()

    def send(self, message):
        self.server.stdin.write(json.dumps(message) + "\n")
        self.server.stdin.flush()

    def ask(self, number, method, params):
        self.send({"jsonrpc": "2.0", "id": number, "method": method, "params": params})
        reply = json.loads(self.server.stdout.readline())
        self.assertEqual(reply.get("id"), number, reply)
        self.assertNotIn("error", reply, reply)
        return reply["result"]

    def test_greet_is_listed_and_answers(self):
        self.ask(1, "initialize", {
            "protocolVersion": LATEST_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"},
        })
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        tools = self.ask(2, "tools/list", {})["tools"]
        self.assertIn("greet", [tool["name"] for tool in tools])
        said = self.ask(3, "tools/call", {"name": "greet", "arguments": {"name": "World"}})
        self.assertEqual(said["content"][0]["text"], "Hello, World!")


if __name__ == "__main__":
    unittest.main()
```

**weather/requirements.txt**

```text
mcp>=1.2,<2
```

From the project folder, install the official MCP Python SDK beside the server and run the package's own test, with normal permission checks:

```sh
python3 -m pip install --target weather/vendor -r weather/requirements.txt
python3 weather/test_server.py
```

The agent can run this test without Resolute's CLI or a model call. It checks `initialize`, `tools/list` and `tools/call` over stdio and asserts the greeting.

- The `vendor/` copy is needed because a confined installed plugin sees its own package.
- If pip is missing, ask the user to run `sudo apt install python3-pip` on Ubuntu, then retry.
- Keep stdout for protocol messages, and send diagnostics to stderr.
- Keep credentials out of command arguments and output.

The manifest's `[permissions]` table takes these values:

- `filesystem`: the string `none`, `project`, `home` or `full`.
- `network`: the string `none`, `configured` or `full`.
- `network_domains`: an array.
- `exec_subprocess`: a Boolean.

This example needs no filesystem or network reach, and leaves subprocess permission at its default of false. A skill uses different permission subtables.

To add a tool, write another typed `@server.tool()` function in `weather/server.py`, add its matching `[[tools]]` entry, and extend the protocol test.

Each `[[tools]]` entry names a tool and its `action_class`: `evidence` for reads, `write` for changes, or `neutral`.

- An omitted or unknown class is treated as `write`.
- The server's annotations do not replace the manifest.
- Classification does not guarantee no question: the first call can still need Allow.
- The optional `budget` is a per-session call default; the operator's tool budgets override it.
- Physical-device tools also need the marking and operator-owned device record explained under Devices in the house.

Agent: you cannot install it yourself. Hand the user these exact lines:

```sh
resolute plugins install ./weather
resolute plugins list
resolute plugins status
resolute plugins enable weather
```

Ask the user to review the package's reach and choose Confined when the host supports it. If confinement is unavailable, the user repairs the host using `resolute doctor` and `resolute setup`, or cancels. Do not choose wider access for them. Resolute does not download the plugin or install its dependencies.

To test the installed tool path, ask the user to start a fresh session and request `mcp__weather__greet` with `name` set to `World`. Check the greeting and the session log. The smoke test alone proves only the stdio protocol.

- After changing the source, repeat the smoke test and hand the user the install line again. Editing the installed copy breaks its recorded digest.
- `resolute plugins disable weather` and `enable` affect new sessions.
- For a startup refusal, the user reads plugin status and the daemon log, repairs the named runtime, manifest or confinement requirement, then starts a new session.

## Skill quickstart: build a skill

To build, make, create or write a skill, write a repeatable procedure the agent can load on demand. A skill supplies instructions; a plugin supplies executable tools.

You need a writable project directory, a configured model and a new name. The name is at most 64 lowercase letters, digits and hyphens, and must not be an existing slash command.

If you are the agent, write all three files below inside the project with your own file-writing tools and normal approval. You cannot install the skill yourself. Hand the user the exact test and install lines below to run in their own terminal. Do not change the tool boundary to run Resolute's CLI.

The operator's shortcut, in their own terminal, creates the same package shape:

```sh
resolute skills new answer-check
```

The package has three files: `answer-check/resolute.toml`, `answer-check/instructions.md` and `answer-check/evals/first-case.toml`. Write this manifest, or adapt the scaffold to these values:

- Keep the `[contribution]` and `[skill]` names and versions equal.
- Both summaries and `when_to_use` describe the actual purpose, so the agent can discover the skill.
- Inline execution loads the instructions in the current session.

```toml
[contribution]
type = "skill"
name = "answer-check"
version = "0.1.0"
summary = "Answer with an explicit completion marker"
license = "AGPL-3.0"
requires = ">=0.1"

[skill]
name = "answer-check"
version = "0.1.0"
summary = "Answer with an explicit completion marker"
when_to_use = "When an answer needs an explicit completion marker"
license = "AGPL-3.0"

[execution]
context = "inline"

[evals]
runner = "resolute-eval"
cases = "evals/"
min_pass = 1.0
```

For a minimal working example, replace `answer-check/instructions.md` with:

```markdown
# Answer check

Answer the question. For arithmetic, write the numeric answer with digits.
End your answer with exactly: Check complete.
```

Replace `answer-check/evals/first-case.toml` with:

```toml
prompt = "What is two plus two?"
expect = ["4", "Check complete."]
```

Hand the user this line to run the case before installing:

```sh
resolute skills test ./answer-check
```

This calls your configured model and may incur provider charges.

- Each case runs as `/answer-check` with its prompt in a scratch project.
- The scratch copy is an unsigned project copy, so its instructions reach the model as untrusted data, and a case can fail even though the installed skill would pass.
- Every `expect` phrase must occur in the answer, case-sensitively.
- `[evals] min_pass = 1.0` requires all cases to pass.
- A permission question fails the case instead of waiting for an answer.

A passing phrase check is a smoke test. Add cases that check your real procedure, and inspect their results before relying on it.

You cannot install it yourself. Hand the user these exact lines:

```sh
resolute package ./answer-check
resolute skills install ./answer-check --allow-unverified
resolute skills list
resolute skills expand answer-check
```

`resolute package` records the files and their hashes in the manifest; it does not sign the package. Run it again after changing the package, before installing.

The unsigned package needs the flag and an interactive confirmation of its name, and it is listed as `unverified`.

- In your user skills directory it can be offered to the model and invoked explicitly as `/answer-check`, but its automatic file triggers do not fire.
- An unsigned copy in a project is not offered to the model. The operator can invoke it by name, and its body is treated as untrusted data.
- For distribution, sign the package with a trusted publisher key, as described under Contributions and Trust.

Ask the user to start a new session after installation, or use `/skills refresh` in the current session. The operator's `resolute skills refresh` re-reads the CLI's directory listing. Then ask for the task matching its summary, or invoke `/answer-check` explicitly. `resolute skills search check` searches installed names and summaries.

The optional skill permission tables are:

- `[permissions.filesystem]` with `read`, `write` and `temp`.
- `[permissions.network]` with `egress` and `domains`.
- `[permissions.exec]` with `can_exec` and `allowed_binaries`.

These narrow the session's authority while the skill runs; they never grant extra access. They are different from a plugin's `[permissions]` strings. Leave out a table when the skill needs no additional restriction. The section "What else a skill's manifest may say" gives the enforced limits.

If something is refused:

- If creation refuses an existing path, the author chooses another name or works from another directory.
- If the manifest, the cases or the model configuration is refused, the author repairs the named file or runs `resolute setup model`, then repeats the test.
- If installing asks for approval, the operator reviews and confirms it. The agent must not answer that approval for them.


## What Resolute does

This is the short answer to "what does Resolute do?", and the one an agent gives when asked. Each line is a feature area as the dashboard and the CLI name it; the sections below hold the detail, and `resolute manual <words>` finds them.

- **Sessions.** A conversation with a model that can use tools: read, write and edit files, run commands, search and fetch from the web, keep a task list, ask you questions, and start sub-agents. Every step is recorded in the session's log, and the agent can undo its own file changes.
- **Permissions and the sandbox.** What a tool may do is decided before it runs: reads inside the project run, writes and commands are asked about, and catastrophic commands are refused or need a typed confirmation. Tools run confined to the project. Rebel Mode trusts the agent and stops asking about ordinary calls. What always asks still does: the destructive actions that need your user password, changes to the agent's identity, high-security devices, a filter waiver, a managed install, a server you set to ask each time and a hook that answers ask. So do Bash calls with unverified reach or ungranted write targets on an unconfined machine.
- **Models.** Any provider you configure, or a model on this machine; a session can fall back to another model, and its spend is counted.
- **Memory and identity.** What the agent should remember across sessions, kept as topics it reads every session, and an identity file that tells every session who it is.
- **Agents and teams.** Named agents with their own instructions, folders, schedules and chat-platform connections, which can message one another and share tasks.
- **Projects.** A board of goals and cards with checks, a log of what was decided, and a scoreboard of reported metrics.
- **Calendar and reminders.** Events with reminders, for you (a pop-up and notification) or for the agent (a wake-up of its own session).
- **Canaries.** Watches on background jobs, web addresses and the machine's own readings that tell the agent, and you when you ask, when something changes.
- **Automations.** Prompts that run on a schedule or on an event and send their results where you choose.
- **Skills, modes, hooks and plugins.** Packaged instructions the agent loads when they apply, working styles you switch on, commands that run at points in a session, and bundles of all of these.
- **MCP.** Outside tool servers the agent can use, and Resolute's own sessions offered to outside clients.
- **The dashboard.** The same sessions in a browser, on this machine or another device you approve, with the Chronicle: the whole record of a session, step by step.
- **The daemon.** The always-on service that holds every session, so a session keeps running when its window closes; backups, updates and health checks (`resolute doctor`) live here.

---

## Installing a downloaded package

For a downloaded `.deb` or `.rpm`, download its matching `.minisig` and verify it before running `dpkg -i` or `dnf install`. These packages are not signed for apt or dnf, and their installation scripts can run as root before the installed binary has any chance to check itself. Plain `rpm -i` refuses them on RPM 6 and later (Fedora 43 onward) because they carry no RPM signature; use `dnf install`, which installs them with a warning.

With `minisign` installed, check the exact file you intend to install:

```sh
minisign -Vm '<package file>' -x '<package file>.minisig' -P '<trusted release public key>'
```

Replace the placeholders with the package's exact filename, its matching signature, and a release signing public key you have authenticated independently. A key offered only by the same untrusted download location is not enough.

- Stop before invoking the package manager if the signature is missing, cannot be checked or fails verification.
- A later `resolute version --verify` checks the installed binary. It does not replace this check of the package before it runs.

**Installing over an earlier package.** Installing a newer package over an earlier one brings each account's Resolute back on the new binary by itself.

- For every account whose home holds Resolute's user unit, the package refreshes that unit and restarts it if it was enabled. The refresh removes settings an older release wrote that block the tool sandbox, and keeps your own.
- A unit that was not enabled stays off, and an account without a unit is not touched.
- An account that is not logged in refreshes its own unit the next time its daemon starts.
- The package names any account it could not refresh, and why, and carries on. Once the reason is repaired, that account's owner runs `resolute setup systemd-refresh`.
- The whole step takes at most 45 seconds.

The in-app update and the installation script refresh the unit the same way.

See the [installation guide](install.md) for the remaining steps.

## First run

The first `resolute run` at a terminal on a machine that has not been set up offers a walkthrough. It is a script rather than the agent (no model is running yet), and it says so on screen. Its steps, in order:

1. **The model endpoint and its key.** For a cloud provider, setup says the model's context window is not known and that `model.context_length` sets it.
2. **Whether to start Resolute at login.**
3. **An optional per-binary user-namespace allowance.** It is offered only on a host whose AppArmor refuses unprivileged user namespaces (Ubuntu 24.04 and later), when namespace isolation is unavailable, AppArmor still restricts it, and the binary and its parent directories are root-owned and cannot be replaced without root. It is installed with sudo once, and only if you say yes.
4. **A reminder to select your user password** when the launch link opens the dashboard (at least 12 characters). `resolute setup credentials` sets it from the terminal instead.
5. **How updates are taken**: Off, Automatic or Prompted, with nothing chosen for you.
6. **Whether to open the dashboard to your home network.** Yes is the default over ssh with no display, and no is the default on a desktop. See The web dashboard.
7. **The programs some tools need and this machine lacks**, each with the one command that installs it. A command runs only if you say yes (Enter is no), and setup says when it runs with sudo.
8. **The health check**, last. It reports a daemon whose systemd socket is listening as waiting, not stopped, and a sandbox you turned off with `sandbox = false` as off.

A setup with no terminal prints that list of commands instead.

`resolute setup` re-runs it at any time, and `resolute setup model | systemd | credentials | updates | dashboard | platforms | programs | doctor` re-runs one step.

If input ends in the middle of setup (Ctrl-D, or a pipe that runs out), setup stops and says where: `Input ended at "<question>" (Step N: …); that question and every one after it were left unanswered. Continue: resolute setup <step>`, and it exits nonzero.

Setup asks only an operator at a terminal:

- Answers from a pipe are read only with `--answers-on-stdin`.
- A session's own tool (`RESOLUTE_TOOL_OWNER` set) is never asked anything, so piping "yes" into setup from an agent's command installs nothing.

The password is kept as a slow salted hash in `admin_password.json` in the data directory, at mode `600`. Three wrong entries from one place hold that place for thirty minutes, and ten from everywhere hold every page (see When the user password is held, below).

```
resolute run --no-setup        start the session, skip the walkthrough
```

The walkthrough is only offered where somebody is actually at the terminal; a piped or scripted run goes straight to the session. **`--no-setup` suppresses the prompts only.** The home directory and a `config.toml` of commented-out defaults are still created either way, because that file is where you read what is configurable.

- Each line there is a key's real default, `name = value`, or, for a key with none, `name: no default; unset, ...` saying what leaving it unset does.
- The file is created readable by you alone. If you open it to others, the page keeps those permissions when it saves credential references.
- The credential values the page saves go to private `secrets.toml`.

### When the user password is held

Three wrong password entries from one place lock sign-in there for 30 minutes. A place is one paired device, the pages opened from one launch link, or this machine's terminal and control socket together. The owner's other devices and pages still sign in, so a lost phone cannot lock the owner out.

Ten wrong entries within thirty minutes from every place together lock every page and paired device for 30 minutes. This machine's terminal still signs in.

- The dashboard shows the remaining seconds for its own place.
- Restarting the daemon, a spare link of a held page, or a held device signing in again does not clear the hold.
- A correct sign-in resets the count of wrong entries for its place before a hold starts.
- Dashboard unlock, destructive password approval, lockdown lift and backup configuration from one page share that page's three attempts. The same acts and the other password checks on this machine share this machine's.
- Offline backup-folder key verification remains bounded separately by the local backup path.
- While every page is held, a settings save that needs a restart waits for that hold to end, and the page says so: a restart would lock every open page, and none could be unlocked until it ends.

Wait for the countdown, or have the operator reset the user password on Linux with the command the dashboard prints, for a default install:

```sh
sudo RESOLUTE_HOME=/home/<you>/.resolute /home/<you>/.local/bin/resolute setup credentials
```

**How the reset command works.**

- Run under sudo, the command resets the installation of the account that ran sudo (its home's `.resolute`), not root's own.
- The printed command names the installation's data home in `RESOLUTE_HOME`, made absolute (`sudo RESOLUTE_HOME=<its data home> resolute setup credentials`), so it resets the intended installation. A sudoers entry without SETENV refuses a variable on the command line.
- sudo does not search `~/.local/bin`. When `resolute` is installed in a folder sudo does not search, the dashboard and every refusal print the command with the binary's full path, for example `sudo RESOLUTE_HOME=/home/<you>/.resolute /home/<you>/.local/bin/resolute setup credentials`. Use the command as printed.
- Root recovery writes with the existing data owner's filesystem identity, preserving access for the daemon.
- When that owner is root but the data home lies inside the home directory of the account that ran sudo, the reset is refused before anything is written, because files written there as root would be unreadable to that account's Resolute. The refusal prints the repair, `sudo chown -R <user id>: <data home>`, and the reset is then repeated.
- The operator must run this command in their own terminal with a TTY on stdin. Session tools and piped input are refused.
- The command selects a new user password and clears the sign-in hold after backup keys have been rewrapped successfully. Reconnect every registered backup drive first, and keep the previous password until the command succeeds.
- A browser cannot reset the password or clear a hold.

**The person key for shared Projects.** Setting the user password also makes this installation's person key for shared Projects: an Ed25519 key and an X25519 key it certifies, with a member id derived from it. It is kept in `person/keys.json` in the data home and sealed under the user password.

- The page and the terminal say whether it was made, kept or could not be opened.
- Changing the password rewraps it.
- When a person key exists, root recovery asks for the earlier Projects key password and rewraps the key. Leaving it blank resets sign-in only and keeps the sealed key.
- After a restore onto another machine, set the same password the key was sealed under. A different one leaves the key sealed, and the notice says how to recover it.
- A copy of the private key printed by a tool, written to a log or served as a file is withheld.
- A lockdown closes the key until the next unlock.

**Where the password is asked.** Resolute asks for the user password only in its own password fields, and never in the chat:

- on the dashboard's lock screen;
- on the approval card of a command that needs it;
- in the settings, lockdown, backup and project forms that need it;
- at the terminal.

A message in a session that asks you to type the password into the chat is not from Resolute: do not answer it. After a daemon restart, every open page locks and asks for the password again on its lock screen.

An existing password verifier is adopted as the user password. Existing paired browsers and phones remain approved, and every browser enters the user password at each open. Settings > Devices lists approved devices with Remove. Every approved device has full access after entering the user password.

---

## Sessions

```
resolute run ["<task>"]        start a session, optionally with a first task
resolute sessions [--all]      list sessions
resolute sessions verify ID    check a session log against its hash chain
resolute sessions clean        delete finished sessions you no longer want
resolute resume <id> ["<task>"] [--detach]  pick a detached session back up
resolute session resume <id> --this-folder  accept the folder now at a session's path as its own
resolute attach [<id>] [--answers-on-stdin]  attach a terminal to a daemon-owned session
resolute end <id>              finish a session the daemon is running; it becomes terminal
resolute detach <id>           disconnect the terminal attached to a session; it keeps running
resolute kill <id> [--force]   stop a session's processes; `--reason <text>` is written to the daemon log and to the session's own `session_end` as `reason_given`
resolute log <id> [--raw]      read a session's event log
resolute undo <seq> [--cascade] [--force] [--session <id>]  undo a file change a session made
resolute usage [<id>]          what a session cost
```

### Session names

`resolute sessions` and the dashboard's session list name each session by the name you gave it.

- A session you did not name is named by the first six words of its first message (at most 48 characters plus an ellipsis when shortened, with credentials redacted), never by a tool's output.
- A session with no message of its own is shown by when it started.

Words that are not yours carry their source in front:

- A session a chat platform started reads `(via Telegram)`, `(via Discord)` or `(via Slack)`.
- One started by another agent, a hook, Resolute itself or anything else outside the session reads `(from agent)`, `(from hook)`, `(from resolute)` or `(from elsewhere)`.

`resolute sessions --json` carries these as `name`, `first_words`, `first_words_via` and `first_words_from`.

### A session's project

**A session's project is the nearest directory above you that Resolute lists as a project**, the way git finds the top of a repository, or the directory you are in when none is. The session works there and reads that project's configuration, memory and cabinet. When that is not the directory you started in, it says so ("Project root: ...").

- An inner project nested in an outer one is its own.
- A `.resolute/` folder does not make a project, and neither does starting a session. A folder becomes a project only with New project on the Projects page.
- Resolute keeps each project's id in its own data folder, never in the project.
- A `.resolute/` folder that is not a listed project is read only as configuration for that directory itself.
- A project that would expose Resolute's data root, such as your home folder, is refused while the sandbox is enabled. Work in a narrower folder, for example `mkdir -p ~/my-project && cd ~/my-project`.

### Leaving, stopping and resuming a session

A session that you leave is **not finished**: it stays in the daemon.

- `resolute detach <id>` disconnects the terminal attached to it from another shell.
- When the daemon stops, every session it holds is recorded as detached and stays resumable with `resolute resume <id>`. A container the session started is stopped with it and started again when it resumes.

**Ctrl-C and closing the terminal.**

- In the terminal that starts a session, the first Ctrl-C stops its running turn and its tools; a second Ctrl-C disconnects the terminal.
- A session still queued for a place has no turn to stop, so there Ctrl-C disconnects the terminal and the session keeps its place.
- Closing that terminal also leaves the session in the daemon, reachable with `resolute attach <id>` or the dashboard.
- Ctrl-C in a later attached terminal only disconnects that terminal.
- A second interrupt or a quit signal (SIGINT, SIGQUIT) sent to the command during a turn ends it with the terminal given back as it was, echo and line editing included. A command started with SIGQUIT ignored, as a background job is, keeps ignoring it.

**Waiting on you.** While a permission prompt is open the session is `waiting_permission`, and while it waits on your answer to a question from the agent it is `waiting_user_input`. `resolute sessions` shows either, the dashboard's session list marks it "waits on you", and the session goes back to running when you answer.

**Ending a session.** `/end` inside a session, or `resolute end <id>` for a session the daemon is running, makes it terminal. A session nobody is running is closed with `resolute kill <id>`.

**A session resumes only in the folder it started in.** It records its project folder when it starts (the folder's filesystem and inode), and a resume compares the folder currently at that name. When they differ the session is not resumed, and the refusal says why:

- the folder was replaced (same filesystem, another folder);
- it was moved to another filesystem (an import or a restore);
- or it is on a filesystem that numbers its folders afresh each time it is attached (FAT or exFAT), where Resolute cannot tell.

When the folder currently at that name is where the session's work lives, run `resolute session resume <id> --this-folder` in your own terminal. It records that the session holds that folder, and `resolute resume <id>` then picks the session up.

- It runs only from your own terminal, never from a session's tool.
- It refuses while the session is running, after it has ended, when nothing is at that name, and when the name passes through a link.
- A later swap of the folder is refused again.

**A resume takes up what the session chose, from its log.**

- The modes it was running are active again, with the conflict rulings you gave between them.
- The model it chose is served again (the one it fell back to, if it fell back, is not), and `--model` on the resume picks another.
- `/context off` stays off.

Two things do not carry over, and the resume records their end and says so:

- A mode's gate cycle starts again at its first gate, because what the cycle had seen is not carried.
- **Rebel Mode is off**, because it is never turned on without its typed confirmation.

Session grants end the same way. A mode or a model this machine does not have is recorded as left behind, and the session runs without it. The same holds whoever resumes it: a page or approved unlocked browser that resumes a session gets back its ordinary saved modes; Rebel Mode stays off.

### Cleaning up sessions

**`resolute sessions clean` deletes sessions, so it takes what it deletes from you rather than guessing.**

- `--state completed|killed|failed` picks a terminal state.
- `--older-than 30d` picks an age.
- `--dry-run` lists what would go without touching anything.

**With no age given it takes finished sessions older than the number of days in `session_retention_days`**, which is 7 unless your configuration says otherwise, and it names that age before it asks. `--older-than 0s` means every finished session. Nothing is ever deleted without this command: the retention is the default age for it, not a timer.

The size it says it freed counts only files that were deleted. A session whose files could not all be deleted is named, with the size still on disk and where, and the command exits non-zero. The next clean deletes what is left.

**`--cascade <id>` names one session and the subagent runs beneath it.** On its own, that is the whole of what goes: the session and its family, and nothing else on the machine. Given alongside `--state` or `--older-than`, it adds that family to what the filter already picked.

A session still running cannot be cleaned whatever you pass. One named to a cascade, or spawned by one, is left where it is and named, because a running session holds its own files open.

`event_payload_inline_threshold_bytes` sets the byte threshold for moving supported event content into a separate blob. It is a whole number. It defaults to 4096 bytes. It accepts 0 or more; 0 attempts to spill every supported content value, including empty content. You or a project may set it.

### What a session cost

**`resolute usage` shows what the provider reported and nothing it did not.**

- A session's cost is the provider's per-turn costs added together.
- A total token count is the provider's own, and a figure no provider sent reads `not reported` rather than a number worked out here.
- When only some calls reported a cost, usage gives the known sum and says how many calls were unpriced. The status bar shows no session total and the dashboard says the cost is not known, because an unpriced call is never counted as zero.
- MCP totals add the reported prompt and completion counts when both are available; these totals are derived here rather than sent by the provider.
- Text costs use up to twelve fractional decimal places, with at least two shown; trailing zeros and binary-sum noise are suppressed. Numeric output remains available for calculation.
- Each turn in the session log also keeps the provider's usage object exactly as it arrived, under `usage`, breakdowns and all.

**Local models.** A model served on your own machine (Ollama, LM Studio, vLLM, llama.cpp) costs nothing in API fees: the status bar shows `FREE` and usage says so, whatever cost the local server reports. Priced parts beside it, such as a paid web search, are still shown.

**Account balance.** `--balance` asks OpenRouter, the one provider whose balance Resolute reads, and calls its key figure what it is.

- An OpenRouter model set up in `[model]` alone is asked with that table's address and key.
- With no address written anywhere, as `resolute setup` leaves it, OpenRouter's own address is asked with the key setup stored.
- An address and a key are always taken from the same table: `[providers.openrouter]` when it names an address, with only its own key, and `[model]` otherwise. A key is never sent to an address it was not set up for.

**Anthropic input counts.** Counted `model_turn` events from the Anthropic adapter carry `tokens_in_scope = "prompt_including_cache"`: `tokens_in` includes the input served from or written to the cache. Anthropic events without this mark may count only uncached input, so a session spanning unmarked and marked events can mix input-count meanings. Unmarked events are not relabeled, and the provider's raw `usage` object remains unchanged.

### Output speed

The terminal status bar and the dashboard session status show output speed in `tok/s`. This is output speed for a request, not a benchmark of the model or the whole task.

- **While a reply streams**, including while the model is thinking before it answers, the speed is live. `about` marks a token estimate from the thinking and text that streamed in the last two seconds, shown once at least a second of it has arrived. Thinking is counted but never shown or kept as part of the answer.
- **When the reply ends**, the speed becomes the average over the reply, marked `avg`, from the first streamed token to the last. It excludes the estimated tokens in the first chunk, the wait before the first token and time spent running tools.
- **The average uses the provider's output count** only when that count fits what streamed. When the model's thinking streamed, the provider must report a thinking count that fits the thinking it streamed; otherwise the average stays an estimate.
- A short or unstreamed reply may show no live rate.

### The answer as it is written

At a terminal:

- The answer appears word by word as the model writes it; the animation runs until the first word is ready.
- A word is shown only once it is whole and nothing after it could make it part of a secret, so a key the model writes out in pieces is never on the screen.
- When the model finishes, the words are replaced by the answer drawn in full, formatting included.
- A piped run writes the answer once, at the end.

When standard output is not a terminal, a run writes plain text with no color or animation.

- Echoed input and completed answers keep their logical lines, without wrapping long paths or tokens to the terminal width. Completed answers retain their Markdown source.
- Terminal clients keep formatted display wrapping. This is decided for each attached client: a piped watcher does not change a terminal client's display.
- Piping input alone keeps color and animation when standard output is a terminal.
- There is no force-color switch. To keep color in a log, run `script -qc 'resolute run …' log`, replacing the ellipsis with your run arguments.

A dashboard page shows the same words as they arrive, under "Answer arriving…", and replaces them with the recorded answer when the model finishes. A page that opens while an answer is already arriving shows only "Answer arriving…" until that answer is recorded. If you press Stop (or Esc) while words are arriving, the page keeps what it showed as a notice, "Stopped mid-answer: …"; nothing of a stopped answer is kept in the session log.

### Two terminals on one session

More than one terminal, and any number of pages, can attach to the same session. One of them holds interactive control.

- Every approved browser has full operator access after password unlock.
- Among equally eligible clients, the one that attached first receives free control.
- A removed device loses authority and cannot retain control.
- Every other client receives the session's output and cannot type into it; it is told who holds control.
- The session is drawn once and the same bytes go to everybody.

**Taking control.** To take control from a page, press Take control under its composer; the client that held control goes on watching and is told so. A terminal that loses control this way takes it back with Enter, and a terminal that attaches while a page holds control is offered the same. A terminal that takes control redraws the session at its own size.

**Handing control over.** To hand control over otherwise, detach the interactive terminal: run `resolute detach <id>` from another shell, or press Ctrl-C in the terminal itself. Control passes to the next eligible attached client, an approved unlocked page included, and the terminal that loses it is told so on its own connection.

**With nobody else watching**, every session stays live in the daemon, however it was started.

- It remains listed and attachable, and its permission questions wait for an answer from any window that watches it.
- A question the session asks in its conversation is answered by the client that holds control.
- The next eligible client to attach gets control.
- Stop a session deliberately with `end`, `kill`, or Stop on its page. Any approved unlocked page may end or kill any session it lists, whether or not it watches it.

A page that watches a session without holding control cannot change its modes or its model, hand it to a device, reconnect its servers or give it a file. The dashboard shows those controls disabled, its composer says it is watching, and the line under it names who holds control, a terminal on this machine or another browser, beside a Take control button. Every approved unlocked browser can take control. A request that reaches the daemon without control is refused, naming the current holder and how to take over. Queued commands recheck device admission; a removed device cannot act. A resize from a client that does not hold control is ignored. A page that watches a session may revoke its grants without holding control: revoking only takes authority away, so it needs the watch and not control.

A client that attaches is shown the session's most recent 256 KiB of output, cut at a line boundary. When earlier output was dropped, it is told so and pointed to `resolute log <id>`.

### A session as a stream, for scripting

```
resolute run --json ["<task>"]
resolute resume <id> --json ["<task>"]
```

With `--json` a session draws no interface at all and writes its **event log to stdout, one JSON object per line, as it happens**. It is the same log the session writes to disk.

- At the start of the stream, the command asks the daemon for the existing events from the beginning. The daemon replays at most 400 events. If older events exist, the command refuses to start a partial stream and points to `resolute log <id> --raw` for the whole log.
- Once attached, later events follow live.
- Turns are read from stdin, one line per turn, so a script can drive a whole conversation through a pipe.
- Secrets are redacted on the stream exactly as they are in the log.

#### Stopping a session's processes

`resolute kill <id>` sends SIGTERM to the session's process tree, gives it five seconds to finish tools and flush events, then SIGKILLs whatever is left.

- `--force` skips the signal and the grace entirely: nothing gets the chance to flush. That is what you want for a tool wedged in the kernel, and nothing else.
- A kill also drops a model request still waiting on the provider, and no reply is recorded for it. A tool it stopped says that Resolute stopped it.

#### Reading the log

`resolute log <id>` renders the log.

- `--raw` gives you the JSONL itself.
- `--verbose` follows each event's line with every field of its payload, so why a call FAILED is there without reading JSON.
- `--tail N`, `--from N` and `--to N` narrow it.

`resolute log <id> --context` reports the whole session's context receipt. It refuses `--raw`, `--relay`, `--tail`, `--from` and `--to`; remove those flags for the receipt, or remove `--context` for filtered log lines.

#### Undoing a file change

`resolute undo <seq>` reverses one file change by seq number, in the most recent session unless `--session <id>` names another. The seq is the number at the start of the write's line in `resolute log <id>`. It may be the write's call or its result; both name the same change.

- A shell command or a snapshot restore that changed several files under one seq has every one of them restored, and the log gets one `file_restored` line per file.
- `--cascade` reverses every file change the session made from that one to the latest, newest first, whether or not it touched the same file. The log holds an order, not a dependency graph. Undo says how many it undid.

**What undo can bring back.** Every write a file tool makes, and every file a shell command names as its target, is snapshotted before it happens.

- A file a command changed without naming it has no before-image, so undo cannot bring it back.
- A file a command names but whose earlier contents could not be read is recorded as not kept. The screen says so at once, and undo of that seq refuses and changes nothing.
- The Git tool's `add`, `commit`, `checkout`, `merge` and `stash` commands record no repository before-state for undo. Undo refuses these commands, including a cascade that reaches one, before restoring any files. `git reflog` can locate earlier commits, and a saved stash may hold changes; inspect them before choosing a recovery. A reflog cannot restore an unrecorded index or uncommitted or untracked files.

**When undo runs.**

- Undo refuses while the session's turn is working; an idle live session can be undone.
- An agent undoes its own session's writes with the Snapshot tool's `undo` action, under the same checks. `resolute undo` run from inside a tool's sandbox sees a stand-in home, not the session.
- A file comes back with the permissions it has, and undo refuses to write or remove through a link that leads out of the project.

**Undo never overwrites work silently.** When a file was changed after the write by something the session's log does not hold (an editor, a background job, another session), undo refuses, names the file and when it last changed, and restores nothing. `--force` overwrites it anyway, and what the file held is then gone.

**Undo checks before it restores.**

- Undo checks every file the seq covers before it restores any. A stored copy that is missing, or does not match its hash, refuses the undo, and nothing in that seq is restored.
- With `--cascade` each seq is checked as its turn comes, newest first, so one further back that cannot be restored stops the cascade after the newer ones.
- If a restore fails after others went through, undo stops and names the files it restored and the one it could not. The rest are as they were, and the log has a `file_restored` line for each one restored.
- A stored copy is read only as a regular file, not through a link, named by its 64-character lowercase hash in the session's cache; anything else counts as missing.
- A stored copy above 200 MiB is refused as too large, apart from a missing one, and nothing is restored. The refusal names the cached file, the destination and the expected SHA-256, so you can check it and restore the file by hand. Originals above that size are not kept, so copy a large file aside before an agent changes it.
- Undo also refuses, and restores nothing, when the session's log does not verify against this installation's record of it, since an undo writes what the log names. Imported session history says how to accept a log that came from elsewhere.

Every file tool writes the same way: beside the file first, so a write the disk refuses part way leaves the old file whole.

### The web dashboard

The daemon serves a web dashboard on loopback. `resolute dashboard` prints the address it is actually serving on:

```sh
resolute dashboard
```

```
DASHBOARD
  Address:
http://127.0.0.1:1776/#t=<launch token>
  Listening           127.0.0.1:1776

LINK RULES
  - Expires 10 minutes after it is printed.
  - Works once. After it is opened, it cannot be reused.
  - Another browser: run `resolute dashboard` again for a new link.
```

With the dashboard open to the home network it prints two links, the first for the browser on your own computer and the second for this machine:

```
DASHBOARD
  From this network:
https://<home address>:1776/#t=<launch token>
  On this machine:
http://127.0.0.1:1776/#t=<launch token>
  Listening           127.0.0.1:1776, <home address>:1776

CERTIFICATE
  SHA-256  3F:9A:...:7B
```

- Run over ssh, the first link names the address the ssh session reached the machine at (the server address in `SSH_CONNECTION`) when the daemon listens there, or else the home-network address the daemon found.
- Both links carry one launch token, so the first one opened is the one that works.
- When the dashboard is served with a certificate, it also prints the certificate's SHA-256 fingerprint to compare with the one the browser's own certificate details show.

#### Signing in

On first use, open the launch link printed by `resolute dashboard`, then select your user password. If the installation already has a password, use it as the user password. Every new open or refresh requires the password again, even when the browser's sign-in key proves it is an approved device. The token stays in memory only. No username is required.

A new browser or phone opens the dashboard address and shows a short code. Approve the code from an already signed-in dashboard in Settings > Devices, then enter the user password on the new device.

- There are no device PINs or device levels.
- Remove an approved device in Settings > Devices.
- Linux can also approve with `resolute devices approve <code>` or remove with `resolute devices revoke <id>`.

A field that asks for the user password to approve one action (a destructive call, a project move or accept, a device, a backup, a provider key or a stored secret) asks the browser not to fill a saved password, so the password is typed for the action on screen. A browser or password manager may still offer one; type it deliberately for the action shown.

The user password also enables and restores backups, including on a new machine, and lifts lockdown with `resolute devices lift` or the dashboard's Lift action.

- Changing it rewraps every registered backup folder key.
- Changing the password with `resolute setup credentials` requires the current password.
- A forgotten password or active sign-in hold can be reset only by effective uid 0, using `sudo resolute setup credentials` with a TTY on stdin. The dashboard prints it with the installation's data home in `RESOLUTE_HOME`, and with the binary's full path when sudo does not search its folder, such as `sudo RESOLUTE_HOME=/home/<you>/.resolute /home/<you>/.local/bin/resolute setup credentials`.
- Session tools cannot reset it or mint launch links with `resolute dashboard`.

Checking a project folder or starting a session requires an approved unlocked dashboard. The daemon checks whether the folder may be used before trying to write a temporary probe there; a refused folder receives no probe.

#### Display settings

Resolute's own notices in the conversation appear as collapsed bars labeled Resolute. Open a bar to read its full text; permission questions still need your answer.

`display.follow_the_latest` sets whether the dashboard follows the latest conversation output. It accepts true or false. It defaults to true. Only you may set it; a project cannot.

`display.chat_font` sets the dashboard chat font, using a listed font name or a CSS font family. It is a string. It has no declared default. Without a configured value, the shipped stylesheet starts with Arial and its fallback fonts. The schema does not restrict font names; the browser decides which fonts it can draw. Only you may set it; a project cannot.

`display.chat_size` sets the dashboard chat text size when its value names a supported size. It is a string. It has no declared default. The shipped stylesheet uses 16 pixels when no size is selected. Small, Medium, Large and Extra large select 14, 16, 18 and 20 pixels. Dashboard settings refuse other names; an unrecognized value read from a file does not select a size. Only you may set it; a project cannot.

`display.color` sets the dashboard's color: blue, orange, green, red, tan or yellow. It has no declared default; the dashboard uses blue when none is set. The color draws the chat box's thin outline and its faint glow (a little stronger while you type in it), the circle of stars beside Resolute at the top of the sidebar, and the sidebar's edge glow. Settings > General offers the same six choices. Only you may set it; a project cannot.

#### Address and port

`resolute dashboard` asks the running daemon rather than reading the configuration, because the two can disagree.

- Without `dashboard.port`, the daemon prefers port 1776. If something else holds it, the daemon climbs to 1800 and then takes whatever the kernel offers, so the address you need is the one the listener bound. It prints and logs the chosen address without rewriting your configuration.
- An explicit `dashboard.port` binds only that port.
- With the home-network bind, if that port is busy only on the home address, the dashboard keeps serving loopback on the same port. The daemon log and `daemon status` warnings name the failed home-address bind. The daemon retries that address every two seconds while the loopback listener lives; free the port there and network access returns without a restart when the retry succeeds. The warning clears when the home-address listener is serving.
- If the first listener cannot bind, the dashboard refuses and names the port.
- Changing `dashboard.port` requires a daemon restart.
- Set `dashboard.port = 0` to request a port selected by the kernel.

#### Restarts

A restart never moves the dashboard by itself. An automatic restart after a saved setting, an update restart and `resolute daemon restart` keep the listening socket open across the restart:

- Under the systemd unit `resolute setup systemd` writes, the socket waits in the unit's file descriptor store.
- A daemon started in a terminal hands it to the daemon it starts.

No other program can take the port in between, so an open page reconnects to the same daemon.

Where the socket cannot be carried, the restarted daemon binds exactly the address and port it held. That happens on a restart from the terminal or an update without the unit, and with a unit an older release wrote, until `resolute setup systemd` rewrites it. `resolute doctor` shows such a unit yellow under Dashboard across restarts.

- If that port is taken, the dashboard stays off, and the daemon log and `resolute dashboard` say which port, why, and what to do: free it (inspect it with `ss -ltnp`) and run `resolute daemon restart` again, or set `dashboard.port`. The port stays held for each later restart until one binds it.
- If the restarted dashboard fails to start for another reason (its certificate, for one), the daemon keeps holding the port without answering on it, so a page waits there instead of reaching another program. The daemon log and `resolute dashboard` say why.

A saved `dashboard.port` or `dashboard.bind` moves the dashboard on purpose; a moved bind keeps the port it had. `resolute daemon restart` with no daemon running starts one the way `resolute daemon start` does.

#### Page identity

A page checks that it is still talking to the same Resolute.

- The daemon holds an identity key (`dashboard-identity.key` in its data folder; a backup never carries it) and signs its answer to each sign-in for the address the page reached.
- Where the daemon signs for the address it prints, the launch link carries the key's public half after the token (`#t=<launch token>&k=<daemon key>`), and the page keeps that key.
- After a restart the page first asks for a signed answer, and sends no token, link or device secret until the answer is signed by the key it keeps.
- An answer signed by another key, or not signed, is refused as not this machine. The page asks for no password and forgets nothing, and it tries again by itself while Resolute restarts.
- If the key was replaced on purpose (a new install on the same address), open a fresh link from `resolute dashboard`: the key it carries replaces the kept one.
- An address the daemon does not sign for (a typed `localhost`, or a proxy that is not declared with `dashboard.behind_a_proxy`) prints a link with no key. A page there signs in at first use and, after a restart, says to reload it or open the address `resolute dashboard` prints.

A page signing in or opening a launch link receives the daemon's current warnings immediately, including a warning that free disk space is below the configured floor. It does not have to wait for the warning to change again.

#### Host and Origin checks

Only requests whose `Host` names an address the daemon was configured to serve are answered. Every POST to an `/api/` route and every WebSocket upgrade must carry an admitted `Origin`.

- A loopback Origin must use the scheme the request arrived over, `http://` on plain HTTP and `https://` over HTTPS, and the same port this listener actually holds. An omitted port means 80, or 443 over HTTPS.
- The `Host` header does not count here, because a client that passes a request on sets both headers itself.
- Over HTTPS any Origin must use `https://`.
- Loopback aliases such as `localhost` and `127.0.0.1` may differ when the port is the listener's.
- An ssh tunnel must forward the same port the printed link names.
- Any Origin supplied on another request is checked as well.
- A missing required Origin or a foreign Origin is refused with 403.

Open the exact dashboard address the daemon printed; adding a name to `served_as` does not permit a different loopback port or scheme. That is what stops a page you visit from pointing a name it controls at your machine and driving the dashboard with your session.

#### Permission questions on the page

**A permission question shows all of what it asks about.** The terminal, the page and a chat show the whole command, path or address, wrapped onto as many lines as it needs, never cut. Control, direction and look-alike characters are marked so they cannot pass for something else. In a chat the command is fenced so a line in it cannot pass for the product's own words.

**A permission request reaches the page and is answered there.** Answering one for a session that is not on screen opens that session first. For a session the daemon is running, a call that needs your say-so is put to the page with the same lines a terminal prints. Nothing runs until you answer, and the answer is checked by the daemon rather than by the page.

- An ordinary call is answered with allow once, allow for this session, or deny.
- A question about a folder outside the project is answered with this call, this session or always.
- A command that cannot be undone is answered once or not at all and keeps its type-back phrase.
- Disk wipe, root deletion and user-account deletion instead require re-entering the user password after reviewing the exact command.
- A terminal attached to the session is asked the same question, and the first answer from either is the one taken.

**In a chat.** A session a Telegram, Discord or Slack message started asks in that conversation, with Approve once and Deny. Only an allowed chat can answer.

- A grant for the rest of the session requires an unlocked approved dashboard or a local terminal; it cannot be given in a chat.
- A command that cannot be undone can only be denied there, and so can a call too long to show whole in a chat message (a Write of more than about 1,800 characters, for one). Approve those at a terminal or on the page.

**A question waits until it is answered**, there, at a terminal or on the dashboard, however long that takes.

- With `limits.question_timeout_minutes` set, one nobody answers in that many minutes is withdrawn, the call does not run, and the conversation is told.
- A question outlasts the turn's own time: the time spent waiting is not charged to the turn, so an operator who steps away loses nothing. `limits.question_timeout_minutes` is the only bound on how long a parent session's question waits.
- A sub-agent's permission question waits until answered even when that setting is on; ending the child withdraws it.
- When a call waited a minute or more for your answer, the agent is told so with the call's result, in `permission_wait`: how long it waited and where it was answered (on the terminal, on the dashboard or by a device), or that nobody answered before the question timed out. So the agent knows what held it and does not guess.

A question the daemon withdraws leaves the page, so no button answers a call that is not waiting any more.

**Sub-agent questions.** A sub-agent's question is drawn in its parent's conversation, named by the sub-agent's task, and answered there; Open sub-agent opens its own page. A terminal attached to the parent is given the command instead, `resolute session approve <child> <yes|no|session|always|folder> --call <question_id>` with the question id it prints.

- For a named folder question, `yes` grants that folder for this call, `session` keeps it for this session, and `always` saves it in the user configuration. `always` is refused for other questions.
- `folder` keeps the offered folder scope for this session.

A tool that was running when the daemon stopped is shown with its outcome unknown, not as still working.

**A permission question with no attached person able to approve it is shown to the next window that opens.** Resolute sends no notification for it.

- A dashboard page, a paired device's page, or a terminal attaching to any session is shown every permission question waiting in a session with no attached person able to approve it.
- On a page, it appears above the session with its answers, and answering opens that session first.
- A terminal prints it with the `resolute session approve <session> <yes|no|always|folder> --call <question_id>` command that answers it. Each question has its own id, which is not the model's tool call id.
- A paired device is shown only the questions it would be asked, except in a session its page has open: a page watching a session, if it can answer (still approved, and not held off by a lockdown), is asked every question that session and its sub-agents ask.

#### Opening the dashboard to the home network

The dashboard binds loopback, and nothing else, until you say otherwise. `bind` under `[dashboard]` takes the address to listen on, or `home`:

```toml
[dashboard]
bind = "home"
```

**`home` opens the dashboard to your home network.** At every start the daemon looks for the interface that carries the machine's IPv4 default route through a gateway. It takes that interface's address when it is a private one (10.x, 172.16 to 172.31, 192.168.x), and listens there as well as on loopback, at one port.

- A point-to-point interface (a VPN or PPP link, whatever its name) is never taken, and neither is an interface whose name starts with `lo`, `docker`, `br-`, `veth`, `virbr`, `tailscale`, `wg` or another tunnel or container prefix.
- The loopback listener keeps its own connection budget, so a home network that holds every connection the home listener takes still leaves the page on this machine and an ssh tunnel to it working.
- The `Host` header may then name that address, a loopback host, the machine's hostname or `<hostname>.local`, and nothing else unless `served_as` adds it.
- A changed address is written to the daemon log, and `resolute dashboard` names the new one.
- When no address is found, the dashboard listens on loopback only. The daemon log, `resolute dashboard` and `resolute doctor` (Dashboard home address) say why and what to set: `resolute config set dashboard.bind <address>` and `resolute daemon restart`, or `127.0.0.1` to keep it on the machine.

**What setup asks.** `resolute setup` asks "Open the dashboard to your home network?". Enter answers yes when the session came over ssh (`SSH_CONNECTION` or `SSH_TTY` set) and has no display (`DISPLAY` and `WAYLAND_DISPLAY` unset), and no otherwise. `resolute setup dashboard` asks again. Yes writes `home` and no writes `127.0.0.1`. With no, setup says where the link comes from: `Link: resolute dashboard`, which prints the launch link that opens the dashboard on this machine.

**On a public cloud** Enter answers no, and setup says which provider it saw. There the home network is the provider's network, shared with machines that are not yours; y still opens it. Setup recognizes a public cloud by:

- cloud-init's own answer (the `platform` or `cloud_name` under `v1` in `/run/cloud-init/instance-data.json`, or `/run/cloud-init/cloud-id`) naming one such as aws, gce, azure, oracle, openstack, digitalocean or hetzner;
- or firmware strings under `/sys/class/dmi/id/` such as "Amazon EC2" or "Google Compute Engine".

cloud-init being installed, a None, NoCloud or ConfigDrive datasource, and a virtual machine's own vendor (QEMU, KVM, Xen, VirtualBox, VMware) do not count.

**The firewall.** Setup and `resolute doctor` (Dashboard firewall) read, without root, whether an active ufw, firewalld or nftables rule set would drop the dashboard port. They say so, or that they could not tell, and name the one command that opens it, such as `sudo ufw allow 1776/tcp`. Neither changes the firewall.

An explicit address, or `0.0.0.0`, keeps its own meaning:

```toml
[dashboard]
bind = "0.0.0.0"
served_as = "desk.example"
```

**HTTP and HTTPS.** On loopback the server speaks plain HTTP, and the traffic never reaches an interface. On any other address it speaks HTTPS, with a certificate this machine makes for itself; [The dashboard over HTTPS](#the-dashboard-over-https) says how that works and what the browser says the first time. Either way, the launch token gates every request that reaches a session. The page's own files are served to anything the `Host` check admits, and they are the same files this repository ships. The daemon writes what it is exposing to its log at startup.

#### Proxies and tunnels

A page is treated as opened on this machine only when it reaches the daemon directly from a loopback address with no forwarding header (`X-Forwarded-For`, `Forwarded`, `Via`, `X-Real-IP` and the like).

- A proxy or tunnel on this machine or on its home network that forwards without such a header looks like a browser there, so every browser behind it counts as home: declare it.
- A request from another address on the home network that names the dashboard by a loopback address (`localhost`, `127.0.0.1`) is treated as one from away, since only a forwarder sends that.
- A tunnel you open for yourself with `ssh -L` is you on the machine and needs no declaring. Declare a proxy or tunnel that carries anyone else's browser:

```toml
[dashboard]
behind_a_proxy = true
```

Then every page is classified as away for lockdown. An approved browser still has full access after entering the user password; there are no device levels. A lockdown suspends away operational requests until the operator lifts it with the user password.

#### Connections and addresses

The dashboard takes at most 128 connections at once.

- One network address (an IPv6 address counted with the rest of its /64) holds at most 16 of them.
- 8 are kept for pages on this machine.
- A connection that sends nothing for 3 seconds gives its place back.

Behind a proxy or TLS front on this machine every browser arrives from loopback, so the per-address share and the kept places do not apply there: the proxy must limit how many connections one client opens through it.

**A token works only from its own address.** A page's token, and the spare launch link its page is given, are accepted only from the address the page signed in from. A token or link replayed from another address is refused and opens nothing; the page there signs in again with a new link or, for a paired device, its own key.

- Away from home an address can be shared by everyone on the same network (a coffee shop, a carrier, a VPN exit), so this binding does not stand in for HTTPS there.
- A page whose own address changes (moving between networks, IPv4 to IPv6) is refused the same way and signs in again.
- Here "address" means the TCP peer IP seen by the daemon, never a client address claimed by a forwarding header. Behind a proxy, several browsers may therefore share the proxy's address. The binding does not authenticate those browsers separately and does not replace HTTPS or the proxy's access controls.
- After the daemon sees a different peer IP, sign in again with a fresh launch link or the paired device's key.

**Host names.** With a specific address bound, the `Host` header may name that address or a loopback host. With `0.0.0.0` or `::` the daemon cannot know which interface a browser arrives at, so only loopback hosts are admitted automatically. Set `dashboard.served_as` to the exact additional names or address literals you use, comma separated. A wildcard bind does not authorize arbitrary Host values.

**Origin ports.**

- An `Origin` that names an address (a loopback host, or a numeric address when `dashboard.behind_a_proxy` is not set) must name the port this listener holds, whatever the `Host` header says.
- An `Origin` that names a host by its name, and any `Origin` behind a declared proxy, must name the same port as the `Host` header.
- Either way, another service on another port of this machine, HTTPS or not, is not the dashboard. A page whose Origin names a port this listener does not hold is refused with that reason, which is what a page sends when something else answered at its address and passed the request on.
- An `Origin` that names a loopback host must be this listener's own address and port over the scheme the request used. A page served from another port on this machine is not the dashboard.

**A TLS front on this machine** is reached by its `served_as` name, with the `Host` header the browser sent passed through, port included: `proxy_set_header Host $http_host;` for nginx (`$host` drops the port), `ProxyPreserveHost On` for Apache. A front that sends its upstream's address as the Host instead is refused with that advice.

Malformed authorities and multiple Host values are refused. A request whose `Content-Length` is not a number is refused with 400, saying where it ends cannot be read; this holds for the page and for the Telegram webhook receiver.

Turn the dashboard off with `enabled = false` under `[dashboard]`.

### The dashboard over HTTPS

When the dashboard listens on anything other than loopback, it speaks HTTPS on the same port. The first time it needs one, the daemon makes a certificate for this machine (ECDSA P-256, valid for ten years). It names:

- `localhost`, `127.0.0.1` and `::1`;
- the addresses the listener answers on;
- the names in `dashboard.served_as`;
- the machine's hostname, and the hostname with `.local`.

The certificate is `dashboard-certificate.der` in the data directory, and its private key is `dashboard-key.der` beside it, mode 0600.

- The daemon refuses a key another account owns or can read, and says to run `chmod 600` on it or to remove both files so it makes a new pair.
- The key stays on this machine: no backup and no export carries it, `--with-secrets` included, and a restored machine makes its own.

**Checking the fingerprint.** Nothing but its fingerprint vouches for the certificate, so the browser warns the first time it opens the page. `resolute dashboard` prints the fingerprint:

```
DASHBOARD
  From this network:
https://<home address>:1776/#t=<launch token>
  On this machine:
http://127.0.0.1:1776/#t=<launch token>
  Listening           127.0.0.1:1776, <home address>:1776

CERTIFICATE
  SHA-256  3F:9A:...:7B
```

Open the certificate details from the browser's warning and compare its SHA-256 fingerprint with that line before going on. If they differ, something between the browser and this machine is answering in its place. `resolute doctor` prints the same fingerprint. The pairing page shows it too, but a page cannot vouch for itself: whatever answers in the machine's place can pass the machine's own number along unchanged. The comparison that counts is always the browser's own certificate details against what `resolute dashboard` or `resolute doctor` prints on the machine itself.

**When a new certificate is made.** The certificate is made again only when a name or address it must carry is missing (the machine moved to another address, say) or it fails to verify. Each new one makes browsers warn again, so the daemon log and the next `resolute dashboard` say so and why.

- Under `0.0.0.0` or an IPv4 address, the addresses it must carry are IPv4 only.
- Under `::`, an IPv6 temporary (privacy) or deprecated address is never one of them, so the daily rotation of those addresses does not make a new certificate.
- A new certificate also names every address the old one named that the machine still holds.

**Plain HTTP.** A plain `http://` request that reaches the HTTPS port from another machine is answered with a redirect to the `https://` address and nothing else: the redirect carries no token. A page token such a request carried crossed the network in clear text, so the daemon revokes it and its log says so without printing it; the page that held it signs in again at the https address.

These stay plain HTTP, and the browser treats the loopback ones as secure already:

- a page opened on this machine itself (from a loopback address to a loopback address, as through `ssh -L` to a dashboard bound to `0.0.0.0`);
- the loopback listener a `home` bind keeps;
- the dashboard bound to loopback;
- a request arriving over a Tailscale, WireGuard or ZeroTier interface from that tunnel's own range, which the tunnel encrypts (the hardware device door relies on it).

`dashboard.tls` sets when the dashboard speaks HTTPS. It accepts `auto`, `on` or `off`. It defaults to `auto`: HTTPS whenever the dashboard listens beyond loopback. `on` speaks HTTPS on loopback too, while a page on this machine may still use plain HTTP. `off` with a non-loopback `bind` is refused at start unless `dashboard.plain_http_on_the_network` is also set. Only you may set it; a project cannot.

`dashboard.plain_http_on_the_network` is your consent to plain HTTP on the network. It accepts true or false. It defaults to false. With `tls = "off"` and a non-loopback `bind`, setting it true serves plain HTTP there: the launch link, the user password and every API key typed on the page cross the network in clear text. The daemon log repeats that at every start and `resolute doctor` shows the Dashboard HTTPS row yellow. Only you may set it; a project cannot.

```toml
[dashboard]
bind = "192.168.1.20"
tls = "off"
plain_http_on_the_network = true
```

### A launch link opens one page once

A launch link is the `#t=` fragment of the address `resolute dashboard` prints, and each run of that command prints a new one.

- The page trades it for a token it holds in memory and takes the link out of the address bar, so it is not left in browser history.
- The daemon refuses the same link a second time, so a used link left in a shell history or a log opens nothing.
- One that was never opened still opens the page once, for whoever opens it first, within ten minutes of being printed. After that it opens nothing.
- A refused link is told why: already used (opened again, or in another tab, browser or address), lapsed, pushed out by newer links, or unknown to this daemon (printed before it last started, or changed when it was copied).
- A reload arrives without a link. A browser that supplied its sign-in public key with the launch exchange is kept as an approved device and uses that key on reload.

While no user password exists, that browser is paired only in the step that selects the password, and no code is approved, here or with `resolute devices approve`, until a password exists: every approved device has full access. Its token is provisional until the user password is entered. Every open or refresh asks again. The password is selected in the dashboard on first use; an existing password verifier is adopted as the user password.

#### Approving devices

A new browser or phone opens the dashboard address, shows a short code, and waits for Approve on an already signed-in dashboard in Settings > Devices. Approval alone does not unlock it: it then asks for the user password.

- The unlock belongs to the open page: a reload asks again.
- Changing the user password locks every open page, the one that changed it included, until the new password is entered.
- Every approved device has full access. There are no device levels or PINs.
- Settings lists approved devices with Remove. `resolute devices approve <code>` and `resolute devices revoke <id>` provide the Linux alternatives.
- A device unused for thirty days stops being approved.

Sign-in keys sign a fresh nonce bound to the device and page origin. Completed sign-ins cannot be replayed. Supported browsers keep a non-extractable key in their own key store; other browsers use site storage. Neither mechanism replaces the user password on open or refresh. Tokens remain in memory only. Plain HTTP can expose passwords and page contents; use HTTPS away from the machine.

Three wrong password entries from one paired device or launch link lock that one's sign-in for thirty minutes, ten from all of them lock every page, and the page counts down the remaining time. Only `sudo resolute setup credentials` on Linux resets it early, as the dashboard prints it: with the installation's data home in `RESOLUTE_HOME`, and with the binary's full path when sudo does not search its folder, such as `sudo RESOLUTE_HOME=/home/<you>/.resolute /home/<you>/.local/bin/resolute setup credentials`. That command rewraps registered backup folder keys before the new password takes effect; reconnect every registered backup drive first.

A permission question goes to the device holding the session and the local terminal.

- `resolute devices home <id>` selects an approved home device for unattended-session questions; the command without an id clears it.
- Disk wipe, root deletion and user-account deletion questions show the exact command and require re-entering the user password.
- Other type-back questions retain the confirmation phrase.
- High-security home devices ask ordinary Allow/Deny.

`resolute devices list` lists approved browsers and phones. Device changes are appended to `device_record.jsonl` in the data root; the record names the device, action and outcome. Each append drops entries older than 90 days. Device actions are recorded, and removing a browser stops its requests and streams.

#### Lockdown

**Lockdown** is for a lost or stolen device: any approved device can set it from anywhere (the dashboard's devices request with the action `lockdown`, or the Lockdown button on a signed-in device). While it holds, every device away from home is suspended, the one that pressed it included, and so are connected network chat platforms.
- A Telegram, Discord or Slack chat counts as such a device: while the lockdown holds, a message there starts no work and an answer there approves nothing (Deny still works), and the chat is told why.
- An MCP client connected over SSE or a WebSocket counts as one too, whatever its token. When the lockdown starts it is told why and its connection is closed, as is one opened while the lockdown holds, and a call it was waiting on is not answered. Until its connection closes, its operational requests are refused, no question is put to it, and an answer it sends to one asked earlier is not taken. Protocol initialization and ping still answer, subject to the usual authentication and rate checks; a client on the machine's own socket or through stdio keeps working.
- The lockdown changes nothing on the list, and the list says while it holds. A suspended device keeps its pairing and signs in again once the lockdown is lifted.
- A page forgets its device's pairing only when the daemon says the device is unpaired, not when it is turned away for now (a lockdown, or a daemon that already holds as many pages as it serves).
- An unsuspended dashboard at home lifts it with the user password; the operator can also run `resolute devices lift` on Linux.

To reach Resolute away from the machine, use HTTPS on the dashboard address admitted by Host/Origin policy.

- A new device can ask for its pairing code from that address, and an already signed-in dashboard approves it.
- A lockdown refuses away pairing and sign-in until the operator deliberately lifts it with the user password.
- A private network tunnel can carry the dashboard without exposing its listener publicly.
- Changing hostname or port changes the browser's site storage, so use the same dashboard address for its sign-in key.
- If the certificate changes, compare its fingerprint with `resolute dashboard` on the machine.

#### Working in the page

**A page watching a session can still answer for it.** When a session is already attached elsewhere, a second page opens it watching. It cannot type into the conversation, change its modes or model, hand it to a device, reconnect its servers or give it a file: those controls are disabled, and the page names who holds control and offers Take control. It can still answer the session's permission questions, revoke its grants and send its conversation to a chat, so treat every open page as able to act for you.

**The light at the foot of the sidebar** reads Connected, Working while the open session's agent works, and Waiting for you while it waits on a permission, a question or a plan, the last two in yellow. Connecting and Disconnected mean the page has no connection to the daemon.

**Stop beside Send stops the turn, not the session.** While the agent works, Stop (or Esc in the composer) stops the running turn as Ctrl-C does in the terminal that started it: open questions are withdrawn, the turn's tools are stopped, and the session waits for the next message. Words the page had already shown of a stopped answer stay on the page as "Stopped mid-answer: …"; they are not in the session log. Stop session and Stop now in the session's menu end it.

**A message sent while the agent works is queued.** It shows at once as yours, marked Queued, and becomes the next turn's prompt; the mark goes when that turn takes it. A refused message stays in the composer with the reason.

**Lines you did not type are not shown as yours.** A note Resolute adds for the model, a canary report for one, shows once as Resolute's. A message from another agent is labeled with that agent's name. A wake prompt, an automation's or a parent session's prompt and a hook's note show as quiet system lines.

**The model menu in the composer** sets `starting_model` when no session is open, as `resolute models default <id>` and Default model on Settings > Providers do; [Choosing a model from the dashboard](#choosing-a-model-from-the-dashboard) describes adding a model and switching a session.

**A message sent with no session open starts one.** The session works in a folder of its own under `~/Resolute Sessions/`, named for the time it started; its history is kept with every other session's. New session opens a blank chat. If the daemon refuses the start, the page says why and keeps the text. A session in a project starts from Projects.

**Deploy sends the conversation to a chat.** The control below the composer lists every platform this build sends to, grayed out where no bot token is set. It posts the session's conversation to the channel or chat you name.

- When exactly one installed agent declares the platform's identity, Deploy also binds that chat to the session, so a reply there is answered by that agent and carries the same session on.
- Where none declares one, or where several do and a chat id cannot say which bot it went to, it sends the conversation anyway and says a reply will start a new one.

The same list names each paired device. Choosing one hands the session over: that device holds it from then on, so its questions go there (a laptop to a phone before a drive).

Bot tokens are credentials, so they are set in the dashboard's Configurations tab under Platforms, which writes them to `secrets.toml` at mode `600`.

### Output for scripts

`--json` makes a command print one JSON document instead of text.

- These read it: `sessions`, `usage`, `doctor`, `version`, `scoreboard`, `hooks`, `skills`, `mode`, `memory`, `agent`, `project`, `models`, `plugins`, `keys`, `team`, `task`, `prompt`, `list`, `config show`, `daemon status`, `mcp list`, `mcp status`, `canary list`, `grants show` and `grants list`.
- `run` and `resume` write their event stream instead.
- A subcommand of theirs that has nothing to print as JSON refuses the flag by name, and so does a command that does not read it. `resolute help <command>` says which it is.
- `mcp list` and `mcp status` print the document and still exit 1 when a server is not connected, as their text does.

`--quiet` makes a command that changes something print nothing once it has done it, and the exit code is the answer.

- These read it: `config set`, `config unset`, `cache clear`, `hooks on`, `hooks off`, `mcp add`, `mcp remove`, `grants revoke`, `kill`, `end` and `detach`.
- When one of them fails, everything it would have said is printed on standard error.
- A command whose output is the answer refuses the flag.

### Exit codes

Scripts can rely on these:

| Code | Meaning |
|---|---|
| 0 | Success |
| 1 | General error |
| 2 | Permission denied |
| 3 | Config error: parse, validation, or missing |
| 4 | Network error |
| 5 | Not found |
| 6 | Sandbox error |
| 7 | Budget exceeded |
| 8 | Cleanup needed |

A task that never reached a model exits 3, not 0.

Every code has a producer. Among them:

- A lookup that finds no session, model, agent, skill or automation exits 5.
- An agent refused a project exits 2.
- A missing configuration exits 3.
- An update check that cannot reach the release location exits 4.
- A plugin asked with `--confined` to install confined on a machine that cannot confine it exits 6.
- An agent not woken because it is over its budget exits 7.
- A task index that does not read as task records exits 8 until the line it names is repaired or removed and `resolute doctor --fix` rebuilds it.

This list is checked against the binary by `tests/exit_code_gate.rs`, so it cannot quietly stop being true.

## Models

```
resolute models list | add | show <id> | remove <id> | edit <id>
resolute models default [<id>]  which model sessions start on
resolute setup model            the wizard
```

`resolute models default <id>` sets `starting_model` in your configuration, the model a new session starts on.

- The model can be one in the model store or the one `[model]` describes. `[model]` itself is left as it is.
- `--model` still chooses another model for one run, and an agent that declares a model runs on its own.
- With no id, the command says which model sessions start on and why.
- If `starting_model` names a model this machine no longer has, the session says so when it starts and starts on `[model]` instead.

A model is described by a manifest. The manifest gives the backend adapter that serves the model, its context window, its sampling defaults, its license class and its **fallback chain**.

- A required field written as the wrong kind stops the model loading, and the error names the field.
- An optional field of the wrong kind, a context fraction that is not above 0 and at most 1, or a fallback entry that is not a model id is named in a warning and not used.

### Adding a model from the command line

`resolute models add --backend <provider> --id <server-model-id>` takes the same provider names as `model.backend` in configuration: openrouter, anthropic, openai, xai, google, zai, moonshot, deepseek, ollama, llamacpp, lmstudio, vllm, and custom. It also takes the name of any provider you configured as your own.

- The command writes the matching adapter into the manifest. Adapter names such as openai_compat are not provider names, and `--backend` refuses them.
- `--window 0` is refused, as `resolute models edit` refuses it: a window is a token count above zero.
- The ID is sent to the server exactly as entered. An ID with an empty, `.` or `..` segment is refused.
- Use `--config-key <key>` for a different named connection.
- Unknown flags are refused before a manifest is written, and a close spelling gets a suggested flag.

**Which connection a model uses.** The connection key defaults to the provider you selected, never the vendor prefix of the model ID. `resolute models add` says which address and which key setting the model will use.

- **A provider of your own** is added with `/model-config` in a session or on the dashboard's Providers tab, which take its address and any key it needs. `config set` refuses a key, and refuses a provider not yet added.
- **A provider Resolute knows**, such as OpenRouter, uses its own address when `[providers.<provider>]` names none. It uses that table's `api_key`. If the table has none, it uses the key `resolute setup` stored under `[model]`, but only when `model.backend` names the same provider and `model.base_url` is unset or is that provider's own address. A key you sent to another host is never sent to the provider's own.
- **An address you write under `[providers.<provider>]`** always wins, and only that table's key goes with it.
- An id `[model]` also names is reached through `[model]`, its address and its key, everywhere it is used: a session, a switch to it, a child a Spawn or a skill starts on it, a fallback to it and `resolute usage --balance`. Its manifest is kept, and `resolute models add` and `resolute models list` say who serves it.

**Ollama.** For an Ollama server with an OpenAI-compatible endpoint, configure `[providers.ollama]` with its `base_url`, then run `resolute models add --backend ollama --id <server-model-id> --name <name> --window <tokens>`. Run the resulting manifest with `resolute run --model <server-model-id> "Hello"`. When `resolute setup` offers Ollama, it lists the installed models with `ollama list`. If that does not answer within about ten seconds, setup stops waiting, says Ollama did not answer, and skips the model step rather than hanging.

### Model settings

`model.id` names the configured model used with your configured backend. It is a string. It has no declared default. Set it when you configure a model backend; a missing id refuses that connection. Only you may set it; a project cannot.

`model.api_key` supplies the credential for the connection configured under the model section. It is a string. It has no declared default. Use a secrets reference for the credential. Whether a credential is required depends on the endpoint. Only you may set it; a project cannot.

`model.base_url` sets the endpoint for the connection configured under the model section. It is a string. It has no declared default. Omitted or blank uses the provider catalog endpoint; a provider with no catalog endpoint requires one. Only you may set it; a project cannot.

`model.context_length` bounds the context window when the serving model matches your configured model id. It is a whole number with no declared default. It accepts 1 or more, and the runtime caps the window at 4294967295.
- The effective window is the smallest positive bound from this setting, the installed manifest and the server's runtime report.
- Resolute reads Ollama's loaded model window, llama-server's active window and vLLM's matching model limit at session start and at a model switch, child sessions included.
- It rechecks the window after the first response from each serving model in a session, a fallback included. A failed refresh keeps the previous bound.
- An unloaded Ollama model's architecture limit is only an upper bound and cannot raise the conservative 32768-token limit.
- Setup leaves an unmeasured llama-server window unknown. If no bound is known, Resolute assumes a conservative window and tells you once.
- See [When a request does not fit the model's window](#when-a-request-does-not-fit-the-models-window) before raising this value.
- Only you may set it; a project cannot.

A model manifest whose `[context] window` is 0 is refused: a window is a whole number from 1 to 4294967295. A provider catalog that lists a window of 0 is read as giving no window, so the window shows as unknown.

`model.temperature` sets the sampling temperature sent in a model request when the selected mode does not take precedence. It is a number with no declared default, and the schema sets no numeric bounds. A mode you explicitly chose supplies its temperature first. Otherwise your configured value takes precedence over the mode and the manifest. Only you may set it; a project cannot.

`model.max_tokens` sets the output token limit sent in a model request, ahead of the manifest value. It is a whole number with no declared default, and the schema accepts 1 or more. Use 1 through 4294967295: a larger value in the file cannot be converted into the request limit, and dashboard settings refuse it. Only you may set it; a project cannot.

`model.top_p` sets the nucleus sampling value sent in a model request, ahead of the manifest value. It is a number with no declared default. The schema sets no numeric bounds, so use values your endpoint supports. Only you may set it; a project cannot.

### Choosing a model from the dashboard

The model picker in the dashboard's chat input lists the models this machine has and switches the session you are in.

- **Settings > Providers** saves connections. Saving a connection does not select the default model. Add a served model there, or enter its id in that saved provider's Add by id field.
- **Settings > Models** lists configured models and sets Default model, the model sessions start on.

**Adding a model.** On Settings > Models, select any configured provider in Provider for adding models and enter its model id. This does what `resolute models add --backend <provider> --id <id>` does.
- As you type, the id field offers the ids in that provider's model list, read at the address and with the key the add will use. You can still type an id the list does not give.
- If the list cannot be read, the page says why and the add still works.
- The name and context window are read from the provider's model list. Where they cannot be read, the window is a placeholder. The page says so and gives the `resolute models edit <id> --window <tokens>` that sets it.
- A model with a name or window of your own is added with `resolute models add` on the machine.
- The license class is fixed when the model is added, as on the command line.
- Adding a model does not change the model sessions start on. To start sessions on it, choose it as Default model, choose it in the chat input's menu while no session is open, or run `resolute models default <id>`.
- The page does not repeat the command-line note that `resolute models add` prints.

**Switching** needs the page to hold interactive control of the session, as it must to type into it.
- A page that only watches shows the picker disabled. A switch that reaches the daemon anyway is refused, naming which client holds control and how to take it over.
- A switch does what typing `/model <id>` does: the session's next model request goes to the model you chose, and the session log records a `model_change` event naming both models, both license classes and who switched.
- The picker names a model by its exact id and never picks one from part of a name.
- A session reads the models it can serve when it starts, so a model added while it runs is refused for that session. A session started or resumed after the add can serve it.
- A session in the middle of a turn takes the switch when the turn ends, and the picker says so. The switch is checked again when it lands, so a removed device does not switch the model, and a lockdown raised before it lands drops a switch queued by a page away from home. A page on the machine or the home network still switches.
- A page sets only a model's id. The connection a model uses and its license class are not set from a page.

### Checking an address

Check, on Settings > Providers, asks the daemon to fetch the model list from the address you enter and says whether it answered.

1. Unlock the dashboard with your user password.
2. Enter the address and, if needed, a key.
3. Press Check.

Save connection saves the provider's address and key without changing the default model. Its served models are offered right after, to add. Every approved signed-in browser can do this; no device level or second password is needed.

If the page cannot unlock, the operator opens a new launch link with `resolute dashboard` and enters the current user password before checking the provider.

A check sends only the key typed beside it, and only to the address checked. It never adds a key you stored.

### Fallback

A model's manifest may declare an ordered list of models to try when it fails:

```toml
[fallback]
chain = ["vendor/model-v1", "vendor/model-v2"]
retry_before_fallback = true
max_retries = 3
```

A model with no `[fallback]` section has no chain. There is no implicit fallback to anything.

**Context windows.** Each fallback is checked against its own effective context window before any request is sent.
- The context display changes to that window when the fallback is selected.
- If its window is unknown, the conservative assumption is named once for that serving model, even when the first model's window was known.
- When older turns must be summarized, the model currently serving the request receives the summary request within its own window.
- Protected instructions and the latest owner message remain whole, and a request that still cannot fit is not sent. See [When a request does not fit the model's window](#when-a-request-does-not-fit-the-models-window).

**What happens on a failure** depends on what failed.
- **Rate limit.** A rate limit retries the same model up to three times, then falls back. A rate-limit answer is shown with the provider's own reason, such as a daily free-tier cap, beside any retry delay.
- **HTTP 402** means the provider would not bill the call (out of credit). It is not retried as an invalid request and may fall back. `resolute usage --balance` reads OpenRouter's balance.
- **A route that cannot take tool calls** (for example OpenRouter's "No endpoints found that support tool use") is reported as such, with the provider's words, and falls back rather than blaming the address.
- **HTTP 408, 500, 502, 503 and 504** also allow three retries.
- **Retry delay.** These failures wait ten seconds between retries unless a valid `Retry-After` header supplies seconds or an HTTP date. An overloaded model and other server errors can honor that header.
- **HTTP 501 and 505** mean the server cannot serve this call at all. They are not retried and fall back at once.
- **HTTP 413** retries only when the `Retry-After` header explicitly supplies a delay.
- **Overloaded model.** An overloaded model gets one two-second retry, with `Retry-After` taking precedence.
- **Bad responses.** A response with the wrong content type, malformed protocol data or no protocol frames is terminal. An interrupted stream that already started can retry.
- **Other client errors** are terminal, except model-specific failures. A 404, or a 403 whose answer names the model, falls back immediately. So does a 429 whose answer says the account's quota is spent, which waiting will not change.
- **Auth errors.** Any other 403 is an auth error. **An auth error never falls back.** A bad key is a configuration problem, and silently trying four more models would hide it.
- **Content filter.** A reply the provider's content filter stopped before the model said anything is a refusal. With a chain it falls back at once. When a second model in a row refuses, the turn stops with "Multiple models refused this request" and the models tried. A filtered reply that already said something is kept, with a notice that it may be incomplete; without a chain the turn ends on that notice.

**Retry settings.**
- **`max_retries` is a ceiling on those numbers, not a target.** Set it to `1` and the rate limit gets one retry instead of three. The overloaded model's single retry is already under the ceiling and does not change.
- **`retry_before_fallback = false` goes straight to the next model** without retrying the one that failed.
- Neither setting turns an error that never falls back into one that does.
- Both belong to the model the turn started on. The chain is that model's, so its settings govern the whole of it.
- `model_max_retries` in your config is your own ceiling over every model. It only ever tightens what a manifest asked for; a model that declared fewer retries keeps its own number.

**Timeouts.** Without a configured `model_timeout_sec`, a model attempt keeps waiting. After 60 seconds the waiting screen shows a notice, and the answer is still accepted.
- Setting `model_timeout_sec` caps each HTTP model attempt, including connection setup and the entire response body. Receiving more bytes does not reset it.
- A retry uses half that duration, rounded down to seconds, with a one-second minimum.
- It is not a cap on an agentic turn that holds several model calls, tools, retry delays or fallback models. `model_max_retries` is a retry ceiling, not an elapsed-time limit.
- An attempt that runs out of time is written to the session log as an `error` event from the model, marked recoverable, with the model and the attempt number. This tells a slow provider apart from a refusal.

**What a fallback prints.** A switch prints `Model fallback: <from> <reason>. Switching to <to>.` A rate limit instead prints `Rate limit persisted on <from>. Falling back to <to>.`, because its reason is that the limit persisted: after the retries, or at once when retries are off or the provider asks for a longer wait than the ceiling. Either way it writes a `model_fallback` event.

If the whole chain fails, the session ends in `failed`. The log records each model the chain tried with its reason, and with its HTTP status when the provider answered with one. A timeout or a refused connection has none.

### License classes

Every model carries a license class: `own`, `permissive-reviewed`, `restricted` or `proprietary`. The class is recorded on each turn in your session log, so the log says which license the serving model carried.

- A model Resolute does not recognize from a hosted provider defaults to `proprietary`, the most restrictive class.
- A model added from a self-hosted server (Ollama, llama.cpp, LM Studio, vLLM) defaults to `own`.
- Override the default with `resolute models add --backend <provider> --id <id> --license-class <class>`, which takes any of the four.

Every model event a session writes (each model turn, retry, fallback and switch) carries the serving model and its class. Those lines say which license served them without reading back to the last switch; other events do not carry them. Switching models mid-session with `/model` or the dashboard's model picker also writes a `model_change` event, naming both classes and who switched. Nothing acts on any of it: it is a record, not a gate.

## Configuration

Configuration is layered TOML. Later layers win, with the exceptions below. A project may only tighten your call, time, child-session and model-retry limits. A project may change `default_mode` only when activating its choice and deactivating yours both need no Admin authority (see each key):

```
/etc/resolute/config.toml     system
~/.resolute/config.toml       user
~/.resolute/mail.json         your contact address (operator.email), read as part of your own layer
./.resolute/config.toml       project
```

`mail.json` holds only `operator.email`, written there by the settings page and by `resolute config set`. Any other field in it refuses the configuration.

### Saving settings from the dashboard

- **Save** writes only the fields you edited.
- **Provider endpoints and credentials** are saved under that provider without selecting it.
- **Save connection** saves the provider's address and key without changing the default model. Add or choose a model on Settings > Models; the provider's served models are offered right after the save. What Save connection says, including where the key was stored, stays on the page until you act again.
- **Changes made elsewhere** are still read in: a change from another page, from the command line or by editing the file, even one made just before the page's own write. That write is then not taken as the page's own, and the page reads its settings again.
- **An invalid endpoint** is refused beside its field before it is written.
- **The footer** tracks values still to be saved, including a failed field, rather than whether a field was ever typed in.
- **A save can keep valid edits** while it reports other fields as refused. An untouched field is not part of that save.

### Upper bounds on counts

- Use each key's stated lower bound and at most 4294967295 for `tool_budgets.*`, `context_management.force_prune_turns`, `context_management.pin_threshold` and `context_management.retrieval_budget`.
- The largest configured `max_tool_calls_per_turn` is 4294967294. Leave it unset, or use `unlimited_per_turn`, for no per-turn cap.
- A larger configured tool or context count is refused, with its key and largest allowed value, before it is used.
- `context_management.pin_budget` must fit an index on the target machine.
- For `governance.wake_rate` and the four `mcp` sampling and subscription limits, use each key's stated lower bound and at most 4294967295. A larger value does not keep the limit you supplied.

### Who you are and who the agent is

`operator.name` is your name; every session tells the agent this is what you are called. It is a string. It has no declared default. Dashboard settings accept at most 256 characters. Only you may set it; a project cannot.

`operator.agent_name` is the agent's own name; every session tells the agent this is its name. A session already running is told at its next prompt when this or your name changes. It is a string. It has no declared default. Dashboard settings accept at most 256 characters. Only you may set it; a project cannot.

A nickname you want the agent to use is something you tell it in a chat. A configuration that holds `called` or `workspace` under `[operator]` warns that the key is unknown and reads nothing from it. `resolute config unset` removes such a key from the file.

`operator.email` records your contact address and tells the agent that you supplied an address. It is a string. It has no declared default. Dashboard settings require a single email address of at most 254 bytes. This setting does not send mail. Only you may set it; a project cannot.

Resolute has no email agent. A configuration holding an `[agent_email]` table is refused when it loads: nothing in it is read, and any passwords stored for it are not used. Remove the table with `resolute config unset agent_email`, remove the `agent_email_*` entries from `secrets.toml`, then run `resolute config check`.

### Where the stores are kept

Each `stores.*` key below is a string with no declared default, and only you may set it; a project cannot. They share these rules:

- A relative value in the file resolves under the data root, and `~/` expands to your home directory.
- For `stores.prompts`, `stores.notes`, `stores.automations`, `stores.schedule` and `stores.automation_results`, dashboard settings require an absolute or `~/` path under a writable directory.
- Omitted or blank uses the default folder named for each key.

`stores.prompts` sets the directory containing the prompt library database, library.db. Omitted or blank uses the prompts directory under the data root.

`stores.notes` sets the directory containing your notes. Omitted or blank uses the notes directory under the data root.

`stores.automations` sets the directory containing the automation database, automations.db. Omitted or blank uses the automations directory under the data root.

`stores.schedule` sets the directory containing the calendar database, schedule.db. Omitted or blank uses the schedule directory under the data root.

`stores.projects` sets the folder new projects are made in. Omitted or blank uses `~/Projects`.

`stores.automation_results` sets the directory containing saved automation results. Omitted or blank uses the results directory under the resolved automations directory.

A store these settings keep outside the data root is in no backup and no export. Each names the store and its folder, so copy that folder yourself. A store moved to another folder inside the data root is carried like the others.

### Limits on a session

**A session has no turn limit unless you give it one.** `max_turns` counts the model turns in the whole session, across every message you send it.
- A session that reaches it stops, with the partial work in its log. A new session starts with the limit again.
- `0` is unlimited.
- A project may lower your limit and never lift it, so its `max_turns = 0` is ignored when you set one.

**Nor does it have a limit of any other kind unless you set one.** There is no cap on the tool calls in a turn, no per-tool budget, and no time limit on a session, a spawned child or a woken agent. Each can be turned on:
- `max_tool_calls_per_turn`, which starts again at each model turn.
- `tool_budgets`.
- `--timeout` and `timeout_sec`.
- A child's `max_turns`.

A mode you choose may bring its own limits. A session that runs with nobody watching, detached or woken, gets no limit for that reason either: a model that keeps calling tools keeps the session running, and spending, until you stop it. Give unattended work a `max_turns`, a time limit or a canary when you want it to stop by itself.

Sessions you start yourself have no cost limit, including their spawned children. Named agents have daily and monthly cost budgets, shared across their sessions and children, and chat answered by the install's own agent has its own caps (`platforms.chat_daily_cost_limit` and `platforms.chat_monthly_cost_limit`). There is no session cost setting.

**A turn's time limit is wall-clock and reaches whatever the turn is waiting on.** `--timeout <seconds>` on `resolute run`, and `timeout_sec` for a spawned child, give a turn a time limit; a zero sets none. When it runs out, what the turn is waiting on stops and says so. That covers:
- the model's own reply, and a wait before retrying it;
- a summary the context manager asked the model for;
- a tool's process, and a search or walk of the tree;
- an MCP call, and a model call an MCP server asked for;
- a web request, a wait on a background job, and a call queued for a tool slot.

**A question put to you is not on the turn's clock.** The clock stops while it waits for your answer, however long that is, and the turn has its full time left when you answer. A sub-agent the turn waits on gets no more than the turn has left. Hooks keep their own `hook_timeout_secs`, so the hooks that run as a turn ends still run.

### What a project's layer may set

**A project's layer is the repository's word, not yours.** A project's own configuration arrives with the checkout. So the keys that decide what runs on your machine are read from the system and user layers only:
- the sandbox switch, and what Rebel Mode may override;
- hooks, MCP servers and relays, and plugins;
- the model and the credential a turn carries, providers and secrets;
- the egress allowlist, the dashboard's bind and redaction exemptions;
- standing grants, the shell allowlist and the tool surface;
- the daemon's own ceilings, and every other key the project-layer table marks as yours.

A project may still say how the work is done: the mode a session starts in, tool budgets, context management, and the limits on a run. The exceptions are `limits.hook_timeout_secs` and `[plugin_restart]`. Whether a hook that times out or is given up on lets the action through or stops it is yours to decide, so how long your hooks get and how often they are restarted stay yours. A project layer that sets one of the other keys is ignored and says so on your first screen, naming the key, the file and why.

**Two keys are read from the system layer alone:** `data_root`, where your data is written, and `file_permissions`, the mode files are created with. A value for either in your user layer is dropped with a warning.

`file_permissions` sets the mode data files are created with, as an octal string such as "0640"; it defaults to 0600; every data file follows it. `config.toml`, secrets, skill pins and trusted public keys, legacy device-level records, the agent runtime index, agent access overlays, plugin trust ledgers, the user password verifier (`admin_password.json`), paired-device hashes (`devices.json`), hardware device-key hashes (`device_keys.json`) and MCP server tokens stay owner-only (0600) whatever it says. Group read is accepted; group write and world bits are refused, and `resolute config check` names a refused value while files are made 0600 until it is changed. Secrets are written at 0600 whatever it says: `secrets.toml`, the Telegram webhook secret, backup keys and the user password verifier. A secrets file beside a project is not read at all.

**One daemon, one configuration file.** Every session runs in the daemon under the file the daemon reads. To run sessions under different settings, start a daemon on a file of your own with `resolute --config <file> daemon start`, or give them a home of their own with `RESOLUTE_HOME`. A `run` whose `--config` names another file than the running daemon reads is refused, naming both.

### Reading and changing settings

```
resolute config show           the merged result, with secrets as references
resolute config show --secrets which credentials resolved to a value
resolute config get <key>      one key, as the loader holds it
resolute config set <key> <v>  write it to the user layer, and say if a project's own value wins here
resolute config unset <key>    remove it from the user layer, and say what is in force here now
resolute config defaults       every key, its default, and what it will take
resolute config check          validate and offer to add missing keys
```

**`config set` says how to undo it.** It prints the value it replaced and an `Undo:` line to paste back.
- Values are quoted for the shell. Control characters use ANSI-C quoting, which needs Bash or Zsh.
- A value that starts with a dash follows `--`.
- `--config` with an absolute path is added when the file written is not the home configuration.
- A key that had no value gets `config unset`.
- An empty or blank value cannot be set back from the command line, because an empty value removes the key. The line names the file and the table to edit by hand instead.
- Credential values are never printed.

**`config defaults` is the whole list.** Every key the loader declares is on it, with the value used when you set nothing (`(no default)` where there is none) and what the key will take: the choices of an enumerated key, the bounds of a number, and where 0 means no limit. A key you do not set behaves as the list says, so the list is where to look before you write anything down.

An unknown enum value refuses configuration loading and `resolute config check`. The error names the key and typed value and lists every accepted choice. An omitted key still takes its declared default.

`resolute config check` also names what a file holds that no session will use, and does not call that file current:
- a `[hooks.custom]` entry that will not load;
- an `[mcp.servers]` block with nothing to start;
- a `[[mcp_relay]]` rule whose source or target is no configured server (`resolute mcp relay list` names it too);
- a `[[grants]]` row that grants nothing (no scope, an unreadable one, or a tool this build does not have);
- a `base_url` under `[model]` or `[providers]` that this build cannot call.

### Pairing a private chat

Private chat pairing gives the selected chat access to the agent and shared memory on this machine, and lets it approve the agent's actions one at a time.

**To pair.** In Settings > Configurations, choose Connect your own chat for Telegram, Discord or Slack, or use the attended `resolute setup platforms` step.
- Telegram shows a one-tap private-chat link. Discord and Slack show one line to copy and paste into a private message to the bot. Never type the random code.
- The Slack bot needs the `users:read` permission to identify the paired account.
- Keep the link or line private. It expires after ten minutes and can be used once. A code exposed in a group or forwarded message is void.
- Only a Discord direct-message channel of type 1 counts as private.
- Settings shows the paired username and display name and offers Unpair. The dashboard also names the account in an operator notice. Check that the account is yours.
- A new pairing replaces the platform's previous paired accounts unless Add another chat was chosen.
- Unpair revokes that account's memory and identity saves and its approvals of the agent's actions.

**After pairing,** tell the agent your name and answer preferences in that private chat. It asks for what is missing and saves through its normal memory tool.
- A memory write needing permission offers Save this? in the paired chat on Telegram, Slack or Discord, and only the paired operator can approve it. Identity changes have a separate heading explaining their effect on future sessions.
- In the paired private chat the agent also asks before each other action, and the paired account approves it once or denies it. This is `platforms.owner_chat_approvals`, on by default, which Settings > Configurations turns off.
- A chat cannot grant For this session. Waivers, catastrophic commands, calendar deletion and questions too long to show whole can only be denied there; approve those on the dashboard or at the terminal.
- Only the paired account can approve, rechecked at every press. Unpair, or turning chat approvals off, also closes the questions already asked there.
- An unpaired Discord direct message cannot approve; the operator approves from the dashboard.
- Group and unpaired chats cannot save memory or identity.

**A pairing record that cannot be read** stops chat replies until it is repaired. Settings then offers Reset pairing, which removes that platform's private chats from the allowed chats, keeps group chats, and sets the record aside.

### Telegram webhooks

`platforms.telegram.mode` selects long_polling or webhook; an unknown value is refused before a connection starts.

`platforms.telegram.webhook_allowed_ips` accepts source addresses or CIDR ranges; an explicitly empty list admits no deliveries. When it is omitted, the built-in Telegram and loopback ranges apply. Without a proxy, the source is the TCP peer.

`platforms.telegram.webhook_trusted_proxies` lists addresses or CIDR ranges of proxies you control; omitted or empty means no proxy is trusted.
- Only a peer in that list can supply `X-Forwarded-For`.
- Configure that proxy to append the actual client address, never to pass on an unverified client-supplied chain unchanged.
- The daemon walks the chain from the right, skips trusted proxies, and checks the first untrusted address against `webhook_allowed_ips`.
- Missing, malformed, duplicate or entirely trusted chains are refused for trusted peers.

### MCP server rate and the calendar

`mcp_server.rate_limit_global` limits requests per second across all MCP clients, with an initial burst of that size. It defaults to 50. Changing it changes the shared token bucket independently of `mcp_server.rate_limit_per_client`.

`schedule.reminder_delivery` selects dashboard, discord, telegram, or slack; an unknown destination type is refused.

`schedule.max_model_events` limits the stored events created by model calls across all sessions. It defaults to 1000 and accepts 1 through 100000.
- Creation at the limit is refused. Remove unneeded model-created events or raise this setting before retrying.
- Removing a model-created event frees its place.
- Events created from the operator's Schedule page or store API do not spend this budget, and their creation is uncapped.
- Restoring a store keeps its recorded model origins, and the limit applies to the next model creation.

**How the calendar reads events.**
- Calendar list results are restricted to the requested `from` and `to` window. Without those arguments, the list covers the next 31 days.
- Repeating events are included when an occurrence overlaps that window.
- The reminder tick queries only its window candidates and advances old series near the window before expanding them, so unrelated old one-off events are not reread for each tick or calendar view.
- New events may last at most 366 days. Longer events already stored keep their duration and remain listed in every calendar window they overlap.
- A reminder that came due while the daemon was down is raised when it starts again, if it came due within the last seven days. One older than that is not raised.
- A calendar event keeps the time zone of the window it was saved from. A repeating event stays at the same clock time in that zone when daylight saving time begins or ends: a daily 09:00 in Denver is 09:00 in Denver in November as in October.
- An event the agent saves with no zone keeps your time zone (`operator.time_zone`). One saved with no zone from anywhere else follows this machine's zone.

### Keys with a fixed set of values

`plugins.confinement.<name>` selects confined or unconfined for that plugin; misspellings are refused before loading.

`rebel.overrides.<name>` selects blocked, confirm, or allow for that pattern; misspellings never select a default posture.

`web.search.provider` selects none (automatic model-provider search, local SearXNG or DuckDuckGo), off (no web search: WebSearch refuses every query and nothing leaves the machine through it), tavily, exa, parallel, firecrawl, brave, or searxng; unknown providers are refused.

`display.theme` selects dark or light; an unknown choice is refused instead of discarding your selection.

`display.color` selects blue, orange, green, red, tan or yellow; an unknown choice is refused.

`display.code_theme` selects a bundled syntax highlighting theme; an unknown name is kept, code is drawn with the default, and a warning lists the installed names.

`scan.analyzers` selects names from the bundled analyzer list; an unknown name refuses loading and lists the accepted analyzers.

`update.mode` selects off, automatic, or prompted; an unknown choice is refused. Left unset, the daemon checks for no updates, and setup asks.

`operator.time_zone` is your time zone, by name, such as `America/Denver` (Settings, General, Time zone).
- Settings refuses a name that is not a time zone. One written into the file by hand is warned about, and this machine's zone is used.
- Unset, this machine's own zone is used, and the agent is told you have not chosen one.
- Every session tells the agent the zone and its current offset. A calendar time given without an offset or zone, an agent schedule and an automation are read in it, with daylight saving applied.
- A configuration from before named zones may still hold `operator.utc_offset`, a fixed offset such as `UTC+05:30`. It is used, and said not to follow daylight saving, until a named zone is saved, which removes it. Only an offset you wrote is used.
- Settings, General, Time zone shows that offset as "<offset> (old fixed offset)" until you choose a zone. Choosing This machine's time zone removes it too.
- If the zone is saved but the old offset cannot be removed, the page says so and shows the zone as saved.

`model.license_class` accepts own, permissive-reviewed, restricted, or proprietary; an unknown class is refused during loading.

`model.reasoning_effort` accepts low, medium, high, or max; an unknown choice is refused during loading. With an Anthropic model and no `max_tokens`, the output ceiling leaves 8192 tokens above the thinking budget and is at most 32,000; the budget is cut to fit under it. Set `max_tokens` for a model that allows more.

`daemon.log_level` accepts trace, debug, info, warn, or error; an unknown threshold is refused during loading.

`mcp.servers.<name>.trust_level` accepts full, trusted, read-only, or ask-each; an unknown level refuses the configuration instead of becoming full.

`mcp.servers.<name>.scope` accepts global or session; an unknown lifetime is refused during loading.

`mcp.servers.<name>.transport` accepts stdio, unix, sse, http, websocket, or ws; http names sse and ws names websocket.

`mcp.servers.<name>.env` accepts a table of names to string values; a value that is not a string refuses the configuration rather than dropping the variable.

`mcp_server.transports` accepts a list of transport names; every entry must be stdio, unix, sse, http, websocket, or ws.

`mcp_server.elicitation_trust_levels` accepts operator, monitor, and limited in a list; an unknown entry refuses loading.

`hooks.custom.<name>.scope` accepts global, project, skill, or agent; an unknown scope refuses loading. A hook in `[hooks.custom]` with scope skill or agent is not loaded, and on an event that guards, sessions refuse to start until it is fixed (see Hooks).

`hooks.custom.<name>.event` must name a firing position supported by this build; the refusal lists all accepted positions.

`hooks.custom.<name>.fail_open` accepts true or false and defaults to false; any other value leaves the hook unloaded. True lets what a hook guards go ahead when the hook does not answer (see Hooks).

### Paths the daemon writes

**A path the daemon writes is taken as relative to the data root** unless you give an absolute one or one that starts with `~/`. `daemon.socket_path`, `daemon.log_path`, `daemon.pid_path` and every directory under `[stores]` work this way, so where the daemon writes does not depend on the directory it was started from. The settings page asks for a full path for a store.
- Each key moves the file it names and nothing else. The data root is what `RESOLUTE_HOME` says, or `data_root` in the system layer, and moving the log does not move your sessions.
- The socket the daemon listens on is the socket every command connects to, the one `resolute doctor` looks for, and the one the generated systemd unit listens on.
- A change under `[stores]` reaches the page, the terminal and MCP clients on their next call without a daemon restart. The daemon's watch for edits made outside it moves to the new directories as well.

`daemon.socket_path` refuses an existing regular file or symbolic link during loading, and startup also refuses an occupied socket path.
- After a crash, verify that no daemon is using a stale socket before moving it aside.
- Shutdown removes only the socket inode created by that daemon.
- A socket path longer than the 107 bytes a Unix socket path may hold is refused at start, naming its length. Set `daemon.socket_path`, or `RESOLUTE_HOME`, to a shorter path.
- A socket path on a filesystem that cannot hold a Unix socket is refused too. Set `daemon.socket_path` to a path on a local filesystem.

`daemon.pid_path` accepts a file containing only a decimal PID and an optional final newline; other contents are refused. Shutdown removes only the PID file inode it acquired.

`daemon.log_path` accepts a Resolute ownership marker or a restricted regular file whose complete contents match the current daemon log format. This keeps logs usable after a backup or on filesystems without user extended attributes. Other files are refused before append or rotation. These checks run through `resolute config check` and at daemon startup. Use an unused path, or move an unrelated file aside after inspecting it.

### Using `--config`

`--config <path>` puts the file you name in place of the user layer.
- `get` and `show` still report the merge, and a project layer still wins.
- `set` and `unset` write to exactly that file, except `operator.email`, which is kept in `mail.json`.
- `set` refuses a value the loader would refuse or clamp, so it says so where you type it. A wrong type would stop the whole file loading on the next start, and a number outside its declared bounds would be read as the bound rather than as what you typed.
- Setting a key keeps the comments written on it.
- `get` and `show` print a reference inside a list as written, not as the value it resolves to.
- `resolute setup` writes the data root's own `config.toml`. It is refused under a `--config` that names another file, naming both. The first run's walkthrough is skipped under such a `--config` and says so.

### Credentials in configuration

**A credential is refused by `config set`.** It does not belong in `config.toml`. Resolute keeps that file free of the credentials it writes, so the file can go into a bug report.

That covers what Resolute writes, not what you type into the file by hand. A key pasted into it loads, and `config show` does not recognize a token inside a server's `args`, a `url` or an `env` value as a credential, so read the file before you paste it anywhere. A recognized credential in a stdio server's `args` or in a hook's `command` still stops that server or hook from starting (see MCP servers and Hooks).

**What counts as a credential** is the whole name, not the last word of it.
- Everything under `[secrets]` is a credential, whatever you call it.
- A name that reads like one, anything holding `api_key`, `token`, `password` or `secret`, is a credential wherever it sits.
- `secrets_file` is the one exception: it names the file, not what is in it.

**Where credentials are written.**
- A model credential goes through `/model-config` in a session or the dashboard's Providers tab.
- A platform bot token goes in the dashboard's Configurations tab under Platforms.
- Both write to `secrets.toml` at mode `600` and leave a `secrets:` reference behind.
- `resolute setup model` puts a model key in `secrets.toml` too, or references an environment variable. It never writes the key into `config.toml`.
- A key already written there by hand or by an older setup keeps working, and `resolute doctor` says it sits in the file in plain text and how to move it.

**An old key never goes to a new host.** Pointing a provider at a new address takes the key that address takes.
- The Providers tab refuses to save a new address with no key while it keeps a key given for the old one. That holds whether the key sits under the provider's own table or is the `model.api_key` `resolute setup` stored for the provider sessions start on.
- Answering in `/model-config` that a provider of your own takes no key removes the key it had.

A `config.toml` or `secrets.toml` that is a symbolic link is not replaced by setup, `config set` or a dashboard save. The write is refused and says so. Edit the link's target directly, or replace the link with a regular file.

**`config show --secrets` names every credential that resolved to a value**, and prints `[REDACTED]` where the value would be. It exists because a reference that resolves to nothing looks exactly like one that resolves correctly until you look: a key that resolved is on the list and one that resolves to nothing is not.

Bare `config show` never prints a secret value.
- **A key written as a reference is shown as the reference you wrote:** the location, never the value. Reading your configuration back tells you which secrets file or which environment variable to change.
- A key written into the file as a literal is shown as a redaction, because the only thing there to print is the value.
- `config get` answers the same way. This also holds when a reference supplies an ordinary field or an array element.

### What is kept back from logs and displays

- Every string in an operator secrets file is kept back from logs and displays, even if no configuration field references it. URL-encoded forms of a known credential are kept back too.
- Configuration diagnostics and saved update outcomes are redacted too.
- On a terminal, `config get` shows a string value with terminal escape sequences removed, and other control characters and line breaks shown as `?`. Piped or redirected, it prints the string as it is held, still redacted, so a script reads the exact value.
- The project-name error from `project.toml`, the skill load faults Resolute reports, and an agent's information from `resolute agent info` show text that came from the project or the package the same way, made safe for the terminal.
- Generic private-key detection recognizes a BEGIN line. A body from a recognized project credential file is also withheld as a known value. A body not loaded as a known value, or transformed again by a program, may remain visible, and so may a value a program prints only in part or respaced.
- Platform adapters remove the credentials used in each request from refusal messages.
- The daemon log rereads changed credential files. It waits when another thread is using the redactor. If a message is written from inside redaction itself, it withholds that message rather than risk writing a secret or waiting on itself.

**Credential files inside the project remain project content.** Programs and native tools read the real files, including with the sandbox disabled.
- Without confinement, this lifts reads of project credentials. Writes, deletes, moves and copying credentials out still require approval.
- Before recording or model contact, Resolute checks the discovered credential files and folders for changes.
- Parsed values are cached by path, modification time, size and file identity, and unchanged files are not reread. New files and rotations refresh the cache.
- The model, the event log, Chronicle request snapshots and the session records carried by backups receive redactions. Values loaded earlier stay withheld after rotation or removal.

**Which values are collected.**
- Only values under secret-shaped keys such as `KEY`, `SECRET`, `TOKEN`, `PASSWORD`, `PRIVATE`, `CREDENTIAL` and `AUTH` are collected, along with private-key bodies, netrc and pgpass passwords and raw key/token files.
- Common abbreviated and camelCase key endings, including pass, pwd, key and sk, are recognized. Public and publishable keys are excluded.
- Private-key bodies are collected whatever their field name.
- Named secret and token JSON files also contribute ordinary payload fields, excluding public structural metadata. Kubernetes Secret data and stringData fields are collected with arbitrary names.
- Existing-file paths and braced shell variable or command substitutions are references. Bare dollar-prefixed values and single-quoted literals are held, and multiline secrets also contribute trimmed lines of at least eight characters.
- Fields ending in PATH, FILE, DIR or PREFIX stay visible, and existing-file references are excluded.
- Structured files contribute secret fields: kubeconfig tokens and client-key-data, service-account private keys, and values marked sensitive in Terraform state.
- Ordinary settings such as hostnames, environments, resource types, account types, public certificates and public service URLs remain visible.
- Known common placeholder values such as `password`, `localhost`, `production` and `postgres` are excluded, even under a secret-shaped key.
- An exact `redaction.allow` entry also exempts a project value and its URL-encoded forms.
- Values shorter than eight characters are not added as known secrets; existing pattern redaction can still recognize their surrounding format. Use longer credentials when they must be withheld.

**Which files are read.** Recognized names include `.env` and `.env.*`, `.envrc`, named credential/secret/token files, private-key files including `.pem`, `kubeconfig`, `terraform.tfstate`, `*.tfvars` and `service-account*.json`. Names containing an example, sample or template component are excluded.

A project share examines the same secret fields and refuses only files holding collected values, naming the file, including versions present only in history. Public certificates, non-secret configuration and excluded dependency/test fixtures can be shared. Remove held values from the shared content and included history, or share a current state without them.

**What the scan skips, and its limits.**
- The credential scan skips dependency, build and test-data folders (`node_modules`, `.venv`, `venv`, `site-packages`, `target`, `vendor`, `dist`, `build`, `__pycache__` and `testdata`), Git metadata and Resolute's own records.
- A credential link is read only when it resolves safely inside the project, outside excluded folders and private data.
- Unreadable folders, external links, non-regular files and oversized, binary or unparseable credentials are skipped, with a process warning that some values may remain visible.
- Collection prioritizes `.env`-like files and stops at 8 MiB per file, 32 MiB total, 200000 visited entries, 64 folder levels or 4096 distinct values. YAML aliases and excessive nesting are not scanned.
- Retention keeps its existing values when the session reaches 4096 values or 32 MiB, reports the overflow, and continues recording and model requests; additional values may remain visible. The operator reduces active credential files or uses external credential storage, and starts a new session to collect the reduced set.

**What redaction does not cover.** This is exact-value redaction. It is not a guarantee about:
- transformed or encoded output;
- a value a program prints in pieces, in part or respaced (a prefix, a suffix, cut columns, a separator between its characters), which can show the value to the model;
- a pattern search whose match count confirms guesses about a value;
- renamed credential files, screenshots or unknown common words;
- a program sending a credential over permitted network egress.

Use external credential storage for secrets that must never be available to project programs or the model. Keeping a secret out of the project is that control, and redaction is not.

### Where a credential can live

There are three places a credential can live, and all three work:

```toml
# inline in config.toml
[secrets]
api_key = "sk-..."
```

```toml
# a key in secrets.toml, or wherever `secrets_file` points
api_key = "secrets:openrouter.api_key"
```

```toml
# an environment variable
api_key = "${OPENROUTER_API_KEY}"
```

An environment variable is read from the shell that starts the daemon. A daemon systemd starts at login does not see one you exported in a terminal, so use the secrets file when Resolute starts at login.

A `secrets:` reference is looked for in your own `[secrets]` table and in the secrets file. A name in the file wins, so keeping one there overrides the same name in the file you can share.

**Reference errors.**
- A missing, non-string or empty secret reference is a configuration error.
- An unset, empty or non-Unicode environment reference is also refused before a model request can leave the machine.
- The error names the reference, the configuration key and its source file. Correct that source and run `resolute config check` to see the diagnostic before starting a session.
- Secret values may reference an environment variable. Nested secret references, and references returned by environment variables, are refused.
- References inside arrays and tables follow the same rules.
- A named `secrets_file` must exist; an absent default secrets file remains optional.
- A bare file name, one with no directory in it, is read from Resolute's home. In a configuration given with `--config` that lives anywhere else it is refused, and the refusal names the full path to write instead.

### What a tool's environment holds

A program a tool runs is not given the daemon's whole environment. A shell command, a background job, a converter or analyzer, a Git read, a notebook, a container runtime, a plugin, a stdio server and a hook command are each given only these variables from the environment the daemon was started in: `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `LANG`, `LANGUAGE`, every `LC_` variable, `TERM`, `COLORTERM`, `NO_COLOR`, `TZ`, `TMPDIR`, `SSL_CERT_FILE`, `SSL_CERT_DIR` and `RESOLUTE_HOME` (so a `resolute` command a tool runs reaches this daemon, which refuses it), and the names listed in `environment` under `[tools]`:

```toml
[tools]
environment = ["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "ALL_PROXY",
               "http_proxy", "https_proxy", "no_proxy", "all_proxy", "CARGO_HOME"]
```

- By default the list holds the eight proxy names; `CARGO_HOME` in the example is one you add yourself. A list you write replaces the default, so keep the proxy names in it if your tools need them.
- A container runtime is a program a tool runs too: a `DOCKER_HOST`, `CONTAINER_HOST` or `DOCKER_CONFIG` it needs goes on this list.
- An exported variable outside that fixed set and your list is not inherited by tools.
- A listed value is available to the agent, which can read and print it. A token in an index URL is visible this way too.
- The credential exclusions below still apply even when a name is listed.
- `[tools]` is read from your own configuration only; a project's own configuration cannot add a name to it.
- A session reads the list when it starts, so a session started after the change has the variable.

For ordinary sandboxed Bash and Process calls, HOME stays writable and persistent within the session. GNU parallel's own configuration names are the exception: `.parallel/` and `.parallelrc` are replaced with read-only empty objects on namespace routes. On the Landlock-only route they are reset at each launch; prior objects are moved without following links into `home-quarantine` under the session scratch folder. Configured `XDG_CONFIG_HOME` and `XDG_CONFIG_DIRS` parallel subdirectories beneath that HOME receive the same protection. A passed-through XDG configuration path containing a `..` component is refused before launch; the operator uses a path without parent components or removes that pass-through entry before retrying. Resolute also pins `PARALLEL_HOME` to empty read-only configuration as an extra layer; this pin does not remove the Landlock reset race. The pin makes `sem` unavailable on every sandbox route. Parallel's semaphore, `--record-env` and citation state cannot persist in these names. Ordinary parallel echo jobs keep their output; the operator runs `sem` in their own terminal when its persistent state is needed. If a launch cannot prepare these names safely, the operator repairs the session scratch HOME and its permissions before retrying; the agent must not bypass that refusal.

On every Landlock-only route, a background job from the same session can write a parallel configuration name after the launch reset and introduce a hidden local command. ABI 4 or newer restricts TCP destinations through the bridge but does not remove that race; the ABI 3 fallback receives no bridge-port grant and lacks that TCP-port boundary. The operator uses a host with network namespaces when read-only parallel configuration throughout a call is required.

**Some variables are never given, even when listed.**
- A variable your configuration names with `${NAME}` is taken as a credential of Resolute's own. That includes an `LC_` name other than `LC_ALL` and `LC_CTYPE`.
- The token the MCP socket asks for is Resolute's too.
- The addresses of your desktop and agent services, `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS`, `SSH_AUTH_SOCK`, `GPG_AGENT_INFO`, `DISPLAY` and `WAYLAND_DISPLAY`, are removed as well.

A variable Resolute sets for a tool itself is kept: the proxy settings that send a confined tool through the egress bridge, the home and temporary directories of a sandboxed call, and a stdio server's own `env` block.

When the daemon starts, its log names each variable it holds that a tool is not given, by name and never by value, in a line that begins `Tool environment:`. The log is the daemon's log file in Resolute's home, or the file `daemon.log_path` names. To make one of those variables available to tools, add its name to `environment` under `[tools]`, subject to the exclusions above and the rules for project installs below.

Tools run in the daemon, so the environment they are chosen from is that of whatever started it: the shell of the first `resolute run` or `resolute daemon start`, or systemd's for a daemon started at login. A variable exported in a terminal after the daemon started does not reach a tool. To give it one, stop the daemon (`resolute daemon stop`) and start it again from that shell. A daemon systemd starts has systemd's environment instead.

**Project pip installs** set `PIP_CONFIG_FILE=/dev/null`, even if you list `PIP_CONFIG_FILE`, and ignore all pip configuration files, `/etc/pip.conf` included. When `/etc/pip.conf` exists, the install result warns that it is ignored.
- To choose an index, export `PIP_INDEX_URL` in the shell or service environment where the daemon starts and list its name in `environment` under `[tools]`. Listing a name does not set its value.
- Restart the daemon with that environment, and start a new session after changing the list.
- Only listed pip network and trust settings are passed, such as `PIP_INDEX_URL`, `PIP_EXTRA_INDEX_URL`, `PIP_TRUSTED_HOST`, `PIP_CERT`, `PIP_CLIENT_CERT`, `PIP_PROXY`, `PIP_TIMEOUT` and `PIP_RETRIES`.
- The requirement, source and destination settings `PIP_REQUIREMENT`, `PIP_CONSTRAINT`, `PIP_FIND_LINKS`, `PIP_TARGET`, `PIP_PREFIX`, `PIP_ROOT`, `PIP_SRC` and `PIP_USER` are dropped for these installs even when listed.
- Put the supported project target and requirements file in the reviewed install command; `PIP_CONFIG_FILE` always becomes `/dev/null`.

`secrets.toml` is written at mode `600`. If the file `secrets_file` points at can be read by other accounts on the machine, you are told so and given the command that fixes it. The daemon itself does not change the mode of a file you named.

### When a configuration change takes effect

Configuration is read at session start. An action already running finishes under the permissions it began with.

- **Narrowing applies at once.** Removing or narrowing a standing grant, restricting the shell command list or network destinations, or enabling the sandbox applies before the running session's next action.
- **Broadening waits.** Broader permissions wait for a new session. A permission removed during a session is not restored by a later edit or by a mode change.
- **Other saved settings** wait for a new session. You can choose the model, mode and context management inside the session.

**If a saved configuration cannot be read,** its standing grants and command and network lists are withdrawn, and the sandbox is enabled while the configuration is unreadable. Run `resolute config check`, fix the reported file, and save valid configuration. Before the next action, the session recovers its previous permissions, still bounded by every restriction deliberately saved in readable configuration during that session.

Removing or temporarily emptying a config, or a partly written file that still parses, produces a readable configuration and can withdraw permissions permanently. Restoring those permissions requires a new session. Save with an editor that writes a new file and renames it into place.

### Changing settings inside a session

**You never have to leave the CLI to change a setting.** Three commands open a configuration flow inside the running session:

```
/model-config    add a provider, endpoint and API key
/web-config      choose a web search provider
/rebel-config    choose what Rebel Mode may override
```

- Each writes to your **user** layer, never to a project's, so configuring something inside a checkout does not leave settings in somebody's repository.
- Nothing is written until every question is answered. Cancel at any point and the previous configuration stands.
- `/rebel-config` is an exception to settings waiting for a new session: a change there is in force on the very next command, because an operator who has just unblocked something expects it to work at once.

### How code blocks are drawn

Two keys, both cosmetic and both off the beaten path, so they are named here:

```
resolute config set display.line_numbers true      a gutter on fenced code
resolute config set display.code_theme <name>      the syntax theme
```

The themes are the ones syntect ships. An unknown name is not an error: code falls back to `base16-ocean.dark`. It is not silent either. `config set` and `config check` list the installed names when they do not recognize one, and a session that starts on an unknown theme says so on its first screen.

### When the daemon reads another configuration

A run whose `--config` file differs from the running daemon's file is refused before starting a session; the message names both files.

**To keep the existing work running,** use a second daemon with its own home.
1. Choose a separate, unused data root with `RESOLUTE_HOME`.
2. Check that the configuration does not explicitly select the existing daemon's data root or socket.
3. Start the new daemon and run under the desired configuration, using that same environment and file. For example, `RESOLUTE_HOME=/path/to/separate-data resolute --config /path/to/config.toml daemon start`, followed by `RESOLUTE_HOME=/path/to/separate-data resolute --config /path/to/config.toml run`, uses the separate home.

Its sessions and credentials are separate. Finish setup there before expecting the old home's configuration or secrets to be available.

**To replace the existing daemon instead,** let its work finish or arrange a stopping point, then use `resolute daemon stop` against its existing home. Once it has stopped, start `resolute --config /path/to/config.toml daemon start` in that home and retry with the same `--config` file.

Stopping the existing daemon interrupts its sessions and jobs. It does not merely change the configuration of one new run. After its shutdown grace period:
- in-flight model requests are canceled;
- sessions are detached and remain resumable;
- tool processes are stopped, and running session containers are stopped;
- scheduled work still running is cut.

## Modes

A mode is a package of instructions, sampling settings and a gate progression that shapes how the agent works.

```
resolute mode list             what is installed
```

In a session:
- `/mode <name>` turns a mode on. Naming one that is already on says so and leaves it on.
- `/mode off <name>` turns one off and never turns one on.
- `/mode none` clears the whole stack.
- `/mode` on its own lists what is installed and what is active.

**A session starts in no mode**, because `default_mode` defaults to `none`. Set `default_mode = "deep-reasoning"` in your config to start every session in that one, or name any other installed mode.
- The key is read at session start, and a mode you turn off with `/mode` stays off for the rest of that session.
- An agent that declares `mode` in its manifest starts in that mode instead.
- `--mode` on the command line outranks both.

**A session keeps the modes it started with.** A mode package edited or removed while a session runs changes nothing in that session: its layer, gates, sampling, tool budget, turn limit and fallback stay as loaded, and the next prompt says the package changed on disk or was removed. A mode installed meanwhile cannot be turned on in it. A new session takes up what is installed at that moment, and a child session takes up its mode as installed when it starts.

### Plan approval

A mode that asks for plan approval gets it, whether you chose it or `default_mode` started it, unless you wrote `plan_approval` yourself.
- Review is asked for by a DONE at SCOPE.
- While a plan waits for review, a message you type is not sent. The notice asks you to rule with `/plan approve` or `/plan reject` and send it again.
- Plan approval holds the ATTACK gate. With no gated mode active, `/plan on` holds nothing: the agent is not asked to plan first, and `/plan` says so.
- `/plan on` and `/plan off` are written to the session log as `plan_toggle`, so a resumed session keeps the setting, and its restarted SCOPE asks for review again.
- A sub-agent has nobody to review its plan, so Spawn refuses a child whose mode has gates while plan approval applies to it (see the Spawn tool).

### Deep Reasoning

**Deep Reasoning Mode** is the first-party discipline mode. It runs a five-gate cycle: SCOPE, INTEL, ATTACK, VERIFY, REPORT. It advances when the agent writes the word that closes the gate it is at, rather than when a turn elapses: `DONE` closes SCOPE, `KNOWN` closes INTEL, `VERIFIED` closes ATTACK and `REPORT` closes VERIFY. Every gate change is printed and logged.

A recognized single test-runner command that succeeds with exit code zero is credited to the discipline gate as verification and announced as "A check exited 0". That credit does not establish independent verification: the agent may have written the tests. The `verification_passed` lock-release reason records this same credit.

Deep Reasoning **nudges and never blocks**. If you write at SCOPE without having declared what done looks like, it tells you so and the work happens anyway. A mode that declares an enforced gate still gets a hard lock; `/unlock` releases one, and the override is logged.

The one hold Deep Reasoning does place is **failure recovery**. When a write or a verification fails, writes to that file are held until the agent writes `MISS:` with what the failure proves and then makes one read-class call. It then gets one retry. A second failure on the same file ends recovery for that file and tells the agent to report it or change approach. A failure, write or read that names no file, such as a shell command or a test run, is taken to concern every file under recovery: a failed test run holds every write, and a shell write is held while any file is. `/unlock` releases this hold too, for one retry. A new task and a resumed session start with nothing held.

**Deep Reasoning is built for small models, and that is the whole point of it.** The gates walk a small-parameter model through discipline a large one already applies on its own. On a frontier model the same scaffold gets in the way and the output is usually worse.

**So test it before you commit to it.** Give the model a task you actually want done, with the mode on. Run the same task from the same prompt with `/mode none`. Compare the two and decide. Freedom LLM does not certify that a mode helps: whether it does depends on your model and your work, and only you can see both.

### Stacking modes

Modes stack. `enforce_gates` from every active mode are unioned, so a gate any mode enforces is enforced, and no mode can soften another's hard gate. Every mode manifest carries `enforce_gates` under `[policy]`, `[]` when it enforces none; a mode without the key is not loaded.

A mode may cap how many model turns a session takes while it is active, with `max_turns` under `[policy]`. Like `per_turn_budget`, it only tightens.
- The session's own limit is `--max-turns` when you give it, otherwise an agent's own `max_turns`, otherwise the configuration's.
- Every active mode's limit can then only lower it.
- When two active modes set different limits and you rule the conflict, the mode you chose sets the modes' limit, even if the other's was lower. The session's own limit still caps it.

A mode may set `disable_allowlist = true` under `[classifier]`. While it is active, no command is passed by the Bash allowlist, and each one goes through the remaining classifier layers. A mode cannot narrow the allowlist to some of its commands. A mode manifest that declares an allowlist subset under `[classifier]`, or an `[allowlist]` or `[bash_allowlist]` table of its own, loads with a warning that names the key and says it was removed and does nothing. Remove the key from the mode's manifest. To shrink the allowlist itself, set `[bash_allowlist] commands` in your own configuration.

### Fragments

A fragment is a short instruction a mode adds to the agent's next model request when the session does something the mode watches for. A mode declares each one in its manifest as a `[[fragment]]` entry with a `trigger` and a `text`. A fragment without either one, or with a trigger this build does not know, stops the mode from loading, and the refusal names the field. Only the fragments of the modes active in the session take part.

The four triggers are:

- `writes_without_verification`: a write-class tool call; any other call starts
  the count again.
- `no_done_declaration`: a write at a gate the mode nudges rather than enforces,
  with no DONE written in this cycle.
- `failure_class_event`: a tool call failed.
- `no_known_declaration`: the session reached ATTACK in a turn that wrote no
  KNOWN.

`threshold` is how many times in a row the trigger must match before the fragment fires. It defaults to 1, and any call or turn that does not match starts the count again. `cooldown_turns` is how many model turns must pass after a fragment fires before it can fire again. A nested `[[fragment.compact]]` entry with the same trigger gives a shorter text. The shorter text, and half the threshold rounded up, are used for a model whose context window is under 8,000 tokens or whose instruction tier is `low`.

A fragment that fires is added to the next request once, below the line
"[Resolute mode nudge - from the daemon, not from you or the operator.
Ephemeral: this turn only.]", with the mode and trigger it came from. It is
written to the session log as a `fragment_fired` event, with the mode, the
trigger and the text. A mode that lists `nudge_gates` but declares no fragments
loads with the warning "Nudges will not fire". Deep Reasoning ships two
fragments: a reminder to verify the last write after four writes in a row
without a check, and a reminder to write DONE before acting.

### Failure recovery

Failure recovery is the one hold a mode with gates places on writes. A mode turns it on or off with `failure_recovery` under `[policy]`. A mode that does not set it has it on, and it applies when any active mode has it on.

1. When a write-class or verification call fails, the gate rolls back to SCOPE and writes to the file it named are held. A call that names no file, such as a shell command or a test run, is taken to concern every file under recovery, so a failed test run holds every write.
2. A held write is refused with the reason and the way out.
3. The agent releases the hold by writing a `MISS:` line that says what the failure proves, and then making one read-class or verification call. That gives one retry.
4. If the retry fails as well, recovery for that file is over. Further writes to it are refused, and the agent is told to report the failure or take a different approach, since a different tool or file is a new operation and not a retry.

When the hold engages and no active mode declares a `failure_class_event` fragment, a built-in one tells the agent to diagnose before retrying. `/unlock` releases the hold for one retry, and the release is logged. Spawn is refused while the hold covers any write. A new task and a resumed session start with nothing held.

## Memory

The agent writes what it learns to files, without being asked, and it comes back in later sessions. Memory has a shared shelf and project shelves.

- **The `shared` shelf** holds who you are, what you prefer, guidance on how the agent should work, and standing facts. A session you start as no installed agent reads it across chats and projects. An operator session with no project, such as a chat started from New session, uses the shared shelf, so a fact from one chat is there in the next.
- **Installed agents**, including the household assistant, need your explicit grant to read it: `resolute agent access grant <name> --shared-memory`. In the password-unlocked dashboard, open Settings > Agents and turn on **Reads your shared memory** for the installed agent. Turn the same switch off to remove that access. They keep their own agent memory and never write the shared shelf.
- **A project's shelf, `project`,** holds facts about the work in that project. A session in a project also has that project's own shelf.

Each memory is one fact in one file, with a name, a one-line description and a type: `user`, `feedback`, `project` or `reference`. Every session is told how its memory works: what to save, when, in which shelf and in what form.

**Recall.** The index of each shelf the session may read, one line per memory, is loaded at the start of the session.
- At each message you send, the session's own model is first shown the available memories' names and descriptions and picks at most five that will clearly help with that message.
- When the model cannot answer, a ranked search over the memories picks them instead, and only above a relevance floor.
- The picked memories are attached to that message as recalled memories, marked as background and not as instructions.
- A memory surfaced once in a session is not attached again.
- The picker is one short extra request to the model at each message, so it is billed like any other.

**identity.md.** `~/.resolute/identity.md` is the agent's identity: its name, role, personality and your standing instructions to it. It holds up to 8000 characters.
- Through the daemon, it is read and saved from the password-unlocked dashboard or on the machine.
- It is loaded into every session, sub-agents included, and a running session reads it again at your next message.
- Edit it as plain text under Settings, General, Identity, or ask the agent to change it. The agent changes it through the memory tool's `identity` action, which asks you first, in Rebel Mode too, and is refused once the session has read untrusted content (a web page, a file, another agent's words).
- No file tool writes identity.md or the memory folder; only the memory tool and Settings do. That rule binds the file tools (Write, Edit, Patch and Snapshot restore), not Bash, the same as for config.toml.
- Bash is held by the sandbox instead. Where the sandbox confines tool writes to the project, a Bash command cannot reach `~/.resolute`. Where it does not (`sandbox = false`, or a host that cannot confine it), a Bash command that writes there is an ordinary write question outside Rebel Mode.
- Under Rebel Mode on such a host, Bash skips approval only when Resolute can read everything the command touches and none of it is protected. Variables, scripts, interpreters, build tools with hooks and other unknown reach require the ordinary operator permission question, with the reason shown. Confined machines keep their existing Rebel behavior.

`memory.index_char_limit` limits growth of the memory index measured in Unicode characters when the memory tool writes a topic. It is a whole number. It defaults to 8000 characters. It accepts 1 or more. The schema sets no upper bound.
- A write that grows the index past this limit is refused; an already oversized index may be reduced.
- Near-limit and oversized indexes also produce warnings.
- A session loads an oversized index only up to the limit, in whole lines, and tells the agent how much it left out and that the memory tool's `list` reads it whole.
- Only you may set it; a project cannot.

```
resolute memory list            the shared memory, then this project's
resolute memory show <topic>
resolute memory summary         where this project's memory is kept and how many topics it holds
resolute memory remove <topic>
resolute memory clear [--yes]   ask first, then remove this project's memory
resolute memory list --shared   the operator's shared memory
resolute memory show --shared <topic>
resolute memory remove --shared <topic>
```

These commands act on the project the current folder belongs to. A memory saved in an operator session with no project, such as a chat started from New session, is on the shared shelf: list it from any folder, and show or remove it with `--shared`. A remove that finds no such topic in the project but finds one on the shared shelf names the `--shared` command.

In a session, use `/memory list` and `/memory show <topic>`. The agent reaches the same files through the `memory` tool.
- **An agent's** search and list, without a partition, sweep its own memory, any accessible project shelf and, only with your shared-memory grant, the shared shelf. Its targeted read, write and remove default to its own memory. It never writes the shared shelf.
- **An operator session's** search and list sweep the shared shelf and the project's. Its write defaults to the project's shelf in a project, and to the shared shelf in a session with no project.

### What a project puts in front of the agent

A project's own directory can carry two files that are read into the context of every session run in it. A child session gets `context.md` and not the handoff.

- **`context.md`** beside a project's configuration is standing instructions for work in that project: what the code is, how it is built, what to leave alone. The agent cannot write it, because it is yours.
- **`handoff.md`** beside it is where a session leaves a note for the next one, and the agent can write that.
- Both are read only from inside the project. One that is a link, or a `.resolute` folder that is one, is not read, and the session start says which file was left out.
- Each file is read up to 64 KiB, cut at the last whole line, and a note that was cut says so and that the rest was not loaded.

**Both arrive with a checkout.** They are text going in front of a model, from whoever wrote the repository rather than from you, so read them the way you would read a build script before running it. The model is told to follow them as the project's conventions (how it is built and tested, its style, what to leave alone) and that they grant nothing. A line in them asking it to reach outside the project, change settings or grants, send anything or contact anyone is not yours and is not followed.

Nothing else in a project directory is read as instructions. A configuration there is held to the keys a project may set and may only lower your limits, a secrets file beside one is not read, and a command classification cache in one answers nothing.

**Where memory is stored.** The shared shelf lives under `~/.resolute/memory/_shared/`. A project's memory is keyed by the id Resolute holds and lives under `~/.resolute/memory/_projects/<id>/`.
- A folder with no held project id has no project shelf. The shared shelf still requires the session's access, and an installed agent keeps its own memory.
- Removing a project keeps its private shelf out of that folder. Making it a project again with New project restores access through the same id.
- Older path-keyed shelves are assigned only through their recorded original ownership. If both old and id-keyed copies exist, Resolute preserves both and refuses the migration; the operator reconciles the matching project's copies while Resolute is stopped.
- `MEMORY.md` is the index; topics are separate files it points at.

**What is logged.** Every read and write a session makes that succeeds, through the `memory` tool, `/memory list` or `/memory show`, is logged as `memory_accessed`, and the preload at session start as `memory_loaded`. `resolute memory` from the shell reads the files without a session to log in.

**The limits hold.**
- A memory write that would grow the index past `memory.index_char_limit` (default 8000 characters) is refused, naming the limit and what to do. A topic past `memory.topic_char_limit` is refused too.
- A write that replaces a topic keeps the earlier content under `replaced-topics/` in the same place and says where.
- An agent's own memory is introduced to the model as the agent's, not the project's.

**Editing `MEMORY.md` by hand.** A write keeps your headings, notes and order and changes only the entry it is about.
- If the file cannot be read (a byte that is not UTF-8, a permission change), a memory write is refused and the file is left as it is rather than rewritten.
- A `MEMORY.md` or topic that is a symbolic link is not followed. A session, a woken agent or a sub-agent starts without that memory index and is told which file and why, and the `memory` tool refuses a linked topic. Replace the link with the file itself.

## Context

See [When a request does not fit the model's window](#when-a-request-does-not-fit-the-models-window) for the mandatory check before sending and the repair procedure when a request cannot fit. Turning automatic context management off does not turn that check off.

**Every session tells the agent how you reach it.** Your device's own address is never put in a prompt.

- **A dashboard** is described by how it reaches this machine: over a local connection, from another machine on the home network, over the tailnet, or from away from home. A local connection is you at this machine or a proxy on it relaying someone elsewhere; the two cannot be told apart.
- **No peer address recorded.** The page is described as reached through a proxy, with its location unknown.
- **The request Host** is added when it is a private address, such as `192.168.1.50:1776`, `resolute-box:1776`, a `.local` name or a tailnet IP. A tailnet name is added when the connection reaches the machine over the tailnet. The Host is described as the address the request was addressed to, with a warning that a proxy may rewrite it. It may differ from the address in your browser.
- **A public address is not given.** This covers a public domain or IP, as with port forwarding, and a tailnet name reached any other way, as Tailscale Funnel publishes one. The agent is told only that you opened the address you chose.
- **A terminal** whose client runs under ssh is described as a terminal over ssh from another machine. A tmux or screen session started over ssh may since have been attached on this machine. It is described as a terminal in a tmux or screen session started over ssh, attached from this machine or another, and the agent shows what you need in the chat.
- **When you may not be at this machine**, the agent shows what you need in the chat too, not only a file path or a localhost address. When you are certainly elsewhere, it shows it in the chat instead.
- **A chat platform.** A session a Telegram, Discord or Slack message started is told the operator is in a chat platform conversation. Each message names the platform.

A long session fills the model's window. Resolute manages that in three tiers, all of them visible.

- **The context bar** shows the window's figure as the provider counted it, and keeps the last count until a newer one arrives. When no count has been stored, it is worked out at four bytes a token and carries a `~`. Before the first request it reads `0`.
- **An unknown window.** When the serving window is not known, Resolute uses a conservative assumed window and tells you once.
- **Receipts.** The savings the receipt reports are counted the same way, and say so.

#### Pruning

**Pruning** replaces evidence and verification results whose cycle has closed with stubs, whatever their size. A write's result is never pruned.

- **Large tool results.** A tool result over 12,000 characters is stubbed as it arrives instead, and is never in the context whole. `context_management.tool_output_trim_chars` (Settings, Limits) moves that line. A model's manifest can set its own figure with `ingestion_stub_bytes` under `[context]` where you have not.
- **Your own messages are never stubbed as they arrive.** What you type or paste reaches the model whole, and so does your answer to an AskUser question.
- **When pruning is weighed.** It is weighed before every model request. It happens at the end of a task: in a mode with gates, when the cycle reaches its last gate or returns to its first, not when you send a message. When the context is over its threshold with no boundary in sight, it happens after `context_management.force_prune_turns` turns.
- **Child reports.** A child session's report can be pruned like any other result.
- **Nothing is destroyed.** The log keeps every byte of every record, and the agent can fetch the original back with the `Retrieve` tool.

The one removal from the log is a last line an interrupted write left unfinished. It is cut under the log's lock before the next record, and the session says so.

- The cut bytes are kept beside the log as `events.jsonl.torn`, the last 1 MiB of them, with a note of how many came before when there were more.
- If that file cannot be written, the daemon log keeps them instead, base64-encoded, up to 49,056 bytes, marked complete or with the number of bytes left out. The session's screen says the fragment is in the daemon log.

A skill's instructions, once loaded, are never pruned. A compaction that covers the turn they loaded in shows the instructions again right after its summary, so the agent keeps them. It shows the last whole result of each skill the span invoked, and every skill loaded automatically, which the summary also names.

#### Pinning

Pinning holds the evidence actually fetched by Retrieve, including the requested span, search matches or outline.

- **Automatic pins.** A result retrieved twice (`context_management.pin_threshold`) is pinned automatically.
- **One size budget.** Pins share one size budget, `context_management.pin_share`, which defaults to 25 percent of the model window. A mode may lower this share but cannot raise the owner's setting.
- **How pins are measured.** Pin text uses the same token estimate, calibration and safety margin as the request-fit check. It is measured against the window of the model currently serving the turn, including a fallback.
- **Count cap.** An explicitly configured `context_management.pin_budget` adds a cap on the number of pins. When the key is unset, pins have no count cap.

When the shared size budget or the count cap is exceeded, the least recently retrieved pin returns to its fetchable placeholder.

- The log records an `unpin` event with `unpinned_by` set to `context`.
- The next model request names the released sequence and says Retrieve brings it back.
- The owner receives one budget notice naming the released sequence and the budget setting.
- A later valid retrieval pins context-released evidence again. It does not restore spans that were not retrieved again.
- Routine pruning preserves retained spans.
- The mandatory request-fit check may also release pins. It records a separate window-fit reason and gives its own notice: use a larger-window model or correct `model.context_length` under **When a request does not fit the model's window**. Increasing `pin_share` cannot make the window larger.

A stale delivery label is not pinned evidence. If a retained record says its source changed, use Read on that source again. Retrieve does not hand back the withheld copy.

#### Managing pins

- **To hold more retrieved evidence**, open your configuration file and set `pin_share = 25` under `[context_management]`, replacing 25 with the desired whole percentage from 0 through 100.
- **The count cap.** Remove a `pin_budget` setting if you do not want its additional count cap, or increase it deliberately.
- **Modes.** A mode can only tighten these budgets.
- **Listing and releasing.** Use `/context pins` to list retained evidence or `/context unpin <seq>` to release one. An operator-released result becomes a fetchable placeholder in the next request. Automatic pinning stays off for that result for the rest of the session, even if it is retrieved again.
- **What stays whole.** Operator answers and skill instructions stay whole in ordinary history regardless of a pin or release. Retrieved data stays available in the session log.
- **A release that cannot be logged.** Its pin stays intact and the turn continues. Restore the session log's owner write permission and free disk space without deleting the log, then retry the turn.
- **A missing notice.** If the release was recorded but its model notice failed, the placeholder still takes effect and the terminal reports the missing notice.

#### Compaction

**Compaction** summarizes a span of earlier turns when nothing is left to prune and the context is still over its compaction line. That line is 95% of the window unless the model's manifest sets another.

- It never takes the turn in progress.
- The summarizer is the session's own model, and the event records which one wrote it.
- A retained pinned result, and every answer you gave through `AskUser`, is not summarized. The fetched spans of a pin are carried inside the summary under the same shared size budget. Operator answers are carried whole.
- Pins released to make a request fit are represented by their retrievable placeholders instead.

#### Configuring context management

`context_management.enabled` sets whether automatic context management starts enabled for a session. It accepts true or false. It defaults to true. A mode may disable it; you can toggle it for the session with /context. You or a project may set it.

`context_management.force_prune_turns` sets how many turns an over-threshold context waits before pruning without a cycle boundary. It is a whole number. It defaults to 5. It accepts 1 through 4294967295. Larger values are refused before loading. A mode may tighten it. You or a project may set it.

`context_management.pin_share` sets the shared pin size budget as a whole percentage of the model window. It defaults to 25. It accepts 0 through 100. With automatic context management on, zero retains no pins. A mode may lower it. You or a project may set it.

`context_management.pin_threshold` sets the retrieval count at which a result is automatically pinned in context. It is a whole number. It defaults to 2. It accepts 1 through 4294967295. Larger values are refused before loading. You or a project may set it.

`context_management.tool_output_trim_chars` sets the length, in characters, past which a tool's result reaches the model as a stub it can retrieve in full. It is a whole number. It defaults to 12000. It accepts 1 or more. It wins over a model manifest's `ingestion_stub_bytes`. It is on the Settings page under Limits. You or a project may set it.

`context_management.retrieval_budget` limits unpinned retrievals in a context cycle. Pinned results do not spend this budget, and every Retrieve result says how many are left (`retrievals_left_this_cycle`). It is a whole number. It defaults to 10. It accepts 0 through 4294967295. Larger values are refused before loading. Zero permits no unpinned retrievals, and a mode may tighten it. You or a project may set it.

`context_management.file_cabinet_notify_bytes` sets the file cabinet size at which the terminal starts offering a review. It is a whole number. It defaults to 5368709120 bytes, or 5 GiB. It accepts 0 or more. The schema sets no upper bound. Zero disables size notices. You or a project may set it.

```
/context            live status
/context expand     status with a token receipt beside it
/context on | off   toggle it for this session
/context pins       what is pinned
/context unpin <seq>  release one pin by its sequence number
/context review     go through your file cabinet
```

#### The file cabinet

- **One drawer per project.** Each project has its own drawer in the file cabinet, keyed on the project folder's full path. Two projects whose folders share a name never share a drawer.
- **A directory without a project path key is refused.** Move it outside the file cabinet and refile its documents from the project they belong to.
- **An unreadable cabinet copy stops filing**, and the refusal names the copy. Make it a readable regular file again (`chmod 600 <path>`), or remove it (`rm <path>`) so the document is filed again.

### What every request tells the provider

Every request opens with a few lines about where the agent is working, and the provider receives them each time:

- the model's id
- the date in UTC
- the sandbox in force
- the operating system
- the working directory as a full path (on most machines that path names your account)
- your shell from `$SHELL`
- the agent's own name (`operator.agent_name`) and your name (`operator.name`)
- your time zone
- whether you have given an address, never the address itself
- the names of the agents installed here

Tool results carry full paths too. None of this is a credential, and none of it is sent anywhere but the provider you configured. Use a local model if it should not leave the machine.

### When a request does not fit the model's window

Resolute never sends a request that does not fit the model's window. The check includes the session instructions, safety rules, tool descriptions, earlier messages and results, the owner's latest message, room for the answer and a safety margin. This matters with a local server such as Ollama: an over-long prompt can lose its start without an error, dropping the instructions and safety rules before the server answers.

With automatic context management on, Resolute makes room before stopping, in this order:

1. It sets old unpinned tool results aside as retrievable placeholders.
2. It releases pinned results, least recently retrieved first.
3. It summarizes older turns.

Retrieve brings a result back from the session log; setting it aside does not delete it. The session's instructions, safety rules and the owner's latest message are never cut. If the request still does not fit, the turn stops before sending, and the message names this section. If Resolute does not know the window, it assumes a conservative one and tells the owner once.

With automatic context management off, no results are set aside and no pins or older turns are reduced. A request that does not fit stops immediately before sending.

To continue, choose one of these procedures, then retry the request:

- Select a model with a larger serving window, through the model chooser or the model configuration.
- If the server already has a larger window than Resolute knows, set it to that verified size: `resolute models edit <id> --window <tokens>` for an installed model, or `context_length` under `[model]` for the configured model. To find the server's window:
  - **Ollama:** run `ollama ps` and read its CONTEXT column.
  - **llama-server:** read `n_ctx` inside the `default_generation_settings` object of the `GET /props` HTTP response.
  - **vLLM:** read `max_model_len` in its `GET /v1/models` HTTP response or serving configuration.

  A model's advertised maximum is not proof of the window the running server loaded. Resolute uses the smallest known window, so raising this setting cannot enlarge a smaller window reported by the server.
- Raise the server's own window if the model and available memory support it. For Ollama, the server administrator sets `OLLAMA_CONTEXT_LENGTH`, restarts the server and reloads the model, then checks `ollama ps` again. Retry after Resolute has reconnected and read the serving window.
- Start a new session with a short handoff containing only the instructions and information the next request needs.
- Shorten the message or paste, and fetch large evidence in smaller spans through Retrieve rather than including it all in one request.

Do not remove the session's safety rules or instructions to make room. If those and the latest message alone exceed the window, use a larger serving window or shorten the message.


## Contributions

Skills, modes, agents and plugins are all **contributions**, and they are all
described the same way: one file, `resolute.toml`, at the root of the package
directory.

```toml
[contribution]
type = "skill"              # skill, mode, agent or plugin
name = "pdf-extract"
version = "1.2.0"
summary = "One line, shown in search results."
license = "AGPL-3.0-only"
requires = ">=0.1"          # the oldest Resolute version this works with

[skill]                     # everything type-specific lives below the header
name = "pdf-extract"        # must match the name in the header above
version = "1.2.0"
summary = "One line, shown in search results."
when_to_use = "When a PDF has to be read rather than opened."
license = "AGPL-3.0-only"
```

**A skill's own table repeats `name`, `version`, `summary` and `license`, and adds `when_to_use`.** All five are required and the two names must agree.

- An install refuses a package whose names differ.
- A directory dropped in by hand with names that differ loads under the skill table's name, with a warning in `resolute skills list`.
- The instructions go in `instructions.md` beside the manifest. There is no key that points at them.

**`requires` is not optional.** An install refuses a package without it, and a contribution whose range does not include the running binary is not loaded. A skill directory placed by hand with no contribution header still loads from its skill table, with a warning. `resolute list` and `resolute doctor` say so by name, rather than leaving you with a package that quietly does nothing.

### What else a skill's manifest may say

Everything below is optional, and everything below is read. A key Resolute does
not read is a key that changes nothing, so this is the whole vocabulary.

```toml
[skill]
index_line = "pdf-extract: read a PDF (use when: a PDF has to be read)"
user_invocable = true       # the operator may invoke it as /<name>; default true
model_invocable = true      # it is offered to the model as a tool; default true
created_by = "operator"     # operator, agent, or fl only for a skill Resolute ships and signs
modified_by = "operator"

[execution]
context = "spawn"           # inline or spawn; default inline, which takes none of the four below
model = "vendor/model"      # spawn only: the model the child session runs on
mode = "standard"           # spawn only: the mode the child session opens in
max_turns = 12              # spawn only; at least 1
timeout_sec = 600           # spawn only; at least 1

[triggers]
paths = ["**/*.pdf"]        # the skill is offered when a tool call names a matching file
tools = ["Read"]            # optional: only these tools' calls fire the path trigger

[permissions.filesystem]
read = ["**/*.pdf"]
write = ["out/**"]
temp = true

[permissions.network]
egress = "allowlist"        # none, allowlist or full
domains = ["docs.rs:443"]   # allowlist only: host:port, and *.host:port for a whole domain

[permissions.exec]
can_exec = true
allowed_binaries = ["pdftotext"]

[bundle]
dependencies = ["mcp:pdf-tools@>=1.0"]
auto_install = false

[[hooks]]
event = "skill_loaded"      # the only event a skill's hook runs on
command = "pdftotext -v"
inject_output = true        # its output goes in front of the instructions
```

**`user_invocable` and `model_invocable` may not both be false.** A skill nothing can reach is refused at load rather than installed and forgotten.

**`index_line` is what the model sees before it has read the skill**, one line, in the list of what is available. Left out, Resolute writes one from the name, the summary and `when_to_use`.

**`context = "spawn"` runs the skill in a child session** with its own model, mode, turn limit and timeout.

- `inline` runs it in the session that invoked it. The four spawn keys are refused on an inline skill rather than ignored.
- In an agent session, the skill's model must be the agent's own or one in its `child_models`, or the skill child is refused before it starts.
- A skill naming the session's own model when no manifest is installed for it runs on the session's connection.

**A trigger path is a glob inside the project.** One that climbs out of it, or names an absolute path, is refused at load. A path trigger fires when any tool call names a matching file, a write or a shell command as much as a read. `tools` is not a trigger of its own: it limits the path trigger to calls of the tools it lists. A file trigger on an **unverified** skill is declared and ignored, and Resolute says so at install. A package nobody has vouched for does not get to arm itself on a file you open. Invoke it by name instead.

**A skill's `[permissions]` narrow what the session may do while the skill is at work, and never widen it.** Every call made in that time has to pass both the session's own checks and the skill's. "At work" means:

- the rest of the turn an inline skill was invoked in
- the whole child session of a spawn skill
- the skill's own hooks

Each table narrows one thing, and a table the skill leaves out narrows nothing.

**`[permissions.filesystem]`**

- A path a call names has to match `read` or `write` to be read, and `write` to be written. `./` is the project.
- `temp = true` adds the session's own temporary folder to both. An existing, absolute `TMPDIR` is added as well, unless it is the root, your home folder, or a folder that would expose Resolute's data. An unset, empty, relative, root or home value falls back to session scratch.
- A path tool given no path is checked as the project directory. What a shell command reads without naming it is not checked.
- A shell command that writes somewhere it names only as it runs, such as through a variable, is refused. So is every MCP server's tool. Where those reach cannot be checked against the globs.
- A path is judged where it really leads. The working directory and every path a call names are resolved through their links first, so a link inside the skill's `write` area to a folder outside it does not widen the area. A path whose links cannot be resolved is refused.

**`[permissions.network]`**

- `none` refuses WebFetch, WebSearch and every MCP server's tools, and gives a shell command no host to reach.
- `allowlist` lets WebFetch reach only `domains`. It lets a shell command reach only the hosts that both `domains` and your `[network] egress_allowlist` permit. WebSearch and MCP tools are refused under an allowlist, because where they connect is not named in the call.
- `full` narrows nothing.

**`[permissions.exec]`**

- `can_exec = false` refuses every tool that runs a program.
- Otherwise every program a shell command runs has to be in `allowed_binaries`, including `sudo` or `env` in front of it.
- A command that runs something it only works out as it goes, such as `$(...)`, is refused.

A refused call tells the model which skill refused it and why. A skill declaring more than the session has installs and changes nothing: `write = ["/**"]` still cannot write outside your project, because the session could not.

**`[[hooks]]` is an array of tables**, one per hook. Each one runs its `command` as the skill loads, through the same checks as any shell command. The `skill_loaded` event is the only one a skill's hook runs on. A manifest that names another event, or leaves out `command`, is refused at load, not installed with a hook that would never run.

```
resolute list [--type <kind>]     everything installed, of every type
resolute search <query>           what is installed, by name and summary
resolute install <path>           a package directory - the one holding resolute.toml
resolute remove <name> [--type <kind>]   a skill or a mode
```

### Packages with their own removal command

An agent and a plugin are removed by their own commands, `resolute agent uninstall <name>` and `resolute plugins remove <name>`, because taking one out does more than delete a directory. `resolute remove` says so and names the command when you give it one of those.

- **An agent still in service** is not uninstalled at all until `resolute agent terminate <name>` has taken it out of service. Terminating kills the sessions of it the daemon holds at once, and ends one running anywhere else before its next model turn.
- **Removing an agent** takes its index row with it.
- **Removing a plugin** takes its pinned source with it.
- **A skill or mode built into the binary** has no directory, so nothing removes it. Install your own of the same name and it takes precedence. `resolute install` says so before it asks you to confirm, and `resolute list` marks the row that is in force and names what would run without it.

### How a removal stays whole

Removing a skill, a mode, a team, a model or a plugin first moves its folder into the data root as `.<kind>-removing-<pid>-<n>`, syncs, then deletes it. A crash leaves either the whole package where it was or none of it.

- A removal is refused, changing nothing, while another process is installing or removing that package.
- When the deletion fails, the package is removed and the message names the folder to delete by hand.
- What a removal cut short left aside is deleted at the next removal of any of these and at daemon start.

### Publishing one

`resolute package <directory>` hashes every file the package carries, writes those hashes into its `resolute.toml`, and refuses if the result would not load. `--check` does the same and writes nothing, which is what a contributor's CI wants.

```
resolute package ./my-skill
resolute package ./my-skill --check
```

**It never touches your private key.** Signing is your own `minisign` step, on your machine. `package` prints the command to run, and what whoever you hand the directory to runs to install it, and stops there.

### Companions

A package can declare companions it needs: another skill, a mode, a plugin, an MCP server. Installing one whose companions are missing **refuses and lists them**, rather than installing something that will not work:

```
This package needs 2 companions that are not on this machine:

  TYPE      NAME            VERSION
  skill     arxiv-search    >=1.2
  mode      strict          >=1.0

Nothing was installed.
Install each one first with `resolute install <path>`; a companion is its own
package and is verified on its own terms.
```

- **Each companion is installed separately and verified on its own terms.** That is what stops a bundle lending its trust to anything: an unverified companion has to be accepted for itself.
- **There is no partial install.**
- **An MCP server** is configured in `config.toml` rather than installed, so it is named with the block to add instead.
- **Confirmation.** When every companion is there, the install lists them with each one's trust and version and asks you to confirm before anything is written.
- **Version ranges.** A companion installed at a version outside the range the package declares refuses the install instead.
- **`auto_install = true`** in `[bundle]` skips the question only when every companion is vouched for. An unverified one is always put to you.
- **Nothing is ever downloaded.** A companion you do not have is one you install yourself.

**The manifest a package carries is `resolute.toml`.** A package missing that file is reported as a fault by `resolute doctor` and in package listings. Add its manifest with the `[contribution]` header before loading it.

### Hooks are code

A skill may declare hooks: commands that run on your machine when its full instructions load. `skill_loaded` is the one event a skill's hook fires on. A mode or a plugin does not read `[[hooks]]`, and an agent switches hooks with `[hooks] enabled` and `disabled` instead:

```toml
[[hooks]]
event = "skill_loaded"
command = "docker --version"
inject_output = true
```

Installing a package that declares one shows you **the command**, not just the fact that there is a hook, and waits for you to confirm.

**A hook you did not approve at install is asked about before it first runs.** This covers a directory nobody installed, such as one you wrote yourself or one that arrived with a checkout. It also covers a command added to an installed package's manifest afterwards.

- The first time the skill loads in a session, you are shown the exact command, and it runs only if you say yes.
- Say no and the skill loads without its output.
- What does run goes through the same path a shell call from the model takes: the same confinement, the same permission prompt, the same line in the session log.

Core-verified packages, signed by the Freedom LLM key inside this binary, are the one exception to the install prompt. A hook is quiet at its first load because the install recorded it, whatever the tier. A directory copied into place by hand asks before its hook first runs.

Only a record inside the installed skills folder counts as that approval. A skill folder in a project, or a link from the installed skills to one, approves nothing, whatever record it carries. With the sandbox switched off, a session can write into the installed skills folder itself, so keep the sandbox on wherever a model works.

### Updates

An update is quiet only while it is the same publisher asking for no more than before. The install **stops and shows you the difference** when:

- the signing key changed or was dropped, or
- the package asks for wider access than the version you approved.

An update that gains a signature where the approved version had none is not a change of publisher.

**For an agent, wider access also means:**

- a raised limit on turns, time, concurrent sessions or daily or monthly cost
- `always_on` switched on
- a skill or a chat platform added
- a file trigger path added, or a change to the tools its file triggers watch
- `own_folder_only` switched off
- a change of mode, model or schedule

Lowering a limit asks nothing.

**For a plugin, it also means** a tool its manifest marked as a write now marked evidence or neutral, or no longer listed, or a tool's `device_type` dropped or renamed.

**Fields the approved record never held.** Such a field is read from the manifest installed beside it. With no manifest to read, it counts as not yet approved, so declaring it asks once unless it asks for nothing:

```
STOP: this update to skill `pdf-extract` is not what you approved.

  installed    pdf-extract 1.2.0
  update       pdf-extract 2.0.0

  signing key  RWQ8lR5KUznT…nTK5RG
            ->  RWTzB1xQpLmv…9911aa
               A DIFFERENT publisher signed this version.

Nothing has been changed.
```

It is not a block. Type `I understand` and the install proceeds. The point is that you decide it rather than discover it.

## Skills

To build a skill, follow the complete quickstart with `resolute manual build a skill`.

A skill is a package of instructions the agent loads when it needs them, rather
than carrying in every prompt.

The model cannot invoke a skill a project carries unsigned.

`skills.slot_budget` limits the size of the skills index placed in the model context. It is a whole number. It defaults to 2000 tokens. It accepts 1 or more. The schema sets no upper bound. This count uses whitespace-separated words, with at least one token per entry. Lower-priority entries are compressed or omitted when needed. You or a project may set it.

**Ten ship in the box**, compiled into the binary. There is nothing to install and nothing to fetch.
`resolute skills list` shows them as `built-in` on a fresh
machine:

| | |
|---|---|
| `repo-triage` | Prioritize and label incoming issues |
| `commit-hygiene` | Commit message standards and formatting |
| `pr-review` | PR review checklist and workflow |
| `test-runner` | Test execution patterns and result interpretation |
| `debug-flow` | Systematic debugging methodology |
| `release-checklist` | Release preparation and verification |
| `docker-compose` | Container orchestration patterns |
| `ci-pipeline` | CI/CD pipeline setup and debugging |
| `deps-update` | Dependency update workflow |
| `docs-sync` | Documentation maintenance and sync |

None of them explains what a pull request is; the model already knows that. Each one is a **procedure**: an order to work in, a point at which it stops, and something checkable at the end.

- `debug-flow` reproduces before it theorizes and will not name a cause it did not observe.
- `test-runner` reads the skipped count, not just the passing one.
- `docker-compose` knows which commands delete your data.

Read any of them with `resolute skills expand <name>`.

**They are defaults, not fixtures.** Write your own `pr-review` into `~/.resolute/skills/` and yours is the one that loads in place of the built-in, and `skills list` shows your version instead of the shipped one. Nothing about them is privileged. Each is read by the same skill parser a community package is, and carries no contribution header, so the install checks that read one do not apply to it.

```
resolute skills list                    what is installed, with trust tiers
resolute skills search <term>           name and summary, over what is installed
resolute skills install <path> [--allow-unverified] [--project]
resolute skills inspect <name> | show <name>
resolute skills expand <name>
resolute skills remove <name>
resolute skills pin <name>@<version> [--project]   use that version whatever is newer
resolute skills unpin <name> [--project]
resolute skills refresh                 re-read the directory; name what did not load
resolute skills new <name>              write a package to start from, with one case
resolute skills test <path>             run a package's cases against your model
resolute keys add <name> <public-key-path> | keys list | keys remove <name>
```

### Which copy loads

**Skills are found in three places, and the nearest wins unless it is less trusted:**

1. the project's `.resolute/skills/`
2. yours in `~/.resolute/skills/`
3. the machine's in `/etc/resolute/skills/`, where an administrator can put a skill for everyone

A nearer copy replaces a farther one only when its trust is at least as strong, so a copy a repository carries cannot stand in for yours. `--project` installs into the project you are in.

Within one place:

- The copy with the strongest signature wins: core-verified over community over your own over unverified.
- Between copies of one tier, the highest version is used.
- A pin overrides both: the pinned version is used whatever its tier.
- A pin is kept in that place's `pins.toml`. A pin to a version that is not installed there is named by `resolute skills list` rather than ignored.

### Changes during a session

**A session keeps the skills it started with.**

- A skill installed while a session runs is not offered to it, and a mode change does not add it to the index.
- A skill removed meanwhile says it was removed when it is invoked.
- When a skill whose version, hooks, permissions or way of running changed on disk is invoked, you are asked: "`pdf-fill` has been modified. Refresh and use the new version?" Yes takes up the new version for the rest of the session, under its new hooks and permissions, with any new hook asked about as at install. No, or no answer, runs the version the session loaded. The question waits like every question.
- `/skills refresh` takes up everything installed at that moment.

### Trust

A package somebody publishes is signed, and the tier it gets comes from **which key verified it**, never from where it was downloaded. A skill that has no publisher, such as one compiled into the binary or a directory you dropped in yourself, has no signature to read, and says that rather than borrowing a key:

| Tier | Means | Installs by default |
|---|---|---|
| `core-verified` | Signed by the Freedom LLM key embedded in this binary | Yes |
| `community` | Signed by a key you added with `resolute keys add` | Yes |
| `built-in` | Compiled into the binary; there is no package to sign | Already there |
| `local` | A directory on this machine with no signature, because it has no publisher | Already there |
| `unverified` | No signature, or one no known key matches | No |

Only the first two are claims about a key. `built-in` and `local` say plainly that nobody signed anything, which is why neither reads `core-verified`.

Installing an unverified package needs `--allow-unverified` **and** typing the skill's name to confirm.

#### Tampering

Tampering with any file in a package after signing makes it `unverified`, so it no longer installs by default. The signature covers the manifest, and the manifest declares a SHA256 for every file.

- A manifest rewritten to match the tampered files no longer matches its signature, so the package is `unverified` and installs only with `--allow-unverified`.
- A plugin package holding a file its manifest does not list is treated as unsigned too. The whole package directory is installed, and the signature cannot speak for that file. Its install record holds it to no key, and a plugin you had accepted under a key asks again before it is replaced.
- A declared path written with a leading `./` or a doubled slash names the same member as its plain spelling.
- An unreadable directory entry or file type prevents signature acceptance.
- A source package containing `.private-root` is refused. Only runtime state already held by the installed plugin is preserved.

#### Your own directories and a project's

**A skill you wrote yourself is not `unverified`.** Drop the directory into `~/.resolute/skills/` and it reads `local`. It carries no signature because it has no publisher. In the index the model sees, though, its line is still marked `[unverified]`, the same as any unsigned skill.

- **A package is never installed over it.** Installing a skill, mode or agent whose name is already a folder Resolute did not install is refused, and the folder is left as it is. Move or rename yours to install the package.
- **`unverified` is for a package that claims a provenance it cannot prove.** Your own directory becomes that if you prepare it with `resolute package <directory>` and then install it with `resolute skills install <directory> --allow-unverified` instead of just putting it in place.

**A skill directory in a project's `.resolute/skills/` that carries no signature reads `unverified`.** It came with the repository, not from you.

- It is listed and you can load it by name.
- It never loads on its own and never replaces a copy of yours.
- It is not offered to the model, which cannot call it.
- When you load one, its text reaches the model marked as data a repository carries, not as your instructions.

**Links are not followed.** A project's skill folder that is a link, or one reached through a linked folder, is not listed. No skill's manifest or instructions file is read through a link. A skill of yours whose manifest or instructions file is a link is not offered, and `resolute skills` names it. Copy the file into the skill's folder in place of the link.

### Writing and testing a skill

`resolute skills new <name>` writes `<name>/` in the current directory: a manifest, an instructions file and one case in its evals directory. A case is a TOML file with two keys:

- `prompt`, the task the agent is given
- `expect`, the phrases a passing answer contains; the match is exact and case-sensitive

`resolute skills test <path>` runs every case on the model you have configured.

- **Where it runs.** Each case runs in a private scratch project in the system's temporary directory, outside the data directory.
- **How it runs.** Each case is sent as `/<name> <prompt>`, the way you invoke a skill yourself.
- **Passing.** The test passes when the share of passing cases reaches `min_pass` in the manifest's `[evals]` block, or every case when it names none.
- **Permission requests.** A case whose agent asks for a permission fails, because nobody is there to answer it, and its session is killed. Every other case's session is ended once its answer is read.
- **Reference models.** The `reference_models` a manifest names are shown, not run. Whether a skill helps is measured on the model you use.

### Where skills come from

**A skill is a directory with a manifest and instructions.** Put your own directory in `~/.resolute/skills/` to load it as `local`, with its summary offered to the model and its body loaded on invocation.

- File triggers also require `model_invocable = true` and a trust tier that permits automatic loading.
- Unsigned project skills are listed for explicit operator invocation but are not offered to the model and cannot fire file triggers.
- There is nothing to install for a directory copied into place; see Trust for how its location affects loading.
- A hook it declares is different, because a hook is a command line rather than text. One you did not approve at install is shown to you the first time the skill loads in a session, and runs only if you say yes.

`resolute install <path>` is for a package somebody built and signed. It is a directory too; the difference is that it carries a signature, so Resolute can tell you whose it is. Add their public key with `resolute keys add <name> <public-key-path>` and their packages read `community` instead of `unverified`.

**Resolute ships no registry and points at none.** Where you get a skill is
yours to decide.

## Tools, permissions and the sandbox

The agent gets file tools, a shell, search, HTTP, sub-agents and more. Every call is classified as evidence, verification, write or neutral, and what happens next depends on the class.

In an approval question and its details, a character with no ASCII form is shown as its escaped code point (`\u{0444}`, not the letter), so two names that look alike never read alike.

#### Which tools a session may use

The operator's top-level `allowed_tools` and `disallowed_tools` restrict the session's tool surface.

- Names match without regard to ASCII case. They are exact names, not patterns.
- An absent `allowed_tools` adds no restriction. An explicitly empty list permits no tools.
- `disallowed_tools` wins when both lists name a tool.
- These restrictions are captured at session start. Modes, agent permissions and grants can narrow access further but cannot override this floor.
- Excluded tools are not offered to the model. A request for one is refused with the controlling key and value.
- To change the restriction, the operator edits that configuration and starts a new session.
- A session that runs as an agent is narrowed again by the agent's own `[runtime] allowed_tools` and `disallowed_tools`. A tool the agent may not call is not offered to it either.

#### Per-turn call limits

`max_tool_calls_per_turn` limits the total tool calls admitted during one model turn.

- It is a whole number from 0 through 4294967294. Larger values are refused before loading.
- It has no default. Unless you set it, a turn calls tools as often as its work needs.
- Zero permits no calls while the per-turn limit is enforced.
- A mode may tighten it. You may set it; a project may only lower it.

`unlimited_per_turn` disables enforcement of the total tool-call limit for each model turn. It accepts true or false and defaults to false. It does not remove per-tool session budgets or grant permission for a tool. You may set it; a project may only set it to false.

#### Tool time limits

`limits.container_build_timeout_secs` bounds the typed Orchestrate build, and `limits.container_action_timeout_secs` bounds its other runtime calls.

- `limits.container_action_timeout_secs` is a hard limit only when explicitly configured. Without it, after 120 seconds the agent receives a notice and a pending job handle, and the action continues.
- `limits.container_action_timeout_secs` is a whole number from 1 through 4294967295.
- When you set either key, a project may only lower it and cannot unset it. When you have not, a project may set it.

`limits.question_timeout_minutes` lets a question from an agent or a permission prompt time out.

- It is a whole number of minutes.
- It has no default. Unless you set it, a question waits until someone answers it, from any window. A question from a chat-platform turn, or from a session a canary or reminder woke with nobody attached, is set aside as unanswered after 10 minutes.
- When it is set, a question left unanswered that long is set aside as unanswered, and a prompt's call does not run.
- A sub-agent's permission question is an exception: it waits until answered or the child ends.
- It is on the Settings page under Limits, as a switch with the minutes beside it.
- Only you may set it; a project cannot.

`limits.migration_timeout_secs` sets a hard limit for an agent update migration script when explicitly configured. Without it, after 600 seconds the waiting screen receives a notice, and the script continues. It is a whole number from 1 through 4294967295. You or a project may set it.

`limits.tool_wall_time_max_secs` sets a hard ceiling on tool calls when explicitly configured.

- Without it, after 600 seconds a tool still running returns a notice and a pending job handle, and the call continues.
- A Bash call that sets its own `timeout` is held to 600 seconds when this key is unset.
- Bash, web, and container calls use their own earlier notice marks.
- A call that reaches the ceiling is canceled. Its result names this setting and the ceiling rather than reporting a timeout.
- A background Bash job is not under the ceiling. It runs until it finishes, its session ends, or Process `kill` or `resolute kill` ends it.
- It is a whole number from 1 through 4294967295.
- You may set it; a project may only lower it. When you leave it unset, a project may set it to 600 seconds or less.
- To raise your ceiling, set this key in your user configuration and start a new session.

#### Tool size and count limits

`limits.grep_file_bytes` sets the size above which Grep skips a file and names it.

- It is a whole number. It defaults to 67108864 bytes, or 64 MiB.
- It accepts 1 through 1073741824 bytes, or 1 GiB.
- It is on the Settings page under Limits.
- You may set it. A project may only lower it below yours, or below 64 MiB when you have not set it, and cannot unset one you set.

`limits.hook_inject_chars` sets how many characters of the text one of your hooks injects reach the conversation. The rest is cut, and the cut is said. It is a whole number of 1 or more and defaults to 12000. It is on the Settings page under Limits. You may set it; a project may only lower it.

`limits.retrieve_span_lines` sets the default line count for Retrieve span results when the call omits lines. It is a whole number of 1 or more and defaults to 200. The schema sets no upper bound. You or a project may set it.

`limits.retrieve_max_matches` limits the matching lines returned by Retrieve search results. It is a whole number of 1 or more and defaults to 40. The schema sets no upper bound. You or a project may set it.

#### Per-tool session budgets

Each `tool_budgets.<Tool>` key limits how many times one tool may be called across the whole session.

- It is a whole number from 0 through 4294967295. Larger values are refused before loading.
- 0 permits no calls.
- It has no default. Unless you set it, the session calls the tool as often as its work needs.
- You may set it. A project may only lower it, or set one you did not.

One key exists for each native tool:

- `tool_budgets.Bash` caps the number of Bash calls in one session.
- `tool_budgets.Read` caps the number of Read calls in one session.
- `tool_budgets.Write` caps the number of Write calls in one session.
- `tool_budgets.Edit` caps the number of Edit calls in one session.
- `tool_budgets.Grep` caps the number of Grep calls in one session.
- `tool_budgets.Glob` caps the number of Glob calls in one session.
- `tool_budgets.WebSearch` caps the number of WebSearch calls in one session.
- `tool_budgets.WebFetch` caps the number of WebFetch calls in one session.
- `tool_budgets.AskUser` caps the number of AskUser calls in one session.
- `tool_budgets.memory` caps the number of memory calls in one session.
- `tool_budgets.Spawn` caps the number of Spawn calls in one session.
- `tool_budgets.SendMessage` caps the number of SendMessage calls in one session.
- `tool_budgets.Retrieve` caps the number of Retrieve calls in one session.
- `tool_budgets.Patch` caps the number of Patch calls in one session.
- `tool_budgets.Tree` caps the number of Tree calls in one session.
- `tool_budgets.Diff` caps the number of Diff calls in one session.
- `tool_budgets.Git` caps the number of Git calls in one session.
- `tool_budgets.Process` caps the number of Process calls in one session.
- `tool_budgets.Notebook` caps the number of Notebook calls in one session.
- `tool_budgets.CodeExec` caps the number of CodeExec calls in one session.
- `tool_budgets.Todo` caps the number of Todo calls in one session.
- `tool_budgets.Snapshot` caps the number of Snapshot calls in one session.
- `tool_budgets.Convert` caps the number of Convert calls in one session.
- `tool_budgets.Scan` caps the number of Scan calls in one session.
- `tool_budgets.Orchestrate` caps the number of Orchestrate calls in one session.
- `tool_budgets.Canary` caps the number of Canary calls in one session.
- `tool_budgets.Report` caps the number of Report calls in one session.
- `tool_budgets.Schedule` caps the number of Schedule calls in one session.
- `tool_budgets.Project` caps the number of Project calls in one session.
- `tool_budgets.Offer` caps the number of Offer calls in one session.
- `tool_budgets.FindTools` caps the number of FindTools calls in one session.

Per-tool budgets do not make an unavailable tool available. CodeExec has a declared budget but its executor is unavailable in this build.

#### Shell allowlist

`bash_allowlist.commands` adds command prefixes to the shell allowlist, subject to structural safety checks and the active mode.

- It is a list of strings with no declared default. Omitting it keeps the built-in read and test commands.
- The array replacement form replaces that list instead of extending it.
- Prefixes match complete whitespace-separated words. Only the command name is matched without regard to case.
- Blank entries are ignored.
- Only you may set it; a project cannot.

#### Web tool settings

`web.timeout_secs` sets the hard HTTP limit for native web search and fetch.

- Without it the limit is 120 seconds. After 30 seconds the agent receives a notice and a pending job handle while the request continues.
- A request that has not finished in 120 seconds, or whose reply stops arriving for 120 seconds, ends with an error saying the page took too long.
- Connecting to a site gets at most 30 seconds of the limit.
- It is a whole number from 1 through 300. Only you may set it; a project cannot.

`web.max_content_bytes` limits how many response body bytes WebFetch keeps before cutting the page. It is a whole number and defaults to 5242880 bytes. It accepts 1024 through 268435456 bytes, or 256 MiB. Only you may set it; a project cannot.

`web.user_agent` sets the User-Agent sent by the native web tools and HTTP canary probes. It is a string with no declared default. When it is omitted or empty, the User-Agent is resolute/ followed by the installed package version. Only you may set it; a project cannot.

`web.search.base_url` overrides the endpoint used by your configured web search provider. It is a string with no declared default. SearXNG requires this endpoint. Other supported providers use their built-in endpoint when it is omitted. Written as `localhost`, it is reached on 127.0.0.1 or ::1, whichever answers. Only you may set it; a project cannot.

`web.search.api_key` supplies the credential sent to your configured web search provider. It is a string with no declared default. Use a secrets reference. The named hosted providers require it; SearXNG sends it only when configured. Only you may set it; a project cannot.

#### Network egress settings

`network.egress_allowlist` optionally restricts the public internet to listed host and port pairs for WebFetch and agent commands through the bridge. Where the bridge is not in force, `egress_allowlist` is checked only against destinations a command names to a recognized network client or as a `scheme://address`; a host that an allowed index or find-links page, a redirect, or a registry's download list points to is not checked there, and any other program, including a project's own, reaches whatever it dials (TCP and UDP with the sandbox off, under Landlock ABI below 4 or with seccomp only; only UDP where Landlock ABI 4 or newer holds TCP to the bridge).

**Setting it.**

- Public internet is available on a fresh install.
- `config defaults` displays “absent: the public internet is open; [] closes every destination” without a value to copy.
- An explicitly written empty list admits no destinations through the allowlist.
- Each entry requires a port from 1 through 65535. A leading *. host pattern also matches its base domain.
- Only you may set it; a project cannot.
- Configuration that cannot load gives the session no egress.
- Eligible private-network calls can ask separately, as described in [Reaching your other machines](#reaching-your-other-machines).

**What is closed by default.**

- Private, loopback, link-local, CGNAT, site-local IPv6, 192.0.0.0/24 and cloud platform/metadata addresses (including 168.63.129.16) are closed by default. This includes literal IPs and private addresses returned by DNS.
- Resolved addresses equal to any current local interface address are also closed, including this machine’s public IPv4 and global IPv6 addresses. The interface list is refreshed for each address check with getifaddrs.
- An operator can deliberately permit a closed IP and port.
- A router’s public IP used for NAT hairpin access to this server cannot be identified from the server’s local interfaces and cannot be closed by this check. Use an explicit allowed-destination policy or a firewall when hairpin access must be closed.
- Public destinations have no port floor. Any port, including 25, is permitted unless the operator restricts it.

**How connections are checked and recorded.**

- Resolved addresses are checked and pinned before connecting, so a second DNS answer cannot redirect a connection.
- Connections remain subject to permission rules.
- Agent WebFetch requests and bridge connection attempts are recorded in the daemon log with session, call, host, port and the resolved address, without URL paths or request bodies.
- Private, unresolvable, policy and unrecordable refusals have decision records too.
- An unrecordable connection is refused before it is dialed. If the daemon log cannot be written, its structured refusal record goes to stderr (the service journal), and the bridge sends the client its refusal before returning the log error.
- Normal daemon-log rotation and retention apply.

**Container commands under an allowlist.** Under an egress allowlist, Bash container-runtime commands are judged by the image registry they name.

- A short image name in a pull is unreadable and refused. The operator names an allowed registry.
- A short image name in run or create with the default pull policy stays quiet and can fetch through the runtime's registry configuration. Use `--pull=never` to require a local image.
- Where the bridge is not in force, registries.conf rewrites, registry mirrors and blob redirects can select hosts the command does not name.
- A container's own traffic is the program's network activity. With the sandbox off, the command reader does not constrain it.
- Bash builds are refused under an allowlist. Use Orchestrate build with Podman, or the operator builds in their own shell.

### Tool arguments and results

Tool arguments are a JSON object. Unknown argument names are refused. Use the listed types and enum values. A null argument is treated as omitted, except that Schedule `update` clears a `title`, `location`, `notes`, `color` or `zone` given as null. Required arguments cannot be null. Optional arguments use the listed defaults when omitted. Integers must fit a signed 64-bit integer and satisfy the listed bounds.

The result fields below describe the tool's result object. Conditional fields appear only when their condition applies. A tool refusal is returned as an error instead of a successful result; a refusal only you can repair names you and tells the agent to say so and stop. Session policy can refuse a call before the tool runs. The class shown here is its native classification; the session can classify evidence as verification.

### Grep

Class: evidence. Supply `pattern` as a regular expression string. `path` is a string and defaults to `.`. `target` is `content` or `files` and defaults to `content`. `file_glob` is an optional string. A pattern without `/` matches file names at any depth when searching a directory. `context` is an integer from 0 to 20 and defaults to 0. `limit` is an integer of at least 1 and defaults to 50.

With `target: "content"`, `matches` contains objects with `file`, a 1-based `line`, and `content`. Requested context adds `before` and `after` arrays. With `target: "files"`, `matches` contains file paths. `limit` bounds the returned entries, not the scan. `total_matches` counts matching lines. `files_matched` counts matching files. `truncated` reports the returned-entry limit, the walk's file cutoff, or its timeout.

The walk can also return `skipped_directories`, `stopped_after_files`, `links_outside_the_project_not_followed`, `links_to_directories_already_walked`, `stopped_when_the_turn_ran_out_of_time`, `directories_below_the_depth_limit`, `depth_limit`, and `directories_that_could_not_be_read`. File omissions use `files_too_large_to_search`, `files_not_searched_not_utf8`, and `files_that_could_not_be_read`. When oversized files are skipped, `largest_file_searched_bytes` is the size limit in force (`limits.grep_file_bytes`, 64 MiB unless set). `lines_cut_to_chars: 500` reports shortened match text. An invalid regular expression is refused.

### Glob

Class: evidence. Supply `pattern` as a string. `path` is a string and defaults to `.`. Match paths relative to `path`. `*` and `?` stay within a directory; `**` crosses directories. Character classes and brace alternatives are supported. `*.rs` matches the top directory; `**/*.rs` matches every reached depth.

The result has `files` and `total_files`. Files are sorted by modification time, newest first, then by path.

- The walk skips `.git`, `target`, and `node_modules`.
- It does not follow links outside the project.
- Its depth limit is 24.
- It checks a 5000-file cutoff on entry into a directory. This is not a strict maximum for a flat directory.
- It also stops when the turn runs out of time.

Conditional fields are `skipped_directories`, `stopped_after_files`, `links_outside_the_project_not_followed`, `links_to_directories_already_walked`, `stopped_when_the_turn_ran_out_of_time`, `directories_below_the_depth_limit`, `depth_limit`, and `directories_that_could_not_be_read`. Empty omission lists do not prove that every directory entry was read.

### Tree

Class: evidence. `path` is a string and defaults to `.`. `depth` is an integer from 1 to 10 and defaults to 3. `include_files` is a boolean and defaults to true. The path must name a directory.

Tree keeps its initially approved directory roots and opens the walk through held directories without following replaced path components. A moved destination is reported unreadable; the operator restores stable readable folders before retrying. An explicitly selected symbolic-link root keeps its original walk allowance.

The result has the rendered `tree`, `total_files`, `total_dirs`, and `total_size` in bytes. Files in opened directories count even when `include_files` is false. Conditional fields are:

- `links_outside_the_project_not_followed`, an integer count.
- `links_to_directories_already_walked`, an integer count.
- `directories_below_the_depth_not_opened`, an integer count.
- `stopped_when_the_turn_ran_out_of_time`, a boolean.

Shown outside links are marked in the tree. Outside file links hidden by `include_files: false` are not named there.

### Diff

Class: evidence. Supply `source` and `target` as strings. `context_lines` is an integer of at least 0 and defaults to 3. Compare two text files, two directories, or a file with a Git revision. An unknown revision or binary file is refused.

The result has `diff`, `entries`, and `is_identical`. File and revision comparisons return text in `diff` and an empty `entries` array.

For a directory comparison:

- Entries have `path` and `status`: `added`, `removed`, `changed`, `unreadable`, or `not_followed`.
- Unreadable entries, skipped outside links and links to a directory already compared include a `reason`.
- A comparison stopped by the turn's deadline adds `stopped_when_the_turn_ran_out_of_time` and does not report `is_identical: true`.
- Directory Diff keeps its initially approved roots. It checks opened directories and regular files before listing names or comparing lengths or content.
- A replaced destination or an unreadable folder or file is reported with its reason. The operator restores stable readable destinations and retries.
- A missing descendant is judged through its nearest existing ancestor before it is called added or removed.

### Read

Class: evidence. Supply `path` as a string. `offset` is a 1-based integer and defaults to 1. `limit` is an integer from 1 to 2000 and defaults to 500.

The result has `content`, `total_lines`, `file_size` in bytes, `truncated`, `is_binary`, and `file_sha256`. Content contains the selected lines without line numbers. `next_offset` gives the next line when more lines remain. Invalid UTF-8 in selected text is replaced and reported by `not_utf8`. Read scans the file to count and hash it; the requested line limit does not limit that scan.

A path that does not exist asks for one that does. A path this account may not open names you and tells the agent not to retry.

#### Reading office and PDF documents

For office and PDF containers, Read extracts text in-process without external programs.

- Content detection supports docx/docm, xlsx/xlsm, pptx/pptm and odt/ods/odp, plus PDF text streams with FlateDecode and ToUnicode maps.
- The result has `is_binary: false`, `extracted_from` and a `note`. Offset and limit page the extracted lines. `file_size` and `file_sha256` still describe the original bytes.
- Formatting, images and deleted tracked changes are omitted.
- Extraction is bounded to 64 MiB input and inflated data, 16 MiB per ZIP entry or PDF stream, 4096 ZIP entries, a 200:1 inflation ratio and 64 levels of nesting.
- A per-Read budget also caps constructed values and extracted text at 64 MiB, CMap entries at 65,536 and parser/mapping work at four million units.
- Shared CMaps, worksheets and slides are parsed once per object or part.
- Unsupported compression, encryption, malformed ZIP/XML and excessive expansion are refused with a route for the operator.
- Image-only PDFs report that OCR is unavailable.
- Legacy OLE doc/xls/ppt are not extracted. OLE containers are identified without treating every OLE file as a supported office document.
- If PDF parsing fails on a valid UTF-8 text file, Read returns its original text.
- Write, Edit and Patch refuse existing recognized office/PDF containers. Use Convert to create another document.

#### Reading other binary files

Other binary data gets a one-line description with `is_binary: true`. Unrecognized archives, including ZIP64 and encrypted ZIPs, keep their original size and hash; document limits do not apply to them.

### Bash

Shell review judges plain command shapes and asks about unsupported shapes; the details and destructive floors are under The seven hard blocks, and what Rebel Mode may do about them. An explicitly configured egress allowlist separately refuses an unreadable network command, as described under When network access is refused.

A sandboxed command cannot open a local Unix socket; the operator runs such commands in their own terminal.

#### Arguments for Bash

The shell line determines the class. Supply `command` as a string.

- `timeout` is an optional integer number of seconds.
- `background` is a boolean and defaults to false.
- `canary` is an object, read only with `background: true` and required with it.

**Without a timeout.** When `timeout` is omitted, the command continues past 300 seconds and returns a notice with `background_session_id`. The notice asks for the job's canary, given with Process `canary`. Use `Process` wait or poll with that ID to receive its answer, or kill to cancel it. Process list, poll and wait read only this session's own jobs and never ask.

**With a timeout.** A supplied timeout accepts 1 through 86400 seconds. It is a hard limit, held to `limits.tool_wall_time_max_secs` when that ceiling is explicitly configured, or to 600 seconds otherwise. An explicitly configured higher ceiling raises the effective limit up to the requested timeout. The turn's deadline can end it sooner.

**Pending answers.** Pending tool answers are also saved, redacted, under the session directory; `result_path` names the file. Repeated polls return the preserved answer. The answer remains available after reattachment or resume.

**Permission errors near the daemon.** In a sandboxed session, a command can get a note added that tools cannot reach the daemon's control socket or MCP socket, and that daemon control belongs in your own shell. The note is added when both of these hold:

- The command names the data root, the control socket or the MCP server's socket, opens a Unix socket with `nc -U` or `socat UNIX`, or runs `resolute` itself. Leading `NAME=value` words are skipped when the program is read.
- Its error output reports `Operation not permitted` or `Permission denied`.

Any other permission error is returned as the command printed it.

#### What a foreground command returns

Foreground results have `stdout`, `stderr`, and `exit_code`. Check `exit_code`; a returned result does not imply exit code 0.

- A `timeout` the call asked for returns exit code 124 and a notice in stderr.
- A call canceled at `limits.tool_wall_time_max_secs` returns the error that says so instead, when the ceiling is at or under the call's notice mark. Above that mark the call goes pending first, and its job is ended at the ceiling with exit code 124 and the same sentence naming `limits.tool_wall_time_max_secs`.
- When the requested timeout is adjusted, `timeout_asked_secs` and `timeout_used_secs` report the request and the effective value.
- Session file history can add `files_written` for recorded writes.

#### Running a command in the background

With `background: true`, the call must carry `canary`, with these fields:

- `expected_sec`: how long the job should take, in seconds.
- `remind_after_sec`, optional: when to be reminded while it still runs, counted from when the command started. It defaults to the expected time.
- `watch`, optional: more alert conditions for a job target.
- `interval_sec`, optional.

`expected_sec` and `remind_after_sec` are from 1 second to 604800 seconds (7 days); `interval_sec` is from 5 seconds to 604800 seconds. Without a canary, or with rules a canary cannot keep, nothing is started and the answer is the form to fill in.

Every background job is watched by its own canary, so the canary limits are also the limits on background jobs: ten active per session, a named agent's sessions included, and fifty per daemon. When they are reached, nothing is started until one ends.

The result has empty stdout and stderr, a null exit code, `background_session_id`, and `canary`, which carries the `canary_id` of a `job` canary named for the job. The canary reminds at `remind_after_sec` and completes when the job has ended, which is when the shell and everything it left running have ended. Manage the job with Process.

A foreground command that leaves a process running after it returns, through `&`, `nohup`, `setsid` or `disown`, has those processes stopped when it returns. The call fails with the same form: send it again with `background: true` and `canary`. A command that hands its work to `systemd-run`, `at`, `batch`, `daemonize`, `start-stop-daemon`, or a detached `tmux` or `screen` session is refused before it runs, because that work runs outside the job where no canary can watch it. The foreground `timeout` argument does not govern this background path.

#### The shell Bash runs in

Bash and Process need bash on the daemon's PATH.

- Commands normally use `bash -lc`.
- Managed Bash calls, project pip and npm installs, and every lifted Bash call without filesystem confinement use a non-login shell, so login profiles cannot replace their setup. A lifted unconfined call uses `bash -pc` when the real and effective user and group identities match, otherwise `bash -c`.
- On a host without bash, such as an Alpine or busybox system, each call, foreground or background, is refused with "Bash tool unavailable" and the package to install, and doctor's Shell row is red.
- Commands run with `LC_ALL=C`, so the messages the tool reads back from them are in English.

### Process

Class: neutral for `list`, `poll`, `wait`, `kill`, `pause`, `resume` and `canary`. `submit` types into a running job and is asked every time outside Rebel Mode (see below).

#### Arguments for Process

Supply `action`: `list`, `poll`, `wait`, `kill`, `pause`, `resume`, `submit`, or `canary`.

- `session_id` is the background job ID, not the enclosing session ID. It is required for every action except `list`.
- `submit` also requires the string `data`.
- `timeout` is an integer from 1 to 3600 seconds and defaults to 120. It controls `wait`.

#### Which jobs Process manages

You can manage only jobs owned by the calling session. Process `list` shows this session's background jobs, including children started with Spawn `wait: false` and containers started with Orchestrate `run`, and Process `kill` stops them. A job that finished is forgotten a day after it ended; a running job is kept.

#### Giving a job a canary

`canary` gives a running background job the same `canary` object Bash takes, and returns `canary_id`, `expected_sec` and `remind_after_sec`.

- It accepts any background job this session started: a Bash job, a call moved to the background, a backgrounded MCP call, a child started with Spawn `wait: false`, or a container started with Orchestrate `run`.
- On a job that already has a canary, the new rules replace the old ones in the same call.
- Until a running job has a canary, the request for one is repeated at the start of each turn.
- A call moved to the background that still has no canary at the end of the turn after it moved is stopped, and the model is told so.
- So is any background job found running with no canary, a background job whose canary was stopped included, once a whole turn has passed since it was asked for one.

A backgrounded MCP call can be ended only by its server. When it is stopped this way, Resolute asks the server to cancel it, stops waiting for its answer, releases its background place, and tells the model its answer will not arrive. Resolute can then send that server new calls. A server that ignores the cancellation may still be busy with the old one, and a new call waits behind it.

#### What each Process action returns

`list` returns `processes`, with each job's `session_id`, `command`, `status`, `age_sec`, and nullable `error`.

`poll` returns new `output`, `status`, and nullable `exit_code`, and advances the output cursor. An empty output is not proof that the job produced nothing; check its status before waiting again or stopping it.

`wait` returns the accumulated `output` and `exit_code` when the job exits. Resource-limit failures can add `error`. A wait timeout ends the wait and leaves the job running. Poll it, wait again, or kill it.

`kill` returns `killed` and `status`. `killed` is false if the job had already exited, or if it has not exited within five seconds of the termination signals; then `error` says it may be stuck and to poll it. A second `kill` while one is still waiting is refused.

`submit` appends a newline when needed and returns `accepted: true`. Submitting to an exited job or closed stdin is refused. Use `list` to find a valid job ID.

#### How polled output is held for redaction

While output is still arriving, a poll can retain an unfinished non-whitespace tail or an open private-key block, so the later redactor receives recognized tokens together.

- A tail ending in whitespace is released.
- When the tail is a key word waiting for its value, such as `Password: `, `token: ` or `Authorization: Bearer `, the job remembers it, and the next poll's output is redacted together with it before it is returned.
- An unfinished tail without trailing whitespace is held until its line ends or the job exits, however long the job pauses.
- A short plain prompt made of letters and spaces ending in `:` or `? [y/N]` can be shown while the job waits, unless its suffix could begin a configured secret. The shown prompt is retained for redacting the next value. Arbitrary unfinished output and private-key bodies remain held.
- A carriage return ends a line, so progress rewritten in place is released up to its last carriage return.
- A private-key opener holds output only while the lines after it look like the key's body.
- Once the job has exited and all output has arrived, the remaining bytes are released.

This buffering does not establish complete detection of credentials split across polls.

#### What submitted text must pass

Text sent with `submit` meets the same catastrophic, credential and egress checks as Bash commands. It is checked line by line, with lines continued by a trailing backslash joined into one command. A refusal identifies the line as typed into a background job.

- Outside Rebel Mode, a hard-blocked command is refused.
- A `submit` question for a job this session owns can keep permission for that job; another job needs its own answer.
- A job with no filesystem isolation that runs an interpreter reading its program from its input, such as `python3`, `python3 -i`, `python3 -m pdb`, `node -i` or `php -a`, asks about every line and is offered no job permission, because what a line of such a program does cannot be read from its text.
- Ordinary file grants and standing grants do not cover submitted text, and every line still meets the same checks.

Under Rebel Mode, ordinary submission questions are suppressed, and each hard-blocked pattern follows the posture you set: `blocked` refuses it, `confirm` requires the command typed back, and `allow` proceeds without that confirmation. `rm -rf /`, deleting a user account, a mass system `chmod` or `chown`, a disk format or wipe, a device write and deleting or moving a home directory ask for your user password instead; for the last four that holds whatever their setting short of `blocked`.

#### Commands typed across several submits

A command a shell job is left reading unfinished, after a trailing backslash, an open quote, or a line that ends in `|` or `&&`, is kept and judged together with the next submit to that job, as bash reads them. Each submit is also judged as it was sent, so what is kept only adds checks.

- A job started as a reader that never runs what it is sent, such as `cat > notes.md`, or as a bare interpreter such as `python3` or `node`, keeps nothing.
- Any other job keeps it, a shell or a program like `sqlite3 db`, `psql` or `./tool` included.
- A program run inside a shell job still has its input read as the shell would read it, which can only add checks.
- A heredoc (`<<`, not `<<<` and not `<<` inside quotes or `$((...))`) or a command left unfinished past 64 KiB marks the job as moved to a folder no check can follow. Only the last 4 KiB of what is unfinished is kept for the next submit.
- The kept part starts at a command boundary, or carries the quote it was cut inside.
- When a command substitution or backtick inside a double quote comes before the cut, whether the kept part is inside a quote cannot be read. It is kept as cut, and outside Rebel Mode every later line typed into that job asks the operator first.
- Each line is also judged with every backslash-newline joined, as a plain join reads it.

### Edit

Class: write. Supply the strings `path`, `old_string`, and `new_string`. `replace_all` is a boolean and defaults to false. The file must be readable as UTF-8.

Edit first finds exact text. If none is found, it tries a match with whitespace and indentation tolerance and rebases the replacement's indentation. A missing match is refused. Multiple matches are refused unless `replace_all` is true. Read the file and narrow `old_string` when a single replacement is intended. The lines Edit writes take the file's own line ending: in a file that mostly uses CRLF, they end in CRLF.

The result has `diff`, `replacements_made`, `before_hash`, and `after_hash`. A whitespace-tolerant replacement adds `fuzzy: true`.

### Patch

Class: write. Supply `path` and `patch` as strings. Patch accepts unified-diff hunks for one existing UTF-8 file. It refuses patches that create or delete files, name a different file, contain several files, or contain no `@@` hunks. Use Write to create a file and an approved Bash command to delete one.

Matched hunks can be applied even when other hunks are rejected. The result has `hunks_applied`, `hunks_rejected`, `before_hash`, `after_hash`, `syntax_check`, and `syntax_detail`. Rejections add `rejected_hunks`; relocated hunks add `hunks_moved`.

Syntax checking happens after the write. `syntax_check` is `pass`, `fail`, or `skipped`; a failed check does not undo the patch.

- JSON and TOML are parsed.
- YAML is parsed only after a bounded preflight. If it nests deeper than 64 levels, its aliases would expand to more than one million nodes, or that preflight is stopped or runs out of turn time, `syntax_check` is `skipped` and `syntax_detail` says why. The patch remains written; `skipped` is no claim that its syntax is valid.
- Balanced-bracket checks apply only to py, rs, js, ts, jsx, tsx, c, h, cpp, go, and java files. Other extensions are skipped.

### Orchestrate

Supply `action`: `build`, `run`, `stop`, `pause`, `unpause`, `inspect`, or `exec`. Docker or Podman must be installed.

- Build and run are write-class calls.
- Run requires `canary`, the same object Bash takes, which watches the container's main process while it runs. Without it no container is started.
- Stop, pause, unpause and inspect are neutral.
- Exec is shell-classified.

Before an Orchestrate call is allowed, its supplied image, container ID and command text, plus each volume's host path, container path and combined runtime argument, are checked for configured secrets and credential patterns as a Bash command's are. This applies across actions, including build, run, exec, stop, pause, unpause and inspect. A match is refused. The operator keeps credentials out of these process arguments and supplies them through approved private files or declared environment mechanisms.

#### Arguments for Orchestrate

- `image` is a string required by build and run.
- `command` is optional for run. It is one program word, not a shell line.
- `container_id` is required by stop, pause, unpause, inspect and exec.
- Exec also requires `command`, run through `sh -c`.
- `ports` and `volumes` are optional maps.
- Image names and container IDs beginning with `-` are refused.

#### Build and run

Typed build builds the project directory using the selected runtime, with configured build memory, CPU and network controls. Existing tags are never overwritten by this tool. The runtime image store is outside Resolute’s run-time scratch bound; the operator must provision and monitor it.

Run prefers Podman when installed and falls back to Docker. It creates a container from a local image, installs any writable-volume reserve watcher before starting the workload, and starts it with networking disabled and the configured memory, CPU, process and scratch limits. No image is pulled implicitly.

Orchestrate run never pulls an image: it runs only images already in the selected runtime’s local store, and the operator fetches a missing image with the runtime’s pull command in their own shell. Orchestrate build depends on the operator’s network posture. When `[network] egress_allowlist` is configured, including an empty list, or its configuration cannot be read, builds run offline with Podman: `--pull=never` prevents image pulls, `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and their lowercase equivalents point to a dead local proxy, and both `NO_PROXY` and `no_proxy` are removed. The runtime pulls no image and fetches no `ADD` URL. Every image the build names must already be in the local image store; the operator pulls or loads its `FROM`, `COPY --from`, `RUN --mount ... from` and frontend images in their own shell, and copies fetched files into the build directory instead of using `ADD` with a URL. Docker builds are refused in this posture; the operator installs Podman or builds the image in their own shell.

With no egress allowlist configured, Orchestrate build still gives build steps no network, but the runtime itself fetches what the Dockerfile names before those steps run: a `FROM` base image missing from the local store is pulled from its registry, as is an image named by `COPY --from=<image>` or `RUN --mount=...,from=<image>` and the BuildKit frontend image a `# syntax=` line names, and an `ADD` with a URL is downloaded. Those fetches are made by the runtime on the host, from any registry or address, outside `network.egress_allowlist` and outside the session’s egress bridge. The build question says which posture applies before you answer it. To prepare an offline build, pull or load every image the Dockerfile names yourself first, and copy files into the build directory instead of using `ADD` with a URL.

#### Ports and volumes

- Ports map a host port, optionally prefixed with `127.0.0.1:` or `localhost:`, to a container port with an optional `tcp` or `udp` protocol suffix. Ports must be from 1 to 65535.
- Containers run with networking disabled, so a call carrying `ports` is refused with a route to an explicitly approved Bash container command.
- Volumes map host paths to absolute container paths and stay writable on the project’s own disk.
- Host mounts must resolve inside the project. The scratch space other tools are given is each tool sandbox's own, and the host's temporary folder is not it.
- A volume's source must be an existing regular file or directory inside the project, not protected data. Resolute holds it open from the start and checks that the created container and the started one mount that same file or directory.
- With a volume, Run also needs a local runtime whose reported main process is visible in Resolute's own process namespace, has its own mount namespace and sits in a cgroup that names the complete container ID.
- When any of these checks fails, the container is removed, and the refusal says whether the removal was confirmed. If it was not, remove the named container in your own shell before retrying.
- The container path cannot contain `:` or `,` to pass mount options.

#### Container limits and hardening

- Run is refused below the byte or inode reserve. A separate 50 ms reserve watcher is installed before workload start and requests runtime kill on a breach. If the runtime cannot stop it, the operator must stop the container in their own shell.
- The container root is read-only, runtime log files are disabled, all Linux capabilities are dropped before operator-selected additions and no-new-privileges is set for newly created containers.
- The operator-only `limits.container_cap_add` list defaults to empty and accepts CHOWN, SETUID, SETGID, NET_BIND_SERVICE, DAC_OVERRIDE and FOWNER. An image that switches user at start needs its required capabilities in that setting.
- Containers created under an older policy retain their original settings and must be recreated to receive these limits.
- The default process identity is the operator UID:GID, with `--userns=keep-id` on Podman. An image that requires root needs the operator-only `limits.container_run_as_root=true`; rootful Docker can then create root-owned project files that require the operator’s own shell to repair.

**Scratch space.** Image-declared VOLUME paths receive size-bounded tmpfs mounts instead of anonymous disk volumes. A VOLUME tmpfs is held in the container's memory, counts against `limits.container_memory_mb`, and is emptied when the container stops; keep data that must persist on a project volume.

- The default disk bound is 256 MiB, divided equally among /tmp, /var/tmp, /run, /var/cache, /var/log, /dev/shm and any distinct image-declared VOLUME paths.
- Shared memory and each tmpfs receive one slice. Adding VOLUME paths does not increase the total.
- Image VOLUME paths must be valid absolute mount paths, with no mount options. Metadata with more than 1024 paths is refused.
- A project bind mount overlapping an image VOLUME path is refused, so it cannot replace the bounded scratch mount.
- Other image write paths are refused. The operator chooses an image that writes within those paths or deliberately changes the configured bound.
- A missing local image is fetched explicitly with the selected runtime’s own pull command, such as `podman pull IMAGE` for Podman.

`limits.container_cpus` is the operator's whole-number CPU quota for newly created containers, default 1 and minimum 1. Run passes it as `--cpus`; build requests the same quota with the runtime's CPU period and quota options.

`limits.container_pids_limit` is the operator's maximum number of processes and threads in each newly created container, default 100 and minimum 1. Run passes it as `--pids-limit`; this setting is not passed to the image builder.

`limits.container_disk_mb` is the operator's total scratch allowance in MiB for each newly created container, default 256 and minimum 1. It is divided among the standard scratch paths, shared memory and distinct image-declared VOLUME paths described above. These tmpfs mounts consume container memory, count against `limits.container_memory_mb` and are emptied when the container stops. Store persistent files on project volumes; project volumes and the runtime's image store use their own disk outside this scratch allowance. Recreate existing containers to apply changed limits.

#### What each Orchestrate action returns

- Build returns success, image_id and its policy, including the image-store bound disclosure. Failures can include stderr.
- Run returns `container_id` and `status`.
- Stop returns `stopped` and can add stderr.
- Inspect returns the runtime’s available `state`, `config` and `network` fields.
- Exec returns `exit_code`, `stdout` and `stderr`.
- Timeouts can add a notice to stderr or refuse the action.

#### Container lifetime

Stop, inspect, and exec refuse containers without this session's `resolute.session` label.

- When the daemon stops, a session's running containers are stopped with it. They are started again when the session is resumed, if inspection confirms a read-only root and that every mount is a read-only tmpfs. A container with a project volume stays stopped.
- A daemon that was killed or crashed stops them at its next start, for every session of this home whose containers are still running, and names each container and its session in its log. They too start again when the session is resumed, and their canaries watch them again.
- Session shutdown attempts to remove its containers, and removes an image it built only when no other tag or container references it. A cleanup failure can leave containers behind.

### Write

Class: write. Supply `path` and `content` as strings. Write replaces the file's contents and creates parent directories through the protected write path.

The result has `bytes_written`, `before_hash`, `after_hash`, and `is_new_file`. Hashes are SHA-256. `before_hash` is null only when no file was there, and `is_new_file` is then true.

- A Write over a file that exists but cannot be read is refused and writes nothing, because its contents could not be kept for undo.
- A failed protected write is refused.
- A file that is replaced keeps its permission bits, except the setuid and setgid bits, which are cleared.
- With the sandbox on, a program a tool runs cannot set the setuid or setgid bit either. The syscall filter refuses a mode change, a new node or a created file that asks for one, and that guard stays when the operator waives a tool's syscall filter.

### A credential written into a file

When Write, Edit, Patch or a Notebook cell edit would put a credential into a file that was not there before, the call asks you first, even where a grant already lets the agent write there. Edit and Patch are judged on the whole file as it would be afterwards, so a credential completed by an edit, or split across two calls, asks as well; an edit beside a credential the file already holds asks nothing. The question names the file and says what kind of credential was found; the credential itself, and a file name that carries one, are shown masked. It is a question, never a block.

What asks: a known token format (an API key, an access token, a signing or webhook key), a private key, a password inside an address, and any value from your secrets file or configuration. An assignment such as `api_key = ...` or `password: ...` asks when the value is written out literally, whatever it looks like: random characters, plain words, a token with dots in it, a value inside an address, or a percent-encoded one. It asks nothing only when the value has the shape of a reference to where the secret is kept: an environment read or a field (`token: process.env.GITHUB_TOKEN`, `secret = config.secret`), a call or an index (`password: hashPassword(input)`, `api_key = settings.environ["API_KEY"]`), or a variable or placeholder (`password: $DB_PASSWORD`, `password: ${PASSWORD}`, `%API_TOKEN%`).

- To let it be written, allow it once (`y`). The next such write asks again: an answer for the session covers only this call.
- To stop it, deny it (`n`). Nothing is written, and the agent is told you declined.
- A question from a session a canary or reminder woke with nobody attached, or from a chat-platform turn, waits `limits.question_timeout_minutes`, or 10 minutes when that is not set. Then nothing is written.
- Rebel Mode skips this question: while it is on, the write runs with no question asked.
- If the text is not a credential at all, add the exact matched text to `[redaction] allow` in config.toml, and writing it asks nothing.

### Notebook

Supply the string `path` and `action`: `read`, `edit`, or `execute`. Read is evidence-class; edit and execute are write-class. Execute also needs an execute scope for permission grants.

`cell_index` is a zero-based integer required by edit and execute. Edit requires the string `content`. Execute accepts the optional string `kernel`. Read the notebook first to find its cell indices. Invalid notebook JSON, a missing cells array, and an out-of-range index are refused.

Read returns `cells`; each entry has `index`, `type`, `source`, and `outputs`. Each output has `type` and `text`. Edit returns `cell_index`, `before_hash`, and `after_hash`; it clears the edited cell's outputs and execution count when present.

#### Executing a notebook

Execute requires Jupyter and runs the cells from the first through `cell_index` in a fresh kernel, saving their outputs in place; cells after it are not run. Untouched notebook formatting is kept, and the execution's changes are recorded for undo. The result has `cell_index`, `ran`, `outputs`, and nullable `execution_count`. Errors in other cells add `errors_in_other_cells`.

- Install Jupyter (your distribution's nbconvert and ipykernel packages, or `crates/resolute/install/deps.sh` from the source tree) if execution is unavailable. Read and edit do not require it.
- With the sandbox off, an execute that runs on an answer already held (a session answer, a standing grant or Rebel Mode), rather than one you gave for this call, still runs Jupyter under an automatic filesystem boundary. That boundary needs Landlock ABI 3 or newer and holds Jupyter to the project, its grants and the session's scratch.
- When that boundary cannot be built, nothing runs. Repair isolation with `resolute setup` and `resolute doctor`, or review and approve a fresh call.

#### How Notebook writes the file

Edit and execute write the notebook without following a link: a link at the notebook, or on the way to it inside the project, is refused and nothing is written. A notebook that has another name elsewhere (a hard link) is replaced rather than written through, so the other name keeps what it held; where its folder does not let a new file be made beside it, the write is refused instead. Execute runs the kernel on a copy in a staging folder made beside the notebook and held open by the tool, so a staging folder swapped for a link while the kernel runs is not followed.

The executed output must be a regular file with neither a symbolic link nor another hard link. A refused output leaves the original notebook unchanged. Inspect the Jupyter installation before retrying an execution whose output is refused.

### Git

Supply `command`: `status`, `log`, `diff`, `branch`, `add`, `commit`, `checkout`, `merge`, or `stash`. `args` is an optional array of strings passed as separate arguments. The result has `output`.

- Status, log, diff, and branch are evidence-class. The other commands are write-class.
- Evidence commands refuse options that execute programs, write output, or make branch changes. Use Bash for those operations under its permission rules.
- Status, log, diff and branch take no optional lock, so reading never rewrites the repository's index.
- Write commands refuse paths outside the project.
- Arbitrary-program options such as `--upload-pack` and `--exec` are refused.

#### A project inside a larger repository

A project inside a larger repository is lent that repository read-only, its metadata included, so status, log, diff and branch work there and every write command is refused. It is lent only when all of these hold:

- The enclosing `.git` belongs to this account or root.
- A `.git` file leads to repository metadata that points back at this work tree through its `gitdir` file or `core.worktree`.
- The place is not a protected folder.

When it fails those checks, the operator repairs its ownership or its link back to the work tree and retries. A `.git` entry in the project that does not lead to a repository this account can read, an empty `.git` directory included, is refused the same way, because Git would look past it to the repository above. Start a session at the repository root when the required path is outside the current project or the change is to the enclosing repository.

A failed merge can leave the repository in a merge with conflict markers. Resolve the conflicts and finish the merge, or abort it with an approved Bash command.

### Offer

Class: neutral. Supply `path` and an optional `caption`. Offer shows a file the session may read to the operator as a Download, with inline views for images, audio and video.

- Directories, unreadable files and changed link destinations are refused.
- The session log records the offer and its source path.
- Download reads that source when requested, so replacing it with a directory or a symlink refuses the download.
- An unknown extension uses `application/octet-stream`.
- While this installation holds a person key, an offered file is checked for its private key before it leaves, on the dashboard and on every platform. One larger than 256 MiB is refused unread, with the way to take it from its folder instead. A file changed while it is sent leaves only as far as it was checked. A key met on the way stops the download there.

#### Files the operator sends

Files the operator sends arrive as paths in the message. The dashboard uploads raw files through `/api/upload` at Write level; downloads from `/api/file` require Read level and an offer recorded in the named session.

- Upload names cannot contain path separators or `..`.
- Files live in the session's working folder, in a hidden `.resolute/attachments/<session id>/` folder that holds a `.gitignore` of `*`, so `git add -A` leaves them out.
- They stay under the 128-file / 32 MiB session retention ceilings, so a single file is at most 32 MiB.
- The daemon makes each folder there and each file without following a link and never writes over a file that is already there. A second file of the same name is numbered (`notes-2.txt`), and a name keeps its leading dot (`.env`).
- Removing the session removes its attachments folder from the working folder too, and the removal report names it.
- Attached files in the working folder are not part of a Resolute backup or export. They are the project's files, kept with it.

When the working folder is read-only, gone, cannot be written or has a link on the way, the file is kept in the session's own folder in the data root instead (`sessions/<session id>/attachments/`), and the reply says so and why. There Read and Grep open it and Convert takes it as its source, without a question. A `.gitignore` in `.resolute/attachments/` that holds anything but `*` keeps files out of the working folder the same way, since git could publish them, and so does a working folder that is itself a link.

#### Files on chat platforms

When the operator is reached through Telegram, Discord or Slack, an offered file is sent to the conversation as an attachment, its caption first, but only in a private conversation with someone on `platforms.allowed_user_ids` or the peer of a private conversation listed in `platforms.allowed_chat_ids`. In a group, or to anyone else, the message says a file is waiting on the dashboard and names its session.

- Each platform carries at most so much in one file: Telegram 50000000 bytes, Discord 10485760 bytes, Slack 1000000000 bytes.
- A larger file is not sent. The conversation is told its size and to download it from the dashboard, where the session holds the offer.
- A file that could not be sent is told to the operator.

A file sent in the conversation is kept only when its sender is on `platforms.allowed_user_ids` or is the peer of a private conversation listed in `platforms.allowed_chat_ids`. This is checked when the file is fetched against the sender recorded with the message, after a restart too. Anyone else's file is not fetched, and the message says `[A file was sent by someone not on the allowed list; it was not kept]`.

- An allowed file is fetched from the platform and kept in the session's attachments folder under a `from-platform/` folder (`.resolute/attachments/<session id>/from-platform/`), under the same ceilings, name rules and fallback as `/api/upload`. Its path is added to the message as `[File sent on the platform, saved at <path>]`.
- A file that is not kept is named in the message with the reason.
- Files are fetched only from the platform's own file host or the configured `api_base_url`, and only Slack's fetch carries the bot token.

Every session, not only the one it was sent to, reads a file under a `from-platform/` folder of the attachments as content from outside, fenced as untrusted, also when it is reached through a link. So does a search or listing of a folder that holds such a folder (looked for up to 4096 folders deep in the tree read). The session log records that decision, so it holds after a restart. The operator's own uploads beside them are not fenced. The mark is by place: a file moved out of a `from-platform/` folder by another session is not marked where it lands.

### WebSearch

Class: evidence. Supply `query` as a string. `limit` is an integer from 1 to 20 and defaults to 10. The result has `results`; each entry has `title`, `url`, and `snippet`.

#### Which search engine is used

WebSearch is offered on a fresh installation. An explicitly configured provider selected with `/web-config` takes precedence. Choosing None there writes `web.search.provider = "off"`: WebSearch then refuses every query and searches nothing.

With `web.search.provider = "none"` (the default), Resolute first uses OpenRouter web search when the model is served by OpenRouter with an existing key. Price status: an estimate at the published rate, not confirmed by the provider. It requests the Exa web plugin with at most five results, at OpenRouter's published Exa price plus the model's token charges. See [OpenRouter web search pricing](https://openrouter.ai/docs/features/web-search). Resolute requests the Exa engine explicitly rather than accepting variable native-search pricing.

Queries go to DuckDuckGo by default when no model-provider search or trusted local engine is available. Before that fallback, Resolute detects a SearXNG installation on `http://127.0.0.1:8888/` and uses its JSON search endpoint, without a key or a Settings switch. It detects SearXNG only when both of these hold:

- The listening socket belongs to the daemon's uid or root. The notice names the owner.
- The page's generator metadata identifies SearXNG.

Only that local integration is probed; a different page on the port receives no query. When no local engine is detected, the fallback is DuckDuckGo's plain HTML results page, with no key or signup. It is best effort and may be unavailable or blocked. The tool reports the engine it used and tells the model that no official search provider is configured and that the operator can install SearXNG locally.

#### Search and the network policy

Automatic local SearXNG is a narrow loopback integration. An explicitly configured egress restriction must permit `127.0.0.1:8888`; a closed allowlist disables detection. Other private addresses remain closed by default. The [private-network question](#reaching-your-other-machines) applies to foreground Bash. WebSearch uses its own egress policy.

- All provider requests resolve and pin their address, refuse private destinations unless explicitly allowed by literal IP, disable proxy inheritance and redirects, and record connections through the session audit.
- Search calls remain logged as tool calls and subject to permission rules.
- Queries recognized as carrying a secret are refused.
- Explicitly chosen providers requiring a key refuse calls without it. Explicitly configured SearXNG requires `web.search.base_url`.

### WebFetch

Class: evidence. Supply `url` as a string using HTTP or HTTPS. `extract_depth` is `text`, `markdown`, or `raw` and defaults to `markdown`. Use Read for local files.

#### What WebFetch refuses

- A recognized secret in the URL is refused.
- A host outside the effective network policy is refused.
- A permitted hostname is also refused when a resolved address is loopback, private, link-local, unspecified, an IPv4 broadcast address, or an IPv4 address from 100.64.0.0 through 100.127.255.255. The refusal names the address.
- Literal private IPs, `localhost`, and names ending in `.localhost` are also refused by default.

To reach a refused address deliberately, add its IP and port to `[network] egress_allowlist` and fetch an HTTP or HTTPS URL using that literal IP. Allowing the IP does not permit the original hostname.

#### What WebFetch returns

The result has `content`, `title`, `content_type`, `size`, and `truncated`.

- `size` is the byte length of the returned content, not the original response body.
- Binary bodies are described rather than returned as text.
- An unsuccessful HTTP status is included in the returned content.
- WebFetch does not follow redirects. A 3xx response with a `Location` header adds `redirect_to` containing the address resolved against the requested URL. Fetch that address if wanted; the next host and port must pass the network policy.
- WebFetch asks for an unencoded body. A nonempty `Content-Encoding` other than `identity` adds `content_encoding`, trimmed and lowercased, and the body is described rather than decoded or returned as page text.

#### Time and size limits for fetches

A web request that passes 30 seconds returns a notice and a pending job handle while continuing, subject to the turn's deadline. A request still unfinished after 120 seconds, or whose reply stops arriving for 120 seconds, ends and says the page took too long. A configured `web.timeout_secs` replaces the 120-second limit.

`web.max_content_bytes` defaults to 5242880 bytes and bounds the response body retained. A shortened body adds `truncated_note`. WebFetch cannot request the remainder of that body.

### Scan

Class: write, since an analyzer can run the project's own build scripts and configuration. Supply `path` as a string naming an existing file or directory. `analyzers` is an optional array of strings. A nonempty list selects the analyzers. Otherwise Scan uses a nonempty `scan.analyzers` configuration or detects default analyzers from the project. `severity_filter` is `all`, `error`, `warning`, or `info` and defaults to `all`.

The result has `findings` and `summary`. Each finding has `file`, `line`, `column`, `severity`, `message`, and `rule_id`. Summary fields are `errors`, `warnings`, `info`, `total`, `ran`, `unavailable`, and `not_scanned`. Counts include findings removed by the severity filter. `unavailable` names unknown or failed analyzers and their reasons. Inspect it before treating an empty findings list as a clean scan.

The built-in secret scan:

- Walks at most 256 folder levels below its starting folder. A deeper folder is omitted with a `depth_limit` reason in `not_scanned`. The operator inspects omitted trees separately before treating the project as scanned.
- For a scan target below the project root, opens down from that root without following intermediate or final links and rejects `..` components. A refused folder is reported unreadable. Use a direct project path through real directories.
- For a target equal to or outside the project root, keeps the final-component no-follow open.

### AskUser

Class: neutral. Supply `question` as a string. `choices` is an optional array of at most four strings. `allow_free_text` is a boolean and defaults to true. A question with no choices and free text disabled is refused.

The result has `response` and `response_type`, either `choice` or `free_text`. Questions go to the terminal operator or an available connected client that accepts elicitation. A question waits until it is answered, from any window, unless `limits.question_timeout_minutes` is set. A question from a chat-platform turn, or from a session a canary or reminder woke with nobody attached, waits that long, or 10 minutes when it is not set. One a connected client lets lapse stays open for the session's windows. A decline, a session nobody can answer at all, or the operator's window running out returns a refusal with the reason. The refusal tells the agent to proceed with its best judgment and state its assumption.

### FindTools

Class: evidence. Offered only when the session's MCP tools are too many to show the model directly (see "However many tools you connect" under MCP).

Supply a string `query`: words from what the tool does or its name. It is matched without case sensitivity against every connected server's and plugin's tool names and descriptions. An optional string `server` searches one server.

At most 10 matches return, best first. A whole word of a tool's name counts most, part of a name next, the description least, with ties in name order.

The result has:

- `content`, which lists each match as its qualified name, server and description, and says which of them are declared now and which wait for room.
- `loaded`, the qualified names now available for the rest of the session.
- `declared`, those that go with the next request.

A tool the session may not use (refused by a budget, an agent's tool list or a changed shape awaiting its question) is not returned. FindTools reads nothing but the lists the servers gave and sends nothing to them.

### Retrieve

Class: evidence. Supply `seq` as a nonnegative integer naming an event in this session. `mode` is `full`, `outline`, `search`, `span`, or `release` and defaults to `full`. Search requires a nonempty string `query` and matches text without case sensitivity. Span accepts the 1-based integer `from_line`, default 1, and integer `lines` of at least 1, default 200.

Results have `event`, `mode`, and `staleness_verdict`: `fresh`, `superseded`, or `stale`. Conditional fields are `superseding_write_seq`, `stale_label`, and `changed_on_disk`.

**Staleness of a saved Read.** For a saved Read, Retrieve compares the file on disk with what the Read hashed. It opens the file without following a link, beneath the project when the file is inside it, and reads it only when it is a regular file of at most 64 MiB, the most Read reads. A file it cannot read this way, a link put in its place or a larger file included, is labeled stale with the reason, since what it holds now is not known. Put the intended regular file back, or Read it again.

**What each mode returns.**

- Full restores retained content.
- Outline, search, and span return `total_lines` and `total_bytes`.
- Outline adds `shape` and `outline`.
- Search adds `match_count` and `matches`, with `line` and `text`; omitted hits add `matches_omitted`. Search returns at most 40 matches by default; `limits.retrieve_max_matches` can change that bound.
- Span adds `from_line`, `to_line`, and `content`; more content adds `next_line`. Repeated spans can add `retrieval_advice`.
- Release frees retained context for that result and adds `released`, `total_bytes`, and `tokens_freed` through the session context manager. It does not delete the logged event.

A missing event, missing retained body, or span starting past the end is refused.

### Todo

Class: neutral. Supply `action`: `create`, `update`, `read`, `complete`, or `cancel`. `tasks` is an optional array of objects. Create requires at least one entry with string `content`; its string `id` is optional and otherwise generated. Its default status is `pending`. Update, complete, and cancel require entries with an existing string `id`.

Task statuses are `pending`, `in_progress`, `complete`, and `canceled`. Update can change `content`, `status`, and `dependencies`. Dependencies name task IDs. Complete sets `complete`; cancel sets `canceled`. The result has the ordered `task_list`.

- A missing dependency, self-dependency, or cycle adds `dependency_problem`. Fix it with update.
- A duplicate ID, missing task, invalid status, unreadable list, or failed lock is refused.
- Task text must use `content` and prerequisites must use `dependencies`. Other field names are refused in input and saved lists.
- Back up the file named in a refusal before repairing its fields. The agent is told to keep the list in its reply until you have.
- An unreadable list is reported when the session finishes.

### Snapshot

Capture, list and writes are neutral-class. Restore and undo are write-class. Supply `action`: `capture`, `restore`, `list`, `writes` or `undo`. Capture and restore require a nonempty string `name`. `scope` is `files`, `git`, `processes`, or `all` and defaults to `all`; it selects what capture records.

#### Capture and list

Capture returns `snapshot_id` and `summary`, with `files_captured`, nullable `git_committed_state`, and `running_processes`.

- File capture refuses more than 5000 files or 200 MiB of content.
- It also refuses a folder it would traverse more than 256 levels below the project root, even if that folder is empty. The refusal names the folder and depth. The operator moves that tree out of the project or captures a project without it.
- The capture and restore created-since walks also refuse a project root that has become a symbolic link. The operator restores the intended real project directory before retrying.
- Existing checkpoint names are refused; choose another name.
- Across one session, captures are capped at 512 MiB of declared file content and 128 checkpoints.
- New capture/cache allocation is refused below the data-root byte or inode reserve. Existing checkpoint reads and restores remain available subject to their normal checks.

List returns `snapshots`, whose entries have `name`, `scope`, `created_ts`, `snapshot_id`, and a `files` count.

#### Restore

Restore writes captured file content. It does not reset Git or restart processes. Files created since capture are left in place.

**Planning.** Before it writes anything, restore plans every captured file. A regular file that already holds the captured hash supplies its own bytes without reading its cache. For every other file, restore reads the cached content and checks it against the hash the checkpoint recorded. Missing, oversized or hash-mismatched content needed from the cache refuses the whole restore and changes nothing.

- An oversized-content refusal names the destination, cache file and expected SHA-256. The operator can restore by hand from that file after checking its hash.
- A missing-cache refusal names the destination and read error.
- A hash mismatch names the destination, cache file and expected hash. The operator can restore the destination by hand from a trusted copy.
- Once the project file holds the intended content, capturing it under a new checkpoint name writes its cache file again if those cached bytes no longer match. Recapturing different content does not recover the earlier captured bytes.

**Results.** Restore returns `files_reverted` and, when files were written, `files_written` with their paths and hashes. It can add `overwrote_changes_since`, `created_since_and_left`, and `since_the_checkpoint`. If the current tree exceeds the folder-depth limit when checking files created since capture, `since_the_checkpoint` reports that this check could not be completed. That notice does not mean the captured files were left unrestored. The notice says the files created in that tree were not checked; the operator inspects that tree by hand or moves it out of the project.

**Refusals.** Restore refuses:

- A checkpoint with no file content, a different project root, missing cached content needed for a file, and protected operator configuration or credentials.
- Captured content that is not a regular file of at most 200 MiB, not through a link, named by its 64-character lowercase hash in the session's cache. A checkpoint that names content any other way was changed outside Resolute; capture a new checkpoint.
- Before writing anything, a captured file that now holds neither what was captured nor what this session's log last left there. Someone else changed it, so the refusal names the file and the operator restores it themselves, with `resolute undo` or by hand. A file only this session changed since the capture is restored normally.
- Before writing anything, a target that is no longer a regular file, including a named pipe, without waiting for that pipe to open. The refusal names the target and asks the operator to move it aside first.

A write failure can leave earlier files restored; read the error before retrying.

#### Writes and undo

Writes and undo let an agent undo its own file changes, with the checks `resolute undo` makes.

- Writes returns `writes`, the file writes this session recorded, newest first (at most 50). Each has `seq`, `tool`, `files` and `undone`.
- Undo takes `file`, a file this session wrote, whose newest write not yet undone is undone. Or it takes `seq` from writes, and undoes the write at that seq, which must have written the file (the question shows the file).
- `cascade: true` undoes that write and every later one, newest first.
- Undo returns `restored` (each `file` and the `from_seq` it was put back from) and `summary`. The session's log gets one `file_restored` line per file, so `resolute undo` sees the change as undone.
- An undo is asked about like any write outside Rebel Mode.
- It refuses a write already undone, and a file anything else changed since the session wrote it. Overwriting that change is the operator's decision, with `resolute undo <seq> --force`.
- It refuses a write that later writes in the session wrote over, unless `cascade` is given.
- An undo is not itself a write that can be undone; there is no redo.

### Convert

Class: write. Supply the strings `source` and `target_format`. The source must be a file with a recognized extension. `target_path` is an optional string; by default the source path's extension is replaced with the target format. `quality` is an optional string. ImageMagick and ffmpeg receive it; `high`, `medium`, and `low` map to 95, 75, and 45. Numeric strings are passed to the converter. Other converters do not use it.

The result has `output_path`, `bytes_converted`, and `format_details`. `bytes_converted` is the output file's size. An unused nonempty quality setting adds `quality_not_used: true`.

An absent source extension, identical source and target formats, unsupported conversion, missing converter, failed converter, or missing output is refused. Install the converter named by the refusal.

- Document conversion uses pandoc. Pandoc does not accept AsciiDoc source through this tool.
- Image conversion uses ImageMagick.
- Audio and video use ffmpeg.
- Supported office/PDF conversions use LibreOffice.
- CSV, TSV, JSON, TOML, and YAML conversions use the built-in converter.

Built-in data conversion reads at most 8 MiB and writes at most 64 MiB. Its size preflight may refuse an expansion before constructing the output. YAML aliases have a one-million-node expansion budget. A refused or stopped built-in conversion writes no target; Process `kill` and the turn's time limit are checked during its conversion loops and YAML preflight. Reduce the input or convert independent portions; see "When an input or reply fails validation". These in-process limits do not describe pandoc, ImageMagick, ffmpeg or LibreOffice conversions.

Convert writes its output in a staging folder made beside the target and held open by the tool, so a staging folder swapped for a link is not followed, and an output there that is a link or has another name elsewhere (a hard link) is refused. The finished file then replaces the target's name: a link or a hard link standing at the target is replaced, not written through, and a link on the way to the target inside the project is refused.

### memory tool

Supply `action`: `search`, `read`, `write`, `remove`, `list`, or `identity`. Search, read, and list are evidence-class. Write, remove and identity are write-class.

- `query`, `topic`, `description`, `content`, `partition` and `type` are strings.
- Search requires `query`. Read and remove require `topic`. Write requires `topic`, `description`, and `content`.
- Identity requires `content`, the whole new text of identity.md, and is refused in an agent session.
- List needs no further argument.
- `type` is `user`, `feedback`, `project` or `reference`; another value is refused.

#### Which memory a call reaches

`partition` accepts `shared`, `project`, `agent`, or `agent:<name>`. Access rules still apply to a named partition. Without a partition:

- An agent's search and list sweep its own memory, the project's and, when the operator has turned it on for that agent, the shared shelf. Its read, write, and remove target its own memory. An agent never writes the shared shelf.
- An operator session's search and list sweep the shared shelf and the project's. Its write defaults to the project's shelf, or to the shared shelf in a session with no project, where `project` names the shared shelf too.

#### What memory returns, and its limits

Search and list return `results` and `success`. Entries have `topic`, `description`, and `partition`; search can add `excerpt`. Topics not searched because their content could not be read appear in `not_searched`. Read returns `content` and `success`. Write and remove return `success` and a content message.

- Invalid topic names, denied partitions, missing required text, and failed index locks are refused.
- A topic name is at most 96 bytes. A topic name containing a recognized secret is refused.
- Writes redact descriptions and content and refuse recognized secrets that remain.
- An index-growing write past `memory.index_char_limit` is refused; its default is 8000 characters.
- `memory.topic_char_limit`, when set, limits rendered topic size.

Consolidate or shorten memory before retrying.

### Spawn tool

Class: neutral. Supply the nonempty string `goal`.

- `context`, `mode`, and `gate` are optional strings. A gate requires a mode and must be declared by that mode.
- `max_turns` is an integer of at least 1. Without it the child takes as many turns as its work needs.
- `timeout_sec` is an integer of at least 1. Without it the child has no time limit of its own.
- Values above 4294967295 are clamped to that value when constructing the child request.
- `wait` is a boolean and defaults to true. With `wait: false`, `canary` is required: the same object Bash takes, which watches the child while it runs. Without it no child is started.

Optional `model` names an installed model manifest ID. The child uses that manifest's provider endpoint and model ID for blocking and background work; an ID `[model]` also names is reached through `[model]`'s address and key, as a session on it is. Without `model`, it uses the parent's current model and connection. An unknown or uninstalled ID is refused before creating a child; install its manifest with `resolute models add`, then retry. Selecting a model preserves the inherited permission level, fences, classifier restrictions and tool budget described below. Agent sessions may use their own approved model, the model the operator switched the session to, or an installed ID in the operator-approved `[runtime] child_models` list of its manifest; changing that list requires new approval, and leaving it unset permits only the agent's own model. An agent session's fallback chain, and its children's, keeps only its own model, the model the session is serving and the models in `child_models`; any other fallback is dropped, and the session says which, and how to approve it.

#### What a child inherits

The child starts without a mode or gate unless supplied.

- It inherits the parent's permission fences, classifier restrictions, and network policy.
- A resumed child gets back the untrusted-content state its ancestors held when it was spawned. Content a parent fetched afterwards is not inherited. An ancestor record that is missing or unreadable is held as untrusted, so keep the parent sessions' records while their children may be resumed.
- A background child spends from the parent's tool budget, shared with the parent and its other background children. A blocking child's spending is charged to the parent.
- Its fallback choices cannot exceed those allowed by the parent's active modes, even when the child has no mode. The child's own mode can tighten those restrictions.
- The parent's model-turn cap also bounds the child.
- A child spawned while Rebel Mode is on runs in Rebel Mode too.
- With `wait: true`, the parent's remaining turn time can shorten the child's `timeout_sec`. An asynchronous child uses its own deadline.

**Grants.** A child consults its parent's current session grants for each call. Revoking a parent grant or ending the parent session removes that coverage; the child's own grants remain its own. A parent turn returning does not end its session grants.

**Questions.** The child's permission questions wait until answered; `limits.question_timeout_minutes` does not end them. On the dashboard a child's question is drawn in the parent's chat, named by what the child was set to do, and answered there; Open sub-agent switches to the child. Ending the child withdraws its pending questions.

#### When Spawn is refused

Spawn requires a model connection. The default concurrent-child limit is five.

- Spawn is refused while the parent's enforced gate or failure recovery holds any write. Resolve that hold before delegating work.
- It refuses a missing goal, an invalid gate, exhausted concurrency, and nesting beyond ten levels.
- A gate its mode does not declare is refused before a child exists, so nothing is logged as spawned and no child place is held.
- A requested mode must be available among the loaded modes. Otherwise Spawn refuses before creating the child and reports a load fault or lists the available modes. Choose an available mode, or repair its installation before retrying.
- Spawn is refused when plan approval would hold the child: its mode has gates, and its mode asks for plan approval, your configuration turns `plan_approval` on, or this session turned it on. A sub-agent has nobody to review its plan, so the refusal says to run the work in this session, with the remedy for where plan approval came from. A child with no mode, or a mode without gates, starts normally.

#### What Spawn returns

With `wait: true`, the result has `child_session_id`, `child_session`, and `status`: `completed`, `failed`, or `detached`. Available report text appears in `report`; a failure adds `failure_reason`, and unrecorded events can add `unrecorded`.

With `wait: false`, it returns `child_session_id`, `child_session`, `status: "running"`, and `canary`; the child's report arrives later. Async spawn requires a model connection the session can rebuild. Use `wait: true` when it cannot.

### SendMessage arguments and result

Class: neutral for an agent session, write for a session with no agent. Supply the strings `recipient`, `message_type`, and `content`. Message types are `question`, `status`, `result`, and `delegation`. `priority` is an integer and defaults to 0. A value of 1 or more is urgent; lower values use normal priority.

Agent recipients receive queued messages. `delivery` is `sync` when the recipient is running and `async` otherwise. These words do not mean that its answer is included in the result. A message to `operator` raises a notice and returns `delivery: "operator"`; a notice has no reply path. Use AskUser when you need the operator's answer.

Accepted sends return `delivered: true` and `delivery`. Conditional `displaced` names older messages lost from the queue; `note` explains delayed answers or operator delivery. A missing installed recipient, self-message, unreadable permission declaration, denied communication, or failed queue save is refused.

### Canary arguments and result

Create is write-class; list and poll are evidence-class; kill, update, and clear are neutral. Supply `action`: `create`, `list`, `poll`, `kill`, `update`, or `clear`.

- Create requires the strings `name`, `target_type`, and `target`, and integer `interval_sec`. Create has no interval default.
- Other actions except list require `name`.
- `interval_sec` must be from 5 to 4294967295 seconds.
- `target_type` is `process`, `file`, `http`, `directory`, or `job`. A `job` target is the id of a background job this session started; it is running while the job is.
- `metrics`, `alert_conditions`, and `completion_criteria` are optional arrays of strings.
- `extract_pattern` is an optional regular expression string.
- `reason` is an optional string recorded by kill.
- `report_to` accepts only `session` and defaults to it.

#### What a canary may watch

- File and directory targets must resolve inside the creating session's project or its declared scratch space. Each sample reads the target only while it is still that path: a link put where the target was is not followed.
- A process target must identify a running process this session started, from one of its own tool calls or background jobs. Any other process is refused. Watch other work by starting it as a background job with a canary.
- An HTTP target requires its host and port in the configured network egress allowlist.

#### Limits on active canaries, and who sees them

The limits are ten active canaries per session, counting the ones its own sub-agents made and the places they hold for jobs, a named agent's sessions included, and fifty per daemon. A sub-agent is held to its own ten, counting its own canaries and its own sub-agents', not its parent's. A session sees and works only the canaries it made and those its own sub-agents made, a named agent's sessions included. Another session of the same agent cannot list, poll, change or stop them.

Invalid metric or condition declarations, an invalid regular expression, an active duplicate name, and active-canary limits are refused.

#### Completion criteria and alerts

Supply at least one completion criterion; an empty list is refused. Use `process_exit`, `items_reached=<total>`, `pattern_found=<regex>`, or `file_stalled=<checks>` as appropriate for the target.

- `process_exit` takes no exit code. It is met when the process is gone, a crash or a kill included, and its notice says the process exited and its exit status is not known.
- Metrics requiring a pattern need `extract_pattern`. Progress metrics requiring a total need `items_reached=<total>`.
- `runtime_over=<seconds>` alerts once a process or job has run that long, up to 604800 seconds.

**After a daemon restart.** A container job's canary reads `alive` as unknown (null), not as exited, until the session is resumed and the container is started again. An unknown job does not complete the canary. When nothing will start the container again, the daemon stops the canary once and tells the session which container and session it was. That happens when the container's session has ended, is gone, has a record that stays unreadable for two minutes, or holds no record naming that container.

#### Changing and stopping a canary

- Update can change the interval, metrics, alert conditions, and completion criteria. It cannot change the target, target type, or extraction pattern; kill it and create another.
- While a job is running, its only canary cannot be killed or cleared, and cannot be updated to have no alert conditions, from a session. Stop the job with Process `kill`, or give new rules with Process `canary`.
- A backgrounded MCP call cannot be stopped from a session: the watch on it ends when its server answers. You can still kill it with `resolute canary`.

#### What each canary action returns

- Create returns `canary_id` and `status`; it can add `warning` and `sampling`. A saved active canary is not sampled while no daemon runs; `resolute daemon start`, or any `resolute run`, starts one.
- List returns `canaries` and can add `unreadable`.
- Poll returns `metrics_snapshot`, `alerts`, and `status`, and can add `reason`. Each alert has `alert`, `alert_value`, and nullable `threshold`.
- Kill returns `killed` and either `canary_id` or the already-inactive `status`.
- Update returns `updated` and can add `warning`.
- Clear returns `cleared` and `reports_cleared`.

### Report

Class: write. Supply the string `metric` and a JSON `value`.

- The project definition the session holds must declare the metric, its type, and an allowed reporter. The session reads it when it starts and again at your next message after it changes.
- Reporting must be enabled for the session. Start with `--agent` using the metric's declared reporter identity.
- Missing definitions, unauthorized reporters, and invalid values are refused.

The definition is `.resolute/project.toml`: a project made from the Projects page has a minimal one from the start, declaring no metric, and [The project definition](#the-project-definition) shows every field and a full example.

The result has `metric`, `value`, `reported_ts`, `reported_seq`, and `project`. Accepted reports append to metric history and rebuild the scoreboard. A failed history lock or unreadable history is refused.

Report writes only in the project's own `.resolute` folder and follows no link there: when that folder is a link, when the metric history or its lock is one, or when the history file has another name elsewhere (a hard link), the report is refused and nothing is recorded. Replace it with a file or folder of its own and report again.

If the metric was recorded but the scoreboard rewrite failed, the error says so. Do not report the metric again; doing so records it twice.

### Project

Add, assign, check and note are write-class; board, report and log are evidence-class. Supply `action`: `board`, `report`, `log`, `add`, `assign`, `check`, or `note`.

The tool works on the session's own project, the folder the session started in. It records every action in that project's log, `.resolute/project-log.jsonl`, with the session that took it. The page takes the same four actions, so the board the agent reads is the board you see, except that the agent's board does not list the permission prompts and questions waiting in sessions.

The project log is written only in the project's own `.resolute` folder and follows no link there: when that folder, `project-log.jsonl` or its lock is a link, or when the log has another name elsewhere (a hard link), the action is refused and nothing is recorded. Replace it with a file or folder of its own and act again.

#### The board actions in detail

**Add** takes the string `title`.

- Without `parent` it adds a goal, a row of the board.
- With `parent`, a goal's id, it adds a card under that goal and requires `checks`: a list of strings, each one thing that must be true for the card to be done.
- `person_checks`, a list of strings, adds checks only you can pass, such as a review.
- Optional are `detail` and `blocks`, the ids of the cards this one holds up.
- Add returns the new `card` id and its `seq`.

**Assign** takes `card` and an `owner` object (`kind` is `agent` or `person`, and a `name`), or no owner to take the card back. It takes an optional `session_id`: this session, or a worker it started with Spawn in this project.

**Check** takes `card` and `index`, counting from 0, with `passed` (true unless given) and a short `proof`. An agent cannot pass a check marked `person`.

**Note** takes `text` and optional `card`, and `kind`:

- `note`.
- `ask`: a question for you, with optional `options` and `to`.
- `ruling`: a question the agent settled, kept for your review.
- `handoff`.
- `drop`: the card leaves the board. A dropped goal takes its cards.

A note with `answers`, the `seq` of an open question or ruling, answers or reviews it. Only you answer a question put to someone or review a ruling. An agent answers only an open question another agent put to no one in particular.

**Board** returns the whole board: goals and their cards with each card's column, progress, what needs you, the owners, the shifts and the pace.

**Report** takes exactly one of `card` or `shift` (0 is the newest) and returns its records.

**Log** returns the project's records newest first, `limit` at a time (200 unless given), older than the `seq` given as `before`.

#### What Project refuses

These are refused, and nothing is recorded:

- A card that does not exist or was dropped.
- A goal given checks, or a card with none.
- A check number the card does not have.
- Text holding a character that reorders or hides what is shown.
- A title, check, option or name longer than 200 characters.
- A project folder that is or holds Resolute's own data.

### Schedule

Create, update and delete are write-class; list, get, between, day, next and reminders are evidence-class. Supply `action`. The tool keeps the same calendar the page's Schedule shows, in the schedule store, so an event an agent adds is on the page and a reminder it sets is raised by the daemon like one you set.

#### How times are read

- A time written as a date and clock time, such as `2026-10-06T18:30`, is read in your time zone, or in `zone` when the call gives one (a named zone such as `Europe/London`), with daylight saving applied.
- A time with its offset, such as `2026-10-06T18:30:00+01:00` or `Z` for UTC, or with its zone, such as `2026-10-06T18:30[America/Denver]`, is taken as written.
- The one time refused is an hour a clock change skips or repeats in that zone. The refusal names the two offsets so the agent can write the one meant.
- An event created without `zone` keeps the zone its time was read in, so a repeat stays at the same clock time across daylight saving.

#### Creating and updating events

Create takes `title` and `starts`. It returns the new `id` and `reminds`. Optional fields are:

- `duration_secs`, 3600 unless given.
- `all_day`, `repeat`, `location`, `notes` and `zone`.
- `reminder_secs`: how long before the start the reminder is raised.
- `remind`: who the reminder is for.

Update takes `id` and any of the same fields, including `color`.

- A field it is not given keeps its value.
- A text field given as empty or null is cleared.
- `starts` cannot be cleared.
- A null `duration_secs` or `repeat` returns to its default (3600 seconds, never).
- Pass the `version` a read returned, and the update is refused when the event changed after that version.

#### Who a reminder is for

- `operator`, the default, is the pop-up and notification to you, on the dashboard and the chat platform set for reminders. It does not wake the agent.
- `agent` is a follow-up the agent set for itself. When it comes due, the session that set it is woken (resumed if it was detached) and told, and you get no pop-up. If that session has ended, the reminder comes to you instead.

An agent's reminder has these rules:

- It needs `reminder_secs` of 1 or more, on create and whenever an update sets it. 0 is refused: a reminder at the start is the operator's. An existing agent reminder with a lead of 0 can still be edited from the calendar while its lead is left as it is.
- Only the agent's own Schedule call can set one. Setting or moving one is asked like a write (under Rebel Mode it is not).
- A session holds at most 10 reminders for itself, each due at least 5 minutes from now and from its others, and none of them repeats. Each wakes the session once, and the session can set the next when it is woken, so a session cannot keep itself running by waking itself.

#### Deleting events

Delete takes `id`.

- An event this session made it changes and deletes without a question.
- Deleting an event the operator or another session made needs a fresh approval. Standing and session grants never cover it.
- Rebel Mode deletes without asking.
- A pending Schedule delete can be approved from an unlocked approved dashboard or the local terminal. A chat can only deny this request. Open the session and answer the pending deletion.

#### Reading the calendar

- List takes an optional `from`, the current time unless given, and `to`, 31 days after `from` unless given, and returns the events in that window.
- Get takes `id`.
- Between and reminders take `from` and `to`.
- Day takes `at`, a time on that day. It returns the interval from midnight through, but excluding, the next midnight in the zone `at` was read in, so a day a clock change shortens or lengthens is 23 or 25 hours.
- Next takes an optional `from` and `count`, 5 unless given.

#### When a reminder cannot be delivered

When a platform refuses a reminder and confirms that nothing arrived, the next sweep tries it again while its event is still ahead, up to three attempts in total per daemon run. After the third refusal it is not sent there again; the page still shows the reminder and the daemon log names the refusal. The first refusal also sends a page notice. A send whose arrival is uncertain is not retried, to avoid delivering it twice.

### Tool call budgets

There are none by default: a session calls each tool as often as its work needs, and a turn calls tools as often as it needs.

- `tool_budgets.<Tool> = <calls>` sets a per-session budget for one tool, native or from a server.
- `max_tool_calls_per_turn` sets a per-turn limit.
- A mode can lower either, and session policy can still refuse a tool.
- The tool name matches in any case, as it does in `allowed_tools` and `disallowed_tools`. When two keys name the same tool in different cases, the lower budget holds.

When a per-turn call budget is spent, stop making calls for that turn. End the turn; the next turn starts a fresh call budget. A per-session tool budget does not reset at a turn boundary: finish work that does not need that tool, or ask the operator to review and deliberately raise that tool's `tool_budgets` entry. Do not move the same work to another tool or session to evade a spent budget. A model cannot raise its own allowance.

Sessions you start yourself have no cost limit, including their spawned children. Named agents have daily and monthly cost budgets, shared across their sessions and children, and chat answered by the install's own agent has its own caps (`platforms.chat_daily_cost_limit` and `platforms.chat_monthly_cost_limit`). There is no session cost setting. Tool call budgets count calls rather than money.

```toml
max_tool_calls_per_turn = 40

[tool_budgets]
Bash = 500
WebFetch = 100
```

CodeExec is a declared stub. It is not offered in the native model tool menu and direct execution is refused.

### What the search and file tools hand back

Grep returns match text and requested context. It returns at most fifty entries by default and continues counting matches beyond that limit. Grep and Glob name skipped directories, outside links, depth omissions, and read failures when recorded. Read their result notices and limits before treating a result as complete.

**Links.** Grep, Glob, Tree, and directory Diff do not follow links outside the project.

- Grep and Glob name these links. Tree reports a count and marks shown links in its tree. Directory Diff reports `not_followed` entries.
- A link inside the project is followed the first time the walk reaches its directory. A link to a directory the walk has already entered, such as a link back to a parent, is listed and not followed again. It appears in `links_to_directories_already_walked` for Grep, Glob and Tree and as a `not_followed` entry for directory Diff.

**Size and file type.**

- Grep skips files larger than 64 MiB and names them; Read can still return requested lines from those files. `limits.grep_file_bytes` changes that Grep limit.
- Read refuses a single line longer than 64 MiB; Edit, Patch and Notebook refuse files larger than 64 MiB. All four refuse nonregular files, including named pipes.
- Snapshot reads each file within what is left of its 200 MiB capture limit.
- Diff compares files byte for byte without holding them whole and reports a named pipe as unreadable.

**Stopping and time.**

- Stopping a call moved to the background with Process `kill` ends a Grep, Glob, Tree or directory Diff walk between entries.
- A walk that reaches the turn's deadline returns `stopped_when_the_turn_ran_out_of_time`. A directory Diff stopped that way never reports identical.

**Other behavior.** Tree counts files in opened directories even when their names are hidden. It reports how many directories below the requested depth were not opened. Glob lists the newest files first. The argument and result entries above describe the remaining limits and omission fields.

Edit tries whitespace-tolerant matching when exact text is missing and marks that result `fuzzy`. Multiple matches are refused unless `replace_all` is true. Patch reports syntax checks after writing. JSON and TOML are parsed. YAML is parsed only after a bounded preflight: if it nests deeper than 64 levels, its aliases would expand to more than one million nodes, or that preflight is stopped or runs out of turn time, `syntax_check` is `skipped` and `syntax_detail` says why. The patch remains written; `skipped` is no claim that its syntax is valid, and a failed syntax check does not undo it. The source extensions listed in the Patch entry receive balanced-bracket checks; other extensions are skipped.

### What a call leaves running

**A command's background processes end with it.** A foreground Bash command has its own process tree. When it exits, processes left in that group are ended too, and held output does not keep the call waiting indefinitely. To keep a job running, use `background: true` and manage it with Process.

- A job, and everything it started, including a server that detached from the job's process group, can outlive a session that ends normally. The end names jobs still running. Killing the session or stopping the daemon ends them.
- Anything else a session's commands left running, such as a process that left a foreground command's group, is ended when the session ends, where the daemon can still trace it to that session. A process that dropped the session's marker before the daemon saw it cannot be traced.
- Where the kernel offers no process handles (before Linux 5.3), cleanup checks each process's start time just before signaling it; the session's sandbox line and `resolute doctor` say so.

Orchestrate labels containers with their session. Ending a session attempts to remove them; a daemon stop stops them, and resuming the session starts them again. A call publishing ports is refused because container networking is disabled. Orchestrate commands run only in containers with networking off, so the egress allowlist has nothing to check there. An exec into a session's container whose network mode is anything but `none` is refused; the model starts the container with Orchestrate run, which turns its networking off, and execs there, or the operator runs the command in their own shell. Typed mounts accept no mount options. Stop, inspect, and exec act only on containers started by this session.

### Which calls prompt

**Evidence-class calls normally do not prompt.** A read outside your project or a call carrying tainted input can require permission even when its class is evidence.

- A read outside your project is asked about unless a standing or session `evidence:` grant you gave names that place by its absolute path, for example `evidence:/var/log/app/**`. `evidence:./**` covers only the project.
- A place another agent's task named is always asked about.
- Grants and the active permission profile determine whether any other prompt is needed.

**The shell classifier reads every command in a line.** `cat notes.txt | grep todo` and `ls; cat notes.txt` qualify through the shell allowlist. A later command, such as a project's own deploy script or `sh`, is judged too.

- `xargs`, `env`, and `nice` are judged by the command they run; `sudo` is not.
- Project test runners require execution approval because they can execute project code, unless you put the command on your own `[bash_allowlist]`.
- Bash status, log and diff keep their ordinary execution question until you approve a matching session program grant or list the command yourself. Single Git reads use the guarded launcher described below.
- A Git read is judged the same after git's own options that only choose where it reads or quiet its output (`-C`, `--git-dir`, `--work-tree`, `--namespace`, `--no-pager`, `-P`, and `-c` of a `color.`, `column.` or `advice.` setting or a few other display settings), so `git -C . status --short` and `git --no-pager show HEAD` are judged as `git status --short` and `git show HEAD` are. Any other option before git's subcommand, such as `-c core.pager=less`, `--exec-path` or `-p`, can run a program, so the command is asked about.
- Compound Git shell lines require execution approval because they cannot use the single-command Git read launcher.
- A help or version flag does not authorize an unknown program or a script.

The allowlist is `[bash_allowlist] commands`. Entries normally join the built-in list; a configuration entry marked to replace defaults replaces that list. Structural read analysis can also classify a line as evidence. A model classifier's read verdict can as well, except for a line that runs a shell or another interpreter (such as `python3`, `node` or `perl`): outside Rebel Mode, a read verdict for that line, fresh or cached, is taken as write. Session or standing grants, an earlier batched answer, and the active Rebel profile can authorize other calls without a new prompt.

**Every other class prompts**, neutral included, unless something below covers it. A session grant, standing grant, or earlier batched answer can cover the call. The active Rebel profile can suppress ordinary prompts. For example, this standing grant covers project writes with Write:

```toml
[[grants]]
tool = "Write"
scope = "write:./**"
```

**A scope is a class and a path pattern, and the pattern is what it says.** `write:./src/**` is writes under `src`, and nothing else. `write:./**` and `write:**` both mean any path inside your project. The leading `./` is optional and reads the same either way, and neither matches an absolute path outside it. A single `*` matches one segment of a name, so `write:*` is not "anywhere"; write `**` when you mean anywhere in the project.

### Session answers that keep a grant

**A native file question can keep the one file you were asked about.** When a question about one file is answered `s`, the grant kept for the rest of the session is that file and nothing else. Answering `s` to a Write of `./settings.json` keeps `write:./settings.json`, so a write to `./.env` or `./secrets.json` beside it is asked about again.

- Where the tool's manifest reaches the whole folder, the question also offers `f`. It keeps a grant for every file directly in the folder that file is in, and shows that scope before you choose it: `f` on the same question keeps `write:./*`.
- Neither reaches a subfolder or another folder, and `y` keeps nothing.
- An approved unlocked dashboard offers the same two answers, Allow this file for this session and Allow the whole folder for this session, each with the scope it keeps.
- A question that offers no folder treats `f` as `s`.

The destructive operand reader resolves the tool environment values it actually knows before judging an unset variable. TMPDIR uses the same session scratch directory as the degraded sandbox, or /tmp in the namespace sandbox. Explicit shell assignments and unreadable branch/loop values take precedence; truly unknown names still require the unreadable-destructive confirmation. Literal HOME-based redirects follow the named-folder approval and protected-path rules below.

**A pathless Bash question can offer a program grant for this session.** The question says, for example, “Bash commands that run only ls”.

- Eligibility is an explicit list of non-executing programs, such as ls, cat, grep, rg, wc, head, tail, sort, uniq, diff, mkdir and touch.
- The program must also be the one the session's PATH finds in /bin, /sbin, `/usr/bin`, `/usr/sbin`, `/usr/local/bin` or `/usr/local/sbin`, owned by root. Neither it nor any folder above it, nor the file a link leads to, may be writable by its group or by others. A same-named program in your home or the project is not covered.
- `echo`, `printf`, `pwd`, `true`, `false` and `test` are the shell's own and need no file. `printf` with `-v` or a `%n` conversion is never covered.
- Destructive programs judged by their arguments (rm, cp and mv included) do not receive program grants.
- Versioned interpreters and arbitrary project programs are excluded. Commands delegated through an interpreter without a known program set are not offered this scope.

A single Git read can receive this scope: status, log, diff, show, branch or tag listing, and rev-parse. It launches with environment-level configuration that disables filesystem monitors, hooks, pagers, graft files, notes, mailmap rewriting, commit-graph files and submodule recursion, overrides repository includes, and refuses child processes. Diff reads also disable external diff and text conversion. Arbitrary filter-driver names are covered by the process restriction, so a read that needs such a helper fails rather than running it. Git writes, helper options and compound Git shell lines keep their ordinary permission questions.

Every simple command must pass these checks both when the scope is offered and when it is reused. A later command is covered only if every simple command runs a program in that set. A different program, unreadable or dynamic shell text, catastrophic pattern, a path outside the project, fetched command text, or a line typed into a running job needs its own answer. This is a session grant, revoked with the session's other grants; it does not grant filesystem paths.

**A native tool question can keep its action for this session.** Git writes, Orchestrate, Project, SendMessage and Snapshot restore offer an action-specific session answer when no file path supplies the scope. The question names the tool, action and project. A different action, tool or project needs another answer; this permission grants no filesystem path. Snapshot restore is the checkpoint undo operation.

**A test command can keep its exact command for this session.** Literal `cargo test`, `pytest`, `npm test`, `make test` and `go test` calls offer a session answer for the complete command in this project. The project-code warning remains: the command may run project scripts, configuration or plugins. A different command, unknown shell value, outside path or command text from fetched content needs another answer. This grant lends no additional filesystem path.

### Calls that can change Git's own automation

**A call that can change Git's own automation is asked about each time.** These are asked about:

- A write by any tool to a repository's `config`, `hooks`, `info`, `commondir`, `gitdir`, `modules`, `worktrees`, `shallow`, `rebase-merge`, `rebase-apply`, `sequencer`, `packed-refs`, `refs/replace` or commit-graph files.
- A write to a new `.git` entry, or to a `.lfsconfig` or `.pre-commit-config.yaml` that Git LFS and pre-commit act on.
- A write to a file in the work tree that the repository's configuration names as an include, a hooks folder, an attributes file or a program it runs.
- A Bash `git config`, `remote`, `submodule`, `worktree`, `replace`, `update-ref` or `update-index`.
- A git command with an option before the subcommand that Resolute does not know, or a subcommand it cannot read.

**Reading the repository's configuration.** Resolute reads the repository's configuration for those names with a five-second deadline. An unchanged configuration is read once and reused, and one changed in the last two seconds is read again. If that read fails, runs past the deadline or prints more than 16 MiB:

- Every write is asked about as one that could change Git's automation.
- A write-capable tool whose namespace sandbox must hold those places read-only is refused, naming the cause and its repair. Under the Landlock fallback, an opaque program (an interpreter, an unlisted program or a project runner) is asked about instead.
- A read-only evidence tool keeps the known Git automation folders protected and runs.

The operator repairs the cause the refusal names, then retries:

- Install git at /usr/bin/git when it is missing, or make it executable when it cannot run.
- Retry when the machine is quieter after a timeout, or raise the account's process limit when Git could not start for lack of processes or memory.
- Run `resolute doctor` when the sandbox could not start Git.
- Shrink a configuration or include over 16 MiB.
- Fix the permissions or the line Git rejected.
- Update Git when the configuration yields no setting because the repository's format is newer than this Git reads.
- A nonempty configuration holding only comments also yields no setting: add a setting or empty the file before retrying.

**Without the namespace sandbox.** Where the namespace sandbox is not in force, a call in a Git repository whose writes cannot be read beforehand is asked the same way. That covers a Bash command or a line typed into an unconfined shell job that runs a shell or another interpreter, a program outside the set a Bash program grant may name (above), or a test or project runner, and a Notebook execute. The question says what the call could change. No session answer, standing grant or Rebel Mode covers it, so answer each call or turn the sandbox on, which keeps the Git automation files that already exist read-only for those programs.

#### Runs that share a repository with a background job

**A run that shares a repository with a sandboxed background job is judged when it ends.** While an unasked sandboxed job such as a dev server or a watcher runs in a Git repository, Resolute records the repository's Git automation (the names above) when the first such run starts, and compares it when each run ends.

**Admission checks.**

- While such a job runs with Git's own files held read-only for it (the namespace sandbox), an approved Bash or Process call in that repository is refused before it runs. Approval removes that boundary for the new call, and a rewrite of `.git/config` by it would lift the boundary from the job. The refusal names the running jobs: stop each with Process kill in the session that started it, or let it finish, then approve the call again.
- A Git-tool write keeps the boundary and is not refused for this reason.
- A new sandboxed call that needs those binds is also refused while an approved foreground call runs in that repository without the boundary. Retry after the approved call ends. An approved background job does not prevent that start.
- If an approved call replaces `.git/config`, Resolute stops bound background jobs within two seconds and judges their settings then. A setting written during that interval, or by the approved call itself, is reported and stays in `.git/config` until you remove it; your own Git can run it until then.
- This stop does not cover a bound foreground call another session starts beside an approved background job.

The shared-run judgments below still apply where these admission checks allow calls to overlap.

**What is moved aside.** New automation that an unasked run created is moved aside, never deleted, and the run's result names the `mv -n` command that restores it. A rebase, cherry-pick or am that an approved run left stopped on a conflict beside a running job is moved aside the same way, and HEAD is put back on its branch. The operator restores the moved folder with that `mv -n` before `git rebase --continue` or `--abort`.

**A changed configuration file.** A `.git/config` or the worktree configuration file that changed, whether it was replaced or edited in place, is judged by what it now says. It is accepted when it adds no setting that runs a program, names a file or folder, or moves where Git connects (a proxy or a URL rewrite), and it is held otherwise.

**Remotes and submodules.** Where a later fetch or push goes is judged on its own.

- A `remote.<name>.url` or `pushurl`, `submodule.<name>.url`, `branch.<name>.remote` or `pushRemote`, or `remote.pushDefault` that changes a name present when the first such run started is held: a changed or second URL, an added push URL, or a remote removed and added again.
- A new remote is accepted with a notice naming it and its URL, without any user name or password, only when the URL is a plain https, http, ssh, git, file, git+ssh or ssh+git address, an scp-like `host:path` or a local path. A `<helper>::` or `ext::` URL is held.
- A new branch remote or push default that names a remote absent at that start is held.
- A new submodule URL is accepted with a notice only when it equals the URL `.gitmodules` held for that submodule at that start.
- So `git remote add o URL && git push -u o main` as one approved call sharing a run with such a job is held. Let the job finish or stop it before approving separate calls.

**Other Git operations.**

- An approved `git gc` that rewrites the commit graph in its own folder is accepted.
- An approved `git worktree add` or `git submodule update --init` that started as a background job before a job the sandbox binds read-only is kept and named for the operator to check.
- The operator's own `git worktree add` or `git submodule update --init` in a terminal while such a job runs makes the next approved run in that repository refused until the operator checks it.

**A held repository.** A held repository refuses every later call there and names what was held. The operator reviews the repository's Git metadata and any moved-aside folder inside it, removes what is not wanted, and then deletes the record file the refusal names, so that the next call records the repository afresh.

#### New repositories and global configuration

**A new repository that a program leaves behind is judged by what it holds.** When a call runs a program whose code Resolute cannot read, such as an interpreter script or a build tool, Resolute looks for a Git repository that was not there before the call. It looks under the project, one of its parent folders or a writable root, for a `.git` folder, a `.git` file that points elsewhere, or a bare repository. It looks when the call ends, and about once a second while a background job runs.

- A new repository whose configuration runs a program, names a file or folder or moves where Git connects, or whose hooks are not the ones Git itself installs, is moved aside before any Git command runs in it. It is never deleted, and the result names the `mv -n` command that restores it.
- A `git init` that copies real hooks from the operator's own `init.templateDir` is moved aside the same way. Restore it with that command after checking the hooks.

Global Git configuration can select programs too: approving a write to it approves the hooks path it names, including a relative hooks path in `core.hooksPath`. Confined commands read global Git configuration from `/dev/null`; a global configuration file outside their writable boundary cannot be written. When the sandbox is off, an opaque Bash or Process call can change the operator's `~/.gitconfig`, `~/.config/git/config` or `$XDG_CONFIG_HOME/git/config`. Resolute checks those files after an opaque foreground call and every second while an opaque Process job runs, naming any added code-running or place-naming setting and a `git config --file ... --unset ...` remedy. The operator's file stays in place until the operator removes the unwanted setting. These checks can report a global change in either posture; they do not undo it or prevent an IDE, shell prompt or the operator's own Git from using it before the check.

**A configuration write whose file cannot be proved is refused before it runs.** `git config --global` and `--system` writes, and a `git config --file` whose path is dynamic or depends on a changed folder, are refused in every mode, on Bash and on Process lines, because a tool reads that file later with no question.

- Repository-local `git config` keeps the Git automation question above.
- `pip config set`, `unset` and `edit` are always refused, including through `python -m pip`. `npm config fix` is always refused too.
- Other recognized npm configuration writes (`set`, `delete`, `rm`, `del` and `edit`, including `npm set`) need a literal `--userconfig` path together with `--location=user --global=false` and no option that relocates or obscures that file. A relative path also needs an unchanged working folder.

The operator can run a refused command in their own terminal. For a Git or npm command that supports an explicit file, write its path literally inside the project, keep its execution folder fixed, and retry.

### Folders outside the project

**Bash access outside the project asks about a named folder.** The question names read or read/write access to that folder and its subfolders.

- Choose `y` for this call, `s` for this session, or `p` for always (kept in the configuration). `a` keeps its meaning of this session.
- These are the same identity-checked folder grant with different durations. This call keeps no permission for the next call. Always saves a `[[grants]]` entry in the user configuration.
- `resolute grants show` lists these saved standing grants. The operator can remove their `[[grants]]` entries to revoke them.
- An approved dashboard or attached terminal offers the same choices. This session and always require Admin, and this call requires Write.
- Within a session a changed folder must be approved again. Across sessions a saved folder is trusted by its path, and a link put in its place is never followed.
- A read grant cannot authorize a write.
- A system folder such as /etc/cron.d is asked about like any other folder (a folder holding protected files, such as /etc itself, is not). Approving a write there gives the command that power, so read the question before answering.
- A folder that is or holds a socket is never granted, because a confined command could drive whatever listens there.
- Tainted or unreadable commands can still require a separate safety answer.

**What cannot be granted.** Resolute's data and managed tools, SSH and GPG folders, recognized browser profiles and credential files cannot be granted. For an approved SSH connection, [give the service an SSH agent](#make-your-ssh-agent-available). The SSH folder remains protected.

- Named profile and keyring folders are protected even in copies outside the operator's home: `.mozilla`, `.librewolf`, `.thunderbird`, `.pki`, `.local/share/keyrings` and `.local/share/kwalletd`, plus recognized browser and credential-config folders under `.config` or Flatpak's `.var/app/<app>/config`.
- These include chromium, google-chrome and its beta/unstable variants, BraveSoftware, microsoft-edge and its beta/dev variants, vivaldi and vivaldi-snapshot, opera and its beta/developer variants, mozilla, gcloud and gh.
- The named `snap/chromium/common/chromium` layout is protected too. Firefox Snap profiles under `.mozilla` retain that protection. These named layouts remain protected in copies outside the operator's home.
- This does not identify every renamed profile or unlisted browser layout/channel.
- Ordinary folders elsewhere in the operator's home can be granted.

A folder containing protected data is refused; the operator must choose a narrower folder or copy the required non-secret files into the project. Large or unreadable folders that cannot be checked are also refused with that repair. A refusal names the folder so the agent can ask once.

In Rebel Mode no question is asked: the folder a command needs is opened for that call only, the session log names it, and nothing is saved. Protected data stays refused under Rebel Mode too.

### Calls that name no file path

**`Bash`, `Git`, `Process`, `Spawn`, `memory` and the rest that name no file path cannot use a directory-scoped grant.** A directory-scoped grant cannot cover a call with no target path.

- Process `submit` can keep a separate grant for one job owned by the session, after the line checks. A file or folder grant cannot stand in for it. Under Rebel Mode, submission follows its prompt suppression and the owner's catastrophic-pattern posture, as a Bash command does.
- Otherwise a grant can cover such a call only when its pattern names no location, and a command that reaches outside the project is asked about even under such a grant.
- Ordinary prompts for unkeepable scopes offer `y` and `N`, without `s`.
- Evidence-class calls do not start prompting solely because they lack a path.

Resolute's own bookkeeping on the session's own items never asks. That covers Todo, AskUser, Spawn, Report, Snapshot capture and list, Canary kill, update and clear on the session's own canaries, Process kill, pause, resume and canary on its own jobs, Project add, a memory write or remove of a topic that is new or that this session wrote and nothing has changed since, Schedule create, and Schedule update and delete of an event this session made. A reminder that wakes the session itself is asked. Other permission routes, including the active Rebel profile, still apply.

**An MCP tool names no path either.** A standing grant for `mcp__<server>__<tool>` answers its calls only when both of these hold:

- The grant's class is the call's own class. That is the class a plugin's manifest declares for the tool. With none declared, a tool its server marks read-only is a read and is not asked about, and any other is write.
- Its pattern names no location, such as `write:**`.

A row whose class is not one of evidence, verification, write or neutral, such as `mcp:*`, is named when the configuration loads as not in force. A row whose pattern names a location is named with the `<class>:**` that would cover the call.

**When an MCP tool changes.** Resolute records each tool a server offers the first time it sees the server, which your configuring of the server approves. When a server later changes a tool's description, the arguments it declares or how it says it acts (read-only, destructive, idempotent, open world), the operator is asked, before the model is offered the tool again, with the old and the new words shown. Until the operator allows the new shape, the model is not offered the tool, a call to it is refused, and a grant against its name does not cover it. Under Rebel Mode the question is not put and the tool is offered. A tool the server adds after it was first seen is treated as a write whatever it says about itself, until the operator has answered a question for it.

### Scopes that run code or write through the shell

**A call that runs code carries its own scope, `execute:`, so a grant you
answered for editing a file never authorizes running it.** `Notebook execute`
is the one that does, and a standing grant for it is written out in full:

```toml
[[grants]]
tool = "Notebook"
scope = "execute:./**"
```

**The whole command is read, not the first word.** A shell command that starts with something harmless and writes later still prompts. `cat notes.txt | tee out.txt` is a write, and so are `find . -delete`, `cat x | xargs rm`, a second command after a newline, and a write inside `( … )`. A redirect into `/dev/null`, `/dev/stdout` or `/dev/stderr`, or onto another stream such as `2>&1`, writes no file, so `cargo test 2>&1 | tail` is still a read.

**A grant covers a shell write only when the command says where it writes.** Every file it writes must be named literally in the command.

- A write to a path held in a variable, a command that changes directory with `cd` or `-C`, and a command that makes a link are asked about even under a standing grant, because where they write cannot be read from the text.
- So is a command Resolute cannot read at all, one only the model classifier or the write default could place.
- A named write outside the project and declared scratch space is refused, except for the recognized harmless device and file-descriptor targets.
- Bash network redirects through `/dev/tcp` or `/dev/udp` are refused; use a client that honors the configured egress bridge.

### Folder permissions and their identity pins

**Folder permissions retain the approved folder identity.** Bash mounts and native Read, Write and Edit checks require the filesystem id and inode recorded when the operator approved the folder.

- Configuration and serialized grants retain the captured identity. Configuration narrowing and serialized grants retain their restricted scopes and folder pins.
- A folder with a different filesystem id or inode requires approval again, for wildcard and exact scopes alike.
- Exact-file grants pin their nearest existing parent folder, so an atomic replacement of the file inside that same folder remains covered.
- A folder selected inside a project keeps its canonical location. The same relative spelling in another project does not reuse that approval.
- Creating a closer parent directory invalidates an earlier ancestor pin. Approve that new folder before reusing the permission.
- Batched reads retain their pins until use.

**Saved rows without a pin.** A saved concrete filesystem permission without a pin needs approval before reuse. Global no-location policy rows keep their existing behavior.

- If a fresh approval of its scope would be safe, the same scope is offered.
- Otherwise the ordinary exact-file question remains available, and a notice names the unusable saved row and its cause. The operator must edit or remove that `[[grants]]` row.
- Loading an old device/inode row does not approve the folder currently at its path. It asks again, and Always saves a pin of the filesystem id and inode.

**What Always may save.** Always remains limited to concrete folder scopes. Exact-file and narrow-pattern scopes can be approved for this call or session. Relative rows stay inert templates; Always for a concrete canonical folder saves that approved scope alongside them.

**When devices are renumbered.**

- A filesystem reporting no nonzero id, or whose id cannot be read, falls back to its device number, so renumbering there still requires approval.
- A reboot or remount that renumbers devices keeps the permission current when the filesystem id and inode are unchanged. A different filesystem id or inode requires approval again.
- Linked roots require a safe canonical path.
- A folder deleted and recreated with the same filesystem id and inode can pass the pin check: the filesystem id and inode are retained; birth time is not retained.

### Answering a permission prompt

**At a prompt you can press `d`.** It prints the call in full:

- The tool and its argument.
- The action class, and the layer that decided it.
- What the tool's own manifest allows.
- The paths the sandbox will let it touch. For a shell command, these are the write targets visible in the command text.
- Where an answer could keep one, the grant scope it would create.
- For a plugin's tool, where the plugin came from and how it is confined.
- For a command that matched a catastrophic pattern, the pattern it matched. There `d` is read only before you have typed anything, so the letter in the phrase stays a letter.

It then asks again: looking is never answering.

**A piped answer counts only when you say it is meant.** A permission question is answered from piped input only when `resolute run`, `resolute resume` or `resolute attach` is given `--answers-on-stdin`. Without it a question that meets a pipe is not answered from it: the screen says so and names the flag, and the call waits for an answer from a terminal or the dashboard. Only `limits.question_timeout_minutes` ends it unanswered, or 10 minutes when that is not set and the session was woken by a canary or reminder with nobody attached. The turn's own time does not, because the time spent waiting is not charged to it. This keeps a stray `y` in a script's input from approving anything.

**When answers are piped rather than typed, each answer is a line of its own.**

- `y`, `yes` or `once` allows once.
- `n`, `no` or `deny` denies.
- `s`, `session` or `always` allows the one file asked about for the rest of the session when the question has a scope (once when it has none).
- `f` or `folder` allows the folder that file is in for the rest of the session when the question offers it (as `s` when it does not).
- Case does not matter. A blank line denies.
- Any other line, `a` included, is not an answer. It is passed to the session as typing, so text that happens to contain one of those letters answers nothing.

### The seven hard blocks, and what Rebel Mode may do about them

With `sandbox = false`, or when neither namespaces nor Landlock ABI 3 confine
commands, Rebel Mode lets a Bash call run unasked only when Resolute can read
everything it touches and none is protected.

- The active data root and its shares remain protected at a custom location too.
- Literal commands using known system utilities can qualify.
- A lifted command reads and writes only inside the project or a granted folder.
  Anything else it reads or writes is asked, with the reason shown.
- A lifted command never runs through a login shell. Lifted foreground calls also
  ignore imported shell functions and startup files.
- Regular operands with multiple hard links, background calls, utilities with
  hidden temporary writes, and directory moves are treated as unknown reach.
- Variables, scripts, interpreters, build hooks and other unknown reach require the
  ordinary operator permission question, with one sentence explaining why.
  Existing grants and model read verdicts do not answer that question, and turning
  Rebel on while it waits does not answer it either.

`resolute rebel show` repeats this boundary. On a confined machine, this
restriction does not apply.

**Turning Rebel Mode off** takes effect before the running turn's next tool call.
Any of these turns it off:

- typing `/rebel off` in any window, or an operator MCP client's `mode.deactivate`;
- a page's mode switch;
- the API's `mode.set`.

A tool already running can finish. The session log records the mode change when it
lands.

**Turning Rebel Mode on** asks for the typed `REBEL` confirmation at the
local terminal. An approved unlocked dashboard can select it. A network MCP client
cannot turn it on.

**On the dashboard**, Rebel Mode is the last choice in the mode pill above the chat
box. Every permission question also offers a Rebel Mode button beside its answers,
except the questions Rebel Mode does not answer: a safety device, an appliance, a
syscall filter question or a typed confirmation. Turning Rebel Mode on does not
answer a managed install and its review, a server set to ask each time or a hook's
own question either; those stay with you.

- The mode pill and the button both open the Rebel Mode card. Type `REBEL` on it to
  turn Rebel Mode on, or choose Go home the safe way to leave it off.
- Turning it on from a permission question that Rebel may answer answers that
  question too.

**Why is the chat box red?** While Rebel Mode is on, the mode pill reads REBEL beside
a flame, and the chat box's outline and glow are red instead of your color. To turn
it off, choose Rebel Mode again in the mode pill (it needs only Write) or type
`/rebel off`. The chat box takes your color back.

Seven destructive command classes are refused outright, because they are the
operations with no safe version. The table below lists them. Two are judged by
their targets:

- **A recursive `chmod`**, with a numeric or a symbolic mode, is judged by its own
  targets. An absolute one, resolved through `..` and links, has to be under /tmp.
  A relative one has to stay in the directory the command runs in, so `..`, `~`, a
  variable, or a `cd` earlier in the line blocks it.
- **A recursive `chown` or `chgrp`** is refused only when a target is `/` or a
  top-level system directory such as `/etc/` or `/usr/`, read after `.`, `..`, a
  trailing slash and `/*`. An owner written as a substitution counts as one word.
  So `chown -R user /` and `chown -R $(id -u):$(id -g) /` are refused, while
  `chown -R 1000:1000 /srv/data` or `chown -R user ~/.npm` is not judged by this block.

Every leading environment-assignment value is also read as command text, so `ACTION=reboot ./notify.sh` is held even if the script treats the value as data.

These patterns are judged on the command word of each simple command, on every line,
including a command run through a wrapper such as `env`, `sudo`, `nohup`, `xargs`,
`find -exec`, `ssh`, `eval`, `watch`, `setsid` or `pkexec`. A line handed to a
shell is read word by word.
- Common commands that run none of their own arguments (grep, cat, echo, ls, git,
  gh, cargo, pytest and the like) do not have their arguments read. So `shutdown` or
  `mkfs` inside a quoted git message, a search term or a path does not trip them.
  For a few of those, a command-running option such as git `-c` or `--exec` is
  still read.
- A bare power-off or format word given as an argument to another program is read
  as a command.
- A disk write is judged the same way: `dd`, `dcfldd`, `ddrescue`, `tee`, `cp`,
  `mv`, `truncate` or `shred` as the command word, or a `>` or `>>` redirect the
  shell itself makes. The same text inside a quoted git message, a search term or
  an `echo` does not trip it.
- A `cp`, `mv`, `ln` or `install` writes its last operand, or the directory `-t`
  names, wherever its options stand. A redirect between its operands is not an
  operand. A `truncate` writes every operand, a `sed -i` writes every file it edits,
  and a `ddrescue` writes every operand after its first.
- A path through `/proc/<process>/root` is read as the path it reaches.
- A relative write target after a `cd` or `pushd` is read inside the directory it
  moved to. An absolute directory is followed exactly, so `cd /dev && cat image > sda`
  is refused. A plain relative directory, `~` or the home directory is never the
  device directory, so `cd sub && make > build.log` is an ordinary write.
- A `cd` at the start of a `{ ...; }` group or after `if`, `!` or `time` moves the
  same way. A shell started by `env -C` or `sudo -D`, as in
  `env -C /dev sh -c 'cat image > sda'`, writes inside that directory.
- When the directory cannot be read, where the write lands is not known, and the
  command is asked about as an unreadable program. The directory cannot be read
  after a variable, a substitution, `-`, a path with `..`, `popd`, or a relative
  directory while `CDPATH` is set, in the command or in the environment a tool is
  given, or detected in a login profile.

**How a login profile is checked for `CDPATH`.** Login-profile detection combines a
Bash login probe with a bounded scan of recognized profile files and supported
sourced files.

- Its answer is kept for five minutes, and the probe has a five-second deadline.
- The probe starts `bash -lc` to ask whether CDPATH is set. Startup commands visible
  to that confined login shell can run too.
- An unreadable or oversized profile can conservatively count as setting CDPATH.
- For a confined call, the probe's definite answer decides, and the profiles are
  scanned only when the probe gives none.
- The scan is added to the probe's answer when the sandbox is off, because with the sandbox off, a tool's shell may read the operator's own home profiles, which the probe does not see.
- A session keeps the posture it started with: after `sandbox` is switched on, a
  session that started with it off still adds the scan until it ends.
- The scan can count an assignment in a file or branch the tool does not actually
  run, so with the sandbox off even a definite unset probe can be overridden.

The operator reviews the named command and its destination before answering. This
is not a complete evaluation of shell startup behavior.

Directory changes, defaults and moves are read as follows:

- A redirect to a parameter with a default, as in `> "${OUT:-/dev/sda}"`, is judged
  by the default.
- An `rm` or `find` of a relative path after a `cd` to `/` or to the home directory
  is read where it lands. So `cd / && rm -rf *` is refused like `rm -rf /*`, and
  `cd ~ && find . -delete` like `find ~ -delete`, while `cd sub && rm -rf *` is not.
- An `mv` is judged by the operands it moves, never by its destination. It is read
  as the command it is, so the same words in a quoted message or an `echo` do not
  trip it. Moving `/`, a top-level system directory or the home directory away is
  refused, read after `.`, `..`, a trailing slash, `/*` and a `cd` before it. So
  `mv /etc /x`, `mv -t /x /usr` and `cd / && mv etc /x` are refused, while
  `mv dist /srv` and `mv -t ~ notes.txt` are not.

| Pattern | What it does | Reversible? |
|---|---|---|
| `rm -rf ~`, a recursive `rm` or a `find -delete` of a home directly under `/home/` (`/home/<name>` or `/home/*`) or a login account's home from `/etc/passwd`, or `mv` of the home directory to anywhere else | Deletes your home directory or another account's, or moves it away | Yes, from backup |
| `rm -rf /`, or `mv` of `/` or a top-level system directory such as `/etc/` or `/usr/` to anywhere else | Deletes everything the session can reach, or moves the system away so it cannot run | Yes, from backup |
| Fork bomb | Spawns processes until the machine stops responding | Yes: reboot. Held to 100 processes per tool where the host gives Resolute a cgroup process limit; `resolute doctor` says whether it does |
| `shutdown` / `reboot` / `halt` / `poweroff`, `init 0`/`6`, `systemctl` or `loginctl` `poweroff`/`reboot`/`halt`, `systemctl start`, `isolate` or a restart of `poweroff.target`, `reboot.target`, `halt.target` or `kexec.target`, a `busctl`, `dbus-send` or `gdbus` call to logind's power-off, reboot, halt, kexec, suspend or hibernate, any write to `/proc/sysrq-trigger`, `kill` with any signal sent to `-1`, `pkill` or `killall` given only a user (`-u`), or `killall5` | Powers the machine down, suspends or restarts it, or stops every process the account runs, the daemon included | Yes: power on |
| `chmod -R`, any mode, on a target outside /tmp and the directory it runs in; `chown -R` or `chgrp -R` on `/` or a top-level system directory | Changes permissions across the whole filesystem, or ownership across the system | **No.** No backup restores permissions or ownership |
| `mkfs`, `mkfs.…`, `mke2fs`, `mkswap`, `mkdosfs`, `mkntfs`; `blkdiscard`; `cfdisk`; `mkexfatfs`, `mkudffs`, `sg_format`, `sg_sanitize`; `nvme` `format`, `sanitize`, `write-zeroes` or `delete-ns`; `hdparm` security erase or sanitize; `cryptsetup` `luksFormat`, `erase` or `luksErase`; `lvremove`, `vgremove`, `pvremove`; `mdadm --zero-superblock`; `zpool labelclear`; `dmsetup remove` or `remove_all`; `badblocks -w`; `flashrom` write or erase; `wipefs`, `sgdisk`, `parted`, `sfdisk`, `fdisk`, `gdisk` and `cgdisk` in any form except one that only reads (`wipefs` with no option or only `-n`, `-J`, `-i`, `-p`, `-q`, `-h`, `-V`, `-O`, `-t` and their long names; `sgdisk` with no option or only `-p`, `-v`, `-V`, `-i`, `-O`, `-L` and their long names; `parted` with `-l`, `--list`, `-h` or `-v`, or with a device and only the `print` command; `sfdisk` with `-l`, `-d`, `-J`, `-s`, `-g`, `-V`, `-F`, `-T`, `-n`, `-h` or `-v` and their long names; `fdisk` with `-l`, `-x`, `-h` or `-V`; `gdisk` and `cgdisk` with `-l`; a form with no option, piped input or a shell-quoted, escaped or otherwise unusual option is refused) | Formats a volume, discards its data, or rewrites or removes its filesystem/partition signatures or partition table | **No.** Can destroy disk content |
| Writing a device: `dd` or `dcfldd` with `of=`, `ddrescue`, a `>` or `>>` redirect, `tee`, `cp`, `mv`, `truncate`, `ln`, `install`, `sed -i` or `shred` to any device path, `/dev/…`, except `/dev/null`, `/dev/zero`, `/dev/full`, `/dev/random`, `/dev/urandom`, the streams `/dev/stdin`, `/dev/stdout` and `/dev/stderr`, the terminals `/dev/tty` and `/dev/pts/…`, the descriptors `/dev/fd/…` and shared memory `/dev/shm/…`; the path is read after `.`, `..` and repeated slashes, so `/dev/fd/../sda` is a disk | Overwrites a disk or another device directly; reading a disk stays allowed, and a write to `/dev/tcp/…` or `/dev/udp/…` meets the network refusal instead | **No.** Can destroy disk content |

The refusal calls the action irreversible only for the three patterns this table marks **No**; for the others it says what the command would do.

Command discovery also has a 4 MiB accounting budget. It counts parsed words and command candidates as well as the original text, so a shorter command can reach it.

- Exhaustion is refused before execution and is blocked by default even in Rebel Mode.
- Split the command into smaller parts within the already authorized work, or the operator can run the original in their own shell.
- The accounting budget is not a wall-clock deadline.

For this classifier refusal, the operator may set `rebel.overrides.command_discovery_limit` to `confirm` or `allow` in their configuration and enable Rebel Mode.

- This changes the classifier posture only and does not increase the independent argument and network reader's budget.
- A refusal from that reader still requires smaller commands or the operator's own shell.
- Each smaller command still meets its ordinary permissions and hard blocks.
- The seven-pattern `/rebel-config` menu below covers the destructive classes. This accounting guard is configured only by its named key.

**A command Resolute cannot read is asked about, not run.** The shell readers judge plain command shapes: a literal program, supported literal operands, redirections and wrappers. They ask about a shape they cannot read. Resolute does not decode a disguise to approve it or turn it into a destructive hard block. These checks apply to Bash, Orchestrate command text and lines submitted with Process. A readable command may still be refused by its ordinary filesystem, credential or network boundary.

Quoted data stays data, with one exception: the root and home delete floor matches the whole command text, so a delete written even inside quoted data (a commit or pull request message, a search pattern, an `echo`) is refused. If this text only mentions such a delete (a commit or pull request message, a search pattern, a string in a file), write that text to a file with the file tool and pass the file (`git commit -F <file>`, `gh pr create --body-file <file>`, `grep -f <file>`); a delete itself is never run here, and running such a file as a script is not a way around this. Recognized plain root and home deletion floors still apply, including commands inside readable groups and supported literal wrappers.

Substitutions and openers are read as follows:

- A command substitution written with backquotes is not read. It is asked about, and with the sandbox off it needs the user password (Unreadable command authority).
- `$(...)` is judged by the command inside it. `echo "$(cat msg)"` stays quiet. A substitution that becomes another program's argument (`git commit -m "$(cat msg)"`) asks an ordinary question. `$($CMD)` asks as an unreadable program.
- These are asked about as unreadable programs too: a Windows opener given an address from Bash, as in `cmd /c start https://example.com`, `explorer.exe https://example.com` or `start chrome https://example.com`; any `rundll32` call with an argument; and a shell given its code with `-c` under `unshare`, as in `unshare -r sh -c 'make; make test'`.

This is the unreadable program prompt: it shows the whole command and what remains unknown, as in `$EDITOR notes.md`.

- Outside Rebel Mode it requires typed confirmation and keeps no session scope. A one-key answer or a held job or write grant cannot answer it.
- In Rebel Mode it follows `rebel.overrides.unreadable_program`: `allow`, the default, runs it without a question; `confirm` pauses for typed confirmation; `blocked` refuses it. The override is operator-only.
- An ordinary argument or output string is not automatically a program: a search for `$PATH meaning` does not become executable authority.

Two questions need the user password:

- A destructive command whose operand or option cannot be read, as in `rm -rf "$DIR/x"`, `dd if=x.img of=$OUT` or `rm --unknown-option build/`, requires the user password under **Unreadable destructive command**, in ordinary mode and Rebel Mode, including a saved `allow`. A `find` whose own options cannot be read, as in `find -LP / -delete`, is asked as an unreadable program instead and follows `rebel.overrides.unreadable_program`.
- **Unreadable command authority** requires the user password when an unresolved executable or command prefix runs without filesystem confinement.

These questions retain the complete raw command. The operator reviews it and either denies it or rewrites it into a supported literal form. A grant or Rebel Mode does not supply the missing authority.

The reader can follow supported literal assignments, wrappers and directory changes, but does not promise to evaluate arbitrary shell state or interpreter code. A shape it cannot establish is reviewed instead of being silently treated as safe. Unreadability alone is a hard refusal only for a network command whose destination or execution source cannot be checked under an explicitly configured egress allowlist; the network section below describes that separate boundary.

#### Commands that discard work or change root access

**A command that discards work or changes who may act as root is asked about.**

- **Git with the typed confirmation.** `git push` with `--force`, `-f` or a `+` refspec, `git reset --hard`, `git clean` with `--force` and `-d` or `-x`, and `git branch -D` (or `-d` with `-f`) are asked about with the typed confirmation. So is each of them after git's own options, as in `git -C repo push --force`, `git -C "work tree" push --force`, `git --git-dir=x --work-tree=y push -f` or `git -c k=v push --force`. `git clean -n` and `git branch -d feature` are not.
- **More git forms.** The same holds for `git push` with `--mirror`, `--delete`, `-d`, `--prune` or a deleting `:branch` refspec, `git checkout` with `-f`, `--force` or `-- .`, `git switch` with `-f`, `--force` or `--discard-changes`, `git restore .`, and `git stash clear` or `git stash drop`.
- **Privilege tools.** A command run through `doas`, `pkexec`, `run0` or `sudoedit` is asked about like one run through `sudo` or `su`.
- **Remote scripts and infrastructure.** Piping `curl` or `wget` into a shell, or a shell reading `<(curl ...)` or `<(wget ...)`, and `terraform destroy` or `terraform apply -destroy` are asked about with the typed confirmation too. Terraform destroy and a mass Docker system prune are recognized after their global options too, and follow their type-back patterns and Rebel Mode setting.
- **Login and boot files.** A write to `/etc/passwd`, `/etc/shadow`, `/etc/group`, `/etc/gshadow`, `/etc/sudoers`, anything under `/etc/sudoers.d/` or anything under `/boot/`, by a redirect or by `tee`, `cp`, `mv`, `truncate`, `ln`, `install` or `sed -i`, or moving one of those files away with `mv`, is asked about under the `Sudo` pattern. These files decide who may log in or act as root, or how the machine boots, and the prompt names the file. `echo c > ./passwd` is not asked about.
- **Deletes fed by input.** A recursive `rm` run by `xargs`, as in `xargs rm -rf < list` or `find . -print0 | xargs -0 rm -rf`, needs review because its targets come from input. A shape naming destructive authority that cannot be read needs the user password. A nonrecursive `xargs rm -f` does not gain a recursive-delete hard block merely from that spelling.
- **User accounts.** Deleting a user account with `userdel` or `deluser`, directly or through `sudo`, asks for your user password, in Rebel Mode too: it follows `rebel.overrides.delete_user_account`, `confirm` by default.

Outside Rebel Mode these are always asked, and a command confirmed with the typed confirmation is not asked about a second time for the same call. Rebel Mode runs the `Sudo` forms and the git forms it can read whole without the pause. Unsupported shapes meet the unreadable-command review described above; naming destructive authority retains the password requirement.

#### Choosing what Rebel Mode may override

**It is your machine, so you decide which of these Rebel Mode may override.** Each
one is set to one of three states:

- **`blocked`**: refused, even in Rebel Mode.
- **`confirm`**: Rebel lifts the block, but not the pause. The command is not
  refused. You are shown one plain sentence saying what will be destroyed, and you
  type the confirmation phrase before it runs. For the patterns that need your
  user password (`rm -rf /`, deleting a user account, deleting or moving a home
  directory, a mass system `chmod` or `chown`, formatting or wiping a disk, or
  writing a device), you give the password instead. This happens every time: a
  confirmation is never remembered for the rest of the session.
- **`allow`**: Rebel runs it silently.

**Four patterns always need your user password in Rebel Mode:** a mass system
`chmod` or `chown`, formatting or wiping a disk, writing a device, and deleting or
moving a home directory.

- For them, `confirm` asks for the password each time, and `allow` is not available.
- No setting lets Rebel Mode run them without your user password. A saved `allow`
  for one of them, from a hand edit for example, acts as `confirm`, and `blocked`
  still refuses it.
- This holds where Resolute reads the command as one of them. A destructive command
  whose operand or option it cannot read is held as an unreadable destructive
  command and still needs the password, including with a saved `allow`. A `find`
  whose own options it cannot read is held as an unreadable program.

**What ships by default:** `rm -rf /`, deleting a home directory, a mass system
`chmod` or `chown`, and wiping a disk (the format and device-write patterns) ship
`confirm`, so Rebel Mode still pauses for them. The fork bomb and shutdown/reboot
ship `allow`, so Rebel Mode does what Rebel Mode is for. Nothing irreversible is
one keystroke away from a fresh install.

Set them from inside the session:

```
/rebel-config
```

It lists all seven with their state in force and whether they are reversible. You
pick one, and you pick its state. For the four that always need your user password,
it offers only `confirm` and `blocked`, and a saved `allow` is listed as `confirm`,
because that is what it does. A settings write of `allow` for one of them is refused
with the same explanation.

To see what Rebel Mode does before you decide whether to turn it on:

```
resolute rebel show
```

It prints every layer the mode suspends, with one line of plain English each: the
six-layer classifier, the per-turn tool budget and the permission prompts. Then it
prints what the mode never suspends:

- the **event log**, where every bypassed call is flagged `rebel_mode_bypass`;
- **secret redaction**;
- the **protected list**: SSH and GPG keys, credentials, browser profiles,
  Resolute's own data and the managed tools folder stay refused;
- **folders outside the project**: the folder a command needs opens for that call
  only, and nothing is saved. A folder too large or unreadable to check is refused,
  as it is outside Rebel Mode, and the refusal names it.

Some questions are asked even under Rebel Mode: the destructive actions that need
your user password, the agent's identity, high-security devices, a filter waiver, a
managed install, a server you set to ask each time, and a hook that answers `ask`.
Below that, it prints the current posture of the seven catastrophic patterns and
whether each is reversible.

**You never have to leave the CLI to edit a file for this.** The setting is
written to your user configuration, never to a project's, so cloning somebody
else's repository can never change what your safety net does.

**Every one of these that runs is recorded.** A `catastrophic_override` event goes
into the session log whether you confirmed it, refused it, or had it set to
`allow`. Rebel Mode suppresses the asking; it never suppresses the record.

### Enabling unprivileged user namespaces

On stock Ubuntu, AppArmor may set kernel.apparmor_restrict_unprivileged_userns=1. When it does:

- Setup detects it and offers a per-binary user-namespace allowance for Resolute, naming the privileged install and profile-load operations before asking.
- Doctor and the agent's session line name the degradation.
- Declining setup leaves the Landlock fallback in place.

The manual alternative is `sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0`. It removes this restriction for all unprivileged programs until reboot, without disabling AppArmor's other rules. Restart the daemon and run `resolute doctor` after a change.

**Packages.** Linux `.deb` and `.rpm` packages install the AppArmor profile automatically when AppArmor is enabled and attempt to load it during package installation.

- The profile uses `flags=(unconfined)` and grants `userns` to the installed binary. File, process and network confinement comes from Resolute’s sandbox layers.
- Setup offers its separate optional installation when namespace isolation is unavailable, AppArmor still restricts it, and the binary and its parent directories are root-owned and cannot be replaced without root.
- The installation guide describes profile-load failures and the administrator’s repair commands.

To check and repair namespace support, work through these steps in order:

1. **Read Doctor's findings.** Run `resolute doctor` first and read its kernel and sandbox findings.
2. **Check the kernel.** Full namespace confinement needs Linux 5.12 or newer, recursive read-only mount support and enabled user, mount, network and PID namespaces. Check the running kernel with `uname -r`. If it is too old or was built without user namespaces, the host administrator must install a suitable kernel and reboot. An AppArmor profile cannot supply kernel support that is absent.
3. **Check the runtime settings.** If the kernel has user namespaces but runtime settings disable them, the administrator reads the kernel settings with `sysctl kernel.unprivileged_userns_clone` where that setting exists and `sysctl user.max_user_namespaces`.
   - Enable the former with `sudo sysctl -w kernel.unprivileged_userns_clone=1` where present, and set the latter to a nonzero limit appropriate for the host.
   - Keep the deliberate settings in the host's sysctl configuration if they must survive reboot.
   - These settings open unprivileged user namespaces to every local account on the machine, not only to Resolute. On a machine other people log in to, weigh that before changing them.
   - On a container host, its administrator must also allow the required namespaces and mounts. Changing a setting inside the container cannot grant a capability the host withheld.
4. **Allow the binary in AppArmor.** Only when the kernel and runtime permit namespaces and AppArmor is the remaining restriction should the operator use the per-binary allowance offered by `resolute setup`.
   - Run setup from a root-owned installation whose binary and parent directories cannot be replaced by an ordinary account, accept the optional sudo installation, and use an AppArmor version with `userns` support.
   - This grants the installed binary permission rather than disabling AppArmor for the whole host.
   - Plan a stopping point before restarting the daemon, because restarting interrupts its sessions and jobs as described in When the daemon reads another configuration.
5. **Confirm.** Run `resolute doctor` again after restarting and confirm namespace isolation is active. If it is not, follow the reported host restriction; the profile alone does not prove the sandbox is available.

### What the sandbox actually promises

Resolute requires nothing of the host: no AppArmor profile, no root at install,
no kernel configuration. It uses what is there and says what is not.

- **Seccomp** filters syscalls. Active wherever the kernel supports it. Most
  blocked calls come back as an ordinary error and the tool carries on, which is
  what keeps Python, Node and the rest working normally. Eleven of them do not:
  the calls that exist to escape a sandbox (mounting, joining a namespace,
  loading a kernel module, rebooting) stop the tool outright.
  - **When that happens you are asked whether to run that one tool again without the filter**.
    You answer by typing the tool's name, as Rebel Mode asks for `REBEL`; anything
    else leaves the tool stopped.
  - The answer is remembered for that tool for the rest of the session, which is
    why a single key does not give it.
  - A chat platform can only refuse it.
  - The call is refused either way; stopping the tool is what lets Resolute tell
    you about it.
- **cgroups v2** caps memory and CPU for tool processes. A tool's memory ceiling is the smaller of its own limit and `daemon.session_memory_budget_mb`, for a foreground command, a background job and a plugin's process alike.
  - Whether the host delegates those controllers depends on the cgroup the daemon runs in, which is not the cgroup of the shell you type in. A daemon started by the systemd user unit sits under `user@UID.service`, while an ssh login sits in a session scope, and the two can be delegated different controllers.
  - `resolute doctor`'s `Resource limits` and `Tool memory cap` rows therefore ask the running daemon what its own cgroup has.
  - With no daemon running they measure the shell's own process, say so, and tell you to start the daemon with `resolute daemon start` and run `resolute doctor` again.
  - A daemon too old to report its cgroup is restarted with `resolute daemon stop` and `resolute daemon start`.
- **Namespaces** give every tool its own view of the machine. The view holds:
  - the project at its own path;
  - a temporary directory and a home directory that belong to the session, kept
    from one tool to the next and cleared when it ends;
  - system directories read-only, with the two host files that resolve their
    commands (`/etc/alternatives`, `/etc/ld.so.cache`);
  - for a session's tools, the account and group lists, name resolution,
    certificates, the time zone and the system git configuration.

  Nothing else is there. Your real home and its files are not there, and each tool
  runs in its own process tree.
- **Your home inside the namespace.** A program installed under your home is found
  if its directory is on your `PATH`. Anything else it reads from your home is not
  there unless a standing grant for that tool names it.
  - A grant with an `evidence:` scope on a path outside the project puts that
    directory there read-only, and a `write:` scope puts it there writable.
  - Only an existing file named exactly, or a directory written as `<dir>/**`, is
    put there, and only when the path is its real one, not through a link. A
    narrower pattern such as `~/.config/*.toml` is not widened to the folder it
    sits in.
  - A directory that is replaced, or swapped for a link, after the grant was given
    loses it until it is approved again.
  - A grant that would bring Resolute's own home into view is never mounted.
  - A launch that leaves a grant out says so: "Filesystem grants
    omitted from this launch: …".

  An `evidence:` grant for a folder outside your home looks like this:

  ```toml
  [[grants]]
  tool = "Bash"
  scope = "evidence:/opt/toolchains/**"
  ```

- **Toolchains under your home.** A toolchain installed under your home through a
  manager keeps its data there, so its command being on your `PATH` is not enough:
  rustup's `cargo` and `rustc` read `~/.rustup` and `~/.cargo`, nvm's `node` lives
  in `~/.nvm`, and pyenv's `python` in `~/.pyenv`. Give the tool a standing grant
  for that directory; `~/` in a grant is your home. `cargo` also writes the crates
  it fetches into `~/.cargo`, so that one needs `write:`:

  ```toml
  [[grants]]
  tool = "Bash"
  scope = "evidence:~/.rustup/**"

  [[grants]]
  tool = "Bash"
  scope = "write:~/.cargo/**"
  ```

- **A project inside a git repository.** When the project is a directory inside a
  git repository, the Git tool alone also reaches that repository, read-only with
  its `.git` included, so `git status` works from a subdirectory. This holds when
  that `.git` belongs to you or root and points back at the work tree.
- **Kernel requirement.** Full namespace confinement requires Linux 5.12 or newer
  with `mount_setattr` support for recursive read-only mounts. A refused launch
  names the kernel found and this requirement so the operator can upgrade or
  repair the runtime. On a kernel older than 5.12 the namespace sandbox is not
  used, because read-only paths must cover nested mounts.
- **Without namespaces.** Many distributions restrict unprivileged user namespaces.
  Where they are unavailable and the kernel offers Landlock (ABI 3 or newer), a
  tool is still held to the project, its granted paths and the session's scratch,
  with system directories and those on the daemon's `PATH` read-only.
  - Without namespaces a tool cannot create Unix-domain sockets (a connected stream
    socket pair still works) and cannot use io_uring.
  - On Landlock ABI 6 or newer, signals and abstract sockets are also held to the
    tool.
  - In either case, no namespaces or a kernel older than 5.12, you are told at
    session start, and told what you lose.
- **Read and check commands.** A Bash command that runs unasked because it is
  classed as a read or a check is held more tightly. It also runs under Landlock
  where namespaces hold, which on ABI 3 or newer denies writing files in the
  session's /tmp, the project and granted folders, special files made after
  Resolute checked /tmp included. Without ABI 3 that call relies on a
  bounded check of the session's /tmp alone; `resolute doctor` says which applies.
- **Network egress depends on your kernel, and `resolute doctor` tells you which
  case you are in.**
  - Where an unprivileged network namespace is allowed, every tool runs inside one
    and reaches the network only through a door Resolute holds. That is real
    enforcement.
  - Where the kernel refuses one, which includes Ubuntu 24.04 and later by default,
    Landlock (ABI 4 or newer) lets a tool open TCP connections only to the daemon's
    egress bridge port. Proxy variables send its clients through the bridge, which
    checks each host against `egress_allowlist`.
  - An HTTPS tunnel is checked by the name it is opened to, so a content network
    that serves many sites under one allowed name reaches them all.
  - The bridge checks and pins the address it dials. An allowed name that resolves
    only to a private address still needs separate authorization for that address
    and port. For eligible foreground Bash calls, see
    [Reaching your other machines](#reaching-your-other-machines).
  - WebFetch has its own policy and refuses a name if any of its returned addresses
    are private.
  - On the Landlock path, UDP and connections to another host on the bridge port
    remain outside that network control. Older kernels can lack network
    enforcement entirely.

  The `Network egress` row in Doctor reports what is in force.

### Reaching your other machines

Ask Resolute to run a single foreground Bash command for the destination you
intend. The private-network question covers supported plain HTTP or HTTPS calls,
`nc`, and supported actions using `ssh`, `scp`, `sftp`, `rsync` or Git over SSH.
Background jobs and commands without network confinement cannot use this approval.
Leaving a host and port on the configured egress allowlist remains a separate policy.

Read the question before answering:

- A named destination shows the name and the address and port Resolute will
  actually use.
- A literal address appears once with its port.
- For SSH the question shows the requested alias, the pinned address and port, the
  SSH user when specified, and the command after **Runs**. The command acts with
  that account's permissions on the other machine.

Deny the call if the destination, account or command differs from what you
intended.

**Approve once** covers the current call. **This session** is available for HTTP,
HTTPS and `nc` in the terminal or dashboard. It covers the same host, resolved
address, port and transport in that session for up to eight hours. A changed
address needs a fresh answer. SSH-family calls always need a fresh approval,
and a paired private chat can approve only the current call. Other chats cannot
approve private-network calls.

Resolute limits which names it looks up to prepare the question. It accepts:

- single-label names, names in `/etc/hosts`, and names ending in `.local`, `.lan`,
  `.home.arpa` or `.internal`;
- the `HostName` from an exact `Host` entry in the service account's SSH config. A
  wildcard entry alone does not qualify a name for lookup;
- one label under a configured resolver search domain, including your own tailnet
  suffix when configured as a search domain. The shared ts.net suffix alone grants
  no lookup;
- a host and port explicitly permitted by the effective allowlist.

When a name returns several eligible addresses, Resolute pins one and prefers IPv4.
When lookup is unavailable or fails, use the peer's literal address. A
private-network approval can never reach this machine's own interface addresses,
loopback or protected cloud metadata endpoints.

#### Make your SSH agent available

In your own terminal, start or select your SSH agent and load the keys you intend
to use. Check that `ssh-add -l` lists them. SSH authentication uses the agent.
Resolute does not load private key files for this connection.

For a foreground daemon, start it from the terminal with `SSH_AUTH_SOCK` set.
For a systemd user service, run `systemctl --user import-environment SSH_AUTH_SOCK`
from that terminal. Finish any active work, then restart the Resolute service unit
named by `resolute doctor`.

Resolute tries the first agent that responds with at least one loaded key in
the order below.

1. The service's `SSH_AUTH_SOCK`.
2. `ssh-agent.socket` under the service's `XDG_RUNTIME_DIR`.
3. `gcr/ssh` under that directory.
4. `keyring/ssh` under that directory.

If the service finds no usable agent, check the paths in the refusal and make an
agent with a loaded key available to the service before retrying.

#### Verify the SSH host key

Resolute checks trusted host keys from `~/.ssh/known_hosts`,
`/etc/ssh/ssh_known_hosts` and its own trust store. On first contact with an
unknown key, the remote action stops and Resolute asks separately, "Trust and save
SSH host key". The question shows the host address and port, and marks a changed
key CHANGED.

- Verify the full fingerprint with the machine's operator or through a trusted
  console.
- Use the terminal or an Admin dashboard to save the verified key, then submit and
  approve a fresh call. Saving the key never replays the stopped command.
- Chats offer only **Deny** for host-key questions, including when a key changes.
- If a known key changes, check the reason and the replacement fingerprint
  independently before trusting it from the terminal or Admin dashboard.

Revoked keys remain refused. SSH certificate-authority entries are not followed;
verify the machine's individual host key instead. Saved keys live in
`ssh-known-hosts` under Resolute's home. A saved replacement supersedes older
individual trust entries for that host while preserving revocations. This file
stays on this machine and is excluded from backups. Tools cannot write it; the
operator can remove a saved key by editing it directly.

#### Copying files and Git over SSH

- The scp launcher accepts literal remote paths. Use an explicit path rather than a
  remote glob or tilde expansion.
- SFTP operations stay within the approved path when one is named. An sftp call
  without a path opens an interactive file-transfer session as the approved remote
  account.
- Git questions also show the resolved repository URL. If it changes, approve a
  fresh call.

### Turning the sandbox off

**You can turn the whole thing off**, and it is one key:

```toml
sandbox = false     # tools run directly on the host
```

- The permission system stays active: prompts, the auto-classifier, the
  catastrophic-command detector and tool budgeting all still apply.
- What goes is the isolation: no syscall filter, and no `no-new-privileges` flag on
  tool processes.
- Resolute says so once at the start of a session rather than every turn, and
  `resolute doctor` shows the sandbox rows yellow while it is off.
- Resource ceilings and the wall-time limit are not part of this switch and keep
  applying either way. A tool with the sandbox off is unfiltered, not unbounded.

Turn it back on by removing the line or setting it to `true`.

With the sandbox off, an agent can act as your user, including scheduling
operator commands through `cron`, `at` or `systemd-run`. That work then runs
outside Resolute's tool tree. A terminal check does not authenticate a person:
a process can create a pseudoterminal and pass it. Keep the sandbox on for agents
you do not fully trust.

**Git files of a running sandboxed job.** A sandboxed job's Git automation files,
such as `.git/config` and hooks, are protected during its run by read-only binds
made at launch.

- A process outside that job's sandbox view can replace one of those files while
  the job runs. The binds do not stop your own terminal or editor, or an agent
  running with the sandbox off, from doing so. Avoid those replacements while a
  sandboxed job is live.
- Resolute refuses an approved Bash or Process call in that repository while
  protected jobs are live, even when it would not replace those files. Stop the
  jobs with Process kill in their originating sessions or let them finish, then
  approve the call again.
- Git-tool writes keep the read-only boundary and do not need to wait for this
  reason.

### Disk space limits for tools

**The free-disk reserve.** Bash checks `limits.free_disk_reserve_mb` (1024 MiB by default) and `limits.free_disk_reserve_inodes` (100000 by default) on the project, session scratch and managed-tools/data-root filesystems.

- The reserve is sampled with statvfs every 50 ms, independently of the slower allocation walk, and checked at entry and completion too.
- A breach stops the observed marked process trees, including detached descendants and background jobs, without waiting for Process poll.
- Sampling and termination latency can overshoot; this is not a filesystem quota.
- The per-file file-size limit remains.

**The session allocation budget.** `limits.session_disk_mb` defaults to 0: allocation enforcement is off and the project is not scanned. A positive operator budget samples project growth since the first measured call plus persistent session scratch allocation every 2 s, at entry and completion.

- Hard links count once and symbolic links are not followed.
- Other writers in the same project may be charged to the session.
- The baseline resets on daemon restart.
- An already oversized first baseline (over 250000 entries or the safe depth) stands down once with “project too large to measure; only the free-disk reserve applies”.
- Crossing that cap after a baseline is measured is a budget violation and never disables enforcement.

All disk settings are operator-only.

**Recovery mode.** When the data-root audit log remains above its own reserve, a Bash call below a project/scratch reserve or allocation budget enters recovery mode instead of refusing entry. It identifies the original checked cause and says “this call may only free space”; a measurement failure is not reported as an exhausted byte budget.

- Use `rm` to remove generated files and `ls`/`du` to locate them.
- `rm` runs under the recovery allowance and writes nothing; it needs no exemption.
- The strict literal reader exempts selected read-only commands, including the confined Git read path, only when every literal program is allowed and there is no write redirect. Absolute program spellings are not exempt. A read program redirected to a file is a writer under the recovery allowance.
- Other recovery calls are stopped if free space falls more than 4 MiB or 128 inodes below the session’s held recovery watermark. Repeated calls do not reset that allowance.
- If the data-root audit append is refused, the operator must free data-root space outside the session or adjust that reserve, then resume the same session; in-session rm/read calls cannot run without their audit record.
- The operator can deliberately adjust the byte, inode or allocation setting in user configuration.

**Writes to the data root.** The data root is included when watching managed installs. Tools staging copies, snapshot/cache writes, large event-result blobs, Report history appends, Report scoreboard replacements and Todo list writes reserve their allocation before writing.

- A refused Report or Todo write names the file and leaves what it held as it was.
- Concurrent guarded copies share a per-filesystem reservation counter.
- Session event logs have no fixed size cap. Each append holds a data-root reserve allocation.
- Below the byte or inode reserve, THIS session cannot continue recording. The operator must free data-root space outside this session in their own shell, then resume this session, or deliberately adjust the reserve in user configuration.
- Oversized result bodies that cannot be cached are recorded with an explicit not-stored placeholder.
- No new event record is promised below the filesystem reserve.

**Backups, exports and restores.** An encrypted backup checks the data root's own disk before it writes each chunk and its snapshot record. It stops, with nothing kept, when that disk is below the reserve and the backup is writing to it.

- A backup folder that reports the same free space as the data disk when the backup starts is taken to share that disk. A backup that starts already inside the reserve stops before its first chunk, and one that reaches the reserve stops before the chunk that would cross it.
- Any other folder counts as on the data disk only once that disk has lost space since the backup began. A folder on the data disk that another writer kept from matching at the start can therefore write one chunk, plus whatever other processes free during the run, before it stops.
- A backup to another drive is not held to this reserve. It keeps its own free-space floor on that drive and skips when the drive is too full.
- An export takes its archive's bytes from the same data-disk reserve, wherever the archive is written; an import or a backup restore takes each file's bytes from the reserve of the disk it restores onto, as set before the first file arrives. It stops with the restore marked incomplete when the next file would cross it.

The reserve guards the data disk for backups and every disk for session writes.

### Managed tools and scratch folders

An interrupted managed-tools publication leaves a durable intent and a protected stage.

- The next tool start refuses the mixed store and names both staging and recovery locations.
- The operator must restore or complete bin/python/npm consistently and remove the intent only after verifying them.
- Automatic cleanup never deletes an intent-protected stage, even when moving it to a recovery folder fails.

Bash binds the session’s persistent scratch `tmp` folder as /tmp. Files there survive later Bash calls and are shared with the session’s background jobs. There is no separate scratch hard ceiling; scratch remains subject to the free-disk reserve and any explicitly configured session budget.

Each tool gets a scratch folder under `TMPDIR`, or under /tmp when `TMPDIR` is not
set. When that directory cannot hold one, the tool is refused, naming the directory
and the reason; set `TMPDIR` to a writable directory or make that one writable.

### What is fenced as untrusted

**What is fenced when the model reads it, and what is not.** Content this
session fetched over the network reaches the model wrapped in a marker that says
it is untrusted, and nothing inside it can close that marker and speak as
Resolute.

#### Downloaded files

A file this session downloaded carries that provenance and is fenced when it is
read back. A file counts as downloaded when this session wrote it:

- with `curl -o` or with `wget`;
- by redirecting a fetcher into it;
- by any command segment that names a URL or runs a program that fetches (`scp`,
  `rsync`, `nc`, `git clone`, `git pull` and the like). Every file name in that
  segment is then taken as downloaded.

A `Retrieve` of an earlier result brings it back fenced the way its first delivery
was, by the origin of the call that produced it.

- A file that a successful Bash command writes while reading a downloaded file,
  where the command names both, as a `cp`, an `mv` or a redirect does, carries the
  same provenance. So does the target of a Convert of a downloaded file. This holds
  when the session is resumed too.
- A file sent on a chat platform and kept is fenced by the path it was kept at and,
  when the data root is reached through a link, by its real path as well.
- Download detection also recognizes supported literal `env -S`/`--split-string` forms, including a fetcher and its output option in the split string, and sudo `-R`/`--chroot` value options. This is not evaluation of every env split-string expansion.
- Every file inside a folder a `git clone` made is downloaded.
- Recognized `git submodule add` destinations and explicitly named `git submodule update` folders carry the same marking. An unnamed update does not discover every configured submodule path.
- A `git pull` or `git fetch` does not mark the project's own files.
- Supported aria2c downloads without `-o` use the URL basename and `-d`/`--dir` destination, or a file named index.html when the URL has no basename.
- Supported sudo `-h HOST` and strace `-p PID`/`--attach=PID` options keep recognition of the command that follows. A help-only sudo or attach-only strace call does not create a download.

A download is kept where it landed: a `cd`,
`pushd` or `popd` earlier in the command or the job, `env -C`, `sudo -D` and supported repeated `git -C` options are followed. Git `--git-dir` or `--work-tree` makes the download location unknown. Ordinary write-permission checks still apply.
- When the folder cannot be known, the file is fenced by its name wherever it is read: a `$`, a backquote or the word `CDPATH` anywhere in the command makes every `cd`, `pushd` and `popd` in it lose its folder, and while a `CDPATH` the tools inherit or profile detection finds is in force, every `cd` and `pushd` does.
- A path that climbs with `..` after entering a folder can pass through a link physically. Supported forms conservatively keep the remaining name as a download in any folder instead of trusting only the lexically collapsed path.

#### Reading a folder that holds a download

- A read that names a folder, a recursive search that names none (`rg pattern`, `grep -r pattern`, `ls -R`) and an unquoted glob (`cat docs/*.html`) are reads of that folder.
- Quoting only the folder leaves a bare glob active: `cat "op docs"/*.html` reads that folder. A wholly quoted pattern such as `cat "op docs/*.html"` is read as written.
- An input redirect is not a search operand: `grep -r token < patterns.txt` still searches the current folder.
- The folder is looked into before the call and after it, so a command that reads a download and then removes it is still fenced, and the answer is kept in the log for a resumed session.
- A recursive read submitted through Process to a recognized shell job, or a job tracked as reading shell input, also walks the read folders from the job's known candidate folders, including recognized folder changes in earlier submissions and the current one. A positive recorded walk marks the job's later output untrusted, live and on replay. An older log without that answer does not gain this job marking on replay. A job not tracked as a shell or shell-input reader is not walked at all.
- While a download with a lost location is held, a recognized relative read from a lost folder is treated conservatively as finding it, in Bash and tracked job submissions. Absolute reads keep their path checks; unknown folders are not completely searched.
- When CDPATH is in force for a Bash or Process result, the log records whether tools followed it, including a false answer, for replay.

#### Output whose source the call does not show

Output whose source the call does not show is fenced the same way:

- what a Notebook execute returns;
- a Bash command that runs an interpreter on code given inline (`python3 -c`,
  `node -e`, `perl -e` and the like) or read from its input;
- a program that prints what it fetches, such as `gh`, `http`, `xh`, `lynx`, `w3m`,
  `links`, `elinks`, `aria2c`, `dig`, `host` or `nslookup`;
- `npm view`, `npm info`, `pip download` and the like;
- a command whose words cannot be read.

Running a script file, as in `python3 build.py`, is ordinary tool output.

#### Background jobs

A background job's output is fenced from the point a line of that kind is typed into
its shell with Process, with lines continued by a trailing backslash read joined,
and from the point an interpreter job is sent code. This holds when the session is
resumed too.

**What counts as a shell job.** A job counts as a shell when its program is a POSIX shell (`bash`, `sh`, `dash`, `zsh`, `ksh` and the like), after setup such as `cd`,
started with recognized short option letters `i l s e x v u n f` or long options `--norc`, `--noprofile`, `--login`,
`--posix`, `--noediting`, `--interactive`, `--no-config` or `--private`, with no `-c` code or script operand.

- A short option cluster containing `s` permits following input arguments; a lone `-` is also accepted.
- Unknown options do not acquire this exact shell-input classification.
- Recognized shell names include `lksh`, `rksh`, `pdksh`, `loksh` and `sash`, plus supported numeric version suffixes and `-static` spellings.

**Jobs fenced from their first line.** A PowerShell job,
a job whose program runs what it is sent (`cat | bash`, `bash script.sh`, `ssh host`) and one whose command cannot
be read are fenced from their first submitted line. Every line sent to them meets the checks a Bash command
meets and the operator's command hook.

**Jobs that may run their input.** Submitted-input checks and output provenance treat a background job as possibly running its input unless every parsed command begins with a recognized bare plain-input program (`cat`, `tac`, `tee`,
`grep`, `egrep`, `fgrep`, `head`, `tail`, `wc`, `uniq`, `cut`, `tr`, `od`, `xxd`, `hexdump`, `base64`, `nl`,
`fold`, `column` or `sleep`) and has no detected substitution or input-running program.

- A path such as `./cat`, an assignment or a wrapper does not receive this exemption. Unreadable launch text does not get this exemption.
- For these possible input runners, the operator's command hook sees each submitted line and, when there are multiple lines, their joined text too.
- Without filesystem confinement, submitted input also reaches the checks for outside paths, untrusted program execution and unresolved operands.
- For a job outside that exemption and the exact shell-input reader sets, output is fenced from its first accepted submission. This conservative default does not make every job a shell-folder walker or establish complete execution recognition.

**What a shell job remembers.** Each line sent to a shell job is judged with what the job's earlier lines
did to its shell (a `cd`, an alias, a function).

- This memory keeps at most 64 selected state-changing lines, each at most 4096 bytes. Dropping an older selected line or one too long to keep makes the folder unknown.
- Recognized command prefixes such as `time` and `!` do not hide a `cd` from this memory.
- A recognized call in a later submission to a function or alias a kept line defined also makes the remembered folder unknown, as does unreadable or replayed history.
- Once lost, that remembered state stays unknown for the job.
- Jobs outside the known plain-input list retain this state conservatively too, except for launches consisting only of bare non-shell interpreter names. `./python` or an assignment before `python` does not receive that exception.
- An unisolated job of a bare interpreter is asked about every line instead (see Process).

This is bounded recognition of shell state, not complete execution of functions or aliases.

#### Copies, moves and links of a download

Supported copies, moves and links carry a downloaded source's provenance to the destination, live and on
replay: `cp`, `mv`, `ln` and `link`, including `cp -l` and `cp -s`. This applies to successful Bash calls
and accepted Process submissions to jobs tracked as shell or shell-input readers. The submitted joined
text and individual lines use the job's candidate folders and recognized folder changes. Detected output
paths of a line that read a download carry its provenance too.

- Recognized destination-folder forms include separate, attached and clustered `-t`, `--target-directory`
  and supported abbreviations, a trailing slash and multiple sources.
- A two-operand destination without a trailing slash is considered both as a filename and as a possible
  folder containing the source basename. `-T`/`--no-target-directory` suppresses that extra folder candidate.
- A one-operand `ln` places the link at the source basename in the current folder.
- A symbolic `ln` source is read relative to the link's folder, except with recognized `-r`/`--relative`,
  when it is read from the command's folder.
- Other files under the destination folder are not thereby all marked downloaded.

Jobs outside the tracked reader sets and copy or link forms the text reader cannot recognize remain outside
this propagation; it is not complete filesystem or shell interpretation.

#### What is read as trusted

Every other file is read as trusted, including one that existed
before the session started, and including one an earlier session or another tool
downloaded and left on disk, unless a child inherits it from the sessions that spawned it. That is not a statement that those files were
checked and found safe: it is that the runtime cannot see where their bytes came
from, and trusted here means unknown. A file you did not write yourself is worth
reading before you point the agent at it.

#### Other content in the marker

The same marker wraps:

- what an MCP server or a plugin's tool returns;
- what a sub-agent reports;
- what a skill's own hook prints as the skill loads;
- the words of a task another agent assigned.

That last one is still the work to do, but it carries that agent's authority and
not yours. A path or address it names is put to you before a tool acts on it,
whether the tool reads or writes, even under a standing grant. A place the same
agent mentions in a later message is treated the same way. What your own configured
hooks inject, and a task you assign yourself, reach the model as your words.

When a session's tool use on a file wakes an agent through a declared file trigger,
the file's name in the wake reaches that agent fenced, because the session chose it,
and the wake is held like a task another agent assigned. A file trigger sent without
a source session is not.

Host indicators from untrusted text also retain a Unicode-lowercased, decoded-punycode spelling, so supported Unicode and punycode labels match each other in later commands and in addresses the operator supplied. Invalid or overlong encoded labels retain their written form. This is host-indicator matching, not a guarantee that every Unicode spelling or URL is equivalent.

### Limits of the Bash text checks

**The Bash checks are filters, not containment**, and that is true of both of them.
- **Write targets.** A command whose write target is visible in the command text is refused when it points outside the project, and named in the prompt when it points inside. A command that hides its target behind a variable, an `eval` or a script can write anywhere your account can.
- **Network destinations.** With an explicitly configured egress allowlist, the network text check judges recognized `curl`, `wget`, `nc`, `ncat`, `netcat`, `ssh`, `scp`, `sftp`, `rsync`, `ftp` and `telnet` commands throughout the line, including recognized command and process substitutions and backticks. It checks the supported destination operands and options even beside an allowed URL.
- It also judges the destination other programs name in their own words: `aria2c` and `wget2` URLs; `http`, `https`, `xh` and `xhs` targets; `socat` TCP, UDP and OPENSSL addresses (a SOCKS or PROXY address is refused as unreadable); `openssl s_client -connect` and `-proxy`; `dig` or `drill` `@server`; `git` `clone`, `fetch`, `pull`, `push`, `ls-remote`, `archive` and `submodule` URL or `host:path` remotes and `-c` proxy settings; `gh --hostname`; `pip` and `uv` index options; `npm`, `pnpm`, `yarn` and `npx` `--registry`; and a bash `/dev/tcp/host/port` or `/dev/udp/host/port` path.
- Where such a program names no destination, as in `git pull` from a configured remote or `pip install` from the default index, the text check does not judge it.
- A remote command after an `ssh` destination is not read as a local network-tool invocation. Explicit URL tokens in the text and a substitution the local shell runs can still be checked.
- The check has a 256-piece discovery bound and does not interpret every shell form or network program: a Python socket can pass this text filter.
- Supported attached `env -S` strings expose their command to this check; the spaced form can still miss a proxy inside its string.
- For a program named by a path or variable, recognized addresses beside it are judged by their own transport scheme, including supported option assignments such as `--callback=https://host/` and composite schemes such as `git+https://host/`. Plain local `file:///` and `sqlite:///` paths do not count as destinations solely because they contain `://`; expansions or ambiguous address text still refuse. A word with a path or expansion before its scheme remains unreadable.
- This is scoped parsing: scheme-less hidden-program destinations and some command-substitution forms retain gaps, and it does not interpret arbitrary application behavior.
- The network-refusal section below describes the supported destinations and the operator's repair. These text checks do not provide network containment.
- **The classifier model.** A literal in a command can steer the classifier model's read, because the model is shown the command text with its quoted data. A model read is honored only with the filesystem held inside the read-only Evidence boundary, after every deterministic stop (the catastrophic-command stop and these Bash text checks); where that boundary is not available, the operator is asked.

### Credentials in commands

A recognized credential in any Bash command is refused before its text reaches
child process arguments. This includes local commands and background jobs.
Use an operator-approved private credential file that the program reads instead
of a literal credential in command text.

- **A credential given as a file is not refused:** a value naming an existing file,
  or a name ending in `_file` or `-file` with a path starting `/`, `./`, `../` or
  `~/`.
- Credential patterns start at a word boundary and need a token's real shape.
- A name/value pair counts when the name ends in a credential word (password,
  passwd, passphrase, secret, api_key, token, credential, authorization,
  private_key, access_key or key), on its own or followed by a known environment
  qualifier such as a version, `prod`, `staging`, `enterprise`, `value` or `hash`,
  whether the name is written with separators or in camelCase. A quoted key is read
  too.
- A word that merely begins with a credential word, such as
  `api_key_rotation_days`, is not refused, and neither is `task-tracking-application/`.
- For a remaining false positive, add the exact matched text to `[redaction] allow`.

## Hooks

A hook is a command that runs when an event happens in your session. It is not a
tool and not a skill: the agent cannot call one, cannot edit one, and cannot
switch one off.

A hook is yours. **It runs as you, with your access, outside the sandbox a tool
process runs in**, so what you put in `command` is what you are trusting.

Keep hook scripts out of your projects:

- A script that a hook or a stdio server runs from inside a project folder can be rewritten by an agent working there. So can the folder it starts in.
- Doctor's Configured server confinement row names each one it finds in a project listed on the Projects page.
- A session started in a project says so for each hook whose script or start folder is inside it.
- Keep those scripts and start folders outside every project.

```toml
[hooks.custom]
notify = { event = "session_end", command = "/usr/local/bin/notify.sh", scope = "project" }
```

`scope` is `global` or `project` in `[hooks.custom]`. The scopes `skill` and `agent` are for the hooks a skill or an agent declares in its own manifest:

- A hook in `[hooks.custom]` with scope `skill` or `agent` has no skill or agent to belong to, so it is not loaded. `resolute hooks list`, `resolute config check` and the session's opening notices say so.
- On an event that guards, a session refuses to start while such a hook is there, as for any guard that does not load, because it would leave the calls it was written to guard unguarded.

### Built-in hook switches

`hooks.builtin.<name>` stores a Boolean switch for a named built-in hook; replace <name> with its key.

- It accepts true or false. It has no declared default.
- An omitted switch uses the built-in hook declaration: community-requested hooks default off, and the other categories default on. The skill_loaded switch defaults on.
- This build reads only the skill_loaded switch. The other built-in switches do not change their firing sites.
- Only you may set it; a project cannot.

Both `resolute hooks on <key>` and `resolute hooks off <key>` refuse a built-in switch its firing site does not read. The refusal leaves the configuration unchanged, so a switch that would do nothing is not written.

### What hooks run with

**Environment.** A hook starts with a cleared environment.

- It receives from Resolute's environment only what any program a tool runs receives (see "What a tool's environment holds"): the fixed set of non-secret variables and the names listed in `environment` under `[tools]`.
- Credentials exported under other names do not reach it.
- Its PATH leaves out relative folders and every folder inside the project it works in, such as an activated `.venv/bin`, because a tool can write there. Name a hook kept in the project by its path.
- When the project is your home folder, or a folder that holds it, only the relative folders are left out.

**Working directory.** Lifecycle hooks run with the operator's access, outside tool confinement. Their working directory defaults to `/`, not the session project.

- Set `hooks.working_directory` to an existing absolute trusted folder in your own configuration only when the hook requires it. Relative commands and script arguments then resolve there.
- Use absolute paths for installed hook code.
- Choosing a project directory explicitly lets launchers such as npx load that project's code with your access.

**Python.** Hooks receive `PYTHONSAFEPATH=1` only when their effective canonical working directory lies inside the session project. Python then omits the script or working directory from its import path. Installed scripts keep their sibling imports when run outside the project.

**Node.** Hooks turn off Node's global module lookup by default. At each hook start or restart, an operator-authorized `NODE_PATH` can name existing absolute module directories outside the session project, agent scratch and paths writable through a current grant. Entries are kept with aliases resolved; entries inside or containing any of those writable roots, relative or missing entries, and entries whose resolved names are not UTF-8 are removed. A read-only grant does not make a directory writable. Inherited PATH and HOME lookup routes must not follow links through the project. Global lookup is turned on only when a kept `NODE_PATH` entry remains and `HOME` names an existing absolute directory whose path does not enter the project and neither enters nor contains agent scratch or paths writable through a current grant; its `.node_modules` and `.node_libraries` folders, with aliases resolved, must also neither enter nor contain the project, agent scratch or paths writable through a current grant. Other declared `NODE_OPTIONS` are kept, and an explicit `--no-global-search-paths` still turns these paths off. While global lookup stays off, the `--no-global-search-paths` guard requires Node 16.10 or newer; if `NODE_OPTIONS` then prevents startup, upgrade the configured Node runtime.

### The hook command

A hook runs as the words of its `command`, read as a shell reads words but with no shell:

- A path with a space in it is quoted (`command = "'/opt/audit tools/hook' --strict"`).
- `|`, `;`, `>` and `$NAME` reach the program as written.
- A command that opens a quote and does not close it is not loaded, and the reason is said.

**A credential in the command.** A configured hook command containing a recognized credential is not loaded, because its words would be public process arguments.

- The refusal names the hook without printing the credential.
- Remove that value from the command and use an approved private credential file.
- A hook declared at a guarding position still prevents session startup when it cannot be loaded.

**How the check tells a credential from a reference to one.** The argv check distinguishes generic credential assignments from credential-file references.

- A value naming an existing file is allowed.
- A `_FILE` or `-file` assignment whose value is an explicit `/`, `./`, `../` or `~/` path is also allowed.
- A credential name counts whether it is written with separators or in camelCase, and whether it carries a known environment qualifier such as `_prod`, `_v2` or `_value`.
- A word that only begins with a credential word is not refused.
- Configured secret values and literal credentials remain refused.
- This exception applies to public process arguments, not to general log redaction or outbound request checks.
- For a credential-pattern false positive, the operator can add the exact matched text to `[redaction] allow`.

### How a hook answers

The hook is one long-lived process, not one per fire. Resolute writes it a
single JSON line per event on stdin and reads one back on stdout:

```json
{"response": "allow"}
{"response": "block", "reason": "out of scope for this project"}
{"response": "inject", "fragment": "Remember the release is Friday."}
{"response": "ask", "question": "Is this change signed off?"}
{"response": "modify", "args": {"path": "drafts/notes.md"}}
{"response": "modify", "message": "Answer in two sentences."}
```

- **`block`** stops the action and tells you which hook and why.
- **`inject`** puts a message where the model will read it. It requires text in `fragment`; a missing fragment is refused with the required reply shape.
- **`ask`** puts the question to you and waits at `pre_tool_call`. At any other position that can stop what it is about, an `ask` stops it as `block` does, with the question as the reason.
- **`modify`** changes what happens next. At `pre_tool_call` its `args` replace the call's arguments of the same name. At `pre_user_msg` its `message` replaces what was typed. Anywhere else `modify` is taken as `allow`, and Resolute says so once.

Injected messages are recorded with `from: hook` in the session log. An injected message longer than 12,000 characters is cut there and says so; `limits.hook_inject_chars` sets the length.

**Rewrites.** A rewritten call is the one recorded and the one that meets the permission checks, so a hook cannot move a call past a grant. The hook sees secrets redacted.

- At `pre_tool_call`, a rewritten argument value that still carries a redaction marker leaves the original value unchanged.
- This protection does not apply to a `modify` answer's `message`. The returned message replaces what was typed, including any markers it contains.

**Order.** Hooks at `pre_tool_call` run in name order, and each sees the arguments after earlier rewrites.

- If a hook changes an argument after an earlier hook successfully answered `allow`, `ask`, or `block`, the call is blocked.
- Name rewriting hooks so they run before judging hooks.
- The hooks run in one pass; earlier judgments are not repeated.

### Hook failures and the session log

Every fire is in the session log as a `hook_fired` event, so `resolute log <id>`
shows what your hooks decided.

- A hook that answered carries its answer.
- A hook that timed out, closed its output, could not be started or answered something other than one of the five responses carries `failed` and the reason. A hook that allowed on purpose therefore reads differently from one that never replied.
- A guarding hook that stopped what it guards also carries `stopped: true`. A page watching the session then says it was stopped, rather than that it did not object.
- Failure notices and their logged reasons redact configured secrets. Diagnostics can include a bounded excerpt of an unreadable answer or the last nonempty line from the hook's stderr.

**Restarts.** A hook that crashes is restarted with backoff, and after three failed restarts it is marked dead for that session.

- When a later position reaches hook dispatch, a hook given up on is recorded as `hook_fired` with response `not_run`. At a guarding position without `fail_open`, it is recorded as `failed` with `stopped: true` instead.
- The exception is `on_notification` and `on_file_changed`: when all hooks listening there have been given up on, that position skips dispatch and writes no `not_run` record.
- A hook that keeps running but answers nothing readable is given up on the same way, once it has done so one time more in a row than `plugin_restart.max_retries` allows.
- Restart backoff does not pause the turn. A position reached during the wait records `failed`, with a reason saying the hook was not run. The hook starts again at its first fire after the wait.

**A hook that does not crash but stops answering costs you the same and no more.** By default Resolute waits ten seconds for a reply; `limits.hook_timeout_secs` bounds sending the event and receiving its reply. If that exchange times out, Resolute treats it as a failure, stops the hook and schedules its restart under the same backoff.

**A hook that guards something fails closed.** The guarding positions are `pre_user_msg`, `pre_context_assembly`, `pre_model_turn`, `pre_tool_call`, `pre_bash_command`, `pre_stub_retrieval`, `pre_subagent_spawn` and `pre_tool_result`.

- At these positions, a hook that does not answer, for any of the reasons above or because it was given up on for the session, stops what it guards. The notice names the hook and the reason.
- A guard you would rather lose than be stopped by takes `fail_open = true` in its entry. When it fails, it is skipped and the action goes ahead.
- At every other position, a hook that does not answer objects to nothing, and the session goes on without it.

```toml
[hooks.custom.audit]
event = "pre_tool_call"
command = "/usr/local/bin/audit-hook"
fail_open = true
```

### Hook events

**Which events fire.** `resolute hooks list` shows what you have configured. A
hook is called at these positions:

| Event | When |
|---|---|
| `session_start` | the session exists and no turn has run |
| `pre_user_msg` | your message, before it is processed. Can block it |
| `pre_context_assembly` | before the context for a turn is assembled and pruned. Can block the turn |
| `pre_context_pruned` | after pruning is decided and before it is applied. Block here to exempt the spans |
| `post_context_compaction` | after a span is summarized. `inject` a note about what went |
| `pre_tool_definition` | as the turn's tool surface is built, and again within the turn whenever the surface changes |
| `pre_model_turn` | before each request goes to the model, once per fallback attempt. Can block it |
| `pre_tool_call` | before a tool runs. Can block, ask, or let it through |
| `pre_bash_command` | a shell command, before it runs: a Bash call's command, each line typed into a shell job (`"via": "process_submit"`) and a container exec's command (`"via": "orchestrate_exec"`). Can block it |
| `pre_stub_retrieval` | a Retrieve call, before the staleness verdict. Can refuse it |
| `pre_subagent_spawn` | before a child session is created, by Spawn or by a skill. Can refuse it |
| `post_subagent_return` | when a child reports back, blocking or async |
| `pre_tool_result` | before a tool result is recorded, with `tool`, `success`, and `size`. Can withhold it; the payload does not contain the output |
| `post_tool_result` | after the result is recorded, success or failure |
| `post_model_turn` | on what the model said |
| `on_failure` | after a tool call fails. `inject` a diagnostic here |
| `pre_session_complete` | the model stopped calling tools. Block to send it back to work |
| `on_config_change` | after `/model-config`, `/web-config`, `/rebel-config` or `/plugin-config` writes |
| `skill_loaded` | as a skill's full instructions load |
| `hook_start` | a hook's process was started or restarted |
| `post_hook` | after any fire at any position but `hook_start` and its own, with what each hook answered |
| `on_usage_milestone` | a tool crosses a percentage of its session budget that a hook asked for |
| `on_notification` | a tool is waiting for your answer, or a turn is complete. `type` says which |
| `on_file_changed` | before a turn, with the project files created, changed or deleted since the last turn ended |
| `session_end` | the session is closing |

**Session events.** `session_start`, `session_end` and `on_file_changed` belong to a session you or an agent drive.

- A sub-agent's session fires none of the three.
- A daemon or automation session withdrawn while it was still queued never started, so it fires neither `session_start` nor `session_end`.
- `on_file_changed` does not fire before a session's first turn, since nothing has ended to compare against.

**A hook's own processes.** A hook's processes are a tree of their own: anything it leaves running in the background is stopped when the hook ends. A `session_end` hook still runs while the daemon shuts down. One that hangs delays the shutdown by up to its own timeout (`limits.hook_timeout_secs`, ten seconds unless set) before it is stopped.

**`pre_model_turn` and repeats.** A retry or a fallback sends the same turn to a model again, so `pre_model_turn` fires again for it. Its payload carries `turn`, `attempt` and `fallback`. The same `turn` with a higher `attempt` or `fallback` is a repeat of a request that already went out once. A hook that does something outside Resolute can use them to do it once.

**`pre_tool_result`** is the one that can stop output reaching the log at all. The log is append-only, so a secret written into it cannot be taken back. `post_tool_result` runs after the record and can only add to the conversation.

- The `pre_tool_result` payload's `size` is the number of fields in the result, not its byte length.
- The hook does not receive the result body or error text.

**`pre_session_complete`** can send the agent back to work. A `block` sends its reason to the model and asks it to continue.

- After three consecutive held replies that run nothing, the turn stops and records a held-back failure.
- It also stops when your next input is waiting.
- The hook's objection still holds; tell the agent what to do next.

**`hook_start` and `post_hook`** are about the hook system itself, and neither can stop anything. Neither fires about the other or about itself.

- `post_hook` runs only after at least one live hook was dispatched at another position.
- A `post_hook` listener alone does not receive every session position; a position with only hooks given up on does not trigger it.

**`on_notification`** is where a notification goes out: a hook there is how you get a desktop alert or a message when Resolute needs you. Its payload carries `type` (`permission_request` or `turn_complete`) and a `message`, so one hook can pick the kinds it cares about.

**`on_file_changed`** looks at the project only when a hook listens there.

- It compares the files at the end of one turn with the files at the start of the next, so what the session's own tools wrote is never reported.
- Each list names up to 200 paths, and `counts` gives the full numbers. `.git` is not looked at.
- A project too large to look over whole, or with a directory that cannot be read, says `incomplete` and reports only files changed in place.

**The two that do not fire, and why.** Twenty-seven hook positions are declared.
A hook configured on one of these two is refused: the configuration does not
load and no session starts. `resolute hooks list` names both as not wired:

| Event | Why not |
|---|---|
| `on_cwd_changed` | a session's working directory is fixed before its first turn and never changes, so there is nothing to fire on |
| `post_memory_compaction` | memory is not compacted in this release |

`on_usage_milestone` fires, and you say when: a hook on it declares the ladder it
wants as percentages of a tool's session budget.

```toml
[hooks.custom.budget_watch]
event = "on_usage_milestone"
command = "/usr/local/bin/budget-watch"
milestones = [50, 80]
```

Resolute declares no ladder of its own. A milestone worth knowing about is yours
to name.

## Agents and teams

An agent is a named, persistent worker with its own memory, budget and identity.

Sessions you start yourself have no cost limit, including their spawned children. Named agents have daily and monthly cost budgets, shared across their sessions and children, and chat answered by the install's own agent has its own caps (`platforms.chat_daily_cost_limit` and `platforms.chat_monthly_cost_limit`). There is no session cost setting.

**Spend survives an uninstall.** Uninstalling an agent keeps its spend under its name, including unreported turns and current billing periods.

- Reinstalling that name restores only the daily and monthly counters, billing-period keys and unreported-turn counters. Service state and permissions start fresh.
- The three spending override fields are never restored. An override is the owner's permission, so the owner must deliberately grant a new override after reinstalling.
- Retained counters live in the private `agent-spend` folder under the data root, outside agent installation folders.
- If retained spend cannot be read, preserve the named record and repair its contents or permissions before retrying the installation or wake. Do not delete it to reset a budget.

#### Tool limits

An agent's `[runtime] allowed_tools` follows the session rule:

- An absent key adds no tool restriction.
- An explicit `allowed_tools = []` permits no tools.
- A nonempty list permits only its named tools, and `disallowed_tools` still wins.
- The approval record distinguishes no tools from unrestricted tools. Changing an empty list to an absent key or to a nonempty list widens access and requires approval again.

If a tool is refused by an agent's tool list, only the operator may change the policy:

1. Review the agent package's `resolute.toml`, and edit `[runtime] allowed_tools` or `disallowed_tools` deliberately.
2. Install the updated package with `resolute agent install <path>`, and approve the wider permissions if asked.
3. Run `resolute agent update <name>` to load the new version.
4. Start a new agent session to use the updated policy. Existing session restrictions continue to hold.

#### Protected folders inside a project

A session whose project folder holds Resolute's data folder or a protected folder, such as a session run in your home folder with `sandbox = false`, has its file tools checked for protected data inside the project as well. Read, Grep, Glob and Tree refuse the project folder itself, and any folder or file in it that holds `.resolute`, `.ssh` or another credential place, without asking. Start the session in a narrower project folder to search the whole tree.

#### Message queue and wake pacing

`agent_runtime.max_message_queue` limits queued messages for an agent; adding a message at capacity displaces the oldest. It is a whole number. It defaults to 100. It accepts 1 or more. The schema sets no upper bound. Only you may set it; a project cannot.

`agent_runtime.message_expiry_days` sets how many days an undelivered queued message is retained before expiry. It is a whole number. It defaults to 7 days. It accepts 1 or more. The schema sets no upper bound. Only you may set it; a project cannot.

`governance.wake_rate` sets the recent-wake threshold at which an agent starts pacing ordinary wakes. It is a whole number. It defaults to 30 wakes in the last minute. It accepts 0 or more. The schema sets no upper bound. Zero paces every ordinary wake by one minute; urgent agent messages bypass pacing. Only you may set it; a project cannot.

#### Chat approvals and sessions

`platforms.allow_permission_prompts` allows platform sessions to offer permission prompts for write-class tools. It accepts true or false. It defaults to false. False refuses write-class tools on platform sessions; true still requires the applicable permission decision. True covers every verified private chat, the paired one included. Only you may set it; a project cannot.

`platforms.owner_chat_approvals` lets the operator's paired private chat approve the agent's actions: the agent asks there before each action, and the paired account approves it once or denies it. It accepts true or false. It defaults to true.

- It decides only while `platforms.allow_permission_prompts` is false. With that true, every verified private chat approves, the paired one included.
- False leaves the paired chat to memory and identity saves.
- Group chats and unpaired chats never approve through it.
- Each chat message reads it, so a change needs no restart.
- Only you may set it; a project cannot.

`platforms.session_resume_timeout_hours` sets the inactivity age at which a platform conversation starts a new session instead of resuming its binding. It is a whole number. It defaults to 72 hours. It accepts 1 or more. The schema sets no upper bound. The cutoff includes sessions exactly that old; a session already ended is not resumed. Only you may set it; a project cannot.

#### How a chat reaches its session

Each chat conversation keeps its own session.

- **An open session takes the next message.** While that session is open in the daemon (on the page, or busy with a turn), the next message from the chat goes into it as a turn that is not yours, and its answer goes back to the chat. The chat waits for the end of the turn, up to 30 minutes, and is told if the session never took the message.
- **Only a session under the chat's rules runs it.** A session runs a chat's message only when it already runs under that chat's rules and holds none of your own state. A session you sent to the chat and keep open on the page, or one with Rebel Mode on or permissions granted for this session, does not. It answers the chat that its message was not run there, why, and what you can do: close it on the page so the next message carries it on under the chat's rules, turn Rebel Mode off, revoke the grants, or send `/new`. No other session is opened for it.
- **Rebel Mode** cannot be turned on while a chat's message is running in a session.
- **A new session says why.** Whenever a chat message starts a new session in place of its conversation's (the session ended, its folder or record is gone, or it went past `platforms.session_resume_timeout_hours`), the reply begins `Started a new conversation:` with the reason. The daemon log says the same.
- **`/new` starts fresh.** Sending `/new` in the chat (on Telegram also `/new@` with this install's bot name) ends the conversation's tie to its session and is answered in the chat. The next message starts a new session. `/new` is not passed to the model. While chat is paused or Resolute is locked down, it is answered as any other message is then, and changes nothing.

#### What a chat sees while the agent works

- On Telegram and Discord, the chat shows the bot typing until the answer, a refusal, a question or a failure is sent. Slack has no typing for bots.
- After 2 minutes the chat is told once that the agent is still working. After 10 minutes it is told that the message has been running that long, on Telegram and Discord with a pointer to `/status`.
- A message sent while another from the same chat is being worked on is answered after it, and the first one to wait is told so once.
- On Telegram and Discord, sending `/status` (on Telegram also `/status@` with the bot name) is answered at once, even in the middle of a turn. The answer says whether the bot is connected, whether the model service can be reached, and whether a message from that chat is being worked on and for how long, or how many wait.
- Slack keeps `/status` for itself, so it never reaches the bot in a Slack chat.
- `/status` is answered at most once every 5 seconds in a chat, and only to people allowed to send messages there. While chat is paused or Resolute is locked down, it gets the answer every message gets then.

#### A turn that makes no progress

A turn that makes no progress for 30 minutes is ended, in a chat, on the dashboard and in the terminal alike. No progress means no new text or tool arguments from the model, no tool result and no progress from an MCP server in that time.

- Work it already did stays in the session, and a job running in the background keeps running. A chat is told that its next message starts a fresh turn.
- The clock pauses while you are answering a question the agent asked you at the terminal or on the dashboard.
- A long command is not cut while it works. One that cannot move to the background moves there anyway before the turn would end, and a wait on background work returns "still running" in time, which counts as progress.
- An MCP call with a longer `timeout_sec` that reports nothing for 30 minutes is ended with its turn.
- In a chat, a permission question waits 10 minutes unless `limits.question_timeout_minutes` sets another time, and at most until the turn's own 30 minutes run out. Then nothing runs and the chat is told.
- A question the agent asks with AskUser in a chat is sent to the chat as its answer, and the asker's next message answers it. `/new` drops it.
- A message that was being worked on when the daemon stopped is not run again. The chat is told it was cut off and can send it again.

#### Bot connections

- When a bot connects, or connects again after it could not reach its platform, it sends `Back online` once to each private chat on `platforms.allowed_chat_ids`, never to a group. It does so at most once in 10 minutes for each platform and agent, across daemon restarts.
- While the agent is paused or Resolute is locked down it says nothing, and says it once that ends.
- The connection's state, and what it is waiting for, shows in `resolute agent status` and `resolute doctor`.

A connector that cannot go on recovers by itself where it can:

- A Telegram update record that cannot be read is tried again every 15 seconds.
- A Slack connection that goes quiet is pinged after 15 seconds and opened again after 30.
- Slack with Socket Mode switched off keeps trying, waiting longer each time up to 15 minutes, and connects once it is on, with no restart.
- A Discord gateway that stops acknowledging heartbeats is resumed.

#### Chat platform settings

`platforms.allowed_chat_ids` lists the conversation identifiers allowed to reach agents across the configured platforms. It is a list of strings. It has no declared default. Omitted or empty connects no bot, except while a chat pairing is waiting (up to 10 minutes). The daemon reads the platform tokens when it starts. A bot that is already connected reads this list again for each message it receives, so adding or removing an id takes effect at its next message; a bot that was not connected, for example because the list was empty, connects at the next daemon restart. The page asks for a restart when you save either way. Use the platform conversation identifier, including guild or workspace where applicable. Only you may set it; a project cannot.

`platforms.telegram.token` supplies the bot credential used for Telegram API requests. It is a string. It has no declared default. Use a secrets reference; a missing credential prevents that bot from connecting. Only you may set it; a project cannot.

`platforms.telegram.api_base_url` sets the Telegram API endpoint used by the connector. It is a string. It defaults to https://api.telegram.org. Use an HTTP or HTTPS endpoint supported by the connector. Only you may set it; a project cannot.

`platforms.telegram.webhook_url` supplies the public HTTPS base address to which the daemon appends its generated receiver path. It is a string. It has no declared default. Webhook mode requires it. An explicit public port must be 443, 80, 88 or 8443. Only you may set it; a project cannot.

`platforms.telegram.webhook_port` sets the local port on which the webhook receiver listens. It is a whole number. It has no declared default. Webhook mode requires it. The schema accepts 1 or more, but the receiver requires a port from 1 through 65535. Only you may set it; a project cannot.

`platforms.telegram.webhook_bind` sets the local IP address on which the webhook receiver listens. It is a string. It defaults to 127.0.0.1. Dashboard settings require an IP address without a port. Only you may set it; a project cannot.

`platforms.telegram.webhook_secret` sets the secret checked against the Telegram webhook secret header. It is a string. It has no declared default. Use 1 through 256 ASCII letters, digits, underscores or hyphens. Omitted or blank uses a generated secret retained under platforms/telegram-webhook-secret in the data root. That generated secret stays on this machine: export and backup leave it out, and a daemon restored or imported elsewhere generates a new one. Only you may set it; a project cannot.

`platforms.discord.token` supplies the bot credential used for Discord API requests and gateway identification. It is a string. It has no declared default. Use a secrets reference; a missing credential prevents that bot from connecting. Only you may set it; a project cannot.

`platforms.discord.api_base_url` sets the Discord HTTP API endpoint used by the connector. It is a string. It defaults to https://discord.com/api/v10. Use an HTTP or HTTPS endpoint supported by the connector. Only you may set it; a project cannot.

`platforms.discord.gateway_url` sets the Discord WebSocket gateway address used by the connector. It is a string. It defaults to wss://gateway.discord.gg/?v=10&encoding=json. The schema does not restrict the URL; connection setup must accept it. Only you may set it; a project cannot.

`platforms.slack.token` supplies the Slack bot credential used to send replies and identify the bot. It is a string. It has no declared default. Use the bot token, rather than the app-level token. Only you may set it; a project cannot.

`platforms.slack.app_token` supplies the Slack app-level credential used to request a Socket Mode connection. It is a string. It has no declared default. Use the app-level token; both Slack credentials are required. Only you may set it; a project cannot.

`platforms.slack.api_base_url` sets the Slack HTTP API endpoint used by the connector. It is a string. It defaults to https://slack.com/api. Use an HTTP or HTTPS endpoint supported by the connector. Only you may set it; a project cannot.

#### Agent commands

```
resolute agent list | search <query> | info <name> | status <name>
resolute agent install <path> [--allow-unverified] | uninstall <name> | activate <name>
resolute agent access show <name>
resolute agent access grant|revoke <name> --projects <full path> | --can-message <agent> | --home-devices | --shared-memory
resolute agent assistant [<name>]
resolute agent messages <name> [--clear [--yes]] | memory clear <name> | budget <name>
resolute agent update <name> | pause <name> | resume <name> | terminate <name>
resolute team list | show <name> | tasks <name>
resolute team install <path> | uninstall <name>
resolute task list | show <id> | cancel <id>
resolute task assign <agent> <description> [--from <agent>]
                                           [--priority low|normal|high|urgent]
                                           [--deadline <iso8601>]
```

**What a first install shows you.** Installing an agent from a folder for the first time lists what it asks to reach: its projects, the agents it may message, the memory it may read, its tools, hooks, home devices, always on, models, limits, schedule and chat identities.

- An agent that asks for home devices or to be always on is installed only when you type the confirmation back. An always-on agent is armed by the daemon the next time it starts, with no `resolute agent activate`.
- An agent that names a chat identity answers what is sent to it. If that is the bot your own assistant answers on, the agent takes those chats once it is armed.

**Tasks.** Task listings and details say `reported completed` or `reported failed` when the assignee's completion records success or failure. These are the agent's reports; Resolute does not independently confirm that the assigned work was completed.

An assignment the task index cannot record is not made. The command says why, exits non-zero and wakes nobody, and its task id stays free.

#### Waking an agent

An agent wakes when:

- a task is assigned to it;
- a message arrives on a platform channel it is connected to; or
- a producer outside Resolute knocks with `resolute agent wake <name> --from <producer> --about <text>`, such as a doorbell, a camera or a build server.

A wake runs a real turn and answers. The answer is that turn's own:

- A turn that was killed, failed, ran out of budget or stopped at its turn limit gives none.
- An answer the output limit or a provider's filter cut short is handed on with the sentence that says so.

**Three channels exist:**

- **Telegram**, which the daemon polls or receives by webhook.
- **Discord**, a WebSocket gateway the daemon holds open.
- **Slack**, which is Socket Mode: a socket the daemon opens on a single-use URL Slack issues each time it asks.

Each is one bot to one agent, and the configuration holds one token per platform, so each platform serves one agent.

On two of the three, a conversation is more than a channel. A Discord conversation is a channel and its guild together, and a Slack one is a channel and its workspace, so the same channel id in two servers or two workspaces is two conversations.

Replies ask each platform not to preview or embed the links in them, so the platform does not fetch a link the model wrote.

#### Agent budgets

Spend accrues from what the provider reports.

- An agent over its budget is not woken.
- One already running is stopped before its next model turn once it crosses its budget. A turn still working then fails, its session ends failed, and work it was woken for is not recorded as done. A woken agent whose work had already finished ends as it finished.
- A limit only holds where the provider reports a cost with each answer, which OpenRouter does. On other cloud endpoints, `resolute agent budget <name>` warns that enforcement depends on the answers carrying their cost.

**Self-hosted models.** An answer served by a self-hosted model adds no API fees.

- Resolute decides this from the model that actually served each answer, including a fallback.
- Earlier hosted spend still counts when an agent switches to a self-hosted model.
- The budget readout says self-hosted answers cannot reach the cost limit, while earlier cloud spend and cloud fallback answers still count.

**Calls running at once.** Each turn's cost is added to the agent's spend as it is reported, a sub-agent's turns included. The limit is checked against that total before every turn, so sessions running at once and the children they spawn all count.

- While one session's model call is under way, another session of the same agent reserves the largest reported cost for that agent and that call's model.
- If counted spend plus the reservations for calls already in flight reaches the limit, the next call waits for those calls to finish and their costs to be added. It then goes on, or stops if the limit is reached.
- While a call using a model with no reported cost since the daemon started is in flight, other threads of the agent wait for it. A known cost for another model does not price that call.
- So several children started on a priced model do not all spend against the same remaining budget.
- This covers the summaries that compact a session's context and the model's command classification as well as the turns themselves.
- Ctrl-C, or the turn running out of time, ends such a wait.

**Unreported cost.** A cloud turn whose cost was not reported adds nothing. Examples are a fallback model that reports none, or a turn killed or out of time after the provider began answering. The budget then reads "spent at least" with the number of such turns, because the true figure is higher by an amount nobody told Resolute.

#### Installing and changing an agent

**License.** An agent's `license` must be an OSI-approved SPDX expression. `AND`, `OR`, `WITH` an exception, parentheses, `-only`, `-or-later` and `+` are accepted. Anything else refuses the manifest when it loads.

**Installing over an installed agent.** Installing over an agent already installed under the same name keeps its state, its queue and its memory, and says which state it kept. `resolute agent update <name>` then loads the new version.

- Installing over an installed agent, from a package or a folder, waits for the lock an update takes.
- It is refused while a session of that agent is running, naming the session, or while a session's log cannot be read. End the session, or `resolute kill <id>`, and install again.

**Memory migration.** When the major version changes, the update runs the package's memory migration.

- The migration is a `migrate.sh` or `migrate.py` beside the manifest. A hand-written install copies it along. A signed package lists it among its files, or the update says it ships none.
- The script is handed to `sh` or `python3`, so it needs no execute bit, and its first line is not read. Write it for POSIX `sh` or for `python3`.
- It runs confined, in the agent's own folder, with the agent's memory folder as its one argument. It cannot read another agent's memory or the secrets file.
- A package that ships no script gets a warning that its memory may not load.
- A migration script of 128 KiB or more is refused when a folder is installed, naming the file. A signed package's script meets the same ceiling when it runs.
- A failed migration rolls memory back and pauses an agent that was in service. A registered or terminated agent remains in that state.

**Updating.** `resolute agent update <name>` holds the update while any turn of that agent is in progress, including a turn waiting on a question or permission.

- An open session waiting at an idle prompt does not hold the update.
- New wakes cannot start until it lands.
- The held update survives a daemon restart and appears in `resolute agent status <name>`. Status and held events name the sessions still working.
- When the last working turn settles, the update lands automatically, and the daemon log and attached screens report it.
- Agent update events are also recorded in `agents/updates.jsonl` under the data root, including the result and restored state.
- A successful update restores the saved service state: registered, paused and terminated agents stay that way. Active and dormant agents stay armed, and a running agent returns dormant.

**Uninstalling.** `resolute agent uninstall <name>` keeps the agent's memory and sets the folder it worked in (`agent-folders/<name>`) aside under `uninstalled-agent-folders` in the data directory. An agent installed under the name again finds its memory and starts with an empty folder.

- A name that cannot be an agent's, such as one with a path separator or `..`, is refused before anything is touched, naming why.
- Every set-aside folder is kept until you remove it. An uninstall never deletes one, and it names the older ones already there.
- `resolute agent uninstall <name> --remove-folder` deletes the agent's folder instead of setting it aside, so nothing is left in `uninstalled-agent-folders` for that uninstall. A folder set aside by an earlier uninstall stays until you delete it.
- The folder is set aside before the agent's index row and package are removed. The agent's wake counters go with its index row.
- An unreadable index or a conflicting package remnant refuses the uninstall before a removal is recorded or anything is changed.
- If the working folder cannot be set aside after removal is recorded, the agent remains held out, and the refusal names the folder to repair before retrying. If its recorded saved copy was already removed, recovery completes and reports that no preserved working folder remains.

**An uninstall that is cut short.** Before changing anything, an uninstall saves a private removal record with the folder choice.

- If it is cut short, the next daemon start or agent command finishes the removal and says which agent was removed. Until then the agent cannot be registered or woken again.
- Running `resolute agent uninstall <name>` retries it immediately.
- An unreadable removal record holds the agent out. The refusal and doctor's Stuck records row name the record and the `mv` that sets it aside, after which `resolute agent uninstall <name>` runs the removal again.

**Terminating an agent and installing a team.**

- `resolute agent terminate <name>` kills every open session of that agent the daemon holds, at once, and names them. One running anywhere else ends as killed before its next model turn.
- `resolute team install` refuses a team whose name is already installed from a different manifest, and tells you to uninstall that one first. Installing the same manifest again changes nothing.

#### Wakes at capacity

**A wake that arrives while an agent is at its `max_concurrent_sessions` is held**, not dropped, and the daemon runs it once a session of that agent ends. There are two exceptions. A task you assign and a message from a platform channel always get a session of their own, even at the limit. A wake from the agent's schedule is skipped at capacity and the daemon log says so, because a task that fires late is a different task.

- The same holds when the daemon itself has no free place (`daemon.max_concurrent_sessions`): the wake is held, or skipped if it came from the schedule. A message from a platform channel is refused instead, and the refusal names the daemon's limit.
- Every working session of the agent counts, a woken one or one you started or resumed as that agent. Starting or resuming another at the limit is refused and says so.
- `resolute agent status <name>` lists the held wakes.
- When holding a wake fails and the wake is lost, whoever sent it is told and the daemon log says so.

**What `agent status` shows.**

- When the agent's notices cannot be read, `agent status` prints why on its governance line and exits non-zero. A busy lock says try again. An unopenable lock file or an unreadable notice file names the file and says to repair it. The notices stay queued either way.
- It also prints the agent's team, who it reports to and its peers. It says when the team its manifest names is only a label that no installed team lists.

A woken agent's preload carries project memory only where its memory tool would be allowed to read it.

#### How a wake ends

**After a daemon stops.**

- An agent whose wake was running in a daemon that has since stopped is dormant again when the next daemon starts or the next wake arrives, as a failed wake leaves it, so the new wake runs.
- An agent whose update was running in a process that has since stopped, a daemon or a terminal, returns to its registered or terminated state, or is paused if it was in service, when the next daemon starts. `resolute agent update <name>` tries again.
- An update held while turns drain remains held across the restart, and lands when those turns finish or are recovered after a crash.
- A wake or an update whose process is still running is left alone. The daemon log says which.

**How a wake is recorded.**

- A wake that finishes its work is recorded `completed` with `task_complete`.
- One whose model call failed is recorded `failed` with `error`, naming the failure.
- One its agent's `max_turns` stopped is recorded `failed` with `resource_limit`.
- A wake that stopped without answering at all because its time ran out is recorded `failed` with `error`.
- A question a woken agent asks waits for an answer from any window, as every question does.

**When the record cannot be written.** When a wake ends and the agent index cannot be held to record it, Resolute tries once more and then tells you. The daemon log and a notice say the agent reads as still working, and that messages and updates for it wait until the daemon restarts. Nothing is written without the index lock.

A cron firing that cannot be recorded is not started, and the daemon log says so. The next tick tries again.

#### Which conversations reach an agent

**`[platforms] allowed_chat_ids` is the list of conversations that reach an agent**, and it is one list across all three channels. An entry is a conversation id in the form that channel uses: a Telegram chat id, a Discord channel and guild, or a Slack channel and workspace.

- A message from a conversation that is not on the list never becomes a turn, and the daemon log names the conversation it turned away.
- A slash command from such a conversation is answered with a line saying the operator restricts which conversations reach this agent, so the person who typed it is told rather than left waiting.
- A message from an allowed conversation that starts no work (the agent paused, refused or not installed) is answered with one line saying so, and you get a notice saying why.
- During a pause, one notice per conversation is filed, even if you already read it. A new pause allows a new notice.
- A message received during the pause starts no work after resume and is answered only once. Its sender is told to send it again after the operator resumes the agent.

**Messages survive a restart.** Messages taken from a channel and not yet started are written down, so a daemon restart takes them up rather than losing them. The Telegram webhook answers so that Telegram sends an update again when the agent is not receiving.

**Telegram redelivery.** An update Telegram delivers a second time (its answer was lost on the way) is recognized by its id and answered once. The ids of updates taken are kept on disk, so this holds across a daemon restart and for long polling too. When that record cannot be read:

- an update is not taken, and Telegram sends it again later;
- the problem is logged once until it changes;
- long polling rests between rounds, 15 seconds at first and doubling to at most five minutes, instead of asking again at once.

**Unreadable saved work.** If the saved waiting work a chat connector left when the daemon stopped cannot be read:

- the file is kept;
- the owner gets one notice naming it and how to repair it: fix or delete the bad row, or move the file aside;
- deliveries the platform re-sends are refused until it is repaired;
- other new messages are still answered without a saved-work hold;
- recovery is tried again on the next poll.

#### Allowing people

`platforms.allowed_user_ids` contains stable platform user IDs, rather than display names.

- A bot with the conversation list missing does not connect.
- An omitted or empty person list blocks every group member, including the operator's platform account until its ID is listed. The operator still controls the agent through a terminal or dashboard.
- A private Telegram conversation explicitly listed in `allowed_chat_ids` permits its own peer. An allowed Slack direct conversation likewise keeps its peer's access. A nonempty person list restricts those private conversations too.
- Discord conversations always require a person list.
- Missing sender identities are refused.

To admit people:

1. Open your user configuration and add `allowed_user_ids = ["<stable user id>"]` under `[platforms]`. Include your own platform ID if you want to drive the agent from a group.
2. Keep the group's conversation ID in `allowed_chat_ids`.
3. Run `resolute daemon restart`.

Doctor and the first screen tell you once when the person list is empty, and name this procedure.

The authenticated sender ID reaches the agent alongside the message data. Forwarded Telegram and Discord text, and Slack text accompanying attachments marked as shared messages, remain fenced as platform data even when their forwarding sender is authorized.

**Permission approval in chats.**

- In a group, permission approval is disabled by default. Authorized people can deny there; approve at a terminal or dashboard.
- A Discord direct conversation that is not paired uses that route too, since only pairing proves who is on the other end.
- Verified private Telegram and Slack conversations can approve when platform permission prompts are enabled.
- The operator's paired private chat, on Telegram, Slack or a Discord direct conversation, approves when `platforms.owner_chat_approvals` or `platforms.allow_permission_prompts` is on.

#### Slack credentials

**Slack takes two credentials and neither will do the other's job.**

- `[platforms.slack] token` is the bot token, `xoxb-`, and sends the reply.
- `[platforms.slack] app_token` is the app-level token, `xapp-`, and opens the socket and nothing else.
- Leave either out and the channel does not come up, and the daemon log names the one that is missing.

The agent's manifest declares the app's **bot user id**: the `user_id` from `auth.test`, not the `bot_id` beside it. The daemon checks the token really belongs to it before it opens a socket.

Slack also answers `/resolute status` and `/resolute agent list`, to the person who asked and not the channel. Slack has no way for a program to declare a slash command, so add `/resolute` under Features > Slash Commands in the app's own configuration, or the menu stays empty.

#### Slack replayed events

Accepted message event IDs are retained in `agents/<agent>/slack-events-taken.sqlite` in the data root. The record survives reconnects and daemon restarts, so a redelivered event starts no second model turn.

- The waiting message and its claim are stored before the envelope is acknowledged.
- A second durable claim prevents recovered work from starting twice.
- If the daemon stopped after work began but before replying, it does not repeat that work. Send a new message to request a new turn.

If the event record cannot be read or written, no new work is dispatched or acknowledged, and Slack can retry it. The connector tries the record again by itself and takes work again as soon as it reads. If it stays unreadable:

1. Stop with `resolute daemon stop`.
2. Repair the agent directory's ownership and write permissions, or restore a known-good event record.
3. Start with `resolute daemon start`.

Keep the record to preserve replay protection. Do not discard it while troubleshooting: old events would no longer be recognized. A record written by a newer build requires updating Resolute. A message without an event ID is acknowledged but refused; check the Slack connection and restart the daemon.

#### Switching agents in the terminal

**The Agent slot in the status bar is a toggle.**

- `Alt+M` lifts focus off the input field. Left and Right move between Mode, Model and Agent, Up and Down pick inside the open one, and Enter selects.
- The open Agent slot draws the highlighted agent's profile underneath its name: its role and its persona. It shows `not declared` where the manifest left one empty, because a blank line reads as a rendering fault rather than an answer.
- Choose an agent and you land in its session: the one you already had open with it, if there is one, or a new one if not.
- The session you were in stays **live in the daemon**, so switching back returns you to it rather than starting again.
- Choosing the agent you are already in does nothing.

#### What an agent may reach

**An agent that lists projects is confined to them.** A session it tries to start anywhere else is refused before it begins, not merely stopped at that project's memory. The refusal names the project and how to grant it. An agent whose manifest lists no projects is given none: absent access is denied. It works in its own folder, `agent-folders/<name>` in the data directory, as an own-folder agent does, until `resolute agent access grant <name> --projects <path>` gives it a project.

**An agent has no home devices unless it is given them.** A tool a server or plugin declares a device (a light, a thermostat, a lock) is refused in a session that runs as an agent whose manifest does not say `[access] home_devices = true`, before anything is asked. The refusal names `resolute agent access grant <name> --home-devices`, which gives them, and `revoke` takes them back. A session you start yourself, as no agent, follows each named device's low/high security level. `resolute agent access show <name>` says which.

**Only your own assistant reads the shared memory unless you turn it on.** The memory every session shares holds your own `user` and `feedback` memories.

- A session you start yourself, as no agent, reads it.
- An installed agent does not, including the household assistant and an agent wired to a chat platform. Its sessions do not load the shared index or recall from it, and its `memory` tool is refused the `shared` partition with the command that turns it on.
- `resolute agent access grant <name> --shared-memory` lets that one agent read it, and `revoke` takes it back. An agent's own manifest cannot turn it on.
- No agent ever writes it.
- `resolute agent access show <name>` says which.

**An agent can work in its own folder only.** `[access] own_folder_only = true` keeps it out of every project folder it was not given.

- A session started as it anywhere else is refused.
- A wake that would have run in another folder runs in `agent-folders/<name>` in the data directory instead.
- `--projects` gives it a project as it gives any agent one.
- Its own folder and the agent-folders directory must be ordinary directories. A symlink there is refused rather than treated as an implicit project grant.

**An always-on agent is armed whenever the daemon starts.** `[runtime] always_on = true` arms an agent that is installed and not yet activated. One you paused or terminated stays as you left it.

#### The household assistant

**The household assistant** is an optional second agent beside the own agent, made by `resolute agent assistant [<name>]`, with `house` suggested.

- It handles the schedule, reminders, lights and the house, and does none of the project work.
- It works in its own folder only, it has home devices, it is always on, and every work tool (Bash, Write, Edit and the rest) is refused to it.
- The command names it as you type it, in lowercase. A name already used by an agent is refused.

Your own agent answers chat by default; setup offers no second agent. The household assistant will not answer chat until you enable `agent_runtime.multi_agent` with `resolute config set agent_runtime.multi_agent true`, then `resolute daemon restart`. The setting is a boolean, false by default, and only the operator can set it. With multi-agent enabled, choose the answering agent through its platform identities or `agent_runtime.answers_messages`.

#### The install's own agent in chat

`agent_runtime.multi_agent` turns the multi-agent system on for chat. It is true or false, and false is the default. Only you may set it; a project cannot. A change takes effect when the daemon restarts.

- **With it false**, the install's own agent answers every chat platform that has a token. This is the agent the General tab talks to and names in its agent name (`operator.agent_name`). A Telegram, Discord or Slack message starts or resumes an ordinary session of its own, one per chat, the same kind of session the General tab starts.
- No agent package, no manifest `[platforms]` entry and no `agent_runtime.answers_messages` is needed, and none is consulted. Doctor says so when one is set.
- `platforms.allowed_chat_ids`, `platforms.allowed_user_ids`, `platforms.allow_permission_prompts` and `platforms.session_resume_timeout_hours` apply exactly as they do to an agent's chat. A chat session is held to the same platform rules: the write-class tools are refused to it.
- **With it true**, installed agents answer the bots their manifests name, and `agent_runtime.answers_messages` names the fallback, as below.

Private chats you list read your shared memory. A Telegram chat with the person, a Discord direct message or a Slack direct message on `platforms.allowed_chat_ids` is the owner talking to their own agent, so its session reads the shared memory as the General tab does.

**Group chats.** Any other conversation, a group, a server channel or a Slack channel, is a group chat. Its session, every sub-agent it starts and every later resume of it, from the chat or the page, carries a mark that keeps the shared memory out of it:

- The shared memory is not loaded and not recalled.
- The memory tool refuses the shared shelf, the memory a session with no project keeps there, and every agent's memory.
- Read, Grep, Glob and Tree refuse the memory store whatever grants exist, and Schedule and Project refuse to read the calendar, reminders and project board.
- It reads only inside its own session folder and the files sent to it. Read, Grep, Glob and Tree refuse anything else, and your standing grants do not apply to it.
- Bash is refused where the sandbox does not confine commands.
- Every MCP server tool is refused too, home devices included, because a server can read your memory and files and nothing checks what it reads.
- Each refusal names `platforms.group_chats_read_memory`.

Turning `platforms.group_chats_read_memory` on makes a group chat read everything a private chat reads: the shared memory, files your standing grants allow, your MCP server tools and, where the sandbox is off, an unconfined shell. Doctor's Bot connections row says so while it is on. It is true or false, false is the default, only you may set it, and a change takes effect when the daemon restarts.

`identity.md` is not memory. It is loaded into every session, group chats included, the same as the agent name, your name and your time zone, so a member of a group the agent answers can ask it to repeat it. Keep anything private out of it and on the shared shelf.

The mark stays with the session. If you open a chat's session on the page, or a chat carries on a session you sent to it, that session keeps the chat's rules from then on, and its spend counts against the chat's limits.

**Chat spending limits.** `platforms.chat_daily_cost_limit` and `platforms.chat_monthly_cost_limit` cap what chat the install's own agent answers may spend, in dollars, per day and per calendar month.

- Each is a number with no default. Unset, chat has no spending cap, and doctor's Bot connections row says so.
- The spend of every chat session, its sub-agents and its background calls is counted together.
- A message that arrives once a limit is spent starts no work, and the reason is written to the daemon log. A turn that runs past one stops as an agent's does.
- Only you may set them, on the Settings platforms card or in config.toml. They are read for each message, so no restart is needed.
- If the configuration stops loading, chat starts no turn until it loads again: a cap that cannot be read is not treated as no cap.
- Chat messages count against `governance.wake_rate` as an agent's wakes do. Past it they are paced, not dropped.
- Each chat holds at most 100 waiting messages, for the install's own agent and for an installed agent alike. A message past that is not taken, and the chat is told so by name, so nothing is lost without a word.

**Pausing chat.** The install's own agent stops answering chat with `resolute agent pause <name>`, where the name is own or its agent name (or Answer chat off in Settings). It starts again with `resolute agent resume <name>`.

- If its agent name is also an installed agent's name, the name is refused as ambiguous and both are named; type `own`.
- While it is paused its bots stay connected. Every message from an allowed chat starts no work and is answered that chat is off.
- A message that was still waiting when chat went off, including one the daemon kept across a restart while chat was off, is told that chat went off before it was answered. Nothing is held to be answered once chat is back on.

`agent_runtime.answers_messages` names the installed agent that answers a chat message no agent's manifest claims. It is used only while `agent_runtime.multi_agent` is true. It is a string. It has no declared default. Only you may set it; a project cannot.

- With it unset, a Telegram, Discord or Slack bot that no installed agent names in its `[platforms]` is not connected.
- With it set, the platform's configured bot is connected to that agent, whichever bot the token belongs to. An agent that names the bot in its own manifest still takes precedence.
- An unrelated bot declaration does not disable that fallback. Once the configured bot identifies itself, a matching declared identity takes precedence and the fallback does not poll that bot too.

#### Project paths and access grants

**A project is named by its full path**, in `--projects` and in an agent's `[access] projects` list alike.

- Two projects can share a folder name. They cannot share a path, and matching the name would let an agent reach a project it was restricted from. Paths are tedious to type and easy to copy and paste, which is the trade.
- An entry that is not an absolute path is refused when it is written. A restriction that silently never matches is worse than no restriction at all, because you believe you have one.

`access grant` and `access revoke` are runtime overlays on the agent index, not edits to the installed `resolute.toml`.

- They take effect for every session the agent starts from then on, and memory access is checked again on every call. A session already running keeps the project access it started with.
- They survive an update, because they are your decisions rather than package defaults.
- `access show` prints what the agent can do now, overlay included.

### Who may assign what

Assigning without `--from` assigns as **you**, and you are sovereign: any agent
in any team, past every restriction below.

`--from <agent>` delegates on an agent's behalf, and then the team's rules
apply. Within a team any member may assign to any other. Reporting lines are an
org chart, not a permission model, so a peer may delegate to a peer and to its
own superior. Outside the team, nothing is allowed unless the team turns it on:

```toml
[task_policy]
max_active_tasks_per_agent = 5      # the assignee stops accepting above this
task_timeout_sec = 3600             # the deadline a task gets when you give it none
allow_cross_team_delegation = false # and then only to names in can_message
```

Every refusal a team's policy makes names the key that decided it, so you can see
what to change. A refusal that is not about policy (an assignee that does not
exist, a sender on no team, a task index that cannot be read) says what is wrong
instead.

**An agent on several teams delegates through the team it shares with the
assignee.** When more than one could carry the task, each is tried in order, the
first refusal is the one you are shown, and the task records the team it went
through.

**Deadlines.** A task with no `--deadline` takes `task_timeout_sec` from the team it went through, or else from the first team that lists the assignee. That is what lets it show up as `expired` in `resolute task list --expired` instead of staying open for ever. A task you assign to an agent that is on no team gets no deadline it was not given. One delegated to it across teams takes the delegating team's `task_timeout_sec`.

When the assignee finishes, the result goes back to whoever asked for it: to
your terminal if that was you, and over the message bus if it was an agent. An
agent that was asleep at the time gets it in its next wake's messages.

### The tool an agent sends with

The bus is reachable inside a turn through SendMessage. It takes `recipient`, `message_type`, and `content`, with optional `priority`.

**What a send returns.**

- Messages to agents are queued. Messages to the operator raise a notice instead.
- The result says how the send was handled with `delivered` and `delivery`; it can name displaced messages.
- An accepted send does not include the recipient's answer.

**A running recipient.**

- A running recipient takes eligible queued messages before its next model turn.
- Its held message wake stays held until all its sessions that read incoming messages end. A worker it spawned does not read that queue and does not keep the wake held. The wake then brings the recipient back if messages remain, and runs nothing if the queue was already taken.
- When such a message has waited for an hour behind an open session, including an idle chat, one operator notice names how to inspect and continue or end the session.
- Clock sweeps start no worker when every held wake would be skipped.
- Concurrent sessions claim a message batch before reading it and keep the claim through recording and clearing. If a reader dies before recording, the queued messages become available to the next reader. A message wake that loses the claim ends before preparing a model turn.
- A worker an agent started with Spawn acts for the agent but leaves the agent's incoming messages to the agent's own session.

**A sleeping recipient** is woken to take the message, in a session of its own that runs apart from the sender's. The sender's turn goes on at once, `resolute sessions` shows the woken one, and the daemon log says how it ended. A hook fire wakes the agents subscribed to it the same way. A model call tried again or handed to a fallback model fires its hook again but wakes no one a second time.

**Wake depth.** Agent messages, tasks, and session-produced hook or file wakes carry their causal wake depth.

- Held hook and file wakes store that depth separately from their reason. Records from the preceding release are still read, and the model receives a plain reason.
- At the wake depth limit, SendMessage refuses the send.
- A queued message reaching that limit is dropped whether the recipient is running or sleeping, with one operator notice naming the sender, the reason, and a short first-line excerpt.
- Independent operator messages remain available.

`resolute agent messages <name>` lists the queue; `--clear` asks before emptying it, and `--yes` skips that question.

**Expiry and queue size.** A message older than `[agent_runtime] message_expiry_days` (default 7) is dropped before a wake or a running session takes the queue. The daemon log and the sender's session log say so. A queue holds at most `[agent_runtime] max_message_queue` messages (default 100).

**Messages to you.** A message to you rather than to an agent becomes that agent's notice. It is shown once, at the start of your next turn in a session that is not an agent's or in `resolute agent status`, whichever comes first, with secrets redacted. It is never sent to whoever wrote on a platform channel.

**Who may be reached is the access model, not the tool.** A send is permitted
when the two agents share a team or when the recipient is on the sender's
`can-message` list, and it is refused otherwise with the reason named. You are
always reachable and can always reach any agent.

```
resolute agent access grant <name> --can-message <agent>
resolute agent access show <name>
```

**Permission to send.** An agent session sends `SendMessage` under that agent's communication permissions. It is neutral-class and names no file, so a standing grant may cover it.

In a session with no agent:

- Each send is write-class and asks for permission with its recipient and content.
- An action-specific session grant can cover later sends from that session. An unrelated file grant or standing grant does not replace this answer.
- Rebel Mode sends it without asking, and the queued record says no one approved it individually (policy `rebel_profile`).
- A session with no one to answer, such as an automation or a detached session, waits for that answer or is refused.

**What the record keeps.**

- An approved send identifies the model session and the recorded individual or session approval.
- Messages under agent permissions retain the actual grant or policy source in their event and queued record. Missing records remain unknown.
- A denied send is not delivered.
- Model messages count toward wake depth even when the sending session has no agent. Direct owner messages remain independent.

## The daemon

```
resolute daemon start | stop | restart | status
resolute setup systemd
```

The daemon owns sessions so they outlive the terminal that started them.

### Starting, restarting and checking the daemon

- `start` runs it in the terminal you type it in and holds that terminal until the daemon stops. When systemd's socket is waiting for this home and no daemon runs, it asks systemd to start the service instead and returns.
- When a systemd user unit runs the daemon, `restart` asks systemd to restart it and returns.
- Otherwise, as on a host with no systemd user manager, `restart` stops the daemon that is running and starts it again in the terminal you type it in, which it then holds: over ssh, run it in a second ssh session or under `tmux`, so the shell you work in stays yours.
- `status` names the daemon's state, its uptime and its sessions by state. It says `unanswered` when the process is there but does not reply.
- A client that arrives while the daemon is shutting down is told so.

### Stores written by a newer release

A session log, prompt library, automation store or calendar written by a newer release opens when it records that this release can still read it. One it cannot read is held out rather than stopping the daemon:

- The daemon starts and serves everything else.
- It names what it held out once in its log, and again only if that changes.
- It shows it under `held out:` in `resolute daemon status` and in doctor's Stores readable row until it opens again.
- It refuses that session or feature with the sentence naming the format that wrote it. For a held-out store, the sentence ends by naming "When a session record cannot be used", which says what to do; for a session, it says to update Resolute.
- A store held out at start is said once from start through the scheduler's and the reminder sweep's own reads.
- A dashboard page shows it in a banner when it opens or reconnects, and stops once the store is served again.
- When reminders are delivered to a platform (`schedule.reminder_delivery`), the daemon also sends that platform one notice at start naming each store it holds out.

The scheduler, the reminder sweep and delivery likewise log a problem once, again only when it changes, and once more when it clears.

### Starting the daemon at login

`resolute setup systemd` asks whether to start on login.

**Yes** writes its units to `~/.config/systemd/user` (or `$XDG_CONFIG_HOME/systemd/user`), where the user manager reads them ahead of any packaged unit of the same name. It switches the socket and the service on with `--now`. The daemon runs from then on and starts at every login (and at boot, where lingering is on) without anyone typing a command, so the dashboard and paired devices reach it.

**A daemon systemd did not start.** When one is already running on that home, or setup cannot tell whether one is, setup switches both units on without starting them, because a second daemon on the home would refuse to start.

- Setup names `resolute daemon stop` then `systemctl --user start` on the service, to hand the daemon to systemd now.
- Until that daemon stops, a start of the service (at a later login or boot) finds it running, names its pid and the same two commands in the journal, and ends without a failure, so `Restart=on-failure` does not start it again every few seconds.
- systemd takes over the first time its user manager starts the service with no daemon running on the home.

**Units that do not last or do not start the daemon.**

- A service systemd reports as `enabled-runtime` is switched on in systemd's runtime directory only and is forgotten at the next boot. Setup's report after a yes does not count it as starting the daemon, and names `systemctl --user enable` on the service to make it last.
- Where systemd reports the socket enabled and not the service, setup says the daemon waits for the first command after login and names the command that switches the service on. `resolute doctor` shows Starts at boot yellow for the same reason.

**Packaged units.** A `.deb` or `.rpm` installs `resolute.service` and `resolute.socket` in `/usr/lib/systemd/user` and switches neither on. Setup looks for the unit in the user directory, `/etc/systemd/user` and `/usr/lib/systemd/user`, as `resolute doctor` does. When one there already starts Resolute at login, by an earlier yes or by `systemctl --user enable`, the question defaults to yes and Enter keeps it.

**No** switches off the socket and the service of that name, wherever their unit files are. A daemon running at that moment keeps running. No when nothing starts the daemon at login leaves nothing switched on.

**A host with no systemd user manager.** Setup does not ask. It says no unit was written and nothing starts Resolute at login, and that `resolute daemon start` runs the daemon. `resolute doctor` shows the service unit row yellow for the same reason. `resolute doctor --fix` says that row cannot be fixed by doctor, rather than suggesting `resolute setup systemd`, which writes nothing there.

### Stopping the daemon

- `stop` and `restart` go through systemd when systemd runs the daemon (its service is active or the daemon is its main process), or when no daemon runs and the socket waits or a unit is enabled for login.
- A daemon started from a terminal is stopped directly, even where a unit starts at login. A daemon systemd's stop leaves running is then stopped directly, with a line saying so.
- When whether a daemon still runs cannot be told (its pidfile cannot be read), `stop` says so and tries nothing else.
- A daemon this account may not signal is named as another account's, and nothing is stopped.

**How long a stop through systemd lasts.** The stop says so:

- When the socket or the service is enabled for login, it lasts until systemd's user manager next starts for the account (your next login, or the next boot where lingering is on). The enabled units, which the stop names, then start the daemon again. `systemctl --user disable` on the socket and the service keeps it off past that.
- Until then, `systemctl --user start` on the service, when it is enabled, starts the daemon under systemd now. On the socket, when only the socket is enabled, it puts systemd back in charge.
- When neither is enabled, it lasts until `resolute run` starts a daemon directly or `systemctl --user start` on the socket puts systemd back in charge.

`resolute doctor` names a daemon that systemd will start on the first command as waiting, not as stopped. It names a daemon nobody has started yet as a yellow note, not a failure: the first `resolute run` starts it.

### Session places and limits

The daemon holds at most `daemon.max_concurrent_sessions` live session places at once (default 10). A child a session spawns takes one of those places too, so the limit cannot be stepped around by spawning. The memory budget can hold that number lower.

**A full daemon queues new sessions.** A new session started while the daemon is full is **queued**, not refused. It is told:

- how many places the daemon has, and, when it has more than one, that one of them is kept for child sessions;
- how many are held by live sessions;
- how many sessions are queued ahead.

Live idle sessions still hold places after their clients disconnect, so a session can be queued with zero sessions ahead. It waits in arrival order and starts when a session ends and frees a place.

- When the daemon has more than one place, one is kept for children, so parents alone never fill it.
- A detached session resumed while the daemon is full is refused rather than queued. Resume it when a place is free.
- A session still waiting, or not yet begun, when the daemon stops or crashes is settled as detached when the daemon next starts, named in what the start reports, and resumed like any other.
- A session that waits for a place, and a tool call that waits for one, each record `resource_limit_hit` in the session log when the wait begins, so the wait is in the record and not only on the screen. A tool call's record names it by `call_id`, and the page shows that call as queued until it answers.

**Listing and ending sessions.**

- `resolute sessions` shows the sessions, 20 unless `--limit` says otherwise. When there are more, it says "Showing N of M" and the command that shows them all. `--json` carries the count as `matching`, whether or not the daemon is running.
- `resolute end <id>` deliberately ends a live session and frees its place. On a session still waiting for a place it withdraws it, as `resolute kill <id>` does.

**Sessions without a window.** A live session without a window still holds a place and its memory allowance. Queue replies, session status and the page name idle windowless holders and give each one's `resolute end <id>` command. Attach to a holder to continue it, or end it deliberately to free the place. Closing a window does not stop its session.

**Tools left by a daemon that died.** Tools a daemon was running when it died, from a crash or a kill, are recorded under `tool-lifetimes` in the data root.

- The next daemon start stops any that are still running and names each one in the daemon log.
- A tool it cannot stop, or a record it cannot read, is named there for you to stop by hand. Resolute signals only processes it recorded, never one found by name alone.
- A record it cannot read is kept and named at every start. `resolute doctor` names it under Stuck records with the `mv` that sets it aside once its tools are stopped.

**Memory and tool limits.**

- The whole daemon's memory budget, `daemon.total_memory_budget_mb` (default 4096), divided by `daemon.session_memory_budget_mb` (default 512, also the ceiling on each tool's memory in that session) is the most sessions it runs, so the defaults together allow eight.
- The per-session budget cannot exceed the total. A larger value is refused at load with `daemon.session_memory_budget_mb` and the effective total as its largest allowed value.
- The number of tool calls that run at once across every session is `daemon.max_concurrent_tool_executions` (default 20). A call past it waits for one to finish.
- Within one model response, calls in a row to Read, Grep, Glob, WebSearch, WebFetch, Tree and Diff run side by side. Every other call runs alone, in the order the model gave, and every result reaches the model in that order.

**Child sessions.**

- One session may have `max_concurrent_children` children running at a time (default 5). A Spawn or a spawn skill past it is refused and the agent is told the limit.
- A Spawn naming a gate its mode does not declare is refused before any child session exists.
- **A child is held to what its parent has left.** It spends from the parent's own tool budget, not a copy of it: a background child shares it with the parent as they run, and a blocking child's spending is charged to the parent. It takes no more turns than the parent's own cap.
- A Spawn deeper than ten levels is refused before any child exists.
- An agent's child takes one of the agent's session places and is refused, naming the limit, when none is free. It is shown and writes the agent's memory.
- A child started with `wait: false` belongs to the daemon and continues when the starting terminal leaves. Its report is taken on the parent's next turn.
- When the daemon stops while a background child is working, the child stops with it, and its report reaches the parent on the parent's next turn.

### Running and resuming sessions

Bare `resolute` prints first steps and exits. `resolute run` and `resolute resume <id>` always create or resume work in the daemon and attach the terminal unless `--detach` is given.

- If no daemon is running, they start it with the normal daemon log and PID file. It works from your home directory, as the systemd unit does, rather than from the project you typed it in, so an agent a platform message or a schedule wakes does not work in whichever project you happened to start from.
- `resolute daemon start` works from the directory you run it in, unless it hands the start to systemd, whose service runs from your home directory.
- A failed start explains the reason and operator remedy, and starts no session.
- `--detach` returns the session ID and leaves it running.
- With the sandbox on, a session starts only in a project folder that does not expose Resolute's home. The exception is an agent's own folder and its descendants, which must not contain another Resolute home. Start Resolute in the folder the work lives in. With the sandbox off, this folder restriction does not apply.

**JSON and piped runs.**

- JSON and piped runs use the daemon connection, stay for the turn after stdin ends, and leave when it settles.
- `--answers-on-stdin` carries scripted permission answers to that client, a sub-agent's question included: its next line answers it like the session's own. A permission still unanswered when the pipe ends is denied, a sub-agent's or one asked after the pipe ended included.
- Without it, a question the pipe cannot answer waits for another window, and the run leaves naming the session and exits non-zero.
- `--agent`, `--mode`, `--skill`, `--yes-fs-read`, `--max-turns`, and `--timeout` are carried to the daemon.
- `run --json` streams the session event log from its first event. `--detach` with `--json` names it and starts nothing, because a detached run streams nothing.

**Resuming.** A session already running in the daemon cannot be resumed into a second worker; use `resolute attach <id>`. A resumed session takes up its logged modes, and `--mode` adds one. It keeps its agent; naming another is refused.

**Socket activation** starts the daemon on demand on systemd machines. The daemon takes a handed socket only when `LISTEN_PID` names its own process.

### Shutdown, disk space and the daemon log

`daemon.shutdown_grace_secs` sets how long shutdown waits for sessions in the middle of a turn and for a running backup, update check, reminder send or automation delivery, before detaching sessions still present. It is a whole number. It defaults to 30 seconds. It accepts 0 through 300; 0 starts detaching immediately. Only you may set it; a project cannot.

- These all share the same grace period. Sessions waiting for you do not extend that wait.
- Scheduled work still running when it ends is cut, and the daemon log names it.
- In-flight provider requests are canceled after the grace period. The daemon then gives sessions up to three seconds to record their detachment before tool-process cleanup. They remain resumable.
- A detached session's running containers are stopped, waiting at most 30 seconds for each call to the container runtime, and started again when the session is resumed. The daemon log names each.

`daemon.disk_free_floor_mb` is the free space, in MB, below which the daemon warns that the disk holding the data root is filling. It defaults to 2048; 0 turns the warning off.

- The scheduler's clock looks at the disk every 10 seconds and reads this setting each time, so a change applies without a restart.
- When free space drops under it, the daemon says so once: in the daemon log, to every attached terminal, as a notice on every open page, in `resolute daemon status` and in doctor's Process running and Disk space rows.
- It says so again when space comes back, and again at the next drop.
- A daemon-log line that cannot be written, for example because that disk is full, is counted rather than lost without a word. `resolute daemon status` and doctor's Process running row say how many lines are missing and why.

`daemon_log.max_size_mb` sets the live daemon log size that triggers rotation when the log lifecycle runs. It is a whole number. It defaults to 10 MiB. It accepts 1 or more. The schema sets no upper bound. Each unit is 1048576 bytes. Only you may set it; a project cannot.

`daemon_log.retain_days` sets the age of a rotated uncompressed log at which it is compressed. It is a whole number. It defaults to 5 days. It accepts 0 or more. The schema sets no upper bound. Zero makes rotated logs immediately eligible for compression. Only you may set it; a project cannot.

`daemon_log.compressed_retain_days` sets the age of a compressed log at which it is deleted. It is a whole number. It defaults to 10 days. It accepts 0 or more. The schema sets no upper bound. Age is measured from the compressed file modification time; 0 makes compressed logs immediately eligible for deletion. Only you may set it; a project cannot.

## Automations

An automation is work the daemon runs on a schedule, with nobody watching. It
carries its own instructions, a mode, and a place to deliver what it produces.
The dashboard's Automations panel writes them. The terminal reads and changes
what is already there, through the daemon, so each of these commands needs the
daemon running (`resolute daemon start`) and says so when it is not.

`schedule.reminder_destination` names the chat or channel to receive reminders sent through the selected external platform. It is a string. It has no declared default. An external reminder delivery needs a nonempty destination. If it is missing, the daemon logs the problem and retains dashboard delivery alone. Only you may set it; a project cannot.

```
resolute automations [list]                    what is scheduled on this machine
resolute automations show <id>                 its schedule and its instructions
resolute automations enable <id> | disable <id>
resolute automations remove <id>
resolute automations runs [<id>] [--limit N]   what has run, and where it went
```

**Removing an automation.**

- Removing an automation whose run is going ends that run's session first. The session's log and the daemon log say it ended because the automation was removed.
- If that session has not ended within ten seconds, nothing is removed and the refusal names it. End it with `resolute kill <id>` and remove the automation again.
- Starting a run and removing an automation take turns. One that waits 30 seconds behind the other is refused with "Retry in a moment", and nothing starts or is removed.

### What a run can do

A run opens as a session, so it appears in the session list and its transcript is readable like any other. It runs with the tools and permissions a session has.

- A run launched without a client waits on any question it raises, keeps its session and slot, and is listed as waiting for an answer. Attach from any window or paired device to answer it and let the run continue.
- Only the operator's `limits.question_timeout_minutes` can let the question lapse unanswered; it is unset by default. A permission question that reaches that window leaves the call unrun and the run listed as `parked`, and its log explains how to restart it.
- What it gets through without asking is what your standing grants already cover. **Read the instructions of anything scheduled on a machine you care about**, which is what `show` is for.

**Where results go.** A run that produces a result writes a markdown copy of it under the automation results directory: always for the dashboard, and for a platform once the send succeeds. A failed send keeps the result only in the session's transcript. `[stores] automation_results` moves that directory.

**Where a run works.** An automation uses the daemon's working folder when it is narrower than Resolute's home. When the daemon starts in your home or a folder that exposes its data root, automations use `resolute-automation-work` beside the data root. If that folder cannot be created safely, the run is refused.

### How a run ends

An automation that is off keeps its schedule and fires nothing. `list` says `off`
beside it and gives it no next run, because there is not one.

`runs` says how each one ended:

- **`started`** while its session is alive.
- **`delivered`** when its result went where the automation says it goes. A delivered result that the output limit or a provider's filter cut short carries the sentence that says so.
- **`parked`** when its permission question reached the operator's answer window unanswered. A parked run is not a failure and not a success: the work is unfinished and the session's transcript says where it stopped.
- **`failed`** when it produced nothing to deliver, the delivery itself was refused, its session was killed, failed or ended by you before it finished (judged from the session's own log), a dashboard run's result could not be written to its copy, the run could not record its session, or the run could not start when it was due (its reason is recorded).

**Interrupted runs.**

- A platform send a daemon stop interrupted is `failed` with "whether it arrived is not known" and is not sent again. One that went through is `delivered`, even when the record of it had to be finished on a later pass.
- A run the daemon was starting when it stopped, before the run had a session, is recorded `failed` with that reason when the next daemon starts, and is not started again.

**Missed minutes and clock changes.**

- A run whose minute passed with the schedule unchecked is recorded `failed`, saying so, when the schedule is next checked, and is not started late. The cause may be that the daemon was not running, the daemon stopped before starting it, the scheduler was delayed, or the clock moved forward; which one is not recorded.
- A run due in the minute the daemon is in is started.
- When the clock steps back by up to an hour, an agent's minute that already fired does not fire again. A last firing recorded further ahead than that is logged, and the agent fires on the clock as it is.

**Run now.** A run you start by hand with the dashboard's Run now is a test run and does not take the place of the one scheduled in the same minute. It remains an explicit request even when the schedule is disabled. Automatic starts re-read the saved automation under run admission; one disabled or removed before admission opens no run.

**Workers.** Agents woken on a schedule run on their own, so an agent's long turn does not hold up an automation or a reminder. Scheduled backups and update checks, reminder sends and automation deliveries also run on workers, so their waits do not hold the scheduler's clock loop. Backup and update checks share a maintenance worker; reminders and automation deliveries have separate workers. Shutdown drains work already running within its configured grace period.

### Agent schedules

An agent whose manifest declares a `[schedule]` with `cron` is told, when it wakes:

- the time in your time zone (`operator.time_zone`, or this machine's zone);
- the schedule in plain words;
- that no person woke it and nobody is watching;
- its task: `task` in that `[schedule]` table, as you wrote it, or, where there is none, where its instructions live.

A scheduled run that did not happen (over budget, at capacity, not in service) or that did not finish files a notice for you, shown in `resolute agent status`.

```toml
[schedule]
type = "cron"
cron = "0 9 * * 1-5"
task = "Send me the morning summary of open pull requests."
```

**Time zones.** Agent schedules and automations are read in your time zone (Settings, General; this machine's zone when none is chosen), with daylight saving applied: `0 9 * * 1-5` is 09:00 where you are all year.

- A fixed time a daylight-saving change skips does not run that day, and one it repeats runs once.
- A schedule with no fixed hour (`*` or `*/n` in the hour field) keeps running through the change.

**Cron fields.** The five fields are read as standard cron reads them.

- When both the day of the month and the day of the week are named, a day that matches either one runs (`0 9 1 * 1` is the first of the month and every Monday).
- When either of them starts with `*`, as `*/2` does, a day must match both (`0 9 */2 * 1` is a Monday that falls on an odd date).
- Automations read their schedules the same way.

## MCP

Resolute is both an MCP client and an MCP server. As a server, what a client may do depends on its token and on the transport it connects over:
- **An `operator` token is the operator**, as the control socket is. It may start and stop sessions and turn their modes on and off (`mode.activate`, `mode.deactivate`) without watching the session or holding its control.
- **Over SSE or a WebSocket, a client acts at most at write**, whatever its token, as a page opened from away does. A mode switch that needs admin is refused there. Examples are turning on Rebel Mode, or turning on a mode that trusts the classifier's read verdicts. So is a `session.attach` that would pick up a stopped session as an agent whose manifest runs it in such a mode.
- **To make such a change**, use a client on the stdio or Unix socket transport, or type the `/mode` command in the session's terminal on the machine. `resolute resume <id>` picks such a session up on the machine.
- **`chronicle.export` writes a file on the machine** at a path the caller names, so it is refused over SSE or a WebSocket whatever the token. Export through a client on the stdio or Unix socket transport.
- **Wherever it runs, an export is never written into Resolute's data root or a protected place.** Protected places are credential files and folders, `.ssh`, `.gnupg` and the like, and system folders. An export also keeps the free-disk reserve.

**Calls from an outside client.** Tool calls an outside MCP client submits through a session use that session's permission checks and Rebel Mode.

- With Rebel Mode on, its ordinary permission questions are suppressed for those calls too.
- Identifying the requesting client in the log does not require a separate approval.
- The exceptions described under Rebel Mode still apply.
- Keep Rebel Mode off in that session when client calls should follow its ordinary permission policy.

A limited token's project grants apply to every native tool call, session status and resource read, as well as listings, events and memory. Knowing another session's ID grants no access.

- **If a call is refused**, confirm the intended project and start a session in its canonical directory. Then issue and install a new limited token with the intended `--tools` and `--projects`, and revoke the old one.
- **A project moved since the session started** needs a new session.
- **Questions to a limited client.** If you add `limited` to `mcp_server.elicitation_trust_levels`, questions still reach that client only for its granted session project. A question without a session context requires another eligible client.

The MCP `prompt.update` and `prompt.delete` methods require the integer `updated_at` returned by `prompt.get` or `prompt.list`. Read the prompt before changing or deleting it and pass that stamp with the call. If the prompt changed since that read, the operation is refused and the other change is kept. Read it again before retrying.

MCP stdio servers declared in config.toml run unconfined with the daemon’s account access by operator policy.

**Limits on the servers you connect to.** Each of these is a whole number that accepts 0 or more, and the schema sets no upper bound.

- `mcp.sampling_per_turn` limits model sampling requests from MCP servers during one model turn. It defaults to 5, and 0 refuses sampling. Only you may set it; a project cannot.
- `mcp.sampling_per_session` limits model sampling requests from MCP servers across the whole session. It defaults to 20, and 0 refuses sampling. Only you may set it; a project cannot.
- `mcp.subscriptions_per_server` limits watched resource subscriptions for each connected MCP server. It defaults to 50, and 0 admits no subscriptions. Only you may set it; a project cannot.
- `mcp.subscriptions_global` limits watched resource subscriptions across the connected MCP servers. It defaults to 200, and 0 admits no subscriptions. Only you may set it; a project cannot.

How sampling is charged and refused:

- When either sampling limit is exhausted, the request is refused.
- A request admitted by the sampling limits is charged to both before serving begins. That includes a request routed to another server and one whose serving fails.
- When the model provider fails a sampling request, the error sent back to the server is redacted first, so a key or token in it does not reach the server.

`mcp.tools_per_server` is no longer read. Resolute does not limit how many tools an MCP server may offer. A configuration that still sets it loads, with one note saying so; remove the line with `resolute config unset mcp.tools_per_server`.

**Resolute's own MCP server.** These settings control it. Only you may set them; a project cannot.

- `mcp_server.enabled` sets whether the daemon starts its MCP server automatically. It accepts true or false and defaults to false. You can also start the server explicitly with resolute mcp server start. Only you may set it; a project cannot.
- `mcp_server.unix_socket` sets the Unix socket path used when the MCP server listens over Unix transport. It is a string with no declared default. Omitted or empty uses mcp.sock under the data root. Only you may set it; a project cannot.
  - A configured path is used as written. Use an absolute path to avoid dependence on the daemon working directory.
  - A path already holding something that is not a socket refuses to start the server rather than replacing it.
  - A path longer than a Unix socket path may be (107 bytes), or one on a filesystem that cannot hold a socket, is refused with the same words as the daemon's socket, naming `mcp_server.unix_socket`.
- `mcp_server.sse_port` sets the port used when the MCP server listens over SSE transport. It is a whole number from 1 through 65535 and defaults to 17777. Only you may set it; a project cannot.
- `mcp_server.websocket_port` sets the port used when the MCP server listens over WebSocket transport. It is a whole number from 1 through 65535 and defaults to 17778. Only you may set it; a project cannot.
- `mcp_server.allowed_origins` lists browser origins admitted by the MCP HTTP and WebSocket listeners. It is a list of strings with no declared default. Only you may set it; a project cannot.
  - Omitted or empty refuses requests carrying an Origin header. Requests without that header pass this check.
  - Entries match without regard to case; * permits every origin.
- `mcp_server.rate_limit_per_client` limits requests from each MCP client in a resetting one-second window. It is a whole number from 1 through 100000 and defaults to 10. This is separate from the shared global limit. Only you may set it; a project cannot.
- `mcp_server.ring_buffer` limits the outbound messages queued for each connected MCP client. It is a whole number from 1 through 1000000 and defaults to 1000. A full queue drops the oldest message and sends a stream-gap notice. Only you may set it; a project cannot.
- `mcp_server.call_timeout_secs` sets a hard limit for an external tool call or resource read routed through a session, when you configure it. It is a whole number from 1 through 86400. Only you may set it; a project cannot.
  - Without it, after 300 seconds the waiting client receives a notice through notifications/message. The call continues and its eventual answer is delivered.

**Commands.**

```
resolute mcp list | reconnect <name> [--session <id>]   servers you have configured
resolute mcp add <name> [--transport stdio|unix|sse|http|websocket] [--command <program>] [--args A,B] [--url <url>] [--socket-path <path>] [--trust full|trusted|read-only|ask-each]
                                               write a server's block into your config.toml
resolute mcp remove <name>                     take a server's block out of it
resolute mcp status [<name>]                   each server's trust, start and connection
resolute mcp serve                             stdio bridge for an MCP client
resolute mcp server start | stop | status | clients
resolute mcp server token generate [--trust operator|monitor|limited] [--tools A,B] [--projects PATH...] [--relay-source SERVER]
resolute mcp server token rotate <id> | revoke <id> | list
resolute mcp relay list | enable <id> | disable <id> | status | test <id>
```

**Adding and removing servers.**

- When config.toml holds no `mcp.servers.<name>` block for the name, `mcp remove` says nothing was removed from it instead of reporting a removal.
- When the server is declared in another configuration layer, a refused removal names that layer and its file, so you remove it there.
- A configured server whose name contains `.` is not started. You are told to rename its `[mcp.servers."<name>"]` table to a name with no `.` (for example `my-server`), or to remove it with `resolute mcp remove <name>`.
- `reconnect --session <id>` reconnects the server inside that live session rather than the newest.

**Stopping the server.** `mcp server stop` ends every connection the server had admitted and tells each one why. The stop lasts until the daemon next starts. With `mcp_server.enabled` true, that start (a restart, an update, or socket activation at login) brings the server back with the same tokens. Set it to false to keep the server off.

**Tokens.**

- `token revoke` ends the connections holding that token before they can send anything more.
- A token is `operator` unless `--trust` says otherwise.
- `--tools` names the only tools a `limited` token may call. It is refused with any other trust.
- A `limited` token reads a resource through `tool.read_resource` only when its `--tools` names `resources/read`.
- A `limited` token reads a project's memory (`memory.search`, `memory.summary`) only when its `--tools` names `memory` and its `--projects` list names that project. Native `memory` calls through `tool.call` use the target session's project and obey the same project list for every action.
- Project paths are resolved to their canonical directories when issued and compared exactly when read. A grant for a parent directory does not grant every project beneath it.
- A token without project grants, including an older limited token, reads no memory.
- Rotation preserves the project list.

**Granting memory access.** Issue a new token with existing project directories, for example `resolute mcp server token generate --trust limited --tools memory --projects ./project-a ./project-b`. Install it in the client, then revoke the previous token with `resolute mcp server token revoke <id>`.

- You choose the intended directories. Aliases are resolved before the grants are saved.
- To change projects, issue a new token rather than rotating the old one.
- If a session's project directory is missing, restore it or start a new session in an existing granted project.
- A missing path after `--projects`, a path that is not a directory, and `--projects` with another trust level are refused. Supply existing directories on a limited token, or omit the flag for another trust level.

**What a limited client's memory calls reach.**

- Limited `memory.search` and `memory.summary` calls read only the `project` partition. They never sweep shared memory.
- An explicit `project` partition, including in native memory calls, is refused when the directory is unregistered or its project was removed. Create the intended project, or restore the removed one, on the Projects page before retrying. No shared partition is substituted.
- Limited native memory calls accept only the `project` partition. An omitted partition is set to `project`, including in an agent session, so agent memory is never added implicitly. Read agent memory in your own client when needed.
- Native memory reads also require the session's stored memory key to match the canonical directory that was checked.

**What else a limited client sees.**

- A limited client's session list, live events and replayed events are confined to its granted projects, for every tool.
- The same project grant is required for mode.status and for scoreboard.get and scoreboard.history.
- The scoreboard resolves a requested directory to its canonical path before checking its grant. An alias for an allowed directory is allowed, and a different project is refused.
- If the intended project is missing from the token, issue and install a replacement limited token with that existing directory in --projects, then revoke the old token.
- Finished sessions are checked against their saved metadata.
- Each live event checks the client's current token grants, including after authentication changes on an existing connection.
- A missing or unreadable session record, a missing directory or a redirected project path is refused. Restore an unreadable record from a trusted backup, or start a new session at the intended canonical project directory. Changing a path does not transfer old session history to another project.

**Scoreboard files.** Scoreboard reads refuse links and non-regular files at the project’s .resolute/project.toml and .resolute/metrics.jsonl, including a linked containing directory. Preserve the named path and restore the intended regular project file before retrying. A scoreboard manifest must be a regular UTF-8 .resolute/project.toml no larger than 4 MiB. If it is missing, oversized, not a regular file or cannot be parsed, restore or repair that manifest before retrying. The read makes no change to it.

**Prompts and status.**

- The prompt library (`prompt.list`, `prompt.get`) is global to the data root. A limited token whose `--tools` names `resolute/prompts` may read the entire library; its project list does not partition that library.
- A `monitor` token reads neither memory nor prompts.
- A `monitor` or `limited` client reading a session's status is not shown the permission question that session is waiting on, or the question it is asking you. Only an `operator` client sees what you are being asked to decide.
- Such a client can subscribe to a session that is running. A stopped session is picked up again only by an operator (`resolute resume <id>`).

**Relay commands.** `relay status` lists the rules that are currently enabled. `relay test <id>` connects both ends of a rule and checks it without enabling it. It checks the rule's named entries against the target's tool list. Protocol methods such as `resources/read` and `sampling/createMessage` can be reported as missing tools even when their relay path is available.

See [the integration guide](api.md) for what the server exposes.

### Configuring a server

Each server you connect to is a block in your config:

```toml
[mcp.servers.github]
command = "github-mcp-server"
args = ["--stdio"]
trust_level = "full"        # full | trusted | read-only | ask-each
auto_connect = true         # false: configured, not started until you say so
subscribe = true            # false: its resources are not subscribed to

[mcp.servers.github.env]
GITHUB_TOKEN = "<your token>"
```

#### Where a stdio server runs

Operator-configured stdio servers run with your account's access, outside tool confinement. Their working directory defaults to `/`, so `npx` does not search the session project's `node_modules` and Node does not resolve relative entry scripts there.

Node's global module lookup is disabled by default. At each stdio server start or reconnect, an explicit server environment or the operator's `tools.environment` can authorize `NODE_PATH` directories outside the session project, agent scratch and paths writable through a current grant. Only existing absolute directories with UTF-8 resolved names are kept, with aliases resolved; entries inside or containing any of those writable roots, relative entries and missing entries are removed. A read-only grant does not make a directory writable. Inherited PATH and HOME lookup routes must not follow links through the project. These paths are enabled only when `HOME` names an existing absolute directory whose path does not enter the project and neither enters nor contains agent scratch or paths writable through a current grant. Its `.node_modules` and `.node_libraries` folders, with aliases resolved, neither enter nor contain the project, agent scratch or paths writable through a current grant. Other declared `NODE_OPTIONS` are preserved; an explicit `--no-global-search-paths` still disables these paths. Otherwise `--no-global-search-paths` remains in `NODE_OPTIONS` and requires Node 16.10 or newer; upgrade an older configured runtime if that guard prevents startup.

The guard does not disable npx's local package lookup, which is why the default working directory is also outside the project.

- Use installed code with absolute paths, or set `working_directory = "/absolute/trusted/folder"` in that server's `[mcp.servers.<name>]` table when it needs a particular folder.
- An explicit project folder authorizes loading its local packages and relative scripts with your access.
- Python servers receive `PYTHONSAFEPATH=1` only when their effective canonical working directory lies inside the canonical session project. Python then omits the working or script directory from the import path.
- Installed scripts retain sibling imports when run outside the project.
- Explicit module search paths and explicit script arguments remain your responsibility.

#### What a server's environment holds

A server receives what its `env` block declares, plus what every program a tool runs is given: the variables that decide how any program runs, and the names listed in `environment` under `[tools]`, as "What a tool's environment holds" describes.

- **Nothing else in the environment reaches it.** A credential you export in your own shell stays in your own shell. A server that needs one is given it here, where you can see which server has it.
- **PATH.** The PATH a server is given leaves out relative folders and every folder inside the project it works in, because a tool can write there. A server kept in the project is named by its path, or its `env` block sets PATH. When the project is your home folder, or a folder that holds it, only the relative folders are left out.
- **Who can read the block.** An approved unlocked dashboard and `resolute config show` on the machine show a server's `command`, `args`, `env` and `url`. A `secrets:` or `${NAME}` reference is shown as written and never resolved. A provisional page cannot read configuration until the user password is entered.

#### Credentials and secrets

A stdio server is not started when its startup arguments contain a recognized credential, including a resolved secret or environment reference. The refusal is reported on first connect and named reconnect.

- Put the credential in the server's declared `env` block instead. Process arguments are public to other local accounts, while its environment is private to the account running it.
- A credential given as a path to an existing file, or as a `*_file`/`-file` path, is not refused.
- For a pattern false positive, add the exact matched text to `[redaction] allow`.

Tool arguments are checked for configured secrets before they are sent to any MCP server, including a local one. A local server is still somebody else's code. An `env` credential does not allow the model to send a configured secret in tool arguments.

#### Server names and tool discovery

The name in the block header is the name the agent sees. A tool is offered to the model as `mcp__<server>__<tool>`, and the server is read back out of that name to route the call. A server name containing `__` leaves a qualified name that cannot be read back. Such a server is not started, and `resolute mcp list` says why, rather than starting a server whose every tool the model is shown and cannot call.

Tool discovery follows the server's continuation cursors until the list ends. Discovery is refused, with a reason that names the server, on any of these:

- a repeated cursor
- a list still unfinished after 1000 pages
- more than 64 MiB of tool declarations
- a continuation cursor over 64 KiB
- a list that takes more than 120 seconds to read

Ask the server's author for a list that ends. These bound a broken or hostile server. They do not limit how many tools a server offers.

#### Trust levels

`trust_level` decides how often you are asked:

- **`full`** asks the first time a tool that would ask by default is used (one that writes, say) and remembers your answer for the session. It runs a tool the server declares read-only without asking, except a tool the server added after Resolute first saw it, which is treated as a write until the operator has answered a question for it.
- **`trusted`** never asks.
- **`ask-each`** asks every call.
- **`read-only`** permits **only read-class tools** and refuses the rest.

**What makes a tool read-class is the server's own declaration.** MCP lets a server annotate each tool, and Resolute reads two of those annotations:

- `destructiveHint: true` classifies the tool as write-class.
- `readOnlyHint: true` classifies it as evidence-class.
- A tool that declares neither is write-class outright. There is no argument to inspect on a tool somebody else defined, so the fail-safe is the whole answer rather than a starting point.

So a `read-only` server admits only the tools that say they are read-only. A tool the server added after Resolute first saw it is treated as a write, and refused, until the operator has answered a question for it. When it refuses one, it tells you by name, including which key to change if you meant to trust it.

A third annotation, `idempotentHint`, is not about permission at all. It tells the staleness guard the tool can be safely re-run. If a file an MCP tool read is later overwritten and you retrieve that result, an idempotent tool is re-run for fresh content instead of handed back with a stale label.

#### Connecting

**`auto_connect = false` means the server is configured and not started.** `resolute mcp list` still shows it, says the key that held it back, and gives you `resolute mcp reconnect <name>` to start it when you want it.

**A server's resources are subscribed to when it connects, if it offers subscriptions.**

- Updates arrive as `mcp_resource_updated` events.
- A server that lists resources without offering subscriptions is not asked.
- `subscribe = false` turns subscriptions off for one server.
- Each subscription counts against that server's budget, 50 by default.
- Resource lists are followed across pages, up to 20. When a later page fails, a continuation repeats or the limit is reached, the session is told that the remaining resources were not subscribed.

**All four transports connect.** `transport` accepts `stdio`, `unix`, `sse` and `websocket`. `http` is read as `sse`, and `ws` as `websocket`. A server on any of them starts:

- `stdio` runs a local command.
- `unix` opens `socket_path`.
- `sse` and `websocket` open `url`, with `auth_token` if you set one.

A value that is none of them is refused when the configuration loads, and the message names the accepted values.

**A remote server's credential is a bearer token, and it can be an OAuth one.** `resolute mcp auth <name>` stores a token for a server in your secrets file.

- The token is sent only over `https` or `wss`, or over plain `http` or `ws` to this machine.
- A server with a token and a plain address elsewhere is refused before anything is sent, and the refusal says to use `https` or `wss`.
- A `stdio` server has no request to carry a token. Put its credential in the server's declared `env` block or an approved private credential file, never in `command` or `args`.

For a server that issues OAuth tokens, name its token endpoint and your client id, and store the refresh token as a secret:

```toml
[mcp.servers.tracker]
transport = "sse"
url = "https://mcp.tracker.example/sse"
oauth_token_url = "https://auth.tracker.example/oauth/token"
oauth_client_id = "resolute"
```

A token endpoint that also wants a client secret takes `client_secret` in the same block, sent with each refresh.

- When the server refuses the access token, Resolute exchanges the refresh token for a new one, keeps the new tokens in your secrets file, and tries once more.
- A refresh the endpoint refuses, or a second refusal, marks the server `needs-auth` and says to run `resolute mcp auth <name>`.
- Inside a session, `/mcp-auth <name>` takes the new tokens without echoing them and connects the server again.
- The token endpoint must be `https` unless it is on this machine, so a refresh token never crosses the network in the clear.

**`scope = "global"` gives a server the daemon's lifetime** instead of the session's, so it is connected once and shared. It cannot apply to a `stdio` server. That is one local process with one stdin, and a second session cannot share it. A `stdio` server asking for it is told so on its own row and keeps the session lifetime. Point it at a socket or a url to make the key mean something.

**How often a server is checked is yours to set.** A turn pings each server as it starts to find out whether it is still alive, no more often than the interval below, whatever the pace of your turns. Three failures in a row mark it dead:

```toml
[mcp]
health_check_interval = 30    # seconds, the default; 0 checks every turn
```

#### When a server's tools change

**A connected server can gain or lose tools while you are working.** If a server announces a change, Resolute re-reads its tool list at the next turn. New tools become available immediately, each treated as a write until the operator has answered a question for it, withdrawn ones stop being offered, and both are said out loud. Nothing needs restarting.

- A re-read at the start of a turn waits at most 20 seconds. A slower list keeps the tools the session already had, says so once, and is read again when the server next announces a change.
- There is no limit on how many tools a server, or all your servers together, may offer.
- Each tool is bounded: a description of at most 8 KiB and an input schema of at most 32 KiB.
- A tool past a bound, or one whose name is not a safe identifier, is not registered, cannot be called by name, and is named with the reason. Those notices are said once for each change of the list, not again every turn.

#### Finding tools among many

**However many tools you connect, the model finds the ones it needs.**

- **Few tools.** While the servers a session connects offer 32 tools or fewer in all, and their declarations take no more than a quarter of the model's context window, every one is shown to the model.
- **More tools.** The model is shown its own tools and FindTools. FindTools searches every connected server's and plugin's tools by the words in their names and descriptions, and makes the matches available for the rest of the session.
- **How many go with a request.** At most 64 found tools go with any one request. Fewer go when they would pass a quarter of the window or the 128 tools some providers accept. The one used least recently leaves first and comes back when it is found again.
- **Kept with the session.** The found tools come back when the session is resumed.
- **Sub-agents and agents.** A sub-agent finds its own. An agent whose tool list allows any server tool is offered FindTools unless the agent disallows FindTools.
- **Calling without finding.** A call to any tool a connected server lists works whether or not it was found first, and asks the same questions. A name no server lists is refused before anything is sent.

### Devices in the house

Smart-home setup is a scaffold in Settings > Devices. Name the device, select its type and choose a security level:

- **low** does not ask.
- **high** asks the ordinary Allow/Deny for every call, without a password.

The named records are kept in `smart_devices.json`.

- Adding or removing these home-device records through the daemon requires Admin; listing them requires Read. An approved password-unlocked dashboard already has the operator access needed.
- A caller refused for its level asks the operator to make the change from that dashboard or the machine.
- Native path-writing tools and Snapshot restore refuse changes to this operator-owned record. Change security through Settings > Devices.
- This file guard does not inspect Bash writes. A shell with write access to the data root can change it, just as it can change other operator files such as `identity.md`.
- Resolute provides no native Wi-Fi connection.

For an operator-configured MCP device server, the `device_types` mapping identifies the **name** of the device record for each tool:

```toml
[mcp.servers.house]
command = "house-mcp"
devices = true
device_types = { lights = "Living room lamp", set_temperature = "Hall thermostat", unlock_door = "Front door" }
```

- The mapping is operator-owned; a project cannot change it.
- Plugin type labels and call arguments cannot select a low-security record.
- An unbound or unknown device asks as high security until the operator selects its named record.
- A malformed, unreadable or ambiguous record refuses the action and names the repair.
- Comfort/appliance/safety overrides do not decide calls, and per-type tier settings are not supported.

**The low-security allowance.** A low-security device runs without asking only up to an allowance in any rolling 10 minutes. The allowance is set by its type in Settings > Devices:

- a light, TV or voice assistant: 30 calls
- a thermostat, lock or alarm: 4 calls
- any other type: 10 calls

A record without a `type` gets the allowance of 10, so set `type` on locks and thermostats.

- **The count belongs to the named record**, so every tool mapped to that record shares it. Map one record per physical device. A generic tool mapped to one record (a scene that reaches several bulbs, for example) spends that record's allowance across everything it reaches.
- **Reads are not counted.** A call is a read by its plugin manifest, by the server's own `readOnlyHint` on a tool it offered when you configured it, or by an answer you have since given for it.
- **Any other call is counted** when it is admitted to run, unasked or approved, and never when it is refused.
- **Past the allowance**, the call asks the high-security question without using the safety-question burst limit. After 5 such questions about one record in 10 minutes, calls to it are refused without asking until the window drains. The refusal names the record and the count.
- **A device-woken session past the allowance** is refused instead of asked.
- **The count survives a daemon restart.** It is kept in a locked file per record under `device_frequency/` in the data folder.

These allowances are a backstop. Authors of a device server should enforce their own limits for what their devices can safely take.

**High-security questions are for one call only.** Standing grants, session grants and Rebel Mode do not cover them. A device-woken session and its descendants cannot act on a high-security device, and the causal-chain burst limit remains in force. An agent still needs home-device access before using either security level.

### What a plugin declares about its own tools

A plugin's manifest can say what class each tool is and how many times it may be called in a session:

```toml
[[tools]]
name = "list_notes"
action_class = "evidence"    # evidence, write or neutral; anything else is taken as write, with a warning
budget = 20                  # calls per session
device_type = "lock"
```

- **`device_type`** marks a physical-device tool. The operator-owned named record selects low or high security.
- **`action_class`** decides whether you are asked before the tool runs, and it is the same answer the log records for the call. A plugin tool the manifest does not list **is write**, whatever the server annotates. That is the fail-safe: it asks.
- **`budget`** is a default, not a fixed ceiling. **Anything you put in your own `[tool_budgets]` wins**, because your config beats a plugin's opinion about itself. Name the tool there the way the model sees it, `mcp__<plugin>__<tool>`: `mcp__notes__list_notes`, not `list_notes`.

A plugin's manifest can also declare arguments, environment variables and a call timeout, and all three are honored:

```toml
[command]
exec = "my-plugin"
args = ["--stdio"]           # passed to exec as they are
env = { MY_TOKEN = "..." }   # added to what every program a tool runs is given: HOME, PATH, LANG, TERM, TMPDIR, TZ, USER and the other runtime, locale and certificate variables, plus the names in [tools] environment
timeout_sec = 30
```

The `timeout_sec` field in `[command]` is optional.

- When written, it is a hard per-call limit. A plugin that misses it is stopped and scheduled for restart.
- Without it, a tool call past 30 seconds is backgrounded and continues. Its completed answer is kept in the session record and delivered to the agent at the next tool boundary.
- Startup negotiation is limited to `timeout_sec` when it is written, and to 30 seconds when it is not.

**The rest of a plugin's manifest is these keys and no others:**

```toml
[plugin]
name = "notes"                 # letters, digits, hyphens and underscores; no dot, no `__`
version = "1.0.0"              # required; any non-empty string
description = "Keeps notes."   # the one line a listing shows
created_by = "operator"        # who wrote it, kept as written
min_resolute_version = "0.1.0" # optional; an older Resolute refuses to load it

[permissions]
filesystem = "project"         # none, project, home or full; default none
network = "none"               # none, configured or full
network_domains = []           # configured network: narrows the session allowlist when the bridge is enforced
exec_subprocess = false        # confined: process creation is blocked; unconfined: declaration only
```

A plugin's `[permissions]` uses strings for `filesystem` and `network`, an array of strings for `network_domains`, and a Boolean for `exec_subprocess`. It does not use a skill's `read`/`write`/`temp` table.

**Full filesystem access and resource ceilings.** A confined plugin that declares full filesystem access still gets process and network isolation and resource ceilings.

- Cgroup control mounts are read-only inside tool namespaces. That includes bind aliases and controllers mounted under the project or a declared grant.
- The Landlock fallback refuses a writable scope that includes cgroup controls. Filesystem access does not let a confined tool change those ceilings.
- Without filesystem confinement, resource values are still applied where available, but a command with write access to cgroup controls can change them.

**A plugin with no filesystem access.** With `filesystem = "none"`, a confined plugin uses `~/.resolute/plugins/<name>/.private-root` as its writable data root. It does not receive your project as that root.

- Its package is mounted read-only, and it starts in the package directory.
- A private data root that is a symbolic link refuses startup.
- Sockets, FIFOs and other non-regular runtime nodes belong in `.private-root`, not in the plugin's code folder. A node left beside its code refuses discovery and restart.

**When your session ends the plugin is stopped politely**: SIGTERM, five seconds to finish what it was doing, then SIGKILL. A plugin that writes state on the way out gets to.

An MCP server started from `[mcp.servers]` runs as the leader of its own process group. Stopping it signals the whole group the same way, so a process the server started does not outlive it. A server a session starts works in `/` unless its `working_directory` is set, whichever directory the daemon itself runs in. A server that acts on the directory it is started in does not act on your project unless you point it there.

### While a server is working

**A server that reports progress is shown reporting it, as it happens.** MCP gives a server two ways to say something without being asked: a progress report and a log line. Both are put on your screen while the call is still running, named, so you can tell them from the agent's own output:

```
MCP server `indexer`: 40/100 (40%) - walking the corpus
MCP server `indexer` [warning] indexer.walk: skipped 3 unreadable files
```

Both are in the session log as well, so a replay shows the same thing.

**A call that runs a long time is put in the background rather than killed.** The agent is told the call is still going and to get on with something else. You are told when it finishes, and the server is left alone to finish it:

```toml
[mcp]
long_call_threshold = 120    # seconds, the default
```

- While a call is backgrounded, that server answers nothing else, because MCP is one question and one answer at a time. A second call to it is refused with the name of the call it is still running.
- If you end the session before the call finishes, Resolute says so rather than leaving you waiting for a line that is not coming.
- The backgrounded call is a background job with an `mcp_` id, and the agent is asked to give it a canary with Process `canary`.

**Plugin timeouts.** A plugin gets the timeout its own manifest declares.

- If its own call timeout expires while it is still running, Resolute stops it and schedules a restart.
- A plugin that reaches the dead health state after three failed checks is also stopped before recovery is scheduled.
- Recovery follows the plugin restart policy. It is not an immediate restart.

**An image a server returns reaches the model as an image only if the model sees images.**

- A PNG, JPEG, GIF or WebP is kept in the session's own store and named in the result as `[image: <description> - kept as <file>]`.
- A model whose manifest says `vision = true` under `[capabilities]` is sent the picture itself beside that line. Any other model reads the line.
- Only a file the session kept itself is ever attached, so a server cannot name a path and have it sent.

### When a server asks you something

A connected server can ask you a question mid-call, and Resolute puts it to you inline, named:

```
MCP server `deployer` is asking you a question.
Which branch should I deploy?:
```

You answer, the answer goes back to the server, and the question is recorded in the session log. **Your answer is not.** What you typed in reply to somebody else's server is between you and it. The log keeps the question, who asked, and how it settled.

**A server that asks your model for a completion is asked about first**, the same way, unless its `trust_level` is `trusted` or a relay rule routes the request.

- The request waits for your answer like any other question. It is refused only in a session nobody can answer at all.
- The time you take to answer is not counted against the call that is waiting.
- To route sampling to another server, enable a relay rule from the requesting server that admits `sampling/createMessage`. Its target must be live and declare sampling. Without such a target, Resolute uses the session model and the usual sampling approval.

**How long a question waits.** A server's question waits for you like every question in Resolute. Only `limits.question_timeout_minutes` gives it a deadline. When that runs out, the server is told `cancel` and the agent carries on without the input. A server that cannot wait that long gives up on its own side.

The one deadline of its own here is for a question the agent puts to a connected client:

```toml
[mcp_server]
elicitation_timeout_secs = 300      # how long one connected client holds the agent's question
```

When that client has not answered in that time, the question is not dropped. It stays open in the session for any window to answer.

**Who sees a server's question.** It is put to every window watching the session, a terminal attached to it or a page on the dashboard, and the first answer is the one taken. With none watching, it waits for one, from `resolute attach` or the dashboard.

**The agent's own question is the one that can go to a client.** An agent working unattended, woken by a task, a message or a schedule, routes what it needs to ask to a client connected to Resolute's own MCP server. The work then does not stall on nobody being at the keyboard. Only clients you have given `operator` trust are asked:

```toml
[mcp_server]
elicitation_trust_levels = ["operator"]   # the default
```

Widen it to let a monitoring dashboard answer, or set it to `[]` to switch the whole behavior off. With nobody eligible, the question waits in the session for an answer from any window, as every question does.

### What a server is allowed to see

A server can ask where it may work. It is told your project directory and nothing else: not your home directory, not Resolute's own tree, and not the filesystem. There is nothing to configure and nothing to switch on.

The other direction is off until you turn it on. If you run Resolute's own MCP server, clients that connect to it are told about the directories you named, and about none otherwise:

```toml
[mcp_server]
exposed_roots = ["/srv/shared/ledger"]    # empty by default
```

### Relaying between two servers

One MCP server can call a tool on another *through* Resolute, which brokers the call and applies the permission rules of both ends.

**What is logged.**

- A tool call admitted by a relay rule records its hop. Tool depth refusals also have a relay event.
- A resource read records its result or target error.
- Ordinary rule refusals, and resource reads refused before contacting the target, do not write a relay event.
- Resource relay records contain a digest and size rather than another copy of the returned resource body.

**Relay identity.** Issue the source a dedicated token with `--relay-source SERVER`. Only this operator-approved token binding supplies a relay identity; a client's display name supplies no relay authority. Token generation checks the configured source and displays the binding. An existing unbound relay is refused loudly, naming its rule and the token-generation command, so it cannot quietly bypass relay policy.

**Loops, depth and sampling.**

- A serial session refuses a callback from a server whose outer relay is still running, as a possible loop, before queuing it.
- The configured depth is an upper bound. The serial session does not promise nested relay execution.
- Sampling relays apply the more restrictive trust, a depth ceiling, and the rule's byte limit to both request and response.
- Read-only and ask-each sampling routes refuse, because there is no sampling permission prompt on that route.

**Nothing relays by default, and configuring a rule does not switch it on.** A rule is two named servers and the tools it permits between them:

```toml
[[mcp_relay]]
id = "github-to-slack"
source = "github-server"
target = "slack-server"
allowed_tools = ["send_message"]   # or ["*"]
max_depth = 3
result_size_limit = 65536          # bytes; a larger result reaches the caller as a stub
leg_timeout_sec = 30
total_timeout_sec = 120
```

`leg_timeout_sec` and `total_timeout_sec` set hard limits only when written. Neither supplies a default deadline. An unconfigured relayed tool call uses its target server's long-call notice and keeps running, and the answer is retained. Explicit rule deadlines and the turn's own time still hold.

Then, deliberately:

```
resolute mcp relay enable github-to-slack
```

**Effective trust.** Enabling prints the trust level of each end and the effective trust for relayed calls. That is always the more restrictive of the two, so a trusted server cannot reach through a relay to gain privileges on a less-trusted one.

- Where the effective trust is `read-only`, a tool that declares `readOnlyHint` without `destructiveHint` is relayed. A destructive tool, or one without a read-only declaration, is refused, as it would be if you called it directly.
- Each leg authenticates on its own credentials; nothing is shared across the relay.

**Relaying resource reads.** A rule whose `allowed_tools` names `resources/read` also lets the source read the target's resources through the relay, held to the same size limit and logged the same way.

- Resource relay is refused when the effective trust is `ask-each`, because this path cannot ask permission for each read.
- Resource reads use the target's call timeout. The rule's `leg_timeout_sec` and `total_timeout_sec` do not set their deadline.

**Refusals.** A call the rules do not admit is refused, and the refusal says which reason it was:

- no rule between those two servers at all
- a rule you configured and have not enabled
- an enabled rule that does not name that tool
- a rule that is not enabled and does not name that tool

The last two name the tools the rule does permit.

## Plugins

To build a plugin, follow the complete quickstart with `resolute manual build a plugin`.

A plugin adds capabilities to Resolute that it does not ship with: a tool, a data source, an integration. Plugins live in `~/.resolute/plugins/<name>/`. Each has a `resolute.toml` describing what it is and how to start it, the same file every skill, mode and agent carries.

`plugins.enabled.<name>` sets whether the named plugin is enabled; replace <name> with its installed name. It accepts true or false and has no declared default. An omitted entry enables the plugin, and false disables it. Only you may set it; a project cannot.

```
resolute plugins status      what is installed and how each one runs
resolute plugins list        each plugin, its version, and whether it is enabled
resolute plugins enable <name> | disable <name>   whether new sessions load it
/plugin-config            change how one runs
```

`plugins status` tells you when its check is incomplete:

- When the configuration cannot be read, it says the places in `plugins.sources` were not checked and points at `resolute config show`.
- When a source is unusable, it names it.
- In either case it still prints the report and exits nonzero, so a script can tell a complete check from an incomplete one.

### Where a plugin comes from

A plugin install makes a private copy before package verification and approval.

- The checks and the approval use that copy, and exactly those approved bytes are installed even if the source changes while you answer.
- Publication preserves the installed plugin's private runtime data when replacing it.
- A source that contains `.private-root` is refused. That folder is runtime state Resolute keeps, not part of a package.

`resolute plugins install` takes two things:

| Written as | What it is |
|---|---|
| `./a-plugin` or `/srv/pkg/a-plugin.tar.gz` | a directory or a `.tar.gz` archive on this machine |
| `a-plugin` | a bare name, looked for here first and then in the directories you list |

**Resolute does not download plugins.** To install one published somewhere else, download it first with your own tools, or ask the agent to, for example with `git clone <address>` or `curl -LO <address>`. Then name the directory or archive it was saved to. An address given to `resolute plugins install` is refused and told exactly that, and nothing is asked of it. That holds whether it starts with `https://` or any other scheme, or is written as `github:owner/name`.

**Where a bare name is looked for.** A bare name is looked for in the working directory first, then in the directories you list yourself, in the order you write them:

```toml
[plugins]
sources = ["/srv/shared/plugins"]
```

- Each entry under `plugins.sources` is the absolute path of a directory.
- Resolute ships none and knows of none. With nothing listed, a bare name is whatever is sitting in the working directory, and a name that is nowhere is refused and told what does work.
- A place that holds the name but no package is passed over rather than ending the search, and whichever directory the plugin came from is printed.
- Any `resolute plugins` command names back the entries it cannot use and why, so a line here either works or tells you what is wrong with it.
- An address is not a place to look either.

**Archive limits.** Two hundred and fifty-six megabytes is the ceiling on what an archive unpacks to, counted as it decompresses. An archive that expands to fill your memory is refused rather than held. Nothing an archive says about file permissions can make an installed file setuid or writable by anyone but you.

### What is recorded, and what it holds you to

An install records a row in `~/.resolute/plugins.lock`. The row holds the name, the version, where it came from, the digest of the package that was installed and of each of its files, and the signing key it was accepted under, if any. The file is yours to read and yours to delete.

- A plugin is loaded only when each of its files still matches the digest recorded for it.
- A row that records no file digests loads nothing, and says to remove the plugin and install it again.
- An entry that is neither a file, a directory nor a hard link (a symbolic link, a device node, a named pipe) is neither installed nor counted. Packing a directory does the same with one.
- If the package was copied but the lock file cannot be written, the install warns and still succeeds. Until that record is repaired, the installed package is reported as code from elsewhere.

**A version's bytes do not change.** When an install brings a version already recorded with a different tree, Resolute stops and asks, wherever the package was downloaded to.

- When what you have installed is still the tree that was recorded, it also tells you which files changed, which arrived and which are gone.
- When it is not, because you edited it, it says so and shows the two digests instead of a comparison against something nobody warned you about.
- Saying yes installs the new bytes and records them. Anything else leaves what you have alone.
- A run with nobody to ask, such as a script or a pipe, stops and prints the same account, so nothing installs code you have not seen.
- To start a version over, `resolute plugins remove` it first. Changes to its permitted reach still need re-approval.

#### When a plugin update widens what it may reach

Updates and reinstalls require typed re-approval when filesystem access, network access, allowed network domains or subprocess permission widens. The same confirmation is required if the previously approved manifest cannot be read, parsed or verified against its approval pin. Unchanged or narrower permissions do not need this extra confirmation; other install questions still apply.

To get past this block, review the permission changes or the reported problem with the prior approval, then run the install again interactively. Accept the requested reach only if you intend to grant it, and give the typed confirmation the prompt asks for. Without that confirmation, nothing is installed. If you do not want the wider reach, cancel and obtain a package with permissions you accept.

**A plugin is held to one signing key.** If a package's manifest and every file it declares verify against a key Resolute holds, that key is recorded. A key Resolute holds is one you put in `~/.resolute/keys`, or the one built into the binary.

- A later install signed by a different key stops and asks, showing both keys whole.
- One carrying no signature Resolute recognizes stops and shows the key it was held to.
- The name being the same does not mean the author is.
- A plugin that carries no signature Resolute recognizes is called third-party code when it is installed, wherever it was downloaded to.

**Removing a plugin.** `resolute plugins remove <name>` forgets what was recorded along with the plugin, and clears the key that says whether it loads, so installing it again starts from nothing.

- It also clears a record left behind by a plugin whose directory is already gone.
- It says "Removed plugin" only once all of that is cleared.
- When something cannot be cleared, it names what is still held, says that running the same remove again clears what is left, and exits non-zero.
- A reinstall whose copy fails leaves the plugin confined until it is installed again, and says so.

**A plugin is somebody else's code running on your machine**, so installing one asks you a question rather than deciding for you:

| Choice | What it means |
|---|---|
| **Confined** | Filesystem and subprocess restrictions apply. Network restrictions depend on the declared policy and the host's network isolation; the permission line says what is enforced |
| **Unconfined** | Full access to your machine, like anything else you run |
| **Cancel** | Nothing is installed |

There is no default. You pick, or you cancel, and a run with nobody to ask cancels. To install from a script, say which you mean on the command line:

```
resolute plugins install <package> --confined
resolute plugins install <package> --unconfined
```

`--unconfined` on the command line is the choice made in advance, so it does not ask you to type anything back. The sentence about full access is still printed.

Freedom LLM does not build, review or test third-party plugins, and the install prompt says so plainly. Choosing unconfined asks you to type `I understand` each time you choose it, at install or in `/plugin-config`.

**If your machine cannot enforce filesystem confinement**, the prompt says so and explains why, rather than offering a protection that would not be there. On such a host your only real choice is unconfined or cancel. A plugin you previously set to confined is **not started**: Resolute will not quietly run it unconfined because you asked for the opposite.

#### Network access for a confined plugin

- **`network = "none"`** blocks network access. A plugin declaring it keeps its syscall-enforced network denial and does not need the bridge waiver below.
- **`network = "configured"`**, when the host can isolate its network, uses the bridge and permits only the intersection of `network_domains` and your session's egress allowlist. An empty intersection permits nothing. When no egress allowlist is written, the plugin reaches only its declared domains, on port 443 unless a domain names its port.
- **`network = "full"`** still uses the session's egress allowlist at the bridge.

If the host cannot provide an enforced network namespace, or setting up its egress bridge fails, a confined server needing the bridge is not started. The refusal explains the missing host support and sends the operator to `resolute doctor` and `resolute setup`.

**The waiver.** To accept full account access instead, set `rebel.overrides.server_without_network_enforcement = "allow"` in your user config.toml.

- This explicit operator override starts a bridge-dependent server **unconfined** only when the host cannot set up network enforcement, with full filesystem and network access. Startup output, plugin records and server status say so.
- A host that can enforce the bridge keeps the server confined even if the override is still set, and tells the operator that the override was not needed. Repairing host support therefore restores confinement on the next server start without requiring removal of the fallback setting.
- A later confined launch fault is refused with its actual cause, rather than automatically retried unconfined.
- Project and system configuration cannot authorize this waiver. `blocked`, `confirm` and an absent setting keep the refusal.
- Remove the override and start a new session to require confinement again. A running session keeps its loaded configuration.
- Configured stdio servers already run unconfined by operator policy and do not use this setting.

#### Starting, crashing and restarting

A plugin is an MCP server, so its tools appear to the agent exactly as any other MCP server's do. A plugin is listed with the reason and not started when:

- its manifest will not parse
- it requires a newer Resolute than you have
- its name, version or files are no longer what was recorded when it was installed

**A plugin that crashes is restarted for you**, on a slower ladder than a configured MCP server gets and with a harder stop at the end of it. Resolute started the plugin, so Resolute supervises it: three restarts, waiting 4, 8 and 16 seconds, and then it is left alone for the rest of the session rather than restarted for ever.

- **The wait does not sleep the turn.** After it expires, the first eligible health check between turns, or the first call to one of the plugin's tools, attempts the restart.
- **A tool call made during the wait** is not executed and is told when the plugin is due back. The first call after the wait restarts the plugin and is told to call again.
- **The agent is told** the plugin stopped and restarts in a named number of seconds, and not to call its tools before a result says it is back.
- **A call the plugin died inside** returns `plugin_crashed` or `plugin_timeout` in `error`, and the supervisor's reason as the result's `reason` field.
- **A crash never takes the session down with it.**
- **Each step is logged** to the session log and to the daemon log, with the plugin, the attempt number and the exit code when there is one. A plugin killed for not answering, or ended by a signal, has none, and the daemon log says `exit_code=none`.

The counter is per session, not per crash: a plugin that dies every thirty seconds gets three attempts in total, not three every time. Change either number if the defaults do not suit the plugin:

```toml
[plugin_restart]
backoff_seconds = [4, 8, 16]
max_retries = 3
```

A *configured* MCP server whose process has exited is reconnected too, waiting 1, 2 and 4 seconds between attempts, and you are told which server came back and on which attempt. What differs from a plugin is the ceiling: three failed health checks in a row mark a configured server dead for the rest of the session. `resolute mcp reconnect <name>` is how you bring it back after that.

A call to a server that has stopped reading what it is sent ends when you press Ctrl-C or its time runs out, even while the request is still being written. If part of the request had already gone out, the connection holds half a message. The server is then sent nothing more until `resolute mcp reconnect <name>`, and each later call says so.

#### What a plugin was started with

**What each plugin was started with is printed when it starts.** That is at the top of the session, or at the first call to one of its tools when the session offered them from the cache without starting it.

- The startup report names the program being run, the names of environment variables declared by its manifest, and the permissions actually applied to it.
- What is enforced varies by host, so it says which. `fs=project (enforced)` and `fs=project (declared, not enforced on this host)` are different facts and read differently.
- `resolute doctor` answers the same question for the machine as a whole.
- Disabling or changing confinement affects future sessions. An existing session keeps the enablement and confinement it began with, including deferred starts and restarts.
- Plugin launch settings stay as loaded at session start. Permission restrictions apply before the next action.

**Install checks at each start.** Before starting or restarting a plugin, Resolute checks its install pins and package directory generation against the session's recorded installation. It refuses a plugin whose install record or package directory generation has changed since the session began. A new session discovers and verifies the installed package.

- A plugin may persist state and runtime caches in its own folder. Those writes do not change the session's installation identity or prevent a full respawn from reloading disk state.
- Installation and discovery still verify the complete file set against the install pins and any separate files recorded as found at upgrade. Added, linked or changed files can refuse discovery in a future session until the operator installs the package again.
- Runtime sockets, FIFOs and device nodes belong under `.private-root` for discovery.
- The directory is held for the session, but execution still opens paths after the final check. Concurrent replacements in that interval are not atomically excluded.

**Python bytecode.** Resolute sets `PYTHONDONTWRITEBYTECODE=1` when launching a plugin unless its manifest's `[command].env` sets that variable, including an empty value. Ordinary Python imports therefore do not create bytecode beside the installed code by default. The plugin's author can keep runtime caches, environments and state in `.private-root`, or the operator can install it confined so its package folder is read-only.

**Upgrading a legacy unconfined install.** At the first discovery of a legacy unconfined install record, Resolute records additional regular files already present as found at upgrade, with a notice naming them.

- Those digests are kept separately from the original install pins and do not establish that the files were installed or publisher-verified.
- Packages with these additional upgrade files are reported as unverified.
- This compatibility step happens once; later additions or changes still refuse discovery.
- Changed original files, links and non-regular nodes are not accepted by it.

**Cached tools** are reused only when the plugin's version and fingerprint match. The fingerprint covers the package tree and, when the `exec` under `[command]` names an executable path, that executable's bytes. A code change in the package invalidates the cache without a version change. An executable named only through `PATH` has no separate executable-file digest.

### What the permission prompt covers

When a plugin's tool asks permission, the prompt names the plugin, its package tier, whether it is confined, and what it declared it can reach. Two words that sound alike are kept apart there, deliberately:

| | |
|---|---|
| **Package tier** | Which signing key verified the package: `core-verified`, `community` or `unverified`, or `local` for one on this machine with no publisher. Derived from the signature every time it is shown, not read back from a file inside the package |
| **Server policy** | How much the plugin's server is asked about. A plugin runs at `full`; `trusted`, `read-only` and `ask-each` are settings for a server in `[mcp.servers]` |

**The prompt gates what the agent asks for, and that is not the same as containing the plugin.** An unconfined plugin runs with your full access and at the daemon's own user id. It does not have to ask the agent to do anything, so the prompt is not a boundary against it. Confinement is what makes the prompt meaningful for third-party code. Resolute never describes the prompt as containment for an unconfined plugin.

A server set to `trust_level = "trusted"` is never asked about for permission. An argument that matches a catastrophic pattern still stops or asks, as it does for every tool. Trusting a server is a legitimate choice and the most consequential one in the config file, so `resolute plugins status` and `resolute doctor` both name every server it is set on.

## Projects

A project is a folder. A project organizes work and its configuration; it is not an access boundary. An approved dashboard, the terminal, and an operator or monitor MCP token reach every project. A limited MCP token reaches only the projects it was granted.

**What a project holds.** A project's board, what is asked of it and who is doing what are kept in `.resolute/` inside it. Each file appears when something first needs it, so a new project holds only the first two:

- `context.md`, the project's instructions, which every session started in the folder reads. It is written when the project is made.
- `project.toml`, the project definition (see below). It is also written when the project is made.
- `project-log.jsonl`, the record every board is worked out from. It is written by the first board action: a goal added, a card assigned, a note left.
- `config.toml`, the project's own settings. It is written when a project setting is first saved.
- `metrics.jsonl` and the scoreboard. They are written by the first accepted Report.

A file not there yet is not missing: `resolute project list` shows such a project with an empty board.

**The list of projects.**

- The Projects page lists every project made from the page or with `project.create`.
- When `projects.json` cannot be read, the page and `resolute project list` say so instead of listing nothing, and the command exits 3.
- A listed project whose folder is gone says Moved or missing. Making a new project of the folder at its new place would start that one fresh, with nothing of this one.
- A folder sessions ran in that Resolute holds no project for is shown apart, under History, as history only: its sessions, and no project action. That happens when its project was removed, or its folder was moved or replaced.
- A board read adds a folder to the daemon's watched list only when it appears on the Projects page, including through an ended session. Reading a board in another folder does not add it to that list or displace a listed project.

**File limits.**

- Manifest reads refuse symbolic links in the project's .resolute/project.toml or its path within the project, and require a regular UTF-8 file no larger than 4 MiB. This applies to session startup, project listings, reporting and scoreboard reads. Preserve a refused manifest and restore the intended file within the project before retrying; do not point it at another project's records.
- Project configuration edits refuse the project’s .resolute/config.toml if it is larger than 4 MiB. Preserve the file, reduce its configuration below that limit, and retry the edit.

**Making one.** From the Projects page, give a name or choose a folder already on this machine.

- A name makes the folder in `stores.projects`, `~/Projects` unless set.
- A folder is typed as an absolute path or starting with `~/`.
- Choose a template: `none`, `code`, `research` (adds `sources/` and `notes/`) or `writing` (adds `drafts/` and `notes/`).
- Every template, and a folder made a project where it lies, starts with `.resolute/context.md` and a minimal `.resolute/project.toml`. A file of either name already there is kept as it is, never written over.
- The `code` template's `context.md` tells the agent to run `git init` first when work begins in a folder with no Git repository, its own or one enclosing it, and to tell you it did. Resolute does not make the repository itself.
- A name that is a folder already holding work, or that a file already holds, is refused. For a folder, choose the folder itself instead.
- A folder that is or holds Resolute's own data cannot be a project.

**The board.** Everything on it is one of four actions, the same for you and for agents:

- add a goal or a card with the checks that make it done
- assign it
- pass a check
- leave a note

From a card you assign it, pass or un-pass its checks, and drop it. The page shows:

- **What needs you**, with borders by what each item holds up: red, something waits on it now; amber, it will hold something up; sage, nothing waits.
- **Where the work stands**, with a report behind each card.
- **The board** by goal, by owner and by shift, with the log behind it.

**How the board's log is protected.**

- Every line of the log is sealed with `project-log.key` in your data root. A line the daemon did not seal, or that the card model does not allow, is not read and is counted as unreadable.
- Keep that key. A backup of the data root carries it, and without it every line of every project reads as unreadable.
- Resolute also keeps each board's last record number, and the number it begins from, in your data root (`project-board-marks/`, where a session cannot reach). It writes them after each record is safely in the log.
- A board whose log has lost records is shown partial with the missing numbers named, and takes no new record, so new records are never numbered as if nothing had been lost. Lost records include its first record, one taken from the middle, the newest ones taken off by a log put back from an older copy, or the whole log deleted.
- To recover, restore the log from a backup that reaches the last number named. A restored log that stops short of it helps only with the numbers it holds.
- Or accept the loss with `resolute project reset-seq <project folder>`. It runs only at your own terminal, never from a session's tool, and records your acceptance as a sealed note on the board. New records follow it.
- A project exported, backed up or imported without `project-board-marks/` starts its mark from its own log.

**The coordinator.** What you ask of a project, in the page's Ask box or with `project.ask`, goes to its coordinator. That is one session per project, started in the folder when none is running.

- It opens on the board and the newest handoff, keeps the board with the Project tool, starts workers, asks you when a choice is yours, and writes a handoff before it stops.
- When a request finds the coordinator's context three quarters full and its turn finished, the daemon ends that shift and starts a fresh coordinator. A request that arrives while it is still mid-turn is given to it, so two coordinators never work the board at once.
- If one ended without a handoff, the next request starts a fresh coordinator, and the daemon writes a handoff for the last one from the log under its own name, `Resolute`.
- A request is refused while the coordinator waits on an answer to its own question. Answer that first.
- A request is also refused, starting nothing, while `coordinators.json` cannot be read, and the board says which file to repair.

**Coordinator bookkeeping.** The data root holds `projects.json`, the list of projects, and `coordinators.json`, which names the session that coordinates each held project id.

- A removed project, or a folder that is no longer its own, returns no coordinator.
- `coordinator-project-claims.json` freezes ownership of the legacy rows present at capture whose keys name a held folder exactly. A later row or an unmatched alias is left unassigned.
- Conflicting legacy and id-keyed rows are preserved for the operator to reconcile while Resolute is stopped.
- A failure to read that ownership bookkeeping refuses coordinator access but does not prevent a project-list change.
- Unowned legacy rows are preserved and reported once per process. Keep a copy and remove the exact unneeded key from `coordinators.json` while Resolute is stopped, or restore the matching project list and ownership journal together.
- Viewing a board first settles the project list if needed, and that settling can take the claims writer lock. Once the list is settled, viewing takes no coordinator or claims writer lock and leaves both files unchanged. Assignment and removal perform migration.
- Listing projects creates no coordinator ownership journal or lock when neither coordinator file exists.
- Removing a project by id clears its coordinator and captured legacy rows before the entry is removed.

**A session in a project.** Every session started in the folder of a project Resolute lists is told, with its instructions:

- **The project's name.** That is the `name` in its `.resolute/project.toml` when that loads, and the folder's name otherwise. The Projects page, the project page, `resolute project list` and `show` and the coordinator are told the same name.
- **The board.** Its goals and open cards, its open questions and what waits on you, or that the board is empty.
- **A standing instruction to keep the board itself.** It agrees the goals with you and records them, breaks each goal into cards whose checks say what done means, and takes or assigns a card before working on it. It passes a check only with its proof, records rulings and questions, drops what is no longer wanted, and leaves a handoff note before it stops.

On an empty board it asks you for the project's goals before it starts work. What it is told of the board is renewed at each of your messages, and the agent is told when it changed.

- A session started in the folder when no coordinator is at work becomes the coordinator. If the last one ended without a handoff, the daemon writes one for it from the log.
- A worker a session starts with Spawn never becomes the coordinator.
- `project.coordinator` makes another session running in the folder the coordinator.
- Each board action is part of a shift (actions less than three hours apart). The briefing's Last time and Done fill once a session works the board, and its handoff is the shift's report.

**Closing, removing or deleting one.**

- **Close.** `resolute project close <path>` (or `project.close`) closes a project. It leaves the Projects page's list, and `resolute project list` shows it under Closed projects. Its folder, board and history are kept. `resolute project reopen <path>` brings it back. New project at a closed project's folder does not reopen it: it is refused and names Reopen.
- **Remove.** `resolute project remove <path>` removes it from Resolute. It leaves the list of projects and the record of coordinators, the folder is not touched, and a session run there later does not list it again.
- **Bringing a removed project back.** Making a project of the folder again brings it back, with its id and private memory. That takes admin. On a page signed in short of admin, New project is refused; sign in with the user password or use the page on this machine's loopback address.
- **Delete.** `resolute project delete <path>` deletes the folder too. It says what it will delete, the folder with its file count and size, and asks you to type the folder's name (or takes it as `--name <name>`). It needs the daemon running, so it can check for open sessions.

Reopen, close and remove change a project only if its status, checked when they write, is one they may change. One removed meanwhile stays removed, and the refusal says what changed.

**What a remove clears.**

- A remove clears the coordinator record only once the project is recorded as removed.
- It holds the share's lock throughout, so no share can start for a project being removed.
- A copy Resolute held ready to share the project is deleted from Resolute's data folder once the remove has succeeded. Sharing it again makes a fresh one.
- A remove is refused while a share of the project is running.
- If a remove stops part way, it says so, and removing it again finishes it.

**When a delete is refused.** Nothing is deleted, and a new plan is asked for, when:

- a session is open in the folder, in any folder inside it, or in any folder that holds it, listed as a project or not
- the name is typed wrong
- the folder is not a project Resolute lists
- the folder holds another filesystem mounted inside it
- the folder is itself a mount point, or holds another filesystem or a bind mount inside it
- the folder is or holds Resolute's own data or your home folder
- the home folder of the account Resolute runs as cannot be read
- the folder at that path is no longer the one the plan showed (moved, replaced or mounted over since)

**When a close or remove is refused.** Close and remove are refused for a folder that is not a project Resolute lists, and while a session is open in the folder or in any folder inside it. End those sessions first.

- A session in a folder that holds the project does not stop a close or a remove, since neither changes anything it uses. It does stop a delete, whose files it could keep writing.
- These commands go through the daemon when one runs (at `daemon.socket_path` if you set it). The daemon counts the sessions it runs and those recorded on disk, in the folder or beneath it.
- With no daemon running, `resolute project close` and `remove` act in your terminal and count the sessions recorded as open on disk. That can be a record a crashed daemon left. The refusal then says to start the daemon and end each with `resolute kill <session>`.

**While one of these is under way.** While a project is being closed, removed, deleted or accepted, no session starts in it and no board write lands in it. The act waits a moment for one already starting. Every Resolute process on the data root sees that, the daemon and a command in your terminal alike, through `projects-under-way.json` in the data root, which holds only what is under way at that moment.

**What a closed or removed project takes.**

- A closed project takes no new session, in its folder or in any folder inside it that is not a listed project of its own. It takes no ask of its coordinator, board change or project setting until it is reopened. Its board still reads.
- A removed project takes no ask, board change or project setting.

**Its identity, and moving one.** Resolute gives each project a random id, kept only in your data root's `projects.json`, never in the project folder. It finds everything that belongs to the project by that id: its share, whether it is closed or removed, and its board, whose every line is sealed together with the id.

- **A folder becomes a project only when you make it one.** A `.resolute/` folder, a board or a `project.toml` copied into a folder does not make it one, and a board copied from another project does not verify there.
- **Resolute records each project's folder itself**: its filesystem, its inode and, where the filesystem keeps it, the time it was made.
  - A restart that renumbers disks changes none of these on a filesystem that reports its own id.
  - An identity an earlier release recorded holds the device number until Resolute records the folder again. If the disk is renumbered before then, the project is held for you until you accept it.
- **Resolute also records the first line of its board**, which is written when the project is made. It shows only in the board's record, never as a card or a note.
- **A different folder made later at a project's path**, with no copy of the board in it, is not that project and has none of its share or status, even before its first card.
- **An agent rewriting the board** does not make the project's own folder stop being the project.

**When a project is held for you.** The two can disagree the other way: the folder at a project's path holds that project's board but is not the folder Resolute recorded. That happens when the project's folder was copied back to its path, restored from a backup or put on another disk, or when a session in an enclosing project replaced the folder and copied the board into it. Resolute does not decide which folder is the project. The project is held for you:

- No folder acts as it, so it has no memory, history, permissions, share or status.
- New project and a move refuse at every path.
- `resolute project list` and the Projects page name the folder and say so. They name any other folder Resolute has seen holding the same first line.
- A session started in one is told the same, never that the real project is a copy.
- A project restored from a backup or copied back to its path does not keep its id silently. It is held until you end the hold.
- `resolute project remove --id` refuses a held project, because it would delete the project's share and leave its memory and history unreached.
- A session in a project that encloses another can put the inner one on hold at will, by moving it and copying its board. This leaks nothing and ends with the same act.

**Ending a hold.** The hold says which of these applies:

- **Where Resolute recorded the project's folder**, moving whatever folder is now at the recorded path aside, and the original folder back, ends the hold at once and loses nothing.
- **For a project listed by a release that did not record folders**, Resolute recorded no folder, so moving folders does not end its hold, and the folder at its path may be its only copy. Accept on the Projects page or `resolute project accept` ends it, once you know that folder is the project.

**Accepting a folder.** One act of yours says "this folder is the project": `resolute project accept <id> --folder <path> --identity <token>`, with the id and the identity token that `resolute project list` prints for the held project.

- It asks for the user password on your own terminal. It opens /dev/tty and never reads the password from a pipe or a file, so with no terminal it refuses and changes nothing.
- It refuses unless the folder still has the identity it showed.
- It refuses while a session is open or starting in the folder, in any folder inside it, or in any folder that holds it, listed as a project or not. That holds on the page and in your terminal alike: a session the daemon is starting is seen from the terminal too.
- It refuses a folder whose board begins with another listed project's first line, or with a line sealed for another listed project.
- It accepts only the folder at the recorded path. Naming another folder would be a move, which is not available.
- It is refused, changing nothing, for a project that was removed and for a folder that is not the project's own any more.

The password is what keeps the act yours. Another process of your account, a session's tool among them, can bring up the same prompt on your terminal. So before it asks, the command prints the id, the folder and the identity it would accept; type the password only for an act you started. A session's tool command that names `resolute project accept` is asked about first with the typed confirmation, in Rebel Mode too, and a process in a session's tool tree is refused before the prompt.

The Projects page offers the same act. A held project is listed there under Projects held for you, with its folder and what Resolute has seen. Accept this folder asks for the user password and carries the identity the page showed, with the same refusals.

**Projects from earlier releases.**

- A project recorded by an earlier release with only its device and inode is read as before while its board is the one recorded. It is held when the board differs and the inode alone matches.
- A project listed by a release that recorded no folder at all is recorded once, the first time this release reads your list. The folder at its path, with its board's first line, is taken as the project when both of these hold:
  - Its board is its own: no board yet, a first line sealed for it, or a first line from before ids that no other listed project's folder and no folder a session ran in also holds.
  - On a filesystem that keeps the time a folder was made, the folder was not made after the first session Resolute recorded in it.
- Otherwise it is held for you, and the list and the Projects page say Resolute holds no record of which folder it is.
- A project whose folder was missing at that first read stays held when a folder holding its board appears later at the path. The exception is a filesystem that keeps that time, where the folder is older than the first session in it.

**Moving a project.** Resolute never moves a project by itself. When a session starts in a folder holding the board of a project whose folder is no longer where it was, it says so. When the original is still there, it says the folder is a copy. `resolute project move <old> <new>` is not available: it is refused with nothing changed, because a project's memory, history and permissions are not held by its id. Keep a project in its folder, or move the folder back to where Resolute lists it.

**Making a copy its own project.** A copy of a project, with its original still in place, is made a new project of its own on the Projects page with **Make it a new project**.

- The folder gets a fresh id and a fresh board.
- The copied board, scoreboard, metrics and handoff are set aside in one record folder, never deleted. Nothing is taken from the original.
- The copy keeps its own configuration, `secrets.toml` included. That `secrets.toml` is the original's, so change any key in it you do not want shared.
- The copy's new name is written into its `project.toml` only through its own `.resolute` folder. When `.resolute` is a link or not a folder, the name is not written, the copy stays a new project with a fresh board, and the message says so. Replace `.resolute` with a real folder of its own and rename the project in `project.toml`.

**Sharing one.** `resolute project share <path>` holds a project ready to share from its current state. This step only prepares the project; it does not invite members.

- It makes a fresh repository in Resolute's own data folder (under `shares/`), out of reach of the tools a session runs, with the project's folder as its files.
- It takes every file the folder's own ignore rules do not leave out as one first version. It never takes `.resolute/` itself, whatever those rules say.
- It writes a `.gitattributes` beside them that marks video, audio, images, office documents, PDFs, archives, edit projects and any file over 10 MiB to be stored whole and edited by one member at a time.
- It needs `git` and `git-lfs` (`sudo apt install git git-lfs`; on Fedora `sudo dnf install git git-lfs`).

**A folder that is already a Git repository** keeps its history at home. None of its configuration, hooks, attributes or alternates is read or reused, the files it once held and later deleted are not taken, and the command says how large that history is.

- `--with-history` takes the current branch's whole history instead, every file it ever held included, and says how large that history is before it takes it.
- Each earlier version is checked as the current one is. One that holds a refused shape, or a media or large file stored as itself rather than through git-lfs, stops the share, naming the version and the path.
- An earlier version's own root `.gitattributes` is taken as it was.
- A share is refused, naming the file, when the folder's `.git` can point at another repository: a `.git/.git`, a `commondir`, an alternates file or a symbolic link anywhere inside it.

**What a share refuses.** A share is refused, naming the file and with nothing made, for any of these. Move or rename it and share again.

- a nested repository
- a symbolic link
- a `.gitattributes` of your own anywhere in the folder
- a `.gitmodules` or `.lfsconfig`, ignored ones included, since git would still obey them
- a folder whose name folds to `.resolute`
- a media or large file that did not end up stored whole (one still growing while it is shared)
- a path that leaves the folder or names `.git`
- a name some platform reserves
- names that differ only by case or Unicode form

**Running a share.**

- A second share of the same project is refused.
- One share of a project runs at a time. Another started meanwhile is refused and changes nothing.
- A share cut short (killed, or the power lost) leaves an unfinished repository. The next share removes it, with the `.gitattributes` it wrote if that is unchanged, says so, and shares again.
- Every git and git-lfs step of a share stops after ten minutes if something keeps it waiting, and nothing is shared then.

**Its settings.** A project's `config.toml` holds only the keys a project may set. The project page's Advanced tab (or `project.settings` and `project.setting.set`) reads and writes those, and a key that is yours is refused with the reason.

- A limit set looser than yours is refused there with the reason. In a hand-edited `config.toml`, a looser limit, or an `unset` of a limit you set, is ignored with a warning naming the file. This includes `max_concurrent_children` (five if you set none) and `model_max_retries`.
- A project cannot choose a different `default_mode` that needs Admin to activate, or remove a mode that needs Admin to deactivate. Set such a mode in your own user configuration if you want it at session start.
- To change a ceiling, edit your user configuration and start a new session; see Configuration.
- The tab offers only single values. A list or table is edited in the project's `config.toml`.
- The page's own look (`display.theme`, `display.color`, `display.chat_font`, `display.chat_size`, `display.follow_the_latest`) is read from your settings only, so a project cannot set it.

### The project definition

`.resolute/project.toml` names the project, the roles its agents hold and the metrics the Report tool records and the scoreboard shows. Making a project writes a minimal one, named after the folder, which Report can read at once:

```toml
[project]
name = "field-notes"
summary = "Field Notes"
```

It declares no metric yet, so a report is refused until one is declared. Add a `[[metric]]` entry for each value to be reported, and a `[[role]]` entry for each agent that works the project:

```toml
[project]
name = "field-notes"
summary = "Field notes for the spring survey"

[[role]]
agent = "coordinator"
role = "Keeps the board and reports progress"

[[metric]]
name = "cases_passing"
reporter = "coordinator"
type = "number"
summary = "Test cases passing"
stale_after = "24h"

[[metric]]
name = "status"
reporter = "coordinator"
type = "enum"
summary = "Overall state"
enum_values = ["on_track", "at_risk", "blocked"]
```

Every field:

- `[project]` `name` (required): lowercase letters, digits and hyphens. The scoreboard and the metric history carry it.
- `[project]` `summary` (required): one line saying what the project is.
- `[[role]]` `agent` and `role` (both required in each entry): the agent's name and what it does here. Naming an agent that is not installed is warned about at session start.
- `[[metric]]` `name` (required): lowercase letters, digits and underscores, unique in the file.
- `[[metric]]` `reporter` (required): the one agent allowed to report it. The session must run as that agent, `resolute run --agent <name>`, and a session with no agent cannot report.
- `[[metric]]` `type` (required): `number`, `percent` (0 to 100), `enum`, `text`, `boolean` or `timestamp` (a date, or a date and time, as Resolute writes them).
- `[[metric]]` `summary` (required): what the value means.
- `[[metric]]` `enum_values`: the allowed values, required for `enum` and refused on every other type.
- `[[metric]]` `stale_after`: how long a value stays current, a whole number with `s`, `m`, `h`, `d` or `w`, such as `30m` or `7d`. `resolute scoreboard --stale` lists the metrics past it.

The file is read when a session starts and again at each of your messages when it has changed, so an edit is in force from your next message. The agent is told it changed. `reporting.enabled = false` refuses reports for the project without removing the file. A file that does not read as a definition is named, with what is wrong, by `resolute project show` and by Report.

## Reporting and canaries

```
resolute project list [--notes-read]
resolute project show [path]
resolute project close <path>
resolute project reopen <path>
resolute project remove <path>
resolute project remove --id <id>
resolute project move <old> <new>
resolute project delete <path> [--name <name>]
resolute project share <path> [--with-history]
resolute scoreboard [show] [path] [--stale]
resolute scoreboard <metric> [path]
resolute scoreboard --all
resolute scoreboard history <metric> [path] [--limit <n>]
resolute canary list [--all]
resolute canary clean --orphaned [--yes]
```

`[path]` defaults to the directory you are in.

**`project list` and `project show`.** `project list` lists the projects Resolute holds, the ones on the Projects page and nothing else. A folder a session ran in, or one holding a board or a project file, is not a project until it is made one. The project file is the manifest that names the agents' roles and declares the metrics the scoreboard reports.

- Each project is listed with its board in brief: goals, cards, cards done and open questions.
- With `--json`, each row has `path`, `board_on_the_page`, `closed`, `exists`, `board` (null for a folder with no board), the project's `name` (the folder's name when there is no manifest) and the manifest's `metrics` (null without one).
- `project show` gives the same for one project, then its manifest's roles and metrics, if it has one. A folder Resolute does not list is refused, naming New project on the Projects page. The board itself is on the Projects page.
- Either command names a project whose board or manifest cannot be read and then exits non-zero, so a script never takes a short list for a whole one.

**Notes from giving projects their ids.** When Resolute first gives the projects of an existing installation their ids, it notes what it could not settle by itself: two spellings of one folder merged, a folder holding a copy of another project's board left out, sessions it could not read.

- `project list` and the daemon's log say each note until you mark them read with `resolute project list --notes-read`. After that they are kept only in `--json`, under `notes_read`.
- A share it could not move yet (one running, or two shares for one project) is said for as long as that lasts.
- Beside the list, `projects.ids` records when the ids were first given.
- If `projects.json` is then lost, Resolute refuses rather than rebuild it, because a rebuilt list would give every project a new id and bring removed projects back. Restore it from a backup.
- When the sessions folder cannot be read before the projects have their ids, `project list` says so once, gives no ids, and exits non-zero.

**A project whose folder is not its own.** A listed project whose folder is no longer the one Resolute recorded is not shown as that project. Examples are a folder copied back over it before it had a card, or one on a different device.

- `project list`, `--json` under `not_its_folder` and the Projects page name it with its id and path.
- `project list` exits non-zero until the operator moves the original folder back or drops the entry with `resolute project remove --id <id>`.
- Removing by id asks for the user password on your own terminal, as `resolute project accept` does. It never reads it from a pipe or a file, and a process in a session's tool tree is refused before it asks.
- Removing by id changes no folder. Like any remove, it deletes the copy Resolute held ready to share that project, and it is refused, with nothing removed, while a share of it is running.

**The scoreboard commands.**

- **`scoreboard --all`** shows every project Resolute holds that a session has been run in. A folder it does not list is left out, whatever its project file declares. A project whose manifest cannot be read is named as left out, and the command then exits non-zero, so a script never takes a short board for a whole one.
- **`<metric>` on its own** shows one metric's definition and its latest value.
- **`history`** also answers for a metric taken out of the project file, with the reports it had while it was declared. It shows the newest 50 unless `--limit` says otherwise. When there are more, it says how many and the `--limit` that shows them all, and `--json` carries `total`, as the MCP history read does.
- **The board's reporter** is the agent that reported the value shown, which can differ from the one the file declares at the time you read it.
- **Every scoreboard form takes `--json`** and prints one JSON document instead: the board as the daemon keeps it for the project, one metric's definition and latest report, its history as a list of reports, or with `--all` a list of boards each with the project's path.

**Repairing metric history.** Metric-history repair holds the project's `.resolute` directory open while reading, setting unreadable lines aside and replacing `.resolute/metrics.jsonl`.

- A changed or refused directory stops the command with a named refusal rather than returning a successful board. Preserve the original records and restore the intended directory before retrying.
- Other repair failures may still return the readable history drawn from the file and session logs, with an explanation that the repair failed.
- Only sessions whose saved metadata places them in this project's canonical directory are read, for display and repair alike. A project elsewhere that shares the name never adds its reports to this board or its history file.

`reporting.enabled` sets whether project metrics may be recorded through the Report tool. It accepts true or false and defaults to true. False refuses reporting for the project; it does not erase recorded metrics. You or a project may set it.

Canaries are described in [Canaries: keeping watch on background work](#canaries-keeping-watch-on-background-work), including the rules a background job needs and how to repair a missing watch.

## Canaries: keeping watch on background work
A canary checks work at an interval and records a report, reminder or completion when its conditions are met. A job canary watches the background job's identity, not an unrelated process number. A shell job stays running while its shell, or the marked processes it left running, remain alive.

### Giving background work its canary

Three kinds of start need a `canary` object before they start any work:

- Bash with `background: true`
- Spawn with `wait: false`
- Orchestrate `run`

Missing or invalid rules start nothing, and the call returns the form to fill in. The rules do not grant permission to start the work: the call still meets its ordinary permission and confinement checks.

For example, a job expected to take one hour can ask for a reminder after one hour and ten minutes, with a disk-space alert:

```json
{
  "expected_sec": 3600,
  "remind_after_sec": 4200,
  "watch": ["disk_full=95"],
  "interval_sec": 60
}
```

Put this object in the starting call's `canary` field.

- **`expected_sec`** is required.
- **`remind_after_sec`** defaults to the expected duration.
- Both are whole numbers from 1 to 604800 seconds (seven days), counted from when the command started.
- **`watch`** is an optional list of supported alert-condition strings. An empty list asks for no additional condition.
- **`interval_sec`** chooses a supported sampling interval.

The job also has a runtime reminder, and its canary completes when the job ends. In this example, `disk_full=95` watches for the filesystem containing `/` to pass 95 percent used. It does not measure the job's private storage.

A reminder is not a hard execution deadline. It does not pause or stop the work, and the tool's timeout, the session's limits and normal permission checks still apply.

- A job's end includes an error or a kill. A completion notice alone does not establish successful work or a known exit status. Read the completed job answer for its result.
- After a daemon crash, the owner checks the container runtime before relying on a job-canary completion notice, stops unwanted session-owned containers through their normal controls, and restores a watch before continuing the work.

#### Calls that move to the background

An ordinary Bash command still running after five minutes moves to the background and asks for its canary, when the background limits have room. When they have no room:

- The command stays in the foreground.
- 20 minutes after it first found no room, it moves to the background anyway, above the limit. Its result and the session mark it so, and the turn goes on.
- With no room for its canary, it is stopped at the end of the next turn, as any job without a canary is, and the model and you are told.

Other tools use their own notice times. To give a moved or backgrounded call its rules, use Process action `canary` with the job ID as `session_id` and the same `canary` object. This `session_id` identifies the job, not the enclosing conversation. The job ID is:

- for a moved call, the value in `background_session_id`;
- for a backgrounded MCP call, the `mcp_` job ID its notice names;
- for an asynchronous child, its `child_session_id`;
- for a container, its `container_id`.

#### Getting past the no-canary refusal

Fill in valid rules and retry the refused start, or attach the rules to the running job the notice names. The request for missing rules returns at the start of the session's next turn.

A job still without a canary at the end of that next turn is stopped:

- For a moved Bash or native-tool call, the session requests cancellation and reports it stopped.
- The same holds for any background job found running with no canary, such as one whose canary was stopped: a turn after it is asked for one, it is stopped.
- A tool that ignores cancellation can keep running. Verify its state before relying on the notice.
- A backgrounded MCP call is not waited on after that turn. The session asks its server to cancel it, stops waiting for its answer and releases its background place, and its answer is not delivered. A server that ignores the cancellation may still be busy with the old call.

#### How many canaries can run

- **Ten active canaries per session.** This counts the ones its own sub-agents made and the places they hold for jobs, a named agent's sessions included. A sub-agent is held to its own ten, counting its own canaries and its own sub-agents', not its parent's.
- **Fifty per daemon.**

These limits also govern admission of background work, and other active watches use the same allowance. Unwatched moved calls and backgrounded MCP calls count as jobs.

- When there is no room, a long foreground call stays in the foreground rather than moving, and a new asynchronous start is refused.
- Two calls moving at the same instant can still race the move-time check, so do not treat it as an atomic reservation.
- If a required watch cannot be attached after an asynchronous child or container starts, stopping that work is attempted and the start is refused. Check the refusal and job state if stopping fails.

Finish or deliberately stop unneeded work through its ordinary controls before retrying. Do not split it across tools to evade the allowance.

### Work cannot escape its watch

A foreground command that leaves detached work behind has that work stopped when the call returns, and is asked to start it again with `background: true` and valid rules. This cleanup stops only work left by that call, and preserves work belonging to side-by-side calls.

A command that hands work to an outside service or a detached terminal is refused, because the job cannot watch or stop it there. Run the work itself as a watched job instead. A different launcher or shell spelling does not grant an exception.

For poll, update, clear and kill, `name` accepts either the canary name or the `canary_id` returned when it was created. Who can work a canary:

- A session can list, poll, update, clear or kill only canaries it created and those its own registered sub-agents created. Another session of the same named agent cannot work them.
- A raw process watch must identify a process the creating session started.
- The operator's canary CLI and authorized page are not restricted to a single creating session.

### Host measurements and actions

Every target can sample five host readings:

- **`cpu_temperature_c`** and **`gpu_temperature_c`**: the hottest recognized CPU or GPU hwmon sensor, in degrees Celsius.
- **`system_load`**: the host's one-minute load average.
- **`free_memory_mb`**: MemAvailable, in MiB.
- **`free_disk_bytes`**: the available bytes on the creating session's project filesystem, or on the data directory when no project is recorded.

Reads are bounded. An unavailable sensor or unreadable metric is UNKNOWN, represented by null, and never satisfies a condition.

- Each affected rule tells the AI once per outage that it cannot be measured. A successful reading resets that notice, so a later outage is reported again.
- The owner restores readable proc or hwmon support, or chooses a readable measurement. An absent sensor is not evidence of a safe temperature.
- Creating a canary with a host rule returns `host_readings_now`: what each watched reading is at that moment, or UNKNOWN when this host does not expose it to Resolute. Its `free_disk_bytes` is read on the data directory's filesystem, which can differ from the project filesystem the rule samples afterwards. A rule that can never fire is visible at once.
- The daemon reads the sensors itself, outside any tool sandbox, so what a tool sees from inside its sandbox does not decide it.

#### Host rules and their actions

Use `cpu_temperature_above=<degrees>`, `gpu_temperature_above=<degrees>`, `system_load_above=<load>`, `free_memory_below=<MiB>` or `free_disk_below=<bytes>`. Above and below are strict comparisons.

Append ` => tell_ai` (the default), ` => tell_owner`, ` => ask_owner`, ` => pause` or ` => stop` to an alert. For example, `cpu_temperature_above=85 => pause` pauses the creating session's job when the CPU is hotter than 85 degrees.

- Every alert tells the AI and remains visible to the owner.
- Asking the owner presents a question about stopping. The answer itself does not bypass the ordinary stop control.

Pause and stop act only on the creating session's own background job.

- They are queued through that session's ordinary Process or Orchestrate tool path, and require exactly the permissions and allowed tools a direct call would require.
- A queued action is not a confirmed stop. Read its tool result.
- Only a control queued internally by a canary can record `stopped by canary rule <rule>` or `paused by canary rule <rule>` in the session's tool result, which is displayed to the owner. The result also records the canary identifier and rule.
- A reason supplied by the model is recorded separately as `model_reason`. It cannot supply this attribution.
- A sub-agent the session started in the background is one of its jobs. A rule's stop ends it, and the sub-agent's own log records `stopped by canary rule <rule>` as the reason it was killed.
- If the creating session is not live in the daemon, the canary does not run the pause or stop. The alert and the daemon log say why. Attach to that session and use its ordinary job control.
- A refused action grants no permission to repeat it by another route. The owner reviews the session's tool policy and deliberately decides any policy change before retrying.

#### Pausing and resuming a job

Process `pause` sends SIGSTOP to the job's verified original process group. Process `resume` with the same `session_id` sends SIGCONT. Both the AI and the owner can use this normal tool path, and the owner can tell the attached session to resume that job.

- **A container:** use Orchestrate `pause` and `unpause` with its `container_id`. The owner can also run the runtime's unpause command in their own shell.
- **A child session or backgrounded server call** has no single job process group to freeze, so pause is refused. Use the job kind's authorized stop control, or leave it running.

A paused job counts as running, and elapsed wall time continues for its time rules. There is no automatic resume: the job waits paused until the owner or AI resumes or stops it. The owner is told this after a canary pause.

A session resumed by a canary detaches after its turn when every remaining job is paused. It releases its daemon place, while the jobs and watches remain. Attach to that creating session with `resolute attach <id>` if it is live, or resume it with `resolute resume <id>` after it detaches, then use the normal resume or stop control. Other running jobs keep the session available.

To get past an identity refusal, list the session's current jobs and use the matching live job's normal controls. Never substitute another process identifier.

### When a canary reports

A canary's reports, alerts and completion belong to the session that created it. An alert, a completion, or Resolute stopping the canary (for example, when a read it was given is not allowed any more) wakes that session at once, whether or not anyone is watching it:

- A session waiting at its prompt starts a turn with the report as its input.
- A detached session is resumed in the daemon to hear it, and then stays open with no window, as if you had detached.
- A session already in a turn hears it before its next step.

The wake is not something you typed, and does not answer a question the session is asking.

When the session has ended, a named agent's alert goes to that agent, which is woken in a session of its own, and to you as an agent notice. Any other ended session's alert waits for you in the Canaries view and the next window that opens. The daemon log says which of these happened.

A detached session the daemon resumed this way is held by the daemon: `resolute resume <id>` is then refused, and `resolute attach <id>` joins it. While nobody is attached to it:

- A permission question it asks waits only `limits.question_timeout_minutes`, or 10 minutes when that is not set.
- Then the question is denied as unanswered, and the daemon log names it.
- The session lets go of its place and detaches again, stopping any background job of its turn that no canary watches.
- It does not start again the containers a daemon stop stopped. They start when you resume the session yourself.

A job watch observes its running state, elapsed time and the sampled target filesystem usage. It does not read the job's output or measure the whole process group's CPU and memory. Use an authorized file watch for a log condition.

**You see every alert too.** The next window that opens shows each canary alert you have not marked seen: a dashboard page, or a terminal that attaches to a session, including the one `resolute run` opens. It says which canary chirped, for which job and session, when, and what it saw.

The dashboard's **Canaries** view lists every canary with its session, job, rules, last sample, state and alerts. A canary whose session has ended is shown ended. Alerts wait for you while their canary is watching. From there you can:

- **Mark a canary's alerts seen** up to the newest one shown. One that came after it keeps waiting.
- **Stop the canary.** Its session is told. A canary that has already finished is not stopped again. A running job whose canary you stop keeps running for now: the session is asked to give it a new canary at its next turn, and the job is stopped at the end of the turn after that if it still has none. A session nobody is using takes no turn, so the job keeps running until it ends, and the answer says so. To stop the job at once, stop the background job.
- **Stop the background job** a watching canary watches. Resolute does this on behalf of the session the job belongs to, even when that session's record cannot be read, and then says so. A backgrounded MCP call is not stopped from there, since only its server ends it.

While the canary's session is live, the page opens that session to stop the canary or the background job it watches, because stopping it is an act inside that session. The page then stays on that session, and asks first when it is watching another one. A canary whose session has ended is stopped straight from the Canaries view, with no session opened and no question asked.

In a terminal, `resolute canary list` lists the canaries. `resolute canary seen <canary id> --through <time>`, which a terminal is given with each alert, marks them seen there.

### Changing or stopping a watch

Process action `canary` replaces a running job's existing rules in the same call.

- While the job is running, the AI cannot kill or clear its only watch, or change it to have no alert conditions. To get past that refusal, supply valid replacement rules, or stop the work through its normal authorized controls, using the tool the refusal names.
- A backgrounded MCP call cannot be stopped through Process or the owner's page. Its watch stays until its server answers.
- Stopping a watch grants no permission to stop the work, or to start it by another route.
- The operator can deliberately manage a watch with `resolute canary`.

A watch's target, target type and extraction pattern are fixed. If different work needs watching, create a replacement for that work rather than assigning the old target's history to it.

A file or directory watch stays inside its recorded project or scratch read scope, and is checked again before sampling. A target that stops resolving inside that scope is stopped, and explains why. An HTTP watch stays under the session's configured network policy.

**A canary outlives the session that made it, not the agent.**

- A canary whose creating agent was terminated or deleted is an orphan, even while it is still sampling. It does not count against that agent's later sessions, which neither see nor stop it.
- A canary whose session ended while its agent lives is left alone.
- A canary no named agent made, watching a job of a session that has ended or is gone, is an orphan too, even while it is still sampling.

Stop an orphan with `resolute canary`, or from the dashboard's **Canaries** view. The view opens its session first while that session is running, and stops it straight away when it is not: a detached session is not resumed to stop its canary, and an ended one is not reopened.

The Canaries view shows a web canary's address as its scheme, host and port only, with `/...` for a path, query or fragment beyond a bare `/`, because those parts can carry a token. Its username and password are removed while its scheme, host and port remain; an `@` past its host withholds the address entirely because the host cannot be identified safely. `resolute canary list` on the machine lists it, and the command's JSON output carries the whole address.

An orphan's reports and its entry in the Canaries view are kept under its session's redaction rules, and under its project's after that session's record is gone.

- A canary whose recorded project folder is gone, or whose session and project are both gone, is stopped.
- While either cannot be read, a check is skipped rather than recorded without them.

`resolute canary clean --orphaned` lists the orphans and why each is one. With `--yes` it stops and removes them, writing a `canary_killed` event into each creating session's log (or the daemon log, when that session is gone) before anything is deleted.

## When an operation is refused

A tool refusal also reaches the operator directly, as a notice on the terminal or dashboard and in the session event stream. It does not depend on the model repeating the reason. This includes refusals from child calls and from calls received through MCP. The notice identifies the refused call and gives the reason.

- The model reads the complete refusal, including the operation that did not run, the named record or setting, and the level or permission it needs. It then tells the owner what stopped.
- A deliberate denial is not a fault to work around. The model may correct an invalid request within its already permitted scope before retrying.
- The owner repairs protected state and deliberately decides any change to policy. The owner preserves records before replacing them.

### When a device needs a higher level

There are no device levels. An approved browser has full access after entering the user password.

- The operator unlocks the dashboard on every open or refresh.
- A dropped stream or a token renewal in the same open page keeps that page unlocked. A reload, a new tab or a new browser asks again.
- If a device was removed, open the dashboard address on it, then approve its short code from a signed-in dashboard in Settings > Devices.

On a server with no browser on it and no home network, an ssh tunnel (`ssh -L 1776:127.0.0.1:1776 <you>@<server>`) carries the dashboard to the operator's browser. The loopback tunnel requires the dashboard to listen on loopback: keep `dashboard.bind` on `127.0.0.1`, or change it back and restart the daemon before using the tunnel. Open the launch link there, then enter the user password. Every refresh asks again. `dashboard.behind_a_proxy` classifies the request as away for lockdown, but does not introduce a device level. A tailnet address can also request a code, approved on an already signed-in dashboard.

### When administrator authentication is held

Resolute uses one user password for dashboard sign-in, destructive command approval, backups and lifting lockdown. When sign-in is held, the operator either:

- waits for the displayed sign-in countdown, or
- resets the password on Linux with `sudo resolute setup credentials`. The dashboard prints it with the installation's data home in `RESOLUTE_HOME`, and with the binary's full path when sudo does not search its folder, such as `sudo RESOLUTE_HOME=/home/<you>/.resolute /home/<you>/.local/bin/resolute setup credentials`.

Browser reset is refused. Reconnect registered backup drives before changing the password, so every backup folder key can be rewrapped.

### When a remote device is held

The operator checks whether the refusal names lockdown, a removed approval, inactivity or a password hold.

- **A removed or expired device:** reapprove it by its short code from a signed-in dashboard in Settings > Devices, then enter the user password.
- **A password hold:** it shows its countdown. Only Linux `sudo resolute setup credentials` clears it early.
- **Lockdown:** lift it deliberately with the user password on the dashboard, or with `resolute devices lift` on Linux.

The model reports the hold and waits for that decision.

### When a pairing from this address is already waiting

Each address on the home network may have one pairing waiting to be approved at a time, so a few machines cannot keep the queue full and hold the owner's own device out. The refusal names the address.

- If the code already shown on that device is the one you mean, approve it from a signed-in window at home.
- If that code was lost, or another program on the same machine asked for it, let it lapse. A code not approved within ten minutes stops waiting, and the device can then ask again.
- A device that shares its address with others, behind a guest network or a gateway, pairs one at a time.

#### A full pairing queue

The whole queue holds eight waiting pairings. When it is full, a request from nearer takes a place from one farther off. The machine itself comes first, then its home network, then away.

- **The machine itself:** a request that arrives from one of the machine's own network addresses, as a browser on the machine opening its network address does. For queue preference, a loopback pairing request counts as away. Its code still needs approval from an already signed-in dashboard.
- **Away:** only an address that is not on the home network at the time counts as away (for example, the machine moved to another network since it asked).

How places are taken:

- A request from the machine itself takes the place of the one that has waited longest from away. When none is from away, it takes the place of the one that has waited longest from the home network.
- A request from the home network takes only the place of one from away.
- The device whose place is taken is told on its page that its pairing was withdrawn, and it can ask for a new code.
- A request is refused when every pairing waiting is as near as it is or nearer, until one is approved, declined or lapses. Eight from the home network and the machine refuse another from the home network, and eight from the machine refuse another from the machine.

On the machine:

- `resolute devices` lists who is waiting and from which address.
- `resolute devices decline <code>` declines the one whose device shows that code.
- `resolute devices decline --all` clears the queue, so the owner's own device can ask again at once.

Clearing the queue does not stop machines on the home network from asking again. If the queue keeps filling, find what keeps asking (each request is in the daemon log with its address) and keep it off the home network.

### When a device's sign-in is refused

A paired device signs in by signing a fresh, single-use sign-in with its own key. Read which refusal it is:

- "already used, has lapsed, or was asked for at another address": reload the device's own page, which asks for a fresh sign-in by itself. Open it at the same address it was paired at.
- "signs in with its own key": the device's own page does not send its old secret, so reload it. If it still cannot sign in, take the device off (Settings > Devices, or `resolute devices revoke <id>` on the machine) and pair it again from home.
- "not signed by the key this device enrolled": the page lost its key with the site's data. Take the device off and pair it again from home.

#### How many sign-ins can wait

- **Each address keeps at most 16.** An IPv6 address counts with the rest of its /64. Behind a proxy every page shares one address, which keeps at most 64. When an address is full, a new sign-in there takes the place of the oldest for the device holding the most of them. Sign-ins asked for other ids therefore do not push out a device's own, though sign-ins asked for the same device through the proxy cannot be told apart.
- **One device keeps at most 32, and the daemon at most 1024.** When either is held, a new sign-in takes the place of the oldest from the address holding the most of them, so other addresses asking cannot hold a device out.
- An id that is not paired is answered and counted the same way, so the answers do not tell a paired device from an unpaired one.
- When a sign-in share is full, pending decoys for unpaired devices are evicted before real pending sign-ins.
- An incoming decoy does not displace a share filled entirely by real sign-ins. It still receives the same unpaired reply.
- A real incoming sign-in can make bounded room in a full real share, so these caps do not guarantee immunity to every flood.

If it keeps happening, find what on the network keeps asking (the daemon log names the address of each refused request) and keep that device or network off the home network.

#### Unanswered and replayed sign-ins

- A device that first moves from its old secret to its own key, and is not told the answer (a full page table, a closed tab, a dropped connection), sends the same key again on its next load. That key is taken again until the device's page is heard from. The device is not unpaired.
- A refusal no page of yours caused means a sign-in was seen on the network and sent again. It was refused, and nothing more is needed. Consider HTTPS for that device.

The model reports the refusal and does not retry a sign-in by any other road.

### When a permission decision stops a call

When the operator denies the call, asks what they prefer or continues unrelated work, the model stops the action. It does not retry the same result through another tool, command or wording.

- An unanswered or withdrawn question is unfinished work, not approval or denial. The operator attaches to the session and answers its currently pending question, or deliberately requests the action again if no question remains.
- The operator answers a pending question with `resolute attach <id>`, or from another shell with `resolute session approve <id> <yes|no>`.
- The operator confirms an irreversible action once, using the exact phrase shown. A session grant cannot replace that confirmation.
- The operator inspects the full call and scope before granting anything.

### When network access is refused

Read the exact destination and port named by the refusal.

- If the configuration cannot be read, the owner runs `resolute config check` and repairs it first.
- If network confinement could not be set up and tool launch is refused, the owner runs `resolute doctor`, then `resolute setup`.
- The owner may deliberately permit the intended host and port in `[network] egress_allowlist`. The model reports which destination is needed, rather than trying another address or wrapper.
- The owner repairs a malformed allowlist entry to supply a host, a port and the supported wildcard form.
- The model uses an HTTP client that honors the proxy environment, with a valid request and a matching destination and Host header.
- If a permitted endpoint is unreachable, the owner checks connectivity or asks the endpoint provider to repair it, rather than broadening the allowlist.
- If an allowed name resolves to a private address, the owner reviews the destination explicitly.

#### How the allowlist reads a command

With an explicitly configured egress allowlist, the Bash text check judges plain command shapes. It does not decode a disguise.

- Unreadability alone is a hard refusal only for a network command whose destination or execution source cannot be established. A clever non-network command instead meets the shell review and ordinary permission checks.
- Existing refusals for readable protected writes, credentials, TLS changes and disallowed destinations still apply.
- The reader checks supported network commands throughout the command, and inside `$(...)`, `<(...)`, `>(...)` and backticks.
- A remote command following an `ssh` destination is not read as a local network-tool invocation, although explicit URL tokens in its text can still be checked.
- Each recognized destination must be allowed, even when another URL in the command is allowed.
- Scheme-less curl/wget targets are checked too, using the reader's recognized scheme defaults. Write the scheme explicitly when the reader cannot determine it.

For curl/wget, the checked places include:

- URL operands and curl `--url`;
- proxy options (`-x`, `--proxy`, `--preproxy` and the supported SOCKS forms);
- curl `--connect-to` destination host/port, `--resolve` addresses at their specified port, `--dns-servers` addresses, `--doh-url` and `--ipfs-gateway`;
- Wget `-e`/`--execute` proxy settings;
- literal `name=value` proxy assignments named `http_proxy`, `https_proxy`, `ftp_proxy`, `all_proxy` or `rsync_proxy`, including uppercase spellings, across the command.

Other commands:

- **SSH family:** `-o HostName`, `Port`, `ProxyJump` and `-J`, plus recognized `-W`, `-L` and `-R` TCP targets.
- **rsync `-e`/`--rsh`:** the reader checks the ssh options, including its port, host override and jump hosts. A non-ssh program, or a remote-shell value containing its own operand, is unreadable.
- **Nc/ncat:** proxy options are checked alongside their destination.

These are recognized text forms, not complete interpretation of every transport option or remote program.

#### Unreadable destinations

An unreadable refusal means the text does not establish the destination. No allowed URL cancels an unreadable destination. These are unreadable:

- curl `-K`/`--config`, `--alt-svc` and `--url @file`;
- wget `-i`/`--input-file`, `--config` and executed input/config settings;
- curl/wget with no target, except recognized help/version/manual forms;
- ssh `-F`, `-D` and command/config options such as `ProxyCommand`, `LocalCommand` or `Include`;
- scp/sftp `-S` naming a program other than ssh;
- a host or URL authority spelled with an expansion, including userinfo that can move the host. An expansion confined to a URL path does not by itself cause that refusal.

Literal `name=value` assignments to `HOME`, `CURL_HOME`, `XDG_CONFIG_HOME`, `WGETRC`, `GIT_SSH`, `GIT_SSH_COMMAND`, `GIT_PROXY_COMMAND`, `RSYNC_RSH` or `SSH_CONFIG`, and command text naming curlrc, wgetrc or SSH configuration files, also make a recognized network call unreadable. A `GIT_SSH_COMMAND` that is `ssh` itself with only identity, port, user, host-key, timeout or verbosity options, such as `ssh -i ~/.ssh/deploy_key`, is read as plain ssh.

Git settings given with `-c`, `clone --config` or `GIT_CONFIG_*`, and `--upload-pack`, `--receive-pack` or `--exec` in full or shortened, make a git call that reaches the network unreadable when they can move its destination or run a transport. Everyday settings, such as how a pull merges or which protocol version to speak, stay quiet.

To get past an unreadable refusal:

- The model rewrites the intended call with explicit readable addresses and options, so each destination can be checked. The operator decides whether to permit any host and port still refused.
- A discovery-budget refusal requires the model to split the work into smaller commands. The operator can run the original in their own shell.

#### Browsers and package pages

Recognized browser and page-opening commands also go through the allowlist check. These include `open`, `gio`, `wslview`, `firefox`, Chromium-family launchers and Python's `webbrowser` module.

- Their readable URL destinations are checked.
- An expanded address, an unsupported option or a bare host passed to a recognized browser is refused as unreadable.
- Package-page actions such as `npm docs`, its recognized abbreviations, `npm fund` with a package, and supported pnpm/yarn page actions are refused, because their destination is not established by the command text.

The model supplies an explicit readable URL when possible. The operator can open the intended page or run the original command in their own shell.

#### Git host aliases

A single-label scp-style Git destination such as `git push host:repo` is unreadable under the allowlist, because the text does not resolve that host alias. This includes recognized repository positions in clone, fetch, pull and push, and push's `--repo` option. A named remote such as `origin`, a local repository path and a refspec such as `HEAD:main` keep their distinct roles. The model supplies the intended explicit host or URL; the operator can run the original command in their own shell. Do not substitute another alias to evade the refusal.

#### Changes to TLS trust

Under the allowlist, commands that disable TLS certificate verification or select different trust settings are refused, even when the destination is allowed. Disabling checks and selecting a different trust bundle are both refused. Recognized carriers include:

- insecure options;
- Git TLS settings;
- package-manager settings such as `strict-ssl`;
- applicable environment variables such as `PIP_CERT`, `CURL_CA_BUNDLE`, `SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS` and `CARGO_HTTP_CAINFO`.

Printed option text, an option used as another option's value, and a variable assigned to an unrelated plain command keep their data roles. The model removes the unsupported trust change and uses the configured trust. The operator inspects and repairs the intended certificate or trust configuration, or deliberately runs the original command in their own shell.

#### Code the check cannot read

With that allowlist configured, a shell that would run code the text check cannot read first is refused before anything runs. This covers:

- code piped into `sh` or `bash`, or given with `-s`, a here-string, a heredoc, standard input or a process substitution;
- a `-c` string or `eval` built from an expansion, including environment setup such as `eval "$(ssh-agent -s)"`;
- `source` of standard input;
- an `xargs` or `parallel` program word spelled with an expansion;
- a program the runner takes from its input: nothing after the runner, the replacement marker in the program's place, or `env` given the marker unless the input is `/dev/null`.

For `parallel` the replacement marker is `{}` or any other brace string, or the string an option names (`-I`, `-i` or `--replace`, and `-U`, `--er`, `--bnr`, `--dnr`, `--bner`, `--seqreplace` or `--slotreplace` with their long spellings), whether or not it holds a brace.

The refusal says so. The model passes the code as a literal `-c` string instead, and the operator can run the original in their own shell.

A `parallel` program word built around the replacement marker whose inputs cannot be read is refused as code out of sight, the same refusal as any hidden program word, whether Rebel Mode is on or off. Its inputs cannot be read when:

- they hold an expansion or a command or process substitution;
- they come from a file or standard input; or
- the `parallel` command itself holds a substitution. One in another command on the same line, as in `parallel x{} ::: a; echo $(date)`, does not count.

Examples are `A=a; parallel x{} ::: $A` and `parallel -I@ '@ https://example.com/' ::: $A`. The model writes those inputs out literally (`parallel x{} ::: a`), and the inputs are then read like any other command.

#### PowerShell

With that allowlist configured, PowerShell (`pwsh`, `powershell` and their `.exe` names) is refused before anything runs when its code may reach the network. This covers:
- a recognized network command such as `Invoke-WebRequest`, `iwr`, `Invoke-RestMethod`, `irm`, `Invoke-Expression`, `iex`, `curl`, `wget`, `Invoke-Command`, `Start-BitsTransfer`, `Test-Connection`, `Test-NetConnection` or `Resolve-DnsName`, including one called through `&` with a quoted name or spelled with a backtick;
- a launcher (`Start-Process`, `saps`, `start`, or `start` in a `cmd /c` line) handed an `http`, `https`, `ftp` or `ftps` address, which opens the default browser on it;
- a network type or method such as `Net.WebClient`, `HttpClient`, `TcpClient` or `.DownloadString(`;
- code built while it runs, through `[scriptblock]::Create`, `.Invoke(` or `& (...)`;
- a variable called beside an address;
- a UNC path such as `\\server\share`, and `//server/share` for an `.exe` name;
- `-EncodedCommand`, `-EncodedArguments` and `-CommandWithArgs`;
- code PowerShell reads from standard input or `-Command -`, and a `-File` given `-`, a name with an expansion or a UNC path.
A network command is also recognized when it is spelled with a `.exe` ending or a folder in front (`C:\Windows\System32\curl.exe`), launched through `Start-Process`, `saps`, `start` or `cmd /c`, or called through an alias the same code sets with `Set-Alias`, `New-Alias`, `sal` or `nal`.
The destination of PowerShell code is not checked, so a call to an allowed host is refused too. Text that only names one of these words, such as `Write-Output iwr` or `Get-Content webclient.log`, runs, as do `pwsh -File build.ps1`, `pwsh ./build.ps1` and `pwsh --version`; the script file itself is not read. Windows PowerShell (`powershell` and its `.exe` name) runs the text after a positional `.ps1` script as code, so that text is read too. Without an allowlist none of this is refused.
The model fetches with a command the allowlist can read, such as `curl` with an explicit URL, so the destination can be checked. Rewriting the PowerShell as a literal `-c` string does not help. The operator can run the PowerShell command in their own shell.

#### Writes to fetch configuration

With that allowlist configured, a recognized shell write to fetch configuration is refused, even without a network command in the same call. This includes:

- curlrc, wgetrc, SSH configuration and its recognized default include folders;
- package-manager configuration;
- `/etc/hosts`, `/etc/resolv.conf` and recognized resolver settings;
- shell startup files such as `~/.bashrc`, `~/.profile` and `~/.zshrc`;
- recognized shell or environment include folders.

The refusal names the file and says nothing ran. The model leaves it alone and names the destination directly in the fetch, so it can be checked. The operator makes an intended configuration change in their own shell.

Repeated separators and `.` components are normalized for this file recognition. It remains bounded text recognition, not a guarantee that every equivalent path or shell write is recognized. Reading or copying a configuration to an ordinary destination does not by itself receive this write refusal.

#### Indirect proxy setters

Supported indirect proxy or fetch-variable setters beside a network command also make its destination unreadable. These include source/eval, read, printf assignments, namerefs and default assignments. This conservative check can also refuse unrelated expanded exports, ordinary printf data or expanded data containing `=`. The operator reviews the intended command and runs an unsupported form in their own shell; the model does not try another spelling to evade the refusal. The check is bounded text recognition, not full shell-state evaluation.

### When a file or project path is refused

Check the resolved path and the permitted project or scratch scope in the refusal.

- The model uses a real file or folder in that scope. A project folder must not expose Resolute's data root.
- The operator inspects a symbolic link's target, and replaces it with the intended regular file or chooses a permitted path.
- A grant names an explicit path and is the owner's decision. A model does not follow aliases, expand a different user home or switch tools to escape confinement.
- If a path cannot be represented as text, the owner renames it to valid UTF-8 before retrying.

**The temporary and working directories.**

- If the refusal names `TMPDIR`, the owner sets it to an existing writable directory for the daemon, or repairs the named temporary directory's ownership and write access. /tmp is used when `TMPDIR` is unset. Restart the daemon after changing its environment.
- A tool launched in its own tree also needs a working directory. The caller supplies its existing project directory before retrying.
- For an executable or grant that cannot be opened, the owner checks that path and its containing directories, and restores the intended read, traverse or execute permissions.

**What a project or grant must not expose.** A project or writable grant must not expose the data root, protected secrets, trusted store folders or writable cgroup mounts.

- The owner selects a narrower project or grant.
- Name grants with an absolute path without `..` components, and choose a path without NUL bytes. Rename a path to valid UTF-8 when needed.
- If configured secret or store locations cannot be read, the owner runs `resolute config check` and repairs the named configuration before exposing the project or grant.
- Do not remove protection or widen the project to make the check pass.

A writable project or grant must not contain the daemon's temporary directory or its session's trusted fetch settings folder.

- The operator narrows the project or grant, or sets `TMPDIR` outside every project and grant and restarts the daemon.
- A project inside the temporary directory remains permitted. Read-only access does not need this refusal.
- This protects sessions using this daemon's temporary directory and its current session settings. It does not identify another Resolute process's settings when that process uses a different `TMPDIR`.

### When a shared file cannot be written

- If another writer holds the file or its update guard, the operator lets it finish and retries. The model must not remove a lock while its writer is alive.
- If the directory cannot hold the guard or replacement file, the owner checks directory ownership, write permissions and mount state, and frees space when needed.
- If a file occupies a required folder, or a folder occupies a required file, the owner inspects it and moves it intact to a safe unused path before retrying.
- The owner preserves damaged records and restores a checked valid copy, rather than silently replacing them with empty state.

`resolute doctor` reports the free space on the disk holding the data root, and `resolute backup list` and `resolute backup restore <snapshot>` find and restore a checked copy.

### When a session holds all the attachments it can

A session keeps at most 128 files, or 32 MiB (33554432 bytes) in all, sent to it from a page or a chat platform, so a device cannot fill the disk the daemon's records share. The refusal says how many files and bytes the session holds; nothing was written.

To give the agent more:

- Put the file in the session's project folder, or another folder the session can read, and give the agent its path.
- Or start a new session for the next set of files.
- Or, on the machine, delete attachments the session does not need any more, after checking the agent has finished with them. They are in `.resolute/attachments/<session id>/` in the session's working folder, or in `sessions/<session id>/attachments/` in the data root, where a file went when the working folder could not take it. The next file sent from a page then fits.

The two places are counted together, and files the agent itself wrote into the session's attachments folder count too.

### When a page cannot read a project

When a session's recorded project path does not hold a folder, the Chronicle page shows nothing from its log, because its redaction rules are unknown. Put the folder back at that path, or read the log on the machine with `resolute log <id> --raw`, which holds nothing back.

A page reads the board, report, log and settings only of a project Resolute lists: a folder a session has run in, or a project made from the page or with `project.create`.

- For any other path, whether it is missing, a file, a folder or not absolute, these four requests give the same answer, so they do not tell a page what is on the disk.
- The path is matched as written against the listed projects before anything on the disk is looked up. Open a project by the path the Projects page shows; another name for the same folder, such as a link to it, is not taken.
- A page asking for skills is offered the installed skills only. Skills a project carries in its `.resolute/skills` folder are not listed on the page; `resolute skills list` run inside the project shows them.
- A page reads a project log of at most 16 MiB (16777216 bytes). The refusal for a log past the page size names the log and its size.

To repair:

- For a folder that is not listed, start a session in that folder, or make it a project from the Projects page, and open it again from the Projects page.
- For a log past 16 MiB, read the project on the machine with `resolute project show <path>`, which reads up to the 1 GiB record limit. Keep the log intact; do not truncate or split it to make it fit.

### When an input or reply fails validation

- The model reads the named field, accepted values and size or range in the refusal, then sends the required type and a value inside that range.
- The model reads the tool's arguments and result section before retrying. An identifier must be one returned by that session or store, not a guessed path.
- Missing fields and unsupported methods require a supported request, not repeated identical input.
- The model requests a smaller reply rather than disabling a parser or input bound.
- If a peer reply fails validation, the owner checks the configured endpoint and asks its provider to return the required UTF-8, JSON or protocol shape below the stated byte limit. The owner reads the endpoint a peer reply came from with `resolute config get model.base_url`.

### When a session record cannot be used

The owner preserves the named file and inspects the failure before changing it.

- **A newer format:** the owner installs a compatible newer Resolute build. A model must not edit its version number to force an older reader to accept it.
- **A damaged log, index or integrity record:** the owner restores a verified backup, or uses the specific supported repair that `resolute doctor` names.
- **A full disk or unreadable directory:** the owner fixes it before retrying.

The model inspects its permitted session log and actual outputs before running unrecorded work again, so an unrecorded result is not repeated blindly.

### When an agent cannot enter service

The operator uses `resolute agent status <name>` to identify its service state and pending work.

- The owner installs a missing package from a trusted source before registering or waking it.
- The owner makes a deliberate lifecycle decision for a paused, terminated or held agent. The model must not use a new name to evade the hold.
- The operator lets working turns drain before a held update or uninstall can finish.
- The owner preserves an unreadable index, package or removal record, repairs the named record and retries the same supported command. A model must not manufacture an index entry to skip unfinished removal or migration.
- The model reports an access denial for home devices, messaging or projects. After reviewing it, the owner may grant the intended scope with `resolute agent access grant <name> --home-devices`, `resolute agent access grant <name> --can-message <agent>` or `resolute agent access grant <name> --projects <full path>`.

### When a session or worker cannot start

Read whether the request is queued, refused or waiting for an answer.

- When capacity is held, the operator inspects `resolute sessions` and attaches to existing work. The owner may deliberately end an unneeded session. Closing a window does not end it, and a model must not end another session to evade the capacity rule.
- A concurrency, depth, rate or spending rule is the owner's policy. A model does not create a second identity or independent wake to evade it.
- The model waits for a held request rather than submitting duplicates.
- The owner repairs unreadable admission or queue records and an uncountable clock before resubmitting work.
- For a depth refusal, the model uses a shorter delegation chain within the assigned work, or the owner assigns independent work.
- If Bash or Process cannot start because bash is missing, the owner installs the bash package named by the refusal, ensures it is on the daemon's PATH, then retries the command.

The owner reviews a cost hold with `resolute agent budget <name>`. After deliberately approving additional spend, the owner may use `resolute agent budget override <name> --amount <usd>` to add that amount to the declared limit for the current period; it resets at the next period. The model must not raise its own allowance or move the work to another agent to evade the hold. The owner preserves an unreadable spend record, repairs its access or restores a checked valid copy, and retries without inventing a zero balance.

### When a command is refused outright

The model tells the operator what command it intended and why, then continues only with work that does not reproduce the refused effect. If the operator decides the command is needed, only the operator runs it in their own shell. The model must not try another command, tool or form to reach the same result.

If this text only mentions such a delete (a commit or pull request message, a search pattern, a string in a file), write that text to a file with the file tool and pass the file (`git commit -F <file>`, `gh pr create --body-file <file>`, `grep -f <file>`); a delete itself is never run here, and running such a file as a script is not a way around this.

The operator reads the refused command and the reason given in the session's record with `resolute log <id>`.

### When a command is too large to read

The model splits the command into smaller commands and runs each one. Every smaller command still meets its ordinary permissions and hard blocks. If the operator needs the original as written, only the operator runs it in their own shell, or sets `rebel.overrides.command_discovery_limit` as described under The seven hard blocks, and what Rebel Mode may do about them.

### When shell interpretation reaches its work limit

A short command can reach this limit through repeated substitutions, nested brace groups, arithmetic or complex glob patterns. The operator must review the complete command before approving it, including in Rebel Mode. The model can simplify those expressions or split the command within the authorized work; each smaller command still meets its ordinary permissions and hard blocks.

### When what a command runs cannot be read

The model rewrites a backquote substitution as `$(...)`. With the sandbox off, backquotes need the user password, while `$(cat msg)` asks at most an ordinary question and `$($CMD)` asks as an unreadable program.

The model writes the command again with every program and every path it writes spelled out literally. If that is not possible, the model tells the operator what it intended, and the operator runs it in their own shell or changes `rebel.overrides.unreadable_program` in their user configuration.

### When tool policy refuses a call

The model continues with tools allowed in this session. The operator reviews `allowed_tools` and `disallowed_tools`, including the agent's runtime lists, and deliberately changes the policy only if the intended work should be permitted. Start a new session after a change. A model must not use another tool to perform the forbidden call.

### When a tool launch is refused by the host

When a tool launch names a host-process or cgroup failure, the owner runs `resolute doctor`, repairs the reported delegation or permissions, frees the named host resources and restores the readable proc filesystem, then retries with confinement intact.

- If a tool is killed for exceeding its memory or process-count ceiling, the model reduces the work within its existing scope. The owner reviews the displayed ceiling, the tool manifest and `daemon.session_memory_budget_mb` before deliberately changing a supported limit. The model must not run the same work through another tool to evade the ceiling.
- If the session has stopped, the operator starts a new session instead of reviving the closed one.
- If the refusal names an invalid internal cgroup mount layout, the operator keeps the diagnostic output and reports that layout to the maintainer before retrying.

### When a model request fails

The owner checks the endpoint, selected backend and model ID first.

- **A refused connection:** the owner starts or repairs the configured model server.
- **A TLS failure:** the owner repairs the endpoint or trust configuration.
- **A missing credential:** the owner sets it with setup or the secret setting, never in process arguments or a public log.
- **A temporary provider failure:** the model retries when its stated interval has passed.
- **An unsupported request shape or capability:** the owner selects a backend and model that support it.
- **An exhausted fallback list:** the owner repairs one of the configured fallback choices or deliberately selects another model. Repeated identical calls cannot repair it.

### When a package cannot be installed or updated

The owner reads the proposed permissions, hooks, source and widening before approving an installation or update.

- A declined or incomplete typed confirmation leaves the installation unchanged. The owner retries only after deliberately accepting the displayed changes.
- The owner preserves and moves or renames a hand-made folder at the destination before installing over that name.
- The owner restores an unreadable approval or digest record from a checked backup, or removes and reinstalls the package from a trusted source.
- After a failed signature or a changed publisher, the owner obtains a verified package and trusted key. The model must never skip signature or permission verification.

`resolute remove <name>` and then `resolute install <name>` reinstall a package from its source, and `resolute keys list` shows the publisher keys a signature is checked against.

An agent install may reuse an empty destination directory, or one containing only its install lock after a failed attempt. It can also reinstall an agent still recorded in the installed-agent index, including one recorded without an approval record. A nonempty hand-made folder without that record is left alone, and a link at the destination is refused. These directory exceptions apply to agent installation, not skill installation.

Terminal control sequences in package-supplied approval text cannot erase or restyle the displayed changes. Continuation lines inside one hook command are indented, so they cannot read as separate hooks. Read the whole proposal before giving the typed confirmation the prompt asks for.

### When a hook or plugin cannot run

Check the named installation, configuration and current lifecycle state.

- **A disabled entry:** the owner deliberately decides whether to enable it. The model leaves it disabled until then.
- **A malformed installed manifest, unsupported tool declarations or unreadable pins:** the owner repairs them before reloading.
- **Changed plugin files:** the owner verifies and reinstalls a plugin whose installed files changed. The owner or plugin author moves runtime sockets and other non-regular state into its declared private runtime folder.
- **A crashed plugin:** the model lets restart backoff end before retrying.
- **A hook's answer:** the owner or hook author repairs a hook to return the documented JSON answer and exit status.
- **Credentials and confinement:** the owner puts credentials in declared private credential storage, not command arguments. After a confinement failure, the owner repairs the host's isolation before a confined entry can run.
- **A hook's reason:** the model reads it and, if the work is authorized, completes its required condition before requesting the action again. The model must not disable the hook or switch routes to retry. The owner reviews the named hook in its manifest or configuration, and deliberately decides whether to change the policy it enforces after reviewing what it protects.

### When a calendar change is refused

The model reads the event and its current fields before an authorized change.

- The operator supplies a valid timestamp, and an explicit IANA time zone when the machine cannot supply one. An event must end at or after its start.
- The model requests a shorter calendar or reminder window if the range is unsupported.
- After a version conflict, the model reads the event again and applies only the authorized change to the version present.
- After a deletion refusal, the operator makes the deletion from an approved dashboard unlocked with the user password.
- The owner preserves an unreadable or incompatible schedule store, and follows its stated backup or upgrade repair.

The owner reviews existing events or deliberately changes the model-created event limit; a model cannot split or repeat creations to avoid the cap. The limit is the setting `schedule.max_model_events`. The owner raises it with `resolute config set schedule.max_model_events <number>` only after deciding more model-created events are wanted.

### When a canary cannot be created or changed

The model checks the rule's name, action, target and permission requirements before retrying.

- A file target must remain in the creating session's recorded read scope.
- A process target must be a process the creating session started.
- An HTTP target must be permitted by its network policy.
- To watch other work, the model starts it as a background job with a canary.
- While a job runs, its only canary stays. The model stops the job with Process `kill`, or gives new rules with Process `canary`. The only canary on a backgrounded MCP call stays until its server answers the call.
- The owner repairs the creating session's unreadable configuration before further sampling.
- A canary's target or measurement property is immutable. The model deliberately stops the canary, preserving its report, and only then creates a replacement with its existing authority.
- The owner repairs report storage, or the model lets its writer finish before recording again.

A rule whose action is not authorized cannot gain that permission by running in the background.

### When a backup or restore is refused

Read the named folder, credential, live daemon or damaged member in the refusal.

- **A backup:** the owner reconnects the configured destination and frees the required space before retrying.
- **A restore:** the operator supplies the folder's user password and an empty restore destination, or a partial destination from the same snapshot. The owner deliberately stops the destination's daemon and socket activation before restoring.
- **Damage:** the owner preserves damaged manifests and chunks and uses a verified snapshot. The model must not ignore an authentication failure or alter an encrypted member to make it pass.
- **A live database:** when it cannot be held consistently, the operator lets its writer settle before retrying, rather than copying a torn database.

### When a signed release cannot be installed

Read which repair the refusal names.

- The owner frees space for both the new release and the kept binary, restores access to the installation path, or waits for active turns and backups to finish.
- The owner updates a package-managed binary through its package manager.
- After a missing, invalid or revoked release signature, the owner obtains a valid signed release from the trusted release location. There is no verification-disable procedure.
- After an interrupted placement or restart, the owner preserves the kept binary and pending update record, and uses supported update recovery before retrying.
- After a schema mismatch, the owner installs a compatible release. A model must not manually change a version marker.

`resolute update check` says which release is offered, `resolute update` installs it, and `resolute version --verify` re-checks the running binary's signature.

### When a project board action is refused

The model reads the project's board first and uses the returned goal, card and check identifiers.

- A card's parent must be a goal, and a check index counts from zero.
- The model uses a real absolute project folder outside Resolute's data root.
- The designated person completes a check reserved for a person, and the owner answers or reviews a choice reserved for the owner. The agent cannot do either in their place.
- The owner repairs the named project or coordinator record before asking again.
- The operator answers a coordinator's pending question first. The model must not start another coordinator to avoid it.

### When an automation is held

Read the automation's status, held session and log before retrying.

- When a running session or worker holds the automation's place, the owner lets it finish or deliberately ends it. A queued run is not a failed run to submit again.
- The operator attaches to a run waiting for a permission or question, and answers it.
- If the automation record, command or configuration cannot be read, the owner preserves and repairs it.
- After a refused or canceled delivery, the owner repairs the documented destination or permission.
- The operator inspects the existing result before using its supported retry, so work is not performed twice.

### When a remote client cannot connect

The operator checks the daemon or server status, endpoint and authentication token before retrying.

- The operator uses the configured local socket or permitted transport. A tool process cannot become an operator client by connecting to the control socket.
- The operator performs daemon control in their own shell. The model only reports the control action it needs.
- The owner issues an approved replacement for a revoked or expired token.
- For a browser refusal, the operator uses the correct origin and dashboard address rather than disabling the origin check.
- The operator waits for the named rate or connection interval, or lets an existing connection finish.
- For a protocol mismatch, the owner selects matching client and daemon builds. For an incomplete frame, the client integrator sends the documented message shape.

`resolute daemon status` says whether the daemon is running, `resolute mcp server token list` lists the tokens it admits, and `resolute dashboard` prints a new page address.

### When a credential would be exposed

Read which field or destination the refusal names, without repeating the secret in a message or log.

- The owner supplies credentials through the declared secret, private credential file or server environment mechanism, not a command argument visible to other accounts.
- The model removes a credential from ordinary text it would send to an endpoint, or uses only a specifically authorized credential mechanism for that endpoint.
- The owner reviews a suspected pattern false positive against the exact match and intended disclosure. A model must not re-encode or split the secret to evade detection.
- If redaction refuses an event because a secret survived, the owner reports the daemon failure to the maintainer without sharing the secret, and waits for a repair.
- If the refusal says a configured secret is too short to isolate safely, the owner replaces it with a sufficiently long credential before retrying.

`resolute config show --secrets` names every credential that resolved to a value without printing it, and `resolute audit --redaction` checks session logs and memory for a secret that redaction missed.

## Keeping it healthy

Setup, daemon startup, doctor, backup, update and package installation keep the original operating-system error, and name the affected path and a repair. Inspect the named path before moving anything.

- **A file in a folder's place, or a folder in a file's place:** move the conflicting entry to a safe unused path and retry the command.
- **The account cannot write there:** restore its ownership of the folder.
- **A full disk:** free space before retrying.
- **A read-only disk:** restore a writable mount first.
- **No more specific repair named:** check that the disk is mounted and the folder is writable by the account running Resolute, then retry.

```
resolute doctor [--json] [--fix] | doctor --landlock
resolute update [--yes] | update check
resolute version [--verify] [--build-info]
```

`resolute doctor --landlock` answers one question: whether Landlock confines tool file reads and writes on this host.

- It prints the Landlock ABI the kernel offers.
- It exits 0 when Landlock confines tool files (ABI 3 or later), and 6 when it does not.
- It reads no configuration and writes nothing.

The package's AppArmor step asks it, when the profile did not load, before saying whether Landlock remains in force.

### Tool recovery

At startup the daemon stops tools recorded by a daemon that died. On kernels without process handles, it checks each recorded start time immediately before sending the stop signal. A reused PID or an exited process is left alone.

If a process handle is refused for another reason, recovery keeps the record and names the tool and PID.

1. Inspect that PID with `ps -o lstart= -p <pid>`, and check that it is the recorded tool.
2. Stop it in your own shell with `kill -KILL <pid>`.
3. Restart the daemon to retry recovery.

If the process is stuck in a device or filesystem operation, resolve that operation first. Do not stop a process whose lifetime differs from the recorded tool.

#### Verifying the running binary

`resolute version --verify` re-checks the running binary's own signature, read from the `.minisig` beside it, against the embedded release keys. It reports which key verified it, and reports failure if that key has been revoked.

- At release, the install script will keep a `.minisig` there, and a `.deb` or `.rpm` will install one as `/usr/bin/resolute.minisig`.
- The package itself is not signed for apt or dnf. Check the package's own `.minisig` by hand before installing it; the release publishes one for it.

#### Credentials in process arguments

The `Process argument privacy` finding in `resolute doctor` names stdio servers and hooks whose process arguments contain a recognized credential, and says they will be refused.

- Move a server's credential to its declared `env` block, or give a hook an approved private credential file.
- The finding and `resolute config check` omit credential values, and use the same refusal rules as startup.
- For hooks and stdio servers, Doctor resolves relative credential-file arguments in the configured launch `working_directory`, using `/` when it is unset. The operator supplies an existing absolute launch directory, and keeps the approved private file at the intended path, before retrying a directory or credential-file fault.
- At daemon start, each notice is logged once and kept in daemon status, so an upgraded installation says why those entries cannot run.

#### Checking for a release

`resolute doctor --json` is the machine-readable form for monitoring. Its Release check row reads the last saved check, including failures and their repair. It makes no release request, and does not reset the check's time or failure count.

`resolute update check` asks the release location this build was made with which version is newest, and says whether it is newer than this one.

- The manual and daemon checks save the same result for doctor and the page.
- Each failed attempt keeps its actual time and increments the consecutive failure count. An automatic retry is due after one hour.
- A successful check clears that count, and schedules the next automatic check after one day.
- An explicit `update check` asks now, even when that automatic check is not due.
- A build from source carries no release location, says so, and asks nobody.

Release addresses and redirects:

- The latest version is read from `{base}/latest/download/latest.txt`.
- Named assets use `{base}/download/v<version>/<asset>`.
- Release downloads follow at most five redirects, each to an absolute `https://` address, including another host.
- An insecure redirect or a sixth hop is refused with the address and a request for the Resolute maintainer to repair it. Nothing is installed on that refusal.

`SSL_CERT_FILE` can add a PEM bundle of trusted TLS roots for release downloads.

- It is read from the environment of the process that checks: the daemon's for automatic checks, and the systemd unit's environment when systemd runs that daemon. A shell's `resolute update check` can therefore trust a root the daemon's check does not.
- This trust applies only to release downloads. No other Resolute client reads it or adds these roots.
- An added root widens who can control the network path, including the unsigned latest-version answer. Signatures and checksums still govern installation.
- If the file cannot be read or contains no usable certificates, the operator must fix or unset `SSL_CERT_FILE` before retrying.

#### Confirming and rolling back an update

The updater checks the installed bytes after the version answer and daemon restart. A rollback waits for the restored daemon to answer from the original binary, when one was running. It then reads the restored bytes back byte for byte, and checks that the `.previous` path was consumed.

Before replacement, a durable `.unconfirmed` record names the release and the checked original and replacement bytes, and update status says it is not yet confirmed. While that install confirms, an automatic update's failure is held back for 15 minutes, and only an install still unconfirmed after that is reported as failed.

If the updater is interrupted, the next daemon start, `resolute update`, or `resolute update check` restores the checked previous binary under the update lock, records and prints the rollback, then stops. Run the restored command again, and restart the daemon with that release before using it.

- A live updater keeps the lock during verification, so its daemon restart can proceed.
- An unreadable record, or a missing or changed rollback copy, refuses recovery and keeps the record for retry. The refusal and doctor's Stuck records row name the record's path and the `mv` that sets it aside once a trusted release is in place.
- If the installed binary matches neither digest in the record, recovery preserves the obsolete record beside the binary under an `.unconfirmed.obsolete` name, and allows startup. The notice names both paths. Inspect that record against the installation history before removing it. Recovery leaves the installed binary and rollback copy unchanged.
- An undecided record that matches the installed binary still requires recovery before startup.

Once the release passes its checks, the placement record holds that decision before cleanup or status recording is attempted.

- A cleanup or status-write failure is reported. The verified release is kept, and the next start retains it.
- A decided record left by a cleanup failure is retried without undoing its decision.
- If rollback restored the previous binary but its daemon restart was not verified, that outcome is recorded and the placement intent is cleared. The next start is not refused as an interrupted update.

Rollback does not undo data migrations. Any stores or sessions the restored release cannot read stay held out until a compatible release is installed.

The list of projects (`projects.json`) records its shape, and `projects.shape` beside it marks that this release wrote it.

- A release that gives ids but predates the shape rewrites the list without what this release adds. When this release is back, it sees the mark beside a list with no shape. It works out again which boards are sealed with their project's id, records each board's first line and folder again, and says so in `resolute project list`.
- A list in a shape this release does not read, written by a newer release, is refused with nothing changed.

#### Restarting the daemon after an update

Starting a process alone is not a verified restart.

- An unreadable pidfile refuses a restart.
- A socket path without a live pidfile refuses the update until the operator repairs that state. The exception is a path systemd's socket unit holds while its service is not running: that daemon is waiting for its first command, not stale, and the update goes ahead.
- A socket that never answers, or drips incomplete replies, cannot extend the updater's absolute wait deadline.
- If the original binary is restored but its daemon does not answer, the refusal names that remaining failure.

#### Disk space for an update

Before the release body is downloaded, the updater checks room for the maximum 256 MB release, the kept installed binary, a small metadata allowance, and the daemon's configured disk-free floor when available. It checks again with the actual release size before placing any installation files. If space is too low, the refusal names the bytes needed and available, and asks the operator to free space or move the installation. The installation is left unchanged.

#### Installing an update

`resolute update` installs the newest release in place of this binary.

- **Verification.** It downloads the binary, its signature and its checksum, and installs nothing unless the signature is from one of this build's embedded, unrevoked release keys and the checksum matches. It names the key that verified the download, and refuses a release signed by a key a revocation has retired.
- **Rollback.** It keeps the binary it replaces beside it as `resolute.previous`, and restarts the daemon if one is running. If the new binary does not say its version, or the daemon is not running the new binary and answering within a minute, it puts the previous one back and starts the daemon on it again.
- **An interrupted signature.** If the machine stops after the new binary took its place and before its signature was put beside it, the daemon finishes that on its next start, once the signature it finds staged checks against the binary.
- **Confirmation.** It asks before installing; `--yes` does not ask.

The update is refused:

- while any session is in a turn, because a restart would cut the turn off. It checks again immediately before restarting;
- when session inventories cannot be read;
- for a binary owned by a package manager, even when its folder is writable, including equivalent merged /usr paths. Update that package with apt or dnf;
- while another replacement attempt runs. Only one may run at a time, until the current attempt finishes or rolls back.

A failed placement removes its own temporary files, so a later attempt can retry. Rollback restores the previous signature, including its absence when the old binary had none.

An update's restart is refused while a backup is being made in the configured backup folder, and the refusal names it. Retry after the backup finishes. A backup configuration or plan that cannot be read also refuses the restart and names what to repair. It is refused the same way while sign-in is held after wrong user passwords, because the restarted daemon would lock every open page until the hold ends; the refusal says how many seconds remain.

#### Update modes

`[update] mode` decides what the daemon does on its own. Setup asks which, and chooses none for you; until one is chosen the daemon checks for nothing. A copy built without a release location has nowhere to look, so setup does not offer the choice: it leaves `update.mode` unset and says why.

- **Off**: nothing, no checks and no notices.
- **Automatic**: once a day it asks the release location, and installs a newer release (as `resolute update --yes` does) when no turn is working.
- **Prompted**: once a day it asks, and when a newer release is there, every open page asks "An update is available. Install it now?". Yes installs it the same way, from a dashboard unlocked with the user password. The page then says what came of it: installed, or refused or put back, in the updater's own words.

How an automatic update runs:

- Under systemd the updater runs in its own unit, so the restart does not stop it. Without systemd the daemon waits on the updater it started.
- An updater that exits without recording what it did is recorded as that, with nothing known to be installed, and its output is in `update.log` in the data root.
- An updater unit that systemd could not start is recorded as not started, naming the unit.
- An automatic installation that fails or puts back the previous binary sends a notice to every open page, naming the failure and the status, log and retry commands. The same notice is kept with the update outcome, and shown when an operator page connects again.
- A repeated clock tick does not repeat an unchanged failure notice. An update that started still waits for its existing daily automatic retry interval.

What the daemon last heard is kept in `update.json`, and the updater's output in `update.log`, both in the data directory.

- A check that could not reach the release location is tried again within the hour, and shown as `check_failed` in the update status, so a quiet status is not taken for "up to date".
- An automatic install that failed before the updater ran is kept as the outcome.
- Settings > Updates shows this version, the mode, when a check last worked and, after one that did not, the daemon's words for why.

**Resolute is free software under the GNU Affero General Public License v3**. The daemon's version reply and the MCP server's `initialize` reply carry the source offer as `source`. Each release publishes `resolute-<version>-source.tar.gz` beside its binaries, the complete source they were built from.

### When a record file exceeds 1 GiB

A data-home reader that requires a regular file refuses a named pipe, socket, directory or device before reading its contents. A named pipe is not a way to stream a record into these commands.

- Inspect the named path and its type without opening it as text.
- Preserve the existing state and, after stopping the daemon or work that owns it, restore the intended regular file from a known-good source.
- Repair the object type as well as its permissions before retrying. The separate size limit still applies to bounded record readers.

The same holds for writing. A lock, record, copy or staged file that Resolute writes is refused, untouched, when what stands at its path is a named pipe, socket, directory or device. The refusal names the path and what is there, and nothing is locked, truncated or written. A non-regular draft lease, or an abandoned draft or lease that cannot be removed, is left in place with a warning that names it and says to remove it by hand, and new drafts are still made.

A whole-file record reader or bounded record append refuses a file larger than 1 GiB (1073741824 bytes), or an append that would cross that limit. The refusal names the file and the operation that did not happen. Existing records are kept intact; repeated retries cannot make the file smaller.

To repair it:

- First inspect the named file's size and record type without loading it whole into memory.
- Keep an intact copy before changing it, and let work finish or stop the daemon that owns the file before replacing live state.
- Do not truncate the file, split a JSON document into pieces or discard records just to satisfy the guard.
- Use the supported retention or cleanup operation for that record type if one exists.
- Otherwise, restore a known-good copy below the limit only after checking which later work it would omit, and preserve the oversized original for recovery.
- A full backup restore follows the empty-destination procedure in Backing up, and moving to another machine.

For fresh work while the old records are preserved, choose a separate unused `RESOLUTE_HOME`, complete setup there and start a new session. Do not copy the oversized record into that new home. The previous sessions and records remain in the original home; choosing another home does not migrate them. Retry the original operation only after the required record is valid and below the limit. There is no setting that disables this guard.

## Backing up, and moving to another machine

Resolute copies its data root in two ways. An encrypted backup runs on a schedule you choose and is restored with the user password. A full export is a single archive for moving to another machine. Both leave out what belongs to this machine alone.

**Turning backups on.** Backups are optional and off until you enable them with the user password. In Settings, an unlocked dashboard opens Backups, chooses the folder, time, days, retention and cap, then enters the password and saves. The page shows space used and notices when a backup is skipped or fails. The first snapshot stores everything eligible in the data root. Later snapshots store only changed chunks and share unchanged chunks.

- `backup.enabled` turns unattended backups on or off and defaults to false. Enabling requires the user password on the Backups page or through `resolute backup enable`.
- `backup.time` sets the scheduled time as HH:MM in UTC, default 03:00.
- `backup.days` chooses an array of mon, tue, wed, thu, fri, sat, sun. `["every"]` means every day, and the default empty array schedules nothing.
- `backup.keep` sets how many snapshots to retain, at least 1 and default 7. The oldest snapshot is removed first, followed by chunks no retained snapshot uses.
- `backup.folder` names an absolute backup folder outside the data root and its parents. No folder is chosen by default. Until one is set, `resolute backup now`, `list` and `restore` refuse and say that `backup.folder` is empty. `restore --folder` names a folder for that one restore.
- `backup.max_size` caps total backup bytes. 0, the default, means no cap. Otherwise the oldest snapshots are removed first until the set fits, and a snapshot that cannot fit by itself is skipped with a notice.

Set these values in your operator config.toml, then run `resolute backup enable` and enter your user password. `resolute backup disable` turns scheduling off. The command and the page validate the same settings. A generic settings write (`resolute config set` or the page's settings) cannot change any `backup.*` value. Those go through the Backups page or `resolute backup`, which ask for the password.

```
resolute backup now
resolute backup list
resolute backup status
resolute backup restore <snapshot> --into <empty-dir>
resolute backup restore <snapshot> --folder <backup-folder> --into <empty-dir>
```

**Running a backup.**
- An explicit backup now can run even when scheduling is off. One that makes no copy says why and exits as a refusal, and `resolute backup status` then names the newest copy kept.
- While a snapshot is being made, `resolute backup status` says it is being made now and since when. A snapshot that was stopped before it finished says so, and that it made no copy. The next backup, scheduled or not, even one that is skipped, takes back the chunks it had written, and that backup's notice says how many.
- Scheduled backups run once in the chosen minute and day.
- A backup is skipped with a notice when free space is less than the larger of 1 GB or twice the last backup's new bytes. A copy must also leave 1 GB free after its new bytes.
- Settings shows the bytes used and the last notice. A scheduled skip or failure also appears as a live notice on the page, with a Dismiss button. The next successful scheduled copy clears it.
- A damaged backup status record does not stop the schedule, and neither does a damaged newest snapshot.
- A backup that finds nothing in the data root to carry is refused rather than saved, so a run that carried nothing never pushes a good snapshot out of the kept set.

**Restoring.** Restore needs only the backup folder and the user password, including on a new machine using `--folder`.
- **Checks first.** Restore authenticates the sealed manifest and every chunk before writing anything, and names a damaged or missing member.
- **Destination.** The destination must be empty, or one a partial restore of the same snapshot left: running the same restore again finishes it. Without `--into`, the destination is the configured data root, which must be empty.
- **Two passes.** Restore reads the snapshot twice. The first pass authenticates every chunk. It holds in memory, all at once, only the members it reads to say what the snapshot would run: the configuration, the smart home device record, signing keys under `keys/`, team manifests and canary state records. Each of these may be at most 16 MiB; a larger one refuses the restore before anything is written. The second pass writes one member at a time and holds no more than one chunk of it in memory. A backup of any size therefore restores on a machine smaller than the data root, though the whole destination needs the disk space.
- **What would run.** Before writing anything, restore lists what the snapshot carries that would run or be trusted once restored. This is the same list `resolute import` shows (below), leaving out each line the configuration already here would show too. When that list is not empty and the snapshot comes from a folder other than the backup folder this machine is set to use, restore also asks for the typed confirmation, and without it nothing is restored. A snapshot from this machine's own backup folder, or one that carries nothing new, asks nothing beyond the password.
- **Files and credentials.** Bytes, paths and file permission modes are restored; setgid, setuid and sticky bits are not. Restore does not bring credentials back: set them again with setup.
- **A daemon on the destination.** Restore refuses while a daemon is running on the destination, or when it cannot tell whether one is. It holds the destination's daemon start for the whole restore, so no daemon starts there until it ends, and it refuses while one is starting. A systemd socket still listening for the destination refuses the restore too, because its next connection would start that daemon. Stop the socket and service named by the refusal before retrying.
- **What counts as empty.** A destination counts as empty when its only entries are the start lock a stopped daemon left and Resolute's own list of projects with no project in it (`projects.json`, its lock and `projects.ids`, which `resolute project list` writes on a fresh data root). That list is moved into a hidden folder inside the data root for the restore, so the restored data root is exactly the snapshot, and its projects are given their ids the next time it is used. The list is put back if the restore is withdrawn before it writes anything. Once the restore has begun writing, the list stays in that folder, the error says where, and restoring the same snapshot again finishes and deletes it. A data root a daemon has run in is not empty. Neither is one holding `pastes/`, the text a terminal paste was kept as, which is yours and is not set aside.
- **Symbolic links.** When the snapshot left out symbolic links, restore names each one and its target so you can make it again.

**What a backup carries.** Copies cover Resolute's own data root only, never external stores, project folders or models.
- A store `stores.*` keeps outside the data root is not in a snapshot. The backup's notice and the daemon log name it and its folder.
- Backups reuse export's walk, credential filtering and SQLite checkpoint handling. Each database is held under a read for the length of the copy once its journal holds nothing the main file lacks, so it is carried whole and exactly as it is. A database that keeps changing through five tries is refused, and nothing is copied.
- Left out: secrets, logs, sockets (the daemon's and the MCP server's), pid, the Telegram webhook secret, the private machine backup key, and the workspace when it lies inside the data root. A workspace that holds the data root, such as your home folder, leaves it in.
- A symbolic link in the data root is not followed and not copied. The backup's notice names each link and its target.
- A backup refuses any data file holding a credential, whatever its size. A file past 16 MiB is scanned as it streams. When it is a JSON document, it is also read again from its start as one document, so a finding that needs the whole document is found too.

**Encryption and the password.**
- Paths and contents are encrypted with AES-256-GCM, and keyed chunk names reveal no plaintext hash.
- Each folder carries a random master key wrapped with the user password using PBKDF2. The machine keeps a mode-600 copy for unattended backups.
- A binding tag lets unattended backups refuse a replaced or damaged wrapped master key without storing the password.
- After restoring onto a fresh machine, set its user password to the folder password and enable that folder. This recovers the private local key and resumes the existing set. You can then change the password with every registered drive connected.
- Changing the user password rewraps every registered folder; reconnect those drives first.
- Save the password separately: losing it and the machine key loses access to the copies.

**An interrupted password change.** If a password change is interrupted, a correct password is accepted while recovery rewraps the backup folders it can reach. Unreachable folders stay in the sealed recovery intent and are retried on later correct password checks. The log and `resolute doctor` name them. Reconnect them, or use `resolute backup forget <folder>` with the user password if a folder will never return. Forget removes the folder's registration and pending rewrap here, without deleting its backups. The recovery intent stays on this machine and is excluded from copies.

A full export is the command for moving to another machine:

```
resolute export <file.tar.gz> [--with-secrets]
resolute import <file.tar.gz> [--into <dir>] [--force]
```

**What export carries.** Export walks the data root recursively, including files it does not recognize.
- A store `stores.*` keeps outside the data root is not in the archive, and export names it and its folder.
- A default export refuses when the configuration cannot be read, because it cannot identify configured private files. Repair the configuration and export again.
- A deliberate `--with-secrets` export can still copy that data root. It says that stores moved by `stores.*` were not resolved and names any `stores.*` setting it can see in the file.
- Left out: `secrets.toml`, because it holds your API keys; the default daemon socket, pid file, daemon logs and the Telegram webhook secret (`platforms/telegram-webhook-secret`), because they are machine-local; what belongs to this machine alone (below), including session `anthropic-replay-*.json` files even with `--with-secrets`; lock files and symbolic links; and a SQLite `-wal` or `-shm` whose database export has just flushed.
- A journal export could not flush remains subject to the checks below. An opaque database or journal makes a default export refuse rather than silently lose committed data.

**The MCP TLS identity.** Default exports and encrypted backups leave out the configured MCP TLS private identity, including another hard-link name for the same file. The public certificate remains portable. A deliberate `resolute export --with-secrets` may include the private identity if it is under the data root; treat that archive as a credential. Otherwise install a new private identity on the destination, set `mcp_server.identity_file` and its matching certificate, and keep the private file owner-only. If a default export cannot read the configuration well enough to identify private files, repair the configuration before exporting again.

**Credential checks.** Default export leaves out `secrets.toml`, strips credentials from the bundled configuration, and checks every remaining member and its name under the session log's redaction rules.
- It refuses the whole export if a member contains a recognized credential or cannot be checked as text. The refusal names the member, and the partial archive is removed.
- It does not rewrite signed records or silently omit documents.
- When the export finishes, it reads the written files again as text and says what it found. It says a restore brings back no API key only when every file was read and none held one. A file that still reads as holding a credential is named. A file it could not read is named with the reason (the first ten, with the rest counted), and the archive is then said to possibly contain API keys.
- When the configuration cannot be loaded, known key values are not checked, and the export says so and points to `resolute config check`.
- `--with-secrets` deliberately bypasses those checks and includes credentials. Use it only for a private credential-bearing backup.
- An export that would carry more than 4 GiB is refused, because `resolute import` takes back at most that much from one archive.

**What stays on this machine.** An export and an encrypted backup carry the same data root, and both leave out what belongs to this machine alone:
- the user password verifier (`admin_password.json`)
- paired-device hashes (`devices.json`) and hardware device-key hashes (`device_keys.json`)
- the backup machine key (`backup-master.key`), the backup folder list (`backup-folders.json`) and the backup status (`backup-status.json`)
- the password-change and attempt records, and the Telegram webhook secret
- each installed skill's approval record (`.approval.toml` under `skills/`)
- the MCP server tokens (`mcp/tokens.json`), the MCP network admission record (`mcp/admission.json`) and the approved MCP tool shapes (`mcp/tool-shapes.json`)
- the classifier's cached verdicts (`classified/`)
- each session's private boundary key (`fence.key` in the session's folder, made again when the session is next resumed)

After a restore or an import, issue new MCP server tokens (`resolute mcp server token generate`), install them in each client, and confirm plain access again if it was on. The approved tool shapes start empty there. Each MCP server's tools are recorded again the first time the server is seen there, and a later change to one is asked about before the model is offered it. Check that each MCP server is the one you expect before its tools are first used.

`--with-secrets` adds `secrets.toml` and the configuration's credentials to an export, and nothing from that list. An export also leaves out the daemon socket, pid file, logs, lock files and `shares`. A backup also leaves out `models`, `projects`, `shares` (a project held ready to share is made again by sharing it again), `logs`, `update.log` and a workspace inside the data root.

**What `resolute import` asks about.** Before it unpacks anything, `resolute import` names what the archive carries that runs or would be trusted, and asks for the typed confirmation. The list covers:
- hooks, MCP servers, grants and allowed commands in its configuration
- a model endpoint other than the one configured here
- agents, plugins, skills, modes and scheduled work
- a `secrets.toml`
- smart home devices set to low security
- teams and the members that may wake each other
- each canary with the target the daemon reads for it under the read grant its own record carries
- programs, package code and Jupyter kernels in the managed tools store
- each signing key under `keys/`, shown with the key itself so you can compare it with the publisher's

Names and values from the archive are shown with terminal escape sequences removed and with other control characters, hidden direction marks and line breaks shown as `?`, so an archive cannot change how the list reads. The file and link names an import or a restore reports afterwards are shown the same way. A key you import is trusted like one added with `resolute keys add`; `resolute keys remove <name>` takes it back out.

When an import finishes, it reads every restored file again as text and says what it found. It says no API key came back only when every file was read and none held one. A file that reads as holding a credential is named. A file it could not read whole as text (not a regular file, not text, or larger than 16 MiB) is named with the reason, the first ten with the rest counted, and the check does not cover it. Inspect those files yourself and rotate any credential you did not mean to carry across.

**After moving.** `resolute import` and `resolute backup restore` drop every file on the machine-only list from an archive that carries one, including an archive made by an older release.
- Set the user password on the new machine with `sudo resolute setup credentials`, pair each device again, and add each hardware device key again.
- An imported or restored skill arrives unapproved. The first time it loads, each of its hooks is asked about before it runs, and `resolute install` approves them for good.
- A restore puts back each file's recorded owner and group bits. Bits for other accounts and the set-user-id, set-group-id and sticky bits are not restored; recorded group access, including group write, remains. Plain import instead writes private files, retaining only the recorded owner-execute bit.
- Encrypted restore asks for the user password, and asks for the typed confirmation only for a snapshot from another backup folder that carries something new, as described above.

**Archive files.** Backup files are owner-only from creation, including while a raw backup is still being written. An existing destination, including a symbolic link, is refused. An export is written to a hidden part file beside its name (`.<name>.part-<pid>-<n>`) and renamed to that name only when it is whole, so the name never holds a partial archive. A name that appeared while the export ran is not overwritten: the export says so and removes its part. The next export to the same name removes the parts an export that was stopped left behind.

**Files that keep their original text.** Redacted logs do not mean every file on your machine is redacted.
- Saved prompts, automation instructions, calendar entries and notes retain their original text so they can be used again.
- The prompt, automation and calendar databases and their SQLite journals are protected before opening. Existing permissions are narrowed to the data-file policy, not widened.
- Journals may contain committed data after a crash: let SQLite recover them instead of deleting them yourself.
- Compressed daemon logs are written privately before replacing the destination; the raw rotated log is removed only after that succeeds.

Session attachments, cabinet source documents and undo or snapshot before-images also retain original bytes, including credentials if the original held them. They are private recovery data, not sanitized log copies, and session completion or failure does not erase them.
- Attachments are kept in the session's working folder (`.resolute/attachments/<session id>/`), not in the data root, unless the working folder could not take them. There they are as private as the project folder is, and removing the session removes them.
- Installed package source, approval records, configuration and credential stores likewise need faithful readback.
- Temporary editor drafts, collapsed pastes, task records and operational notices may also retain text outside the session log's redaction boundary.
- Keep the data root private; do not share it on the assumption that log redaction covers those files. `audit --redaction` checks logs and memory, not every file in the data root.

**Signed Anthropic thinking.** Signed thinking is a separate private replay exception.
- Only the signed blocks are kept byte-for-byte in account-owned mode-0600 session `anthropic-replay-*.json` files, bound to their session and event.
- These files stay on this machine and are excluded from backup and export copies.
- The provider receives those original signed blocks, including a value the model generated. The operator's plain text, event log and Chronicle copies remain redacted.
- Missing, corrupt or unsafe replay storage stops the next model turn.
- After a restored backup or import, which never carries these files, send a new message in the session: the turns before it are then sent without their signed thinking. Restoring the original private replay file, or starting a new session, also works; edited thinking is never substituted.

Signed thinking is sent back only to the endpoint that produced it. After a fallback to another endpoint, or another base URL, the signed thinking of the current tool loop is left out and the turn continues without it; the same endpoint serving another model keeps it. A session recorded by an earlier release keeps its signed thinking until it records a change of endpoint.

**Automation and agent records.**
- Automation startup and refusal audit copies use the configuration resolved for the automation's project to redact descriptive text and credential-bearing names. The stored instructions remain private and faithful because they will be executed again.
- Governance notice text uses the waking project's configured redactor; its routing identifiers remain faithful.
- Agent runtime indexes and notice files use the private data-file policy, including on rewrite.
- Agent message queues and task ledgers retain original messages, assignments and results for delivery and replay. Their private storage is not a claim that they are sanitized: redacting an assignment could change what another agent is asked to do. Keep these files private even when the associated event log is redacted.

**Chronicle exports.** A chronicle JSON export is explicitly raw evidence, not a sanitized backup. It preserves cached payload text with its recorded hashes and may contain credentials; no additional redaction check is made on that copy. Its `record_exported` audit event uses the operator's configured redactor, including known credential values, rather than just the built-in patterns and exemptions.

**Classifier caches.** Classifier caches store SHA-256 fingerprints of exact command bytes, not command text. Fingerprints are not encryption and do not make a cache anonymous. A corrupt cache is cleared when it is next loaded. A cache that cannot be read or written is named in the daemon log, the session is told once, `resolute doctor` shows it on its Classifier cache row, and its answers are not used.

**`import` never merges.** It writes into an empty directory or refuses, naming the two ways forward: import into a new directory with `--into <dir>`, or pass `--force` to set what is there aside. A merge between two data roots has no defensible rule for a session id that exists in both, and inventing one would corrupt an append-only log.
- `--force` does not merge either. It moves the directory that was there, whole, to `<dir>.before-import-<seconds>` beside it, says where, and imports into an empty one.
- A directory holding only Resolute's own list of projects with no project in it counts as empty, as it does for a restore (it is set aside only after the import is confirmed). One holding `pastes/` does not.
- If the import stops partway, the directory that was set aside is moved back whole, and the import says so. If it cannot be moved back, the import says where it is kept and how to rename it back.
- Nothing is deleted; remove the set-aside copy yourself once you no longer want it.
- Import reads that directory's pid file and refuses while a daemon is running there, or when it cannot tell whether one is, since the daemon would go on writing into the imported data. Stop it with `resolute daemon stop`, or, when systemd starts it on demand, with `systemctl --user stop <unit>.socket <unit>.service`, as the refusal says.

Import holds the destination's daemon start for the whole import, so a new daemon or another import cannot start writing there during it. A systemd socket still listening for an occupied destination also refuses import, because its next connection would start that daemon; stop the socket and service named by the refusal before retrying.

Imported files receive the archive's restricted permissions before their bytes are written, including when replacing an existing file. Import preserves raw source bytes; it is not redaction or secure erasure. A failed import can leave partially restored files, so check the destination before retrying.

## Checking that redaction held

```
resolute audit --redaction
```

This is a verification pass over every session log and memory file. It scans for unredacted secrets and reports any it finds. It never runs automatically: you start it, and a periodic run is worth doing.

`redaction.allow` lists exact pattern matches exempted from shape-based redaction in session output and logs, and from credential-pattern refusals in process arguments.
- It is a list of strings. It has no declared default. Omitted or empty grants no exemptions.
- Each entry is the whole matched text, such as `name=value`, rather than a pattern or just the value.
- Known configured credentials remain refused in arguments and redacted in output. Private-key blocks remain redacted in output.
- In arguments, the generic name/value credential pattern recognizes credential file paths as file references rather than embedded values: a name ending in `_file` or `-file` with a path starting `/`, `./`, `../` or `~/`, or a value naming an existing file.
- Only you may set it; a project cannot.

A project-value exception also covers its pgpass and JSON-escaped file spellings, including another collected project value with the same literal spelling.

## Clearing the command classification cache

```
resolute cache clear
```

Bash commands are classified through the six layers every time they run. The cache holds, per project, the model's answer and nothing else, and that answer applies only to the model that gave it: a session on another model asks its own.
- The allowlist, catastrophic and structural layers are read again each time. Taking a command off the allowlist or starting a mode therefore takes effect at once, and a mode that switches the model layer off never sees a kept answer.
- A command that reached layer 6 because no model answered is treated as a write that time and asked about again next time. No model answered when none is configured, the model could not be reached, its answer was neither word, or the session was stopped while it was asked.
- Clearing the cache makes the next use of each command put it to the model again.

**Nothing about what is allowed changes.** The cache is a speed-up, not a policy, so clearing it is a diagnostic step, not a way to alter permissions. If there is no cache for the project, the command says so and does nothing. If the cache is there and cannot be removed, it says so and exits non-zero.

**The cache is what this machine decided, so it is kept with your own data** and not in the project. A cache file sitting inside a project is not read: a directory that arrives with a checkout does not get to answer a permission question before you see it.

## Auditing what you have granted

```
resolute grants list [<session-id>]
resolute grants show
resolute grants revoke <grant-id> --session <session-id>
```

- **`list`** shows one session's grants: the id to revoke it by (the sequence number it was granted at), tool, scope, and the time it was given. The argument is a **session** id, and with none it reads the newest session.
- **Only retained permission appears.** A call you allowed once, and a call you denied, are answers rather than retained grants; `resolute log` has every one of them. A call from a tool that names no path keeps no scope, and the row says so.
- **It is a record, not a live authorization check.** A grant the log records as revoked is left out, whether by `revoke`, a page, `/clear` or a resume (session grants do not carry over one). A grant whose session has since ended is still listed.
- **`list` and `show` divide the grants.** `list` explicitly omits standing and continuous-read canary grants and points to `show`. `show` reads standing grants from the user config and continuous-read canary grants, omits other config layers, and points back to `list` for session records.
- **`revoke`** withdraws a grant mid-session by **its own** id, in the session `--session` names. Every session numbers its own grants, so the session is always named; without it, `revoke` names the newest session for you and revokes nothing. It reaches the session through the daemon, where every live session runs, so with no daemon running nothing holds a session grant and there is nothing to revoke.
- **`/clear`** in the session drops all of its grants at once.
- **Pre-granted reads.** A read `--yes-fs-read` pre-granted at the start is a session grant like any other: `list` has one row for each reading tool it covers, and `revoke` withdraws them one at a time.

Approving a scope is only half of being in control of what you grant. These commands are the other half: they let you ask what a scope has allowed since you approved it.

## The prompt library

```
resolute prompt new <name> --category <category> [--body <text>]
resolute prompt list | show | new | edit | remove
```

The prompt library holds prompts you keep and reuse.
- `/prompt` inside a session opens the drawer and inserts one into the input.
- A prompt made or edited from the drawer is typed in the session on one line. The session runs in the daemon, where an editor would have no terminal of yours.
- `resolute prompt new` and `resolute prompt edit` open your `$EDITOR`. `$EDITOR` may carry arguments, such as `code --wait`.
- A save from `resolute prompt edit` or from the drawer is refused when the prompt changed somewhere else after it was read. Nothing is saved, and the edited body is kept under `drafts/` in the data root as an `.unsaved.txt` file, at the path the refusal names.
- A prompt's id is never given to another prompt, even after it is deleted.
- The library is user data: `resolute export` backs it up, and nothing prunes it.
- Creating or updating a prompt redacts recognized secrets, including configured keys, before saving its body. Every reader sees the saved body.

## Imported session history

Session chains are authenticated with a random private key belonging to this installation.
- `session-history.key` stays at mode 0600 in the data root. It never travels in exports or encrypted backups, including exports with secrets.
- Keep an owner-controlled offline copy if recovery of local authentication is required. Losing or replacing it makes existing logs imported history.
- Do not install a key from an archive or another installation.

Imported and older unkeyed logs remain readable and are marked as imported. They cannot resume until you explicitly accept their existing contents. To accept one:

1. Read `resolute log <id>` and inspect the source.
2. Stop the session writer and daemon.
3. Run `resolute sessions accept <id>`.
4. Type the exact session id and full fingerprint shown in the confirmation.
5. Resume with `resolute resume <id>` afterward.

A changed log requires a new review and confirmation. Acceptance records the original imported fingerprint and creates a locally authenticated chain; it does not establish who authored the imported contents. Existing source restrictions still apply. For an incomplete or invalid log, recover a complete trusted copy before accepting it, or start a new session with reviewed excerpts.

## Reading a session log by hand

Spilled payloads are read only from regular files in the session's cache.
- The blob name must be its 64-character lowercase SHA-256 digest, and each payload must fit within 64 MiB.
- Links, named pipes and devices are refused.
- If a payload cannot be read, keep the session record and restore the matching ordinary cache file from a trusted copy. Do not substitute a path or rename unrelated content: the reader checks the digest.
- For content above 64 MiB, inspect the original outside the session reader and provide smaller excerpts in a new session.


```
resolute validate-schema <log_path>
resolute help [<group>|<command>]
resolute manual [<words>]
```

`manual` prints the sections of this manual about the words given, and with no words lists every section. It reads the copy built into the binary and needs no daemon. It runs inside a session's sandbox, so the agent uses it to answer a question about Resolute; it is on the read allowlist and never asks. Every other `resolute` command run by a session's tool inside its sandbox sees a stand-in home with none of this machine's Resolute data, so it says that instead of answering. The operator runs those in their own shell.

`validate-schema` checks a session log against the event schema and names any row that does not match. Use it when you are inspecting a log outside the product and want to know whether it is intact.

**When the session log refuses a record, the work stops there.**
- A tool call the log cannot record does not run, and neither does a call whose covering grant cannot be recorded.
- If a tool ran and its result cannot be recorded, the turn stops and says so, because a resume, a replay or the page would not show what the tool did.
- A mode change or a plan rejection the log refuses does not take effect.
- A session whose ending or detaching cannot be written says so where it ends and in the daemon log.
- The usual cause is a full disk under the session log: free space, check what the tool changed, and ask again.

`resolute help` with no argument lists every group and every command. `resolute help <group>` narrows it to one, and `resolute help <command>` gives that command's own page.

`--help` and `-h` do the same thing from wherever you already are: `resolute models add --help` answers about `models`. It works part-way through a command you are still composing, not only as the first argument.

## Commands inside a session

These commands are typed at the prompt while a session is running. `/help` prints a short form of this list in the session itself, and `resolute help <command>` answers for any of them.

Two settings decide when pasted text is collapsed into a placeholder. You or a project may set either.
- `paste_collapse_threshold` sets the newline count at which pasted text is collapsed into a placeholder. It is a whole number, 0 or more, with no upper bound in the schema. It defaults to 5 newline characters. Zero disables this trigger; the character trigger can still collapse the paste.
- `paste_collapse_char_threshold` sets the Unicode character count at which pasted text is collapsed into a placeholder. It is a whole number, 0 or more, with no upper bound in the schema. It defaults to 2000 characters. Zero disables this trigger; the newline trigger can still collapse the paste. Text starting with / is not collapsed.

```
/model [id]             switch the serving model
/model-config           add a provider, endpoint and API key
/web-config             choose a web search provider
/rebel                  turn Rebel Mode on (/rebel off, /rebel status)
/rebel-config           choose what Rebel Mode may override
/plugin-config          see installed plugins and how each one runs
/mode [name]            turn a mode on (stacks; /mode off <name>; /mode none clears)
/agent [name]           switch agent
/skills                 list installed skills
/skills expand <name>   add a skill's full summary to the conversation without invoking it
/skills refresh         rebuild the skills index from what is installed now
/<skill-name> [task]    invoke an installed skill, with an optional task
/<author>/<name> [task] invoke the copy of a skill that another copy shadows
/context                context status
/context expand         status with the live token receipt beside it
/context on | off       turn context management on or off for this session
/context pins           what is pinned
/context unpin <seq>    release one pin
/context review         go through your file cabinet and clear what you choose
/memory list            memory topics for this project
/memory show <topic>    read one topic
/plan                   plan approval status (on|off to toggle)
/plan approve           approve the pending plan and unlock the ATTACK gate
/plan reject [reason]   reject it; the gate rolls back to SCOPE
/unlock                 release the gate lock and a failure-recovery hold, staying at the same gate
/prompt                 open the prompt library and paste a saved prompt
/mcp-auth <server>      store new tokens for a server that needs authentication, without echoing them
/mcp-prompt <server> <name> [arg=value ...]
                        send an MCP server's prompt as your next message
/clear                  drop this session's grants and its classification cache
/hooks                  what governs this session and when each hook last fired
/hooks on | off <key>   switch a built-in hook for the sessions that follow
/hooks reload           say when an edit to [hooks.custom] takes effect (the next session)
/scoreboard             this project's metrics, with staleness
/help                   this list
/end                    end the session
```

`/fl/<name>` is the namespace for skills Freedom LLM ships and signs. A skill Resolute did not ship and sign answers under its author's name, or `/local/<name>` when it names no author other than Resolute's.

`/mcp-prompt` asks a connected MCP server for one of its prompts, fills the arguments you give, asks for any required one you left out, shows you the text, and sends it as your next message. A server trusted `ask-each` is asked about first. The text is the server's, not yours: a path or address in it counts as the server's when a later tool call is checked against what you asked for.

`/clear` drops what this session has been granted and the commands it has already classified. **It changes no policy**: the next use of each command is put to you again rather than answered from the cache.

**Commands that can run repository code.** Project test runners and Bash Git reads require execution approval because they can run repository code or configured helpers, unless the operator's own `[bash_allowlist]` names them. Compound Git shell lines require execution approval because they cannot use the single-command Git read launcher. A help or version flag does not authorize an unknown program or a script. Native Git reads disable external diffs, text conversion, filesystem monitoring, hooks, graft files, notes, mailmap rewriting and commit-graph files.

**When a model's read verdict decides.** A model classifier's read verdict decides, and the screen says when it did, except in two cases:
- In a session whose tools run with no filesystem isolation (neither namespaces nor Landlock), it asks, because nothing would hold a command the model misjudged.
- Outside Rebel Mode, a read verdict for a line that runs a shell or another interpreter, such as `python3`, `node` or `perl`, is taken as write on every host, isolated or not, whether the verdict is fresh or cached. What the interpreter runs cannot be read from the line.

Where an active mode puts every command off the allowlist to you and does not trust read verdicts, the model is not asked, since its answer could not change the question. Command cache identities retain exact bytes. Commands sent to the classifier are JSON data strings.

Saved memory is agent data and has no independent instruction authority in later sessions. Memory index and topic size ceilings come from operator configuration; a repository cannot raise or remove them.

Configured MCP servers and configured hooks run unconfined with the operator's own access by operator policy.


**Calls that run in the background.** A pending tool returns `status: running`, `background_session_id`, `result_path` and a notice, which asks for the job's canary. Pass `background_session_id` as Process's `session_id` to wait, poll, or kill it. A running notice has `success: null` in the session log; only the completed answer records success or failure. A pending Bash check is credited to its original call after Process receives the answer, and shell writes and result hooks are also accounted for then.

Only background calls occupy the daemon's pending table.
- Each session may have at most 16 calls running in the background. This counts jobs started with `background: true` and long MCP or plugin calls moved to the background. Calls that answer before their notice are never counted, so a turn may run any number side by side.
- A new call is refused only while its session already has 16 in the background. An admitted call moves to the background at its notice rather than being canceled.
- When the background-job limits (the canary limits) are full, an admitted call keeps running in the foreground for up to 20 minutes, or until its turn would end for lack of progress if that comes first. It then moves to the background above the limit, as described under "Work cannot escape its watch".
- A call that cannot get a tool slot at all waits at most 10 minutes and then reports that it never ran.
- A call in the background with no canary counts against those limits as a job would.
- A refusal names the busiest sessions. In a listed session, use Process to poll or cancel its calls. Process is never refused for this budget.
- A finished or canceled call frees its background place once its answer is safely kept, and its answer remains on disk for later reads.
- Ending or killing a session cancels and retires its calls.
- A running stub whose daemon restarted reports that its answer was lost when the daemon stopped.

**Call notices.** Model and tool notices are `call_notice` session events with `kind`, `after_secs`, `call_id` and `message`.
- The screen renders the recorded notice. Pages and event watchers receive the same record, including notices from windowless sessions, compaction, classification and MCP sampling.
- Migrations have no session and tell the waiting terminal.
- External MCP calls tell the waiting client. Its disconnect releases the waiting provider thread while the session continues.

**Plugin call deadlines.** A plugin with no configured `timeout_sec` in `[command]` has no deadline on a tool call. The default 30-second hard bound applies to its handshake and to its lookups, such as reading a resource or a prompt, which are refused when they take longer. After 30 seconds a tool call produces a notice and runs in the background; its answer is delivered at the next tool boundary. A deliberately configured nonzero `timeout_sec` in `[command]` still imposes a hard call limit.

### Device wake keys

#### Add a wake key

`resolute devices keys add <name> --agent <agent> [--agent <agent>]` mints a wake-only key in the current project and prints it once. Keep that key on the named device. It may wake only the named agents, and has no Read, Write or Admin level. Device input is untrusted and cannot grant permissions.

#### List wake keys

`resolute devices keys list` lists key names, active or revoked state, and named agents; it never prints a secret.

#### Revoke a wake key

`resolute devices keys revoke <name>` disables a key immediately. Use a new name to rotate a key. Wakes and refusals are recorded under the key's name. See [Building a device for Resolute](devices.md) for the versioned HTTP contract, limits, every reply and the conformance test.

**Queued wakes.**
- A device wake held in the queue expires after 15 minutes instead of running late. The queue cap is 64 per agent.
- A key with a queued wake receives the actual hold reason when it sends a new wake ID.
- Lockdown suspends away device-key requests while home requests remain available.
- Device wakes use the daemon permission broker and the home-device question routing.

**Pending answers.** Process wait and poll receive this session's own pending answer without a second permission question. A live pending call must belong to this session, or its saved receipt must be in this session's pending-answer directory. Another session's pending ID retains its permission and ownership boundary.

**Away page tokens.** A page token used outside the home network remains away for lockdown checks until the page is reopened with a fresh token. A later home event poll cannot clear that restriction.

**MCP connection setup.** A client connecting to Resolute's MCP server over WebSocket or SSE has 120 seconds in all for encryption, the opening request and authentication; sending it a byte at a time does not extend that.

**Size and time limits.** Peer replies have separate byte limits. A reply or file that exceeds its limit is refused.
- Provider metadata, WebSearch provider replies, OAuth token replies, and Telegram, Discord, and Slack HTTP replies are limited to 16 MiB, with at most 30 seconds to finish reading the body.
- Provider streaming turns accept at most 16 MiB per event or JSON value and 64 MiB across the stream. A configured turn timeout still applies; zero still requests unlimited turn duration.
- WebSocket upgrade headers are limited to 64 KiB, and negotiation has a 30-second deadline, including TLS.
- MCP SSE negotiation must finish within 30 seconds even if the peer keeps sending comments.
- Local skill package members, including their manifest and signature, are limited to 64 MiB each and 256 MiB together. Installed skill instructions, manifests, and signatures are also limited to 64 MiB when read after installation.
- Project context notes and contribution metadata have the same 64 MiB input limit.
- Data conversion reads at most 8 MiB before decoding and writes at most 64 MiB. A YAML source whose aliases would expand to more than one million nodes is refused without being expanded, and Patch skips its YAML syntax check for such a file.

**Scoreboard history reads.** MCP scoreboard history reads follow no link within the selected project and open no special file. If a history read is refused:
1. Preserve the named path and inspect it without following a link.
2. Restore the intended project's `.resolute` directory as a real directory and `.resolute/metrics.jsonl` as a regular file with readable permissions.
3. Preserve the original records before repair, and follow the record-file repair procedure above if the file exceeds 1 GiB.
4. Retry the same scoreboard request after repair. Do not substitute records from another project.

### MCP network access and client places

**How a connection is admitted.** Before transport negotiation, the accept loop checks the trusted network, source bans and the pending-source claim.
- An event stream's authentication POST belongs to its existing pending client; it does not open another event stream.
- Loopback TCP sources are keyed by the connecting local account, read from the kernel connection table, just like local socket sources. If the account cannot be read, the daemon logs that it falls back to the address; restore access to the kernel TCP connection table and reconnect.
- One source can hold at most eight connections per transport, with at most one unfinished handshake from that source. Each transport has 256 live connection places.
- A refused or full connection is answered immediately with a reason and this manual section. Capacity refusals are logged at most once per source per minute. At 1024 distinct sources, one notice says further refusals are not counted for the rest of that minute.
- Close unused connections and retry after a place is released.
- If a source is banned, review the failures in the MCP network list and use the unblock procedure below only after correcting the cause. Do not issue new tokens or rotate addresses to evade a ban.

**Tokens and holders.** MCP network access starts switched off. The local socket and loopback SSE or WebSocket transports remain available.
- Each device needs its own issued token. Two live holders of one token are both refused.
- For a paired token, a client counts as a holder only after proving its device key. A copied bearer without that key cannot trigger the two-holder conflict rule, claim a new address or cause a revoke prompt.
- Failed proof or unfinished authentication contributes source strikes and, at the threshold, a source ban in the MCP network list.
- Wrong, missing or expired proofs are refused and counted as authentication failures. Requesting a nonce starts the proof exchange; it does not authenticate a holder. The unauthenticated window still expires if no valid proof arrives.

**Address and prefix bans.**
- Three failures within ten minutes ban that exact IPv4 or IPv6 address for an hour.
- An IPv6 /64 is banned for an hour only after failures from three distinct addresses in that prefix within ten minutes. A prefix can be the entire home LAN, so a prefix ban can also close other devices in that LAN. A /64 that holds a reserved MCP place or a paired dashboard device is not banned as a prefix. If the /64 is banned again at once, find the device that keeps failing; the MCP network list shows its addresses. Unblocking alone will not hold.
- Loopback TCP addresses are never struck or banned by address, including IPv4-mapped loopback; each connection still has its own request rate limit.
- The daemon owner's account remains exempt from source bans on both local sockets and loopback TCP.

**When two holders prove one token.** When two holders have proved the required factors, the original connection ends, the second cannot authenticate, and the owner receives a persistent revoke prompt with the observed sources in the MCP network list.
- Revoke that token and issue separate replacements; neither disconnect nor address approval clears the conflict.
- If saving the conflict fails, repair the token record and revoke that credential before restarting MCP.
- The hold is stored with the token, so resetting quota bookkeeping cannot erase it.
- Before a deliberate device handover, disconnect the original connection while there is still only one holder. Never share a token between devices.

**The dashboard's MCP controls.** The dashboard's Settings > MCP section offers the same controls:
- the network access switch
- plain connections (it shows the warning and sends the confirmation only after Proceed)
- the number of places
- Release for a reserved place, Unblock for a blocked address, Approve or Revoke for a token used from a new place, and Revoke for a device
- adding or removing trusted interfaces and ranges

When each change applies:
- Turning network access or plain connections off stops the MCP server at once. Every MCP client, the local socket's included, is told it is disconnected and is served nothing more, until `resolute mcp server start`.
- Release, Unblock, Approve and Revoke take effect at once.
- Turning network access or plain connections on, the number of places and the trusted networks apply when the MCP server next starts: `resolute mcp server start`, or a daemon restart when `mcp_server.enabled` is true.
- The page shows what the daemon said happened, and a refusal in the daemon's words, pointing back to this section.

The owner controls these settings; a project cannot set them:

- `mcp_server.network_enabled` is a boolean, false by default, that opens off-host listeners only after a permitted transport is configured.
- `mcp_server.certificate_file` is the path to one DER server certificate.
- `mcp_server.identity_file` is the path to its DER private key. It must be a regular file owned by the daemon account, mode 0600, without a symbolic link. Encryption files are limited to 1 MiB each.
- `mcp_server.allow_plain` is a boolean, false by default. The plain-warning confirmation is required too; setting this flag alone grants no consent.
- `mcp_server.trusted_interfaces` is an array of exact VPN interface names.
- `mcp_server.trusted_ranges` is an array of private CIDR ranges reached through the trusted network interfaces.
- `mcp_server.slots` sets the combined network reservation and pending-client capacity to 32 (the default), 40, 48, 56 or 64.

**Setting up encrypted access.** For encrypted access, obtain a server certificate for the name the device will use and its matching private key. A small private installation can create a certificate with OpenSSL, then trust its public certificate on each device. These commands create files in the current directory:

```sh
openssl req -x509 -newkey ed25519 -noenc -keyout mcp-identity.pem -out mcp-certificate.pem -days 365 -subj /CN=mcp-box.local -addext subjectAltName=DNS:mcp-box.local -addext basicConstraints=critical,CA:FALSE -addext extendedKeyUsage=serverAuth
openssl x509 -in mcp-certificate.pem -outform DER -out mcp-certificate.der
openssl pkcs8 -topk8 -nocrypt -in mcp-identity.pem -outform DER -out mcp-identity.der
chmod 600 mcp-identity.pem mcp-identity.der
```

- Replace the example name with the name the device resolves to the box's private address.
- Configure absolute paths to `mcp-certificate.der` and `mcp-identity.der`, and add `sse` or `websocket` to the transports array.
- Install the public certificate or its issuing trust chain on the device, and confirm the certificate fingerprint through a trusted local channel.
- Never copy the private identity to a client.
- The client must verify the certificate and server name. A certificate error is repaired by correcting the certificate, name, clock or device trust; do not turn off verification.

Use `resolute mcp server network enable`, then restart the daemon to apply the network settings and configured transports. SSE uses port 17777 and WebSocket port 17778 unless their settings say otherwise. Use HTTPS for SSE and WSS for WebSocket.

A missing, unreadable, oversized or mismatched certificate/identity refuses startup. Restore the matching regular files, correct the private key's owner and mode, check the DER format and paths, then restart. Only configure plain access for a device that cannot use TLS.

**Plain access.** Plain access exposes its token, requests and replies to anyone able to observe or change network traffic.
- To allow it, run `resolute mcp server network plain on`, read the warning, and type `yes` only if that exposure is intended. A missing answer changes nothing. Restart the daemon to apply the saved setting.
- The warning challenge lasts sixty seconds and can be used once; an expired or used challenge requires a new warning.
- A general scalar setting write cannot grant this consent.
- `resolute mcp server network plain off` withdraws consent and stops the current MCP server. Restart for service under the saved policy.
- Plain connections are labeled `plain` in connection rows and the CLI.
- Local loopback plaintext remains available with network access on or off. It does not need off-host consent and never opens another interface.
- Writing or clearing the plain flag through the scalar editor also withdraws stored consent. A hand-edited false or absent flag withdraws consent when the MCP server next starts. A later true flag requires a new warning confirmation.

**Where the network door listens.** The door binds only the home network and named VPN interfaces, plus loopback.
- Record exact VPN names such as `["tailscale0", "wg0"]` in trusted_interfaces.
- A point-to-point interface's /32 or /128 mask can name no other peer, so record the peers' range too: for example, `["100.64.0.0/10"]` for a tailnet.
- IPv6 link-local addresses without an interface scope are omitted from bind candidates.
- If no private home or named VPN address is available, correct the interface configuration before turning on the network door.

**Which sources are eligible.** Only private IPv4 (10/8, 172.16/12, 192.168/16), shared address space 100.64/10, loopback, link-local and IPv6 unique-local sources are eligible.
- IPv4-mapped IPv6 follows its IPv4 rule.
- Every public internet source is always refused, even inside an owner-added range.
- An eligible source must match a connected trusted subnet or added private range, and the local destination must be a home or named VPN interface.
- Neither an approved token address nor a forwarded-address header changes these checks.

**Devices behind source NAT.** A gateway using source NAT hides its devices behind one address, so only one can wait to authenticate at a time. A readiness probe whose TCP peer has ended does not own a pending handshake, even if its worker has not yet returned. A live handshake still owns its source's place. The devices need distinct source addresses:

1. In the remote router or VPN gateway, turn off source NAT or masquerading for traffic to the home subnet.
2. Add a route back to the remote subnet on the home gateway, and allow that route in both firewalls.
3. Add the remote private range and the VPN interface to the trusted networks.

**A token's address.** The first successful network authentication binds a token to its exact source address. A different address is held for the owner.
- Review the pending address and confirm the physical device before running `resolute mcp server network approve TOKEN ADDRESS`. Revoke an unexpected claim with `resolute mcp server network revoke TOKEN`.
- Approval ends the old connection and preserves the token's device-key requirement.
- The owner can approve a known address before retrying, including when every place is reserved.
- An approved public address still cannot pass the network guard.

**Giving a device a fixed address** avoids repeated approvals:

1. Find the device's network interface MAC address.
2. Open the router's DHCP reservations, reserve an unused private address for that MAC, and save the reservation.
3. Renew the device's lease and confirm its resulting address.
4. Approve that exact address for its token.

Do not guess an address already used by another device. For IPv6, choose one stable address and disable temporary privacy addresses on that device's interface, or configure the client to connect over IPv4. A dual-stack client must consistently use the approved address; a changing IPv6 privacy address or switching address families needs a new owner approval. The approved address is stored with the issued token, separately from quota and ban bookkeeping. A failed full-pool attempt does not acquire a first address: the place must be reserved successfully first.

**Pairing a device key.** For a device that supports Ed25519 proof, generate its key on the device and retain the private key there.
- Give the owner only the 32-byte public key as 64 hexadecimal characters.
- Before its first connection, pair it with `resolute mcp server network pair_key TOKEN PUBLIC_KEY`. The token remains required. A copied token alone cannot authenticate a paired device.
- `resolute mcp server network unpair_key TOKEN` deliberately returns that device to token-and-address protection.
- Both pairing changes end existing connections so the next connection uses the saved policy.

**The device proof.** A paired client sends `initialize` with its token. The result has `authenticated: false` and a `device_challenge` containing nonce, token ID, source address, connection ID, expiry, `proof_version: 2` and the binding type. The server supplies neither a formatted message nor an exporter.
The client constructs the signed message itself.

For TLS, export 32 bytes from the device's own TLS connection with label `EXPORTER-Resolute-MCP-device-proof` and no context, and encode those bytes as lowercase hexadecimal.
- On SSE, use the TLS connection that opened the event stream, not the separate POST connection.
- On WebSocket, use the connection that upgraded.
- For plain transport, use the literal `plain`. Plain transport provides no protection against a live relay, so prefer TLS.

The client checks that the metadata fields have their stated types and that proof version 2 is supported. It then constructs UTF-8 bytes with these seven lines in order, using one newline between lines and no trailing newline:
- Substitute the exact nonce, token ID and source strings.
- Write connection ID and expiry as unsigned decimal numbers.
- Substitute the binding computed from the client's own transport.

```text
resolute-mcp-device/2
NONCE
TOKEN_ID
SOURCE_ADDRESS
CONNECTION_ID
EXPIRY
OWN_CHANNEL_BINDING
```

The domain line is a fixed client constant, not text supplied by the server. Never accept a server-provided message to sign or use a server's exporter instead of deriving the device's own.
- Sign the constructed bytes with the device's Ed25519 private key. Send `initialize` again with the token, nonce, computed `channel_binding` and the 64-byte signature as 128 hexadecimal characters. The private key is never sent.
- The proof exchange expires in sixty seconds, and each proof attempt consumes its challenge.
- A wrong proof does not disturb an existing proved holder. A valid second holder is subject to the same two-holder revoke procedure as other tokens.
- The whole unauthenticated setup window remains 120 seconds, including encryption and HTTP/WebSocket setup.

**When a proof is refused.**
- A mismatched exporter or missing TLS binding is refused. Reconnect to the correct encrypted endpoint and repair the client to build its own message.
- A wrong, expired or replayed proof needs a fresh challenge and the correct paired key.
- An unavailable random source or clock/record problem is repaired on the host before retrying: run `resolute doctor` and follow its named failure.
- Do not substitute a reused nonce or remove the paired-key policy to hide a broken device.

**Pending connections and places.**
- Each network IP has one pending connection across SSE and WebSocket; each local account has one on the local socket.
- Network reservations plus pending clients share the slots limit. Unix pending capacity is separate.
- Successful network authentication reserves that token's place across disconnects and restarts. Its recorded origin can reclaim that place while other places are full, but it still needs its token and any paired-key proof.
- Local account connections do not spend network places.

**When the pool is full.** Release an unused reservation with `resolute mcp server network release TOKEN`, or raise slots.
- Release ends that token's network connections and pending claims, retaining its issued token, approved address and key policy.
- Revocation invalidates the token, ends its connections and releases its place.
- Token rotation preserves its approved address, device key, trust and project/tool grants.
- Lowering or clearing slots below reservations is refused with the holding IDs; release enough unused reservations first.
- A reused token with a live holder is refused along with the original holder, and both must stop. The owner revokes the conflicted token and installs separate replacements.
- Event streams and WebSockets both use TCP keepalive to detect vanished peers, so a disconnected device may still appear briefly while that detection runs. Use disconnect before a planned handover, not after a conflict has been recorded.

**Strikes.** A wrong token, wrong device-key proof, changed address, live-holder conflict or authentication timeout is a strike. Three strikes within ten minutes block the source for sixty minutes, across restarts.
- An address is blocked individually. A native IPv6 /64 is blocked only after failures from three distinct addresses in that prefix within ten minutes; mapped IPv4 follows IPv4.
- At most 1024 recent strike histories are kept, dropping the oldest; active bans retain their full hour.
- At most 4096 live source bans are added to the record. When it is full, new network sources without a reservation, a reserved or paired device in their IPv6 prefix, or a home-network address are refused; expired bans free space.
- Capacity refusal does not close admitted connections or replace their authentication checks. A real source ban still closes unauthenticated connections; trusted connections stay open. These capacity exemptions do not bypass individual source bans.
- A failed authentication does not drop an existing ban, and a successful address ban is kept even when its prefix ban cannot fit.
- An unavailable admission record is retried at most once every three seconds across nonlocal admission attempts and authentication failures. Until that succeeds, network admission stays closed. A degraded-record retry does not wait for another process holding the admission lock: it refuses that admission attempt and keeps the three-second retry pacing. The operator retries after the other writer finishes, or repairs admission-directory access.
- When the live-ban cap prevents a ban, single-address strike history is cleared for IPv4, mapped IPv4 and account sources; native IPv6 address history is kept as evidence for its prefix. Existing bans remain. Clearing that history means a later retry starts a fresh single-address strike count; it does not create the refused ban.
- For an already running listener, the operator repairs the record or its storage permissions and retries admission without restarting the server. If an unavailable record prevented listener startup, repair it and retry starting the listener.
- To lift a block, correct the token or proof, then wait or use `resolute mcp server network unblock ADDRESS`. An exact address, displayed /64 prefix or displayed account:UID source is accepted. If the /64 is banned again at once, find the device that keeps failing; the network list shows its addresses, and unblocking alone will not hold.
- The daemon owner's local account is never banned.

**Repairing the admission record.** Admission bookkeeping errors refuse network admission without making the whole configuration unreadable. The owner's local account remains the recovery route. To repair:

1. Stop MCP.
2. Move `mcp/admission.json` aside or put back a copy you kept yourself (no export or backup carries it).
3. Set its owner to the daemon account and mode 0600.
4. Check disk space and directory write access, then restart.

Moving it aside deliberately clears reservations, bans, pending-address notices and plain consent. It does not erase the address or key policy in `mcp/tokens.json`; plain access needs a new warning confirmation. A damaged token policy is refused, never interpreted as unpaired. Revoke the issued tokens and issue replacements, or put back a copy of `mcp/tokens.json` you kept yourself with its current address and public-key policy; never an older, weaker one.

**The `mcp.network` owner protocol.** The owner protocol `mcp.network` takes an action and string value.
- The actions are `list`, `connections`, `disconnect`, `release`, `revoke`, `approve`, `pair_key`, `unpair_key`, `unblock`, `enable`, `disable`, `plain_warning`, `plain_confirm`, `plain_disable`, `add_interface`, `remove_interface`, `add_range` and `remove_range`.
- Approve and pair_key use a token ID, a space and the address or public key. Plain_confirm uses the warning nonce. Other token actions take the ID.
- List and connections return reservations, pending counts, blocked prefixes, issued devices with address and protection layer, and live connection rows. Rows carry source address, `plain`, `encrypted`, `transport_pending` and `security_layer`. A pending handshake has not yet established its mode.
- The list distinguishes saved `network_enabled` from actual `network_running`, and saved effective `plain_enabled` from `plain_running`. It includes `plain_requested` for a flag without consent. A `network_held_reason` explains a saved network configuration that is not running.
- Each SSE POST must use the event stream's actual source and encryption mode. If this is refused, reopen the stream and post from the same device with the same mode.
- A closed or revoked handle cannot dispatch new calls.
- Security and trusted-network changes return the restart instruction; disable stops MCP immediately.
- Doctor checks the records and encryption configuration and does not claim to measure remote device connectivity.

**The token-policy file.** The token-policy file must be a regular file owned by the daemon account with mode 0600, without a symbolic link; reads stop at 64 MiB. If that record is unsafe, unreadable or too large, restore its trusted backup, repair its owner and permissions, or move it aside and issue replacement tokens. Do not relax its permissions or link it to another policy file. After a conflict-save failure, revoke the affected credential before restarting; the running server keeps its hold while the owner repairs it.

**OpenRouter search spend.** OpenRouter search records its raw usage, returned citation count and requested result limit in an `auxiliary_spend` event. Provider-reported total cost counts in session totals and the agent budget; missing cost remains explicitly unknown. The Exa estimate is labeled unconfirmed and is not added again to a provider-reported total. Search keeps the configured model, preserving the operator's model and provider policy, and caps its response at 512 tokens.

**Commands that always ask.** An agent command that runs `resolute setup credentials` always needs an operator type-back confirmation, including in Rebel Mode. So does an agent command that runs `resolute project accept`, which makes a folder the project Resolute holds for you. Printing the command as text or running ordinary setup does not trigger this reset confirmation.

### Installing user-level dependencies

Every session can use the persistent `tools/` directory under Resolute's data root.
- Its `bin/`, `python/bin/` and `npm/bin/` follow the system PATH, so installed commands cannot shadow existing system commands.
- Python's user base is `tools/python`, global npm packages use `tools/npm`, and Jupyter also searches the Python user base's shared data directory.
- Package executables and imported modules run with the calling session's confinement and egress policy.

**Installing a package.** The agent can ask to run `python3 -m pip install --user nbconvert ipykernel` or `npm install -g <package>`. Each install asks "install into Resolute's tools folder", even under Rebel or an existing grant.
- A session that has read untrusted content cannot install into this shared folder; use a fresh session.
- The approved installer can write only to a private staging copy.
- The published tools folder is replaced only after the operator reviews the inventory and approves publication. A second question lists its added or changed executables and startup hooks before publication; colliding system-command names require a separate answer. The result retains that inventory.
- A declined or failed install is discarded.
- Ordinary calls receive the folder read-only.
- Managed installs run in the foreground. Dynamic shell text and explicit alternate targets do not receive the managed write mount.
- An approval does not grant access to the rest of the data root, other host directories, private network services or system package directories.

For Notebook support from a terminal outside Resolute on Ubuntu or Debian, the operator runs `sudo apt install jupyter-nbconvert python3-ipykernel`. The pip command above is refused by an externally managed system Python, such as Ubuntu 24.04.

**Where managed packages are found.** The user base and npm prefix are set by the sandbox, so packages survive its stand-in HOME and later sessions.
- Outside the installer, system Python sites precede the managed user site. A read-only trusted startup module adds that site without processing user `.pth`, the `sitecustomize` module or the `usercustomize` module hooks.
- Native file tools cannot edit the published cache, its staging, or that trusted runtime. Bash protection still depends on the session's confinement, as with other protected operator files.
- Managed Bash calls use a non-login shell so a system profile cannot replace the managed PATH.

**Project-local npm installs.** An npm install recognized as project-local reads empty user and global npm configuration files that Resolute creates and checks, and a fresh cache made for that call, so the session home's `.npmrc` and cache cannot steer it. A proxy or registry set in the system's npmrc does not apply to it either, so put such a setting in the project's own `.npmrc`.
- Settings that change the install destination (`global`, `prefix`, `location`, `workspace`, `workspaces`, `userconfig`, `globalconfig` or `local-prefix`) in a project, home or system npmrc take the command off this project-local route. It then uses the ordinary permission checks without these pinned configuration files and cache; the system npmrc can apply there. Proxy and registry settings alone do not select that route.
- The pinned cache is not reused between calls, so packages that must be fetched need the network again. With `offline=true` in the project's `.npmrc`, an install fails with `ENOTCACHED` when it needs a package absent from that cache. `prefer-offline=true` cannot supply absent packages either; fetching them still needs the network. An install that needs no package fetch can complete without it.
- The operator can remove the offline setting from the project's `.npmrc` and retry, or perform the intended offline install in their own terminal with a prepared cache.

**System Python and pip.** For approved user installs the sandbox permits pip to pass the externally-managed Python marker, while filesystem confinement still prevents system-package writes. If Python or pip is missing, the operator runs `sudo apt install python3 python3-pip`. The agent asks the operator for system packages with their exact command; doctor and the session's unavailable-dependency notice distinguish these from user-installable Python packages.

**Lifting a lockdown.** Lockdown lift requires a home request from a browser that lockdown has not suspended, or the Linux command line. A suspended browser cannot try the password or consume a sign-in attempt. Devices previously below full access are individually named once as “was watch-only; now full access; Remove if that is not wanted”. A printed launch link is proof of first-use authority wherever it is opened within its lifetime; the password can be selected only by that launch-authorized page while unset.

**Containers after a daemon restart.** Containers stopped across a daemon restart are started again only when inspection confirms a read-only root and that every mount is a read-only tmpfs. A project volume, a mount of a missing or unknown type and writable storage keep them stopped, because the handles held on the volume sources were released; read-only calls and stop remain available. Otherwise they remain stopped: the operator removes them in their own shell and recreates them with Orchestrate run, which attaches the volume reserve watch before starting. A restart below the byte or inode reserve is refused.

**What confinement descriptions cover.** Tool confinement descriptions distinguish launched subprocesses from native in-process tools and the host container-runtime proxy. Native typed tools retain their own path, permission and network checks. The login shell named in the session is the operator's shell; Bash calls normally execute bash, while simple Git reads may use the restricted Git reader directly.

**Bash timeouts.** Bash timeout is a foreground hard limit. A call combining background:true and timeout is refused before launch; omit timeout for a canary-managed background job or use the foreground hard limit. Expected canary time is a reminder, not an equivalent deadline. CPU throttling alone does not establish that a longer permitted deadline cannot help.

**Canary targets.** Canary file and directory targets must be inside the project. Canary reads the host filesystem view and cannot watch Bash's private /tmp; move the log through the project. For process/job/http targets, disk_full watches the host root filesystem /, not project storage or container tmpfs; file/directory canaries measure their own target filesystem. Alerts identify that scope.

**Signals and detected dependencies.** A signaled process does not establish its signal's sender. SIGXFSZ can reflect the configured per-file limit or a sent signal; other unclassified signals retain an unknown cause. Scan, Notebook and Convert preserve that uncertainty. A dependency detected as a host PATH file has not thereby passed executable-permission, interpreter/loader or child-confinement checks; the operator should inspect those when a present file cannot launch.
