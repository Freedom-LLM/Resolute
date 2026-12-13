# Resolute architecture

This document describes how Resolute is built: its main parts, how they connect, and the decisions behind them. It is written for developers working on Resolute or integrating with it. Where this document and the code disagree, **the code is right**.

---

## What Resolute is

Resolute is an agent runtime for Linux, licensed AGPL-3.0. A long-running daemon holds every session, and clients attach to it. It is built for long-horizon, tool-driven work.

Models are reached through the supported API adapters: OpenAI-compatible, Anthropic, Google Gemini and llama.cpp. Resolute ships no default model; the operator chooses one at first run. Freedom LLM's own models are optional downloads, never assumed.

Two features set it apart:

- **The Mode System.** A mode decides what goes into the model's context and how the agent loop behaves.
- **Memory and context management.** The agent writes its own memory through the memory tool. Context management prunes, stubs and files older material without calling a model; only compaction calls one, to summarize the span it replaces.

Both rest on one foundation: **the append-only session event log is the single source of truth**, and every session can be replayed from it.

### Design goals

In priority order:

1. **Trustworthy execution.** Sandboxed tools, explicit permissions and sessions that can be audited. Resolute should never surprise the person running it.
2. **A small core.** A few maintainers own the core; everything else is open to the community.
3. **Works with the ecosystem.** MCP-native, and fully useful on any competent model.

## Shape

```
CLI client                      dashboard page
     |                                |
  newline-delimited JSON         HTTP JSON requests + NDJSON stream
  over a Unix socket                  |
     |                                |
RESOLUTE DAEMON — single static Rust binary
  1. Agent Loop        event-sourced sessions
  2. Model Gateway     OpenAI-compatible / Anthropic / Gemini / llama.cpp
  3. Tool Runtime      sandboxed execution + permissions
  4. Plugin Host       out-of-process, MCP-shaped protocol
  5. Skill Engine      versioned packages, progressive disclosure
  6. Mode System       context slots, fragments, loop policy
  7. Memory Engine     agent-authored files, memory tool, recall
  8. Context Manager   view assembly, pruning, stubs, receipts
     |
  MCP client           consume external MCP servers
```

### Clients

- **The CLI** is a thin client. It sends commands to the daemon over a Unix socket as newline-delimited JSON and displays what comes back. `resolute run` starts the daemon when none is running.
- **The dashboard** sends requests over HTTP and reads the daemon's messages from one streaming HTTP response in NDJSON. NDJSON is newline-delimited JSON.
- **Several clients can attach to one session.** One holds control and the others watch. A watching client with write access takes control with `control.take`. The client in control stops a running turn with `turn.stop`, which leaves the session open.
- **A client that cannot read a message from the daemon stops** and says the daemon is probably a different version, rather than guess at what it was asked.

### Dashboard network and identity

- **Binding.** The dashboard listens on loopback by default. `dashboard.bind = "home"` adds the private address of the network interface carrying the default route, looked up at every start.
- **HTTPS.** Beyond loopback it serves HTTPS on the same port (`daemon/dashboard_tls.rs`) with a certificate the machine makes for itself. Its key is stored at mode 0600 in the data root and left out of every backup and export. The first byte of each connection decides between TLS and a redirect to the https address. Loopback stays plain HTTP. That is the default, `dashboard.tls = "auto"`: `"on"` serves HTTPS on loopback too, and plain HTTP beyond loopback needs both `dashboard.tls = "off"` and `dashboard.plain_http_on_the_network = true`.
- **Origin.** A page's Origin is checked against the port its connection actually reached.
- **Page identity** (`daemon/page_identity.rs`). The daemon signs its sign-in answer with an identity key, also stored at 0600 and left out of backups. The launch link carries the key's public half. After a restart, the page verifies it is talking to the same daemon before it sends any token, link or device secret.

### Restarts

- A settings change that needs a restart schedules one after five quiet seconds; each further change resets the timer. The restart waits for running turns, backups and sign-ins to finish. If a session log cannot be read, the restart stays pending and the page explains how to repair it.
- The dashboard's listening socket is kept across a restart (`daemon/carried.rs`). Under systemd it is held in the unit's descriptor store; a daemon started from a terminal hands it to its successor. Where it cannot be carried, the new daemon binds exactly the same address and port, or leaves the dashboard off and says why.

### Attachments

Files attached to a session are kept in `<working folder>/.resolute/attachments/<session id>/`. If the working folder cannot take them, they go to `sessions/<session id>/attachments/` in the data root, and the attachment notice names the path used.

### Chat platforms

- Telegram, Discord and Slack each have their own card in Settings. The allowed chats and people are edited once, above the cards.
- With `agent_runtime.multi_agent` off (the default), the install's own agent, named in General, answers each configured chat in an ordinary session of its own. No agent package or `agent_runtime.answers_messages` setting is needed, and the allowed chats and people and the platform tool restrictions still apply. With multi-agent on, installed agents and the configured fallback answer instead.
- A chat keeps its session. A new message joins the session already open for it, as a turn that is not the operator's, but only if that session runs under the chat's rules and holds none of the operator's state; otherwise the chat is told why. Whenever a chat moves to a new session, the log and the chat say why. `/new` in the chat starts a fresh one.
- Group chats get no shared memory by default, including their sub-agents and later resumes; `identity.md` still gives the agent its identity and standing instructions. `platforms.group_chats_read_memory` opts groups in.
- The **Answer chat** switch pauses and resumes answering without a restart. While paused, the bots stay connected and each message from an allowed chat is told at once that the chat is paused, so nothing piles up for later.
- Optional daily and monthly spend limits for chat count chat sessions, their sub-agents and background calls together. Unset, there is no cap.

## Implementation

- **Rust**, edition 2024, statically linked against **musl** by default: one binary with no runtime library dependencies on the host. Tools that run other programs, such as `Notebook` and `Scan`, use the interpreters and linters the host has, and `resolute doctor` lists any that are missing.
- **Targets.** `x86_64-unknown-linux-musl` is primary. `aarch64-unknown-linux-musl` is built when its target is installed and is best-effort: it is not run on an ARM64 machine as part of a release. `crates/resolute/ops/build-release.sh --with-glibc` also builds dynamically linked `*-linux-gnu` binaries, and a release built that way publishes them beside the musl ones. There is no 32-bit build.
- **Library plus a binary.** The subsystems live in `src/lib.rs`, so the test suite exercises each one directly rather than through the CLI. `src/main.rs` holds argument dispatch and the top-level command handlers.

## Module map

Modules are layered, and dependencies are meant to point downward. Where a lower module needs something a higher one owns, it often declares a trait and the higher module supplies the implementation, though some lower modules still call higher ones directly. The trait pattern recurs throughout the crate:

- `daemon::sessions::SessionSupervisor` lets the process model reach sessions.
- `setup::model::Probe` lets first-run setup reach the model gateway.
- `update::compat` states the version rule once, and the session layer and the prompt library both call it.

The table gives each product module's role in one line; modules compiled only for tests are left out. Modules with more to say have a subsection below it.

| Module | What it owns |
| --- | --- |
| `config` | Three-layer TOML merge, validation, secrets, provenance and the key schema. |
| `daemon` | Process model, socket, signals, shutdown, crash recovery, the session registry, paired devices, the scheduler and the chat platforms. |
| `storage` | Directory tree, atomic writes, file locks, permissions and log lifecycle. |
| `license` | The source offer the GNU AGPL asks for: the license and where the complete source of this build is, answered by the daemon's version reply and the MCP server's `initialize`. |
| `install` | System requirements, the optional dependency table and the per-route capability table (Convert's converters), each with the one command that installs it. `what_this_machine_cannot_do` is what every session and `resolute doctor` say this machine lacks. |
| `setup` | Silent setup and the first-run wizard. |
| `backup` | Encrypted incremental snapshots of the data root, export, import and verified restore. |
| `update` | Version checks, data-format gates, configuration checks and `resolute update`. |
| `chronicle` | One session's run assembled from the log it already wrote. |
| `events` | The 74 event types, event timestamps and the chained append. |
| `session` | The agent loop, the running session, child and headless sessions, the state machine, file history and undo. |
| `gateway` | Model backends, adapters, fallback chains, license classes, HTTP transport and the context window. |
| `tools` | The native tools, their schemas, budgets, paths, call plumbing, canary and background jobs. |
| `sandbox` | Namespaces, permission classifier, grants, redaction, Rebel, catastrophic detector, seccomp filters and tool-process recovery. |
| `plugin` | Plugin host protocol, crash isolation, manifests and installation. |
| `hooks` | The hook events and the runner that executes them. |
| `taxonomy` | Action-class taxonomy. |
| `output` | The print macros every command writes through. |
| `modes` | Mode packages, stacking, conflicts, fragments, gates, failure recovery and plan approval. |
| `memory` | Agent-authored file memory, partitions (shared, project, agent), identity.md, and `tool.rs`, the six actions the agent calls. |
| `context` | The send-time fit check, context slots, pruning, stubs, staleness, compaction and receipts. |
| `skills` | Skill manifests, invocation, package signing, trust tiers and version pins. |
| `mcp` | The MCP client, the MCP server and the relay broker. |
| `agents` | Agent identity, scheduling, messaging, teams, platforms, access control and wake admission. |
| `projects` | A project's board, the installation's identity for shared Projects, and project sharing. |
| `reporting` | Projects, metrics, scoreboards and history. |
| `cli` | Command tree, exit codes, `run`, `models`, `sessions`/`log`, `manual`, in-session commands, doctor and the operator-only command table. |
| `cli::ui` | The interactive surface: palette, status bar, input, firework, markdown and screen. |
| `security` | Threat model, release signing, egress control, secret coverage, disclosure, the untrusted-input fence and bounded network readers. |
| `refusal` | Who a refusal belongs to (the caller, the daemon or a counterparty), so its words say whose fault it is and who can fix it. |
| `contribution` | The contribution standard and update re-consent. |
| `acceptance` | The 46 acceptance tests and the release scope checklist. |

### config

- **The schema decides what is read.** A key or section with no row in `schema.rs` is stripped by the loader, and every reader downstream then finds nothing. The tables the schema declares free-form are kept whole and checked by the code that reads them: `[mcp.servers.*]`, `[hooks.custom.*]`, `[providers.*]`, `[[mcp_relay]]` and `[[grants]]`.
- `tests/config_key_readers_gate.rs` checks that every key the schema declares has a reader in the source.
- **Secrets.** The schema includes `[secrets]`, the first of the three ways a secret can be set. Its values also feed secret redaction, alongside credentials set elsewhere in the configuration.
- **A project may tighten the operator's limits, never loosen them.** A raised or removed value for any of these is ignored and named: `max_turns`, `max_tool_calls_per_turn`, `unlimited_per_turn`, `limits.tool_wall_time_max_secs`, `limits.hook_inject_chars`, `limits.container_build_timeout_secs`, `limits.container_action_timeout_secs`, `limits.grep_file_bytes`, `max_concurrent_children`, `model_max_retries` and any `tool_budgets` entry.
- `limits.grep_file_bytes` is held to the 64 MiB default when the operator sets none. The two container timeouts are held only when the operator sets them.
- `plan_approval` is the operator's alone.
- When the owner leaves the tool wall-time ceiling unset, a project cannot raise the built-in 600-second bound on a Bash call that requests a timeout. This does not impose a hard deadline on a call with no timeout.
- A project may change `default_mode` only when activating its choice and deactivating the owner's choice both need no Admin authority.
- **Live narrowing** (`authority.rs`). Before a session's next action, the saved standing grants, Bash allowlist, network allowlist and sandbox setting are read again, and only what narrows them is applied.
  - A widening waits for a new session.
  - A mode change cannot undo a narrowing.
  - An unreadable configuration withdraws standing permissions and turns the sandbox on until it reads again. Repair restores the previous permissions within every deliberately saved restriction.

### daemon

**Sessions and the registry**

- Every session runs in the daemon. The registry's `SocketIo` is a `cli::ui::screen::Io`, so each session runs the same loop and renderers a terminal draws, and the rendered bytes go down the wire.
- That `Io` answers whether it is writing to a terminal. The renderer does not ask `isatty` about the daemon's own stdin, which is `/dev/null` and would draw every daemon session as if for a pipe.
- The registry owns a stop flag that every session thread carries. The daemon raises it before its shutdown sweep, so a tool that registers after the sweep is killed at registration rather than outliving the daemon.
- **Interactive control.** When control of a session is free, the registry offers it to the highest-level attached client that can type, a page included. A client below write never holds it and is told who does. A watching client at write takes it on request, and the one that held it is told. A terminal that lost control takes it back with Enter.
- **Turning Rebel off** from a typed line, the page's mode switch or an MCP client goes through the session's revocations, so the next irreversible call is asked or refused. It needs write; denying a question needs only read.
- **Permission questions.** The registry's `who_is_asked` sends a permission question to the device holding its session rather than to every page. Its `waiting` read finds permission requests that no attached person can approve, filters them for the asking device, and supplies them when a page opens or a terminal attaches.
- The permission broker (`daemon/perm.rs`) refuses destructive approval unless the transport verified the user password. Chat connectors can deny these requests.
- **Wakes.** A wake sent to a running daemon is answered as it runs. The daemon sends a keep-alive while the wake runs. The caller gives up after about ten seconds of silence and leaves the wake queued, rather than waiting with no word on a daemon that has stopped responding.

**Paired devices and sign-in**

- `devices.rs`: the device list, lockdown, 30-day inactivity and the home device. At daemon start it removes keys left by the retired PIN protocol.
- `levels.rs`: request authority classifications used by local and MCP routes. Internally, deleting stored records needs admin, while file changes by tools follow tool permissions. Every approved browser has full operator access after password unlock.
- `home_network.rs`: the machine, or a network it sits on directly. Never a tailnet, a bridge or a proxy.
- `device_record.rs`: what each device changed.
- `credentials.rs`: the single user password, backup-key rewrap, and persisted sign-in holds. There is one hold per paired device, per launch link and for this machine, under a ceiling across all of them.
- **Browser sign-in** uses a separate key that signs a single-use, expiring nonce bound to the device and Origin. Where the page has Web Cryptography and IndexedDB, the key is made in the browser's own key store, where no page script can read it out. Elsewhere it is an Ed25519 key in site storage. One-time enrollment retires an older pairing's secret. Over plain HTTP, someone on the network path can still read the traffic or relay it live.

**Canaries**

- `canaries.rs` is the canary sampler. An alert, a completion or a daemon stop wakes the session that set the canary at once: a live one at its prompt, a detached one resumed in the daemon, and an ended agent session's agent.
- At most one wake runs for a session at a time, and wakes back off with each wake in the hour.

**The scheduler** (`cron.rs`) runs in three lanes:

- **A clock thread** admits cron fires on time and decides capacity, reservation and pacing.
- **Three scheduled-work workers**, one each for the backup tick and update check, for reminders, and for automation result deliveries.
  - A lane whose last run is still going is skipped and logged, never queued.
  - Reminder sends are bounded, and a refused reminder is tried three times.
  - The daemon's stop waits within `shutdown_grace_secs` for work under way and logs whatever it cuts.
- **Per-agent scheduled-agent workers** plus the held-wake dispatch, bounded by `max_concurrent_sessions`.

**Chat platforms**

- `platform_pairing.rs` proves the operator's own private chat with a one-time code and pins its owner, so memory and identity are written only there.
- `platforms.rs` runs each chat's typing ticker, the still-working lines, `/status`, Back online and the connector supervisor.

### storage

- **File locks** (`lock.rs`). An advisory `flock` guards every file that more than one writer rewrites whole. These include the agent and task indexes, notices, message queues, session marks, config edits, the event log, reporting history and the File Cabinet's size counter.
- It is `flock` rather than a mutex because the writers are not all in one process: the daemon holds several threads, and the CLI is a separate process amending the same file while it runs.
- Without the lock, data is lost: the agent index loses a whole row, the task index three to four assignments per run, and the File Cabinet's size counter the number its 5 GB notice is built on.
- A session event can still be appended if its lock cannot be taken; a warning names the lost protection.
- `atomic::cut_a_torn_tail` trims an unfinished last line only while an event-log writer holds the lock.
- **Permissions** (`perms.rs`). Ordinary data gets the `file_permissions` mode: 0600 by default, never world-accessible.
- Files that grant authority stay owner-only whatever that setting says: config.toml, secrets, pins and public keys, device tier overrides, the agent runtime index, access overlays, plugin trust ledgers, the user password verifier, pairing books, hardware device-key hashes and MCP tokens.

### setup

- The first-run wizard covers the model, starting at login, the user password, how updates are taken, and dashboard access on the home network.
- Setup and doctor check whether lingering is enabled. If it is not, they explain that a user daemon stops at logout and does not start at boot, and give the command to enable it.
- `resolute setup platforms` pairs the operator's chat.
- `setup systemd-refresh` brings an older user unit up to date. Package configuration runs it as each account that has one.

### backup

**Consistent copies**

- A snapshot and an export hold each SQLite store still while copying it: a read hold is accepted only when its write-ahead log has no extra committed pages; otherwise it releases the hold, checkpoints and retries. The copied bytes are therefore one consistent database.
- A store kept busy past five tries refuses the snapshot by name rather than copying a torn one.
- A link in the data root is left out of a snapshot and named.
- A snapshot that cannot be read is set aside and named rather than stopping pruning.

**What stays on this machine**

- The generated Telegram webhook secret and the backup machine key stay on this machine. Neither is in a backup or an export.
- Export, backup, import and restore share one machine-local exclusion policy for administrator and device records, backup metadata and installed skill approvals. It applies to records in older archives too.
- Default outgoing archives omit the configured MCP TLS private identity and its hard-link aliases. An export with secrets may include that identity.

**Restore and import**

- Restore and import refuse while the pidfile shows a live daemon on the target.
- Import also refuses a target whose systemd socket unit is waiting. It holds the daemon's start lock from that check through the restore, so a starting daemon or a second import cannot interleave.
- Imported or restored skills need hook approval again.
- Plain import discloses what the archive would run or trust, signing public keys included, before typed confirmation.
- Encrypted restore asks for the user password and discloses the same for whatever the configuration already here would not show. It also asks for typed confirmation when the snapshot comes from a folder other than this machine's backup folder and carries something new.
- The first pass of an encrypted restore holds only those disclosed members in memory, each at most 16 MiB.
- Restore keeps recorded owner and group permissions and removes world and privileged bits.

### update

- **Where releases come from.** The release location is built into the binary and read in GitHub's per-tag layout, through at most five https redirects.
- **Verification.** The signed download is verified against the embedded release-key ring (previous, current and next), with authenticated revocations applied first. The trusted comment and checksum are checked too.
- **Placement.** The swap keeps the previous binary, and the installed bytes are read back.
- **Rollback.** If the new daemon is not running the placed file and answering within a minute, the update rolls back, and the rollback is read back as well.
- **Interrupted updates.** Before placing a release, the updater writes `<binary>.unconfirmed`. An update killed during its liveness check is rolled back, or its decided outcome completed, at the next daemon start, `resolute update` or `resolute update check`. The placed binary's digest is compared before it is run.
- A placement that a crash cut short between the binary and its signature is finished at the next daemon start or the next update.
- **Automatic checks** (`daemon/updates.rs`) carry out the owner's Off, Automatic or Prompted choice. A check runs a day after a success and an hour after a failure, kept in one record that the manual check shares.

### chronicle

- Chronicle derives everything from the session's log and keeps no state of its own: turns, what each cost, the spans the model could not see, and what the log cannot account for.
- `why.rs` explains one event from the fields the runtime recorded, with the rule that governs it, and never by asking a model.
- `export.rs` writes one session's record to a file that reads on its own: the events up to a ceiling the document states, the turns and the payloads. It transmits nothing.
- An export writes to the filesystem only: the path an operator names, a temporary file beside it, the lock file beside the session's own log, and one event in that log recording the copy.
- `chronicle.run`, `chronicle.why` and `chronicle.export` serve all three over the daemon's MCP server.
- `steps.rs` folds the same log into typed steps for the full Chronicle page: a call with its result, a question with its answer, and model turns with tokens, latency and cost. Only the operator's own words are kind `user`. It also serves one event whole.
- Both the steps and the single event re-run the session's own project redaction on the way out.

### events

- The event catalog is a source file, written and edited directly rather than produced by the build. It is the one place a type is added.
- `clock.rs` is the ISO-8601 conversion every event's `ts` needs, and gives `ts_ms` from the same clock reading.
- **Receipts.** For a locked, chained append, a receipt naming the line's hash, the chain head and the log length is written to `events.pending` and flushed when it can be stored.
- If a receipt cannot be stored, the event is still written and chained. A warning explains that automatic repair of an interrupted chain write needs that receipt.
- On resume, an append that a crash left in the log but not in `events.chain` is chained from its receipt only when every field matches. Otherwise the log stays marked as extended.

### session

- **The agent loop** is `turn.rs`. It lives here rather than in the binary so it can be tested.
- A tool call runs in three steps: prepare (hooks, permission, records), execute, and finish (result, gates, recovery).
- Read-only calls in one response therefore execute side by side on worker threads. Each worker carries the session's process owner, cancellation, held configuration, sandbox namespaces and stop flag. Preparing and finishing stay on the session's thread, in the model's order.
- `live.rs` is the running session. It writes the log and replays it on resume.
- `spawn.rs` runs the child-session lifecycle and `detached.rs` the headless one.
- A record the session's log refuses, or a write fault, is reported once on the session's own screen as well as in the daemon log.
- A log line that cannot be read is skipped, counted and reported. `resume` refuses a log with such a line rather than continue from a history with a hole in it.
- **Origins** (`origin.rs`). Every session start records whether a hardware wake began its causal chain, and its safety roots. Children, and the sessions a message or task wakes, inherit them. A safety device is never acted on in such a chain, and the safety-question limit is charged to the root.
- **Idle turns** (`idle.rs`). A turn ends after 30 minutes without progress and keeps its background work. The timer pauses while the operator answers a question at the terminal or on the dashboard.

### gateway

- `openai.rs` is the HTTP transport and `sse.rs` the shared event-stream parser.
- **The context window** (`window.rs`). Runtime metadata is read, bounded, under one two-second deadline. The effective window is the smallest positive bound among the configured, manifest and reported values.
- A report from an unloaded architecture cannot raise the conservative limit.
- The same resolver sizes child sessions. Each serving model is refreshed once after its first response in a session, and a failed refresh keeps the previous bound.

### tools

- 31 native tools declared and 30 with bodies. CodeExec is the deferred one.
- `exec::IMPLEMENTED` is the single list that decides both what the model is offered and what the manual describes. A body whose name is missing from it is unreachable.
- `surface.rs` renders the tool schemas into the OpenAI tool definitions.
- `jobs.rs` maps background job identities to their owner and running state for Bash, moved calls, MCP calls, children and containers. Its lookup tables are held in daemon memory.

### sandbox

**Parts**

- `reach`: where a shell command really writes and reads, held to the project by the shell confinement gates.
- `protected`: what no answer can grant. That is the data and managed tools folders, credential folders and files, browser profiles, and a folder that is or holds a socket. It is checked when a folder is asked about, when it is saved as Always, every time a grant is used, and before any question for a native tool's outside path.
- `plugin`: the confinement a plugin's approval grants it.
- `tiers`: Resolute's list of device types and their tier (comfort, appliance, safety). A tool that its server or plugin declares a device is asked about by that tier before any standing grant, session grant or Rebel Mode is consulted. A device type's tier is changed under a lock on its record, and a lowering is checked against the record as it stands under that lock.
- `recovery.rs` records each tool process's lifetime and cgroup under `tool-lifetimes/` in the data root. At the next start, whatever a daemon that died left running is found from those records, stopped and named in the daemon log. A record it cannot act on is kept and named.

**The allowlist and plain commands**

- `classifier::on_allowlist` requires EVERY segment of the line to be on the allowlist on its own. A transparent runner is judged by the command it runs, and a writing flag or a redirect into a file is refused. Judging only the first word would let `cat a; ./deploy.sh` run unasked. `taxonomy::bash` asks the same function.
- `plain_shape` reads what a shell command plainly is: a literal program, literal operands, plain redirections and wrappers. It asks about anything it cannot read that way instead of decoding it.
- A hard refusal is kept for an unreadable network command. A command that is not plain and names a destructive program or device still needs the user password.

**The catastrophic detector**

- It judges the command word of each simple command, later lines included, so a quoted message or a directory name does not trip it.
- A line typed into a running job with Process meets the same detector, credential and egress checks as a Bash command. Each line is checked on its own, and lines continued by a trailing backslash are joined.

**Input to running jobs**

- Outside Rebel Mode, submitted input is asked about separately from ordinary file grants and standing grants.
- A question for an owned job may grant input permission for that job. Each later submission still meets the command checks and any required question about unconfined reach.
- Under Rebel it follows prompt suppression and the owner's catastrophic-pattern posture. That includes refusal for blocked patterns, and the required phrase or user password for confirm patterns.

**Seccomp filters**

- `policy::on_violation` is the one function that answers whether a blocked syscall gets `EPERM` or a kill.
- `seccomp::local_services_confinement_filter` is added when no namespace holds. It refuses local UNIX sockets other than a connected stream pair, and `io_uring`.
- `seccomp::host_ipc_confinement_filter` refuses System V IPC calls to a tool that shares the host's IPC namespace when the ordinary filter is waived. The ordinary filter refuses them itself.
- The setuid and setgid guard refuses mode changes, new nodes and created files that ask for those bits, and answers `openat2` with `ENOSYS`. It is in the ordinary filter and in every confinement filter that stays when the ordinary one is waived.
- Every filter kills a call made under another architecture or the x32 ABI.

### plugin

- `install.rs` handles discovery under `~/.resolute/plugins` and the confined/unconfined consent model.
- **Pins.** A session records each plugin's install pins and package directory generation, held open. A deferred first start or a relaunch refuses changed pins or a changed generation.
- The session keeps the enablement and confinement it began with. The next session discovers the installed package and checks its complete file set against the pins.
- Cached tools can be offered before the process starts. The process then starts at its first call.
- **Updates and reinstalls** require typed re-approval if filesystem, network, allowed-domain or subprocess reach widens, or if the previously approved manifest cannot be verified against its pin. The operator reviews the changes or the approval problem, runs the install again interactively and gives the typed confirmation it asks for. Without confirmation nothing is installed.
- Unchanged or narrower reach needs no extra type-back.
- **Install** stages one private copy of the source, digests and verifies that copy, asks over it, and publishes exactly it. A change to the source while the question is open is never installed as approved.

### hooks

- The 31 hook events across 27 event keys, and `runner.rs` executing them. **Twenty-five of the 27 positions fire.**
- The runner keeps one persistent process per hook, started with a cleared environment, and talks to it over JSON-line IPC.
- Restarts back off at 4, 8 and 16 seconds, and the backoff never sleeps the turn.
- A hook given up on still writes `hook_fired`, answered `not_run`, at each position it misses.
- `session::turn::fire_hooks_at` is the one place a position fires, logs `hook_fired` and wakes a subscribed agent.

### output

- A closed standard output (a broken pipe) is not a crash.
- A diagnostic is written to standard output instead only when standard error is a broken pipe.
- Any other failure to write a diagnostic, such as a full disk or an I/O error, is not retried elsewhere.
- A diagnostic that was not delivered makes the command exit with failure.
- Under test, the text goes to the harness capture.

### context

- **The send-time check** is mandatory: it never sends a request that does not fit the serving window.
  - Room is made in this order: old results, then the least-recently-retrieved pins, then older turns.
  - Protected instructions, safety rules and the latest owner message stay whole.
  - A request that still does not fit stops with the manual repair procedure.
- **Compaction** uses the model currently serving the request and that model's effective window, including after a fallback. The display changes to the fallback window before its first answer.
- **Loading** (`load.rs`) scans what is installed to fill the context slots.
- A project's own files (its standing note, handoff and skills) are read only from inside the project. A file that is a link, or sits behind one, is left out and named with what to do, never followed.
- A project note brings at most 64 KiB into a session, with a line saying the rest was left out.

### skills

- `invoke.rs` loads a skill's full instructions when it is invoked.
- **There is no distribution: a skill is a directory.** Skills are read from a project's `.resolute/skills/`, `~/.resolute/skills/` and `/etc/resolute/skills/`. A skill is dropped there by hand or installed from a path (`skills install --project` for the first).
- `pins.rs` holds a skill to the version the operator chose.

### mcp

**Client and server**

- `stdio.rs` is the JSON-RPC client.
- `provider.rs`, `listen.rs` and `net.rs` are the server half. It listens on a Unix socket, stdio, SSE/HTTP and WebSocket, with `tokens.rs` for auth.
- The broker holds the relay policy and parses `[[mcp_relay]]` rules. The relay execution path runs through it.
- `sampling.rs`, `elicitation.rs` and `roots.rs` handle the three feature requests a server may send back to its client. A server's `ping` is answered too, and any other request gets a method-not-found error. All three carry an id, so `request_by`'s read loop dispatches an id-carrying request to its handler rather than reading it as a notification.

**Server limits and tokens**

- The server gives a WebSocket or SSE client one total deadline for its opening request.
- A `limited` token reads resources only when its tools name `resources/read`, memory only when they name `memory`, and the prompt library only when they name `resolute/prompts`.
- Limited tokens also carry canonical project grants. Memory reads, session listings, live events and replay check those grants. Native memory is confined to the project partition and to a stored key that matches the checked directory.
- Rotation keeps the grants.
- The prompt-library grant reads the whole data-root library.

**Tool lists**

- On the client half, every transport's tool list is read by `list_tools_within`. It refuses a single tool past its description or schema size or with an unsafe name. It stops a list on a repeated cursor, after 1000 pages, past 64 MiB of retained declarations, or past 120 seconds. None of these limits how many tools a server offers.
- A session whose MCP tools number over 32, or take over a quarter of the window, declares them through the native FindTools.
- The registry then holds a loaded set of at most 64, least recently used out first, and the request carries only those. The list of every connected tool stays the input to the new-tool and changed-shape questions.

### agents

**Admission**

- `admission.rs` is the one governance point every wake goes through. It checks depth, concurrency, budget and rate, in that order, returns each decision with its reason, and logs every one.
- The session a wake will run is counted and reserved in the same step that reads the count (`inflight.rs`). Wakes that arrive together therefore cannot pass an agent's limit side by side.
- A session started or resumed as the agent through the daemon is counted the same way for as long as it works.
- A rate threshold paces and never refuses. A depth cap refuses and has no dial, because a runaway is spent by the time anyone kills it.
- **The daemon-wide session limit** is also held in `inflight.rs`. When the daemon is full:
  - a wake is held and runs when a place frees;
  - a scheduled wake is skipped and logged;
  - a platform message is refused and told the daemon's limit;
  - a task the operator assigns is held and runs when a place frees.

**Identity, access and the household assistant**

- Access control covers project folders, an own folder (where an agent given no project works) and home devices.
- `assistant.rs` makes the household assistant from its template.
- `origin.rs` records that a session began from a platform message. Its children, and the sessions its messages and tasks wake, carry the platform's policy. An origin that cannot be read counts as a platform origin.
- Always-on agents are armed at daemon start.

**Notices**

- `notices.rs` is how a flag finds the operator. There is one file per agent, shown at the start of the operator's next turn and in `agent status`, and never sent to a platform user.
- The platform worker files a notice when a message starts no work, a wake cannot answer, or a reply is refused.
- Messages not yet started are kept in `<platform>-waiting.json`, so a restart takes them up.

**Chat platforms**

- `telegram.rs`, `discord.rs` and `slack.rs` are the wire halves of the three connectors: a long poll, a gateway socket and a Socket Mode socket.
- Everything between "a message arrived" and "here is the reply" is one shared function in `daemon::platforms`.
- A permission such a session needs is asked on the same platform by `daemon::platform_asks`, with Approve once and Deny.
  - A grant for the session is given only at a terminal or a page at Admin. An irreversible, safety or calendar deletion call can only be denied on the platform.
  - It is answered only from an allowed chat and refused while a lockdown holds.
  - It is withdrawn unanswered after `limits.question_timeout_minutes`, or after ten minutes when that is not set. The turn's own time limit never cuts a waiting question short.
- `chat_words.rs` holds the texts that reach a chat and rewrites a refusal on its way there. A chat is never given a terminal step, and is pointed to the Settings page when one holds the setting.

**Packages**

- A package's memory migration is a `migrate.sh` or `migrate.py` beside the manifest, run by `sh` or `python3`, confined, in the agent's own folder (`cli/team_cmd.rs`). It runs on update and is rolled back on failure.
- An uninstall writes an intent record first. One cut short leaves the agent whole, or held out until the next daemon start or `agent uninstall` finishes it.

### projects

- **The board.** The append-only project log, and the four actions (add, assign, check, note) shared by the operator's messages and the agent's Project tool. The board, shifts and reports are worked out from the log on every read.
- **Identity** (`person.rs`). The installation's identity for shared Projects: a person key and the X25519 key it certifies, the member id, and the store sealed under the user password. It also holds the detectors every redactor checks, so a copied private key is withheld, and the step-up each owner or manager act needs.
- **Tree checks** (`tree_check.rs`). A raw tree listing is read before anything touches the tree. It refuses, naming the path:
  - any attributes file other than Resolute's own at the root;
  - `.lfsconfig` and `.gitmodules` under any platform alias;
  - gitlinks and symbolic links;
  - absolute or traversing paths and `.git` components;
  - reserved or colliding names.
- Write scope is judged against the old and new trees.

**Sharing** (`repo.rs`, `resolute project share`)

- A share holds a project ready to share from its current state. With `--with-history` it builds on top of its current branch's whole history, and every earlier version is checked the same way.
- The share is a fresh repository in the data root's `shares/`, out of reach of every tool a session runs, because a tool can write anywhere in the project.
- It carries none of an adopted repository's config, hooks, attributes or alternates. Without `--with-history` it has one root commit. Either way it carries the generated attributes that lock media and any file over 10 MiB.
- Every git call is pinned, run with a cleared environment in its own process group, and stopped with that group after ten minutes.
- One share runs at a time, under a lock on `.resolute`. A repository that a share cut short leaves behind (no `attributes-blob`) is removed by the next share.
- A folder holding a refused shape is refused before anything is added.

### cli

- `manual` is the manual built into the binary, readable from inside a session's sandbox.
- `slash.rs` handles in-session commands.
- `operator_act.rs` is the one table of commands that write a credential, an approval or a grant. It is checked before dispatch, so a process in a session's tool tree is refused. MCP token and device-key changes also need the operator's own terminal.

### cli::ui

- Every character Resolute prints must be one that PuTTY draws in Courier New.
- `tests/putty_safe_output_gate.rs` enforces that rule over the whole product: the real binary across every declared command, all twenty-one slash commands, and a sweep of every string literal outside a doc comment. A predicate that states the rule is not proof that anything obeys it.

### security

- **Release signing** uses an ordered embedded key ring, with authenticated, accumulated key revocations saved under the data root.
- **The untrusted-input fence** (`injection.rs`) is the path every device, platform and agent text takes to reach the model.
- **The security record.** Every change to a security control is also kept in `security-changes.jsonl` under the data root, which log retention does not delete. The record names the paired device a change came from.
- **Bounded readers** (`outbound.rs`) are the shared network readers and file helpers: 16 MiB and 30 s for a peer body, a handshake deadline a trickle cannot renew, and a 64 KiB upgrade head.
- File tools also use checked streaming and descriptor-relative readers. Read limits each line rather than the whole file. Other file limits depend on the tool.
- **The egress door** resolves a name once and dials only addresses outside this machine and its private networks, unless that address is itself allowed. It reads a request head under one deadline that a byte trickle cannot renew.
- The egress check judges the command word of each simple command.
- **Secrets in arguments.** A local Bash command, an Orchestrate `exec` command, a configured MCP server's startup arguments and a configured hook command are checked for configured secrets and credential patterns before they become process arguments. A credential passed as a file path or a `*_FILE` name is not refused.

### contribution

- **One header for every type.** A contribution has one `resolute.toml` with a `[contribution]` table identical in shape across all five header types. Everything type-specific is in its own table below.
- Four of the five types are installable. A `tool` header is read but not installed.
- One file and one reader serve all five types, so a contributor learns the header once and can publish any of the four that install.
- **Update re-consent** (`approval.rs`). What a contribution reaches is recorded at approval: its permissions, hooks and command, and for an agent its manifest's limits, tools, skills, platforms, mode, model and schedule.
- An update that reaches further stops and shows the difference. Limits compare by size, and a narrowing is quiet.
- A field the record never held is read from the manifest installed beside the record. When there is none, it counts as not yet approved.

### The dashboard page

- The page (`dashboard/src`) is one React tree the daemon serves. It reads daemon state through the same message shapes as the control socket.
- The banners for daemon-wide notices, and for questions from sessions not on screen, re-read the session list every five seconds. Answering such a question opens its session first.
- A page that signs in or exchanges a launch link receives the daemon's current warnings at once, including an active low-disk warning, rather than waiting for another change.
- Every write control asks one shared check (`pageLevel.ts`, `PageActions.tsx`), which passes once the page is unlocked with the user password. An action the server refuses is rolled back and reported.

### Shipped alongside the binary

- `crates/resolute/install/install.sh` and `crates/resolute/install/deps.sh`.
- `crates/resolute/packaging/`: `.deb`, `.rpm` and systemd **user** units.
- `crates/resolute/ops/build-release.sh`, `sign-release.sh` and `publish-release.sh`.
- `SECURITY.md`, generated from `security::disclosure` and `security::threat`.
- `crates/resolute/assets/logo.ans`, which is compiled into the binary rather than read at runtime.


## Decisions that shape everything downstream

These decisions run through the whole design. Most later choices follow from one of them.

### The event log is the source of truth

- **Replay reads the log.** Nothing else about a session is authoritative.
- **The format carries a version.** A log also records the oldest binary that can read it.
- **A log this binary cannot read is held out.** `resolute sessions` marks it and `resume` refuses it. The daemon names it in its own log, refuses to open it and serves every other session as usual.
- **A newer log this binary can read opens as usual.**
- **Prompt libraries and stores follow the same rule.** One this binary can read opens. One it cannot is held out: the daemon starts without that feature, names it, and shows it in `resolute daemon status` until it opens again.
- **One log takes one writer at a time.** Two writers would interleave turns into a record that reads as one.
  - Inside the daemon, a second worker that tries to open a log another worker holds is refused by name.
  - A process outside the daemon that is still writing a session is found by its program name (`resolute`) and named with its process id. Resume refuses until it stops.

### No default model

The setup wizard never steers the operator toward a Freedom LLM model.

### Config forces nothing

- The `config.toml` written on first run is entirely commented out. Setup adds only the values the operator chooses, such as the update mode, and everything else runs on built-in defaults.
- Every key's effective value can be traced to where it came from: a built-in default, or the file that set it and, for a TOML file, the line.

### Per-user, always

- **The daemon runs as the account that started it**, however Resolute was installed. It never runs as a system service.
- **Where it runs:** as a systemd *user* service where setup wrote one, in the background where `resolute run` started it, or in the terminal that ran `resolute daemon start`.
- **One data root holds config and data together.** It is `~/.resolute/` unless `RESOLUTE_HOME` or a system `data_root` names another.
- **Each data root gets its own user unit.**

### Warn, do not block

- Under-spec hardware, a sandbox layer the host does not offer and missing optional dependencies are all reported plainly. None is fatal. The operator decides.
- **The exception:** when the host does offer a sandbox layer and it then fails to set up, the tool is refused. It never runs with less protection than the posture reported.

### Updates are the owner's choice

- **Setup asks Off, Automatic or Prompted** and preselects none. It skips the question when a package manager owns the binary or the build has no release location. Until the owner chooses, nothing is checked.
- **Only signed binaries install.** An update installs only a binary signed by the key the running build trusts (`src/update/`, `daemon/updates.rs`).
- **The old binary is kept beside the new one.** It is put back if the new daemon is not running and answering within a minute.
- **Success is read back, not assumed.**
  - An update counts as done only when the installed bytes read back as the verified ones.
  - A rollback counts as done only when the restored bytes read back correctly and, if a daemon was running, the old daemon answers again.
- **One install runs at a time.**
- **The restart waits** while any turn is working, any session log cannot be read, a backup is running, or sign-in is held on every page.
- **Free space is checked twice**, before the download and again before installation. The check counts both the release and the kept previous binary. If there is not enough, the update is refused with the amount needed and how to free it.
- **Failures are reported.** If an automatic installation fails or restores the previous binary, the owner is told the outcome and what to do. The notice goes through the same push and retained page notice that prompted updates use.
- **Nothing is forced.** A binary that a package manager owns is left to the package manager.

### Fail closed on integrity

The installer refuses to run rather than skip signature verification. There is no override flag.

## What is deliberately not built

### Out of scope

These are out of scope. The architecture does not rule any of them out.

- A desktop application.
- Daemon support on Windows or macOS.
- Any hosted or cloud service.
- Multi-tenant isolation.
- Automatic per-role model routing. An agent's manifest may name its model and the child models it may use; nothing beyond that picks a model by role.
- Distributed-compute hooks.
- Autonomous unattended operation without permission grants.
- Memory shared across projects, beyond the shared shelf available to operator sessions and to agents explicitly granted it.
- Any trained memory organ.

### Nothing reports on an operator

- **No usage data is sent** to the publisher or to any third party.
- **The event log is the data, and it stays on the operator's machine.** `resolute usage` and the chronicle read it locally.
- **Secret redaction runs over what is exported by default.** `resolute export --with-secrets` keeps credentials when asked to, and the chronicle's raw export says plainly that it is not redacted again.
- **Only what the operator explicitly sends leaves the machine.**
- **Nothing in the binary exports an event log for training.**

### Dashboard sign-in

The dashboard is a browser interface served by the daemon and compiled into the binary.

- **First use.** A launch link authorizes first use. The operator then chooses the installation's user password.
- **Every open.** Each approved browser signs a fresh nonce with its sign-in key on every open or refresh. It then supplies the user password before the daemon serves any call or stream. The browser token is held only in memory.
- **New devices.** A new device shows a short code, which is approved from a dashboard that is already signed in.
- **Access.** Every approved device has full access once the password unlocks it. There are no device PINs, and no device can be set to a lower level: every approved device acts at admin.
- **Wrong passwords.**
  - Three wrong entries hold that device's or launch link's sign-in for thirty minutes.
  - Ten wrong entries from all places together within thirty minutes hold every page and paired device.
  - The page shows a countdown.
  - Only Linux `sudo resolute setup credentials` clears a hold early. The dashboard prints it with the installation's data home in `RESOLUTE_HOME`, and with the binary's full path when sudo does not search its folder, such as `sudo RESOLUTE_HOME=/home/<you>/.resolute /home/<you>/.local/bin/resolute setup credentials`.
- **What the password also protects.**
  - Backups: enable and restore.
  - Lifting lockdown.
  - Disk wipe, root deletion and user-account deletion. Each is approved only after the page shows exactly what will run.
- **Changing the password** rewraps every registered backup folder key in one transaction.
- **Upgrades.** Password verifiers and paired devices from earlier versions carry over in place. PIN challenges are neither issued nor accepted.
- **High-security smart-home devices** take an ordinary Allow or Deny, with no PIN or password.

### Reproducible builds

**Reproducible builds are a goal, not a guarantee.**

- Static musl linking helps, but differences in system libraries may still change the hash.
- The build environment is documented so a third party can attempt to reproduce a build.
- `resolute version --build-info` prints the facts to compare, and claims nothing more.
- **The trust mechanism is the minisign signature.** The updater checks it with the public key compiled into the binary, and the installer with the key embedded in it. The SHA256 is checked too, and nothing installs until both pass.
- A build with no embedded key reports that it cannot verify itself. It never reports a pass.


## What runs today

This section lists what the runtime does now, what is deliberately left unbuilt, and how the sandbox behaves on hosts that grant it more or less.

### The runtime

- **Core.** Conversation history, the event log, the context slots, the tool surface and the agent loop, the native tools, permission prompts and denials, the catastrophic-command block, session grants, the layered classifier on Bash, secret redaction, MCP servers over stdio, skill invocation, slash commands, cost and context readouts, `sessions`, `log` and `resume`, and context pruning and compaction.
- **The daemon owns every session.** A CLI attaches to it over the socket.
- **A session carries what `resolute run` is given** into the daemon: a mode, skills, an agent, a JSON stream.
- **A watching client is kept informed.** Any client watching a session's events, the dashboard included, is told what the session's screen shows and asks. It receives the words of the answer as they stream (`text.delta`), when the session is waiting on an answer and whether that answer is a secret, which grants the session holds, and its parting words when it ends.
- **A kill stops a session that is waiting on the model**, whether for a turn, the classifier or a compaction summary.

### MCP server

The MCP server listens on all four transports: stdio, a Unix socket, SSE/HTTP and WebSocket.

- `resolute mcp server status` names the transports the running server has bound. When the server is not running, it says so and lists the transports configured.
- An external client authenticates with a bearer token. It can drive sessions, subscribe to filtered event streams and call tools.
- **A `tool.call` is queued into the target session**, so it goes through the same permission pipeline as a model's tool call. There is no second copy of that pipeline to drift.
- A session started over MCP is the same session `resolute sessions` lists.
- `events.subscribe` is offered to any client its trust allows, and works over WebSocket.
- **The Unix socket refuses tools.** Like the control socket, it refuses a tool a session is running, or anything that tool started, based on the kernel's report of the connecting peer.
- **Tool processes get a fixed environment.** They never receive the token variable or the variables that name the operator's local services (`XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS`, `SSH_AUTH_SOCK`, `GPG_AGENT_INFO`, `DISPLAY`, `WAYLAND_DISPLAY`). A tool process is given only a fixed set of non-secret variables plus the names the operator lists under `[tools] environment`. `sandbox::environment` chooses them all.
- **Calls are attributed.** An external client's call is recorded with `requested_by`, naming the client by its connection number and token source. The name the client sent is shown only as claimed.

### MCP network access

- **Off by default.** Off-host listeners require a permitted home or named VPN interface, and an eligible source in its subnet or a trusted range.
- **TLS or consent.** They need TLS, or the owner's explicit consent for plain access.
- **Capacity.** TCP reservations and pending clients share the configured capacity of 32, 40, 48, 56 or 64, loopback included. Unix pending capacity and owner recovery are counted separately.
- **Setup window.** Authentication has a 120-second setup window.
- **Bans.** Three failures in ten minutes ban an exact source address for an hour. An IPv6 /64 is banned only after failures from three distinct addresses in that prefix within ten minutes. Loopback addresses are never banned by address.
- **Token binding.** Each token binds an approved exact source address and may require a paired device key. The client builds its signed message with its own TLS exporter.
- **Proof first.** A client's proof is checked before anything happens to the source address or the token's holder.
- **Two holders.** When two proved clients present the same token, both are refused and the token stays held until the owner revokes it.
- **Release and revoke.** Releasing a client place keeps the token's identity. Revoking the token removes its authority.
- The manual explains certificate setup, fixed addresses, plain-access consent and recovery under "MCP network access and client places".

### MCP client

The client side speaks the same four transports.

- `stdio` runs a local command and `unix` opens a socket path. `sse` and `websocket` open a URL, with an optional bearer token.
- A `transport` value that is none of the four is named on `resolute mcp list` with the reason. It is never dropped silently.
- `scope = "global"` gives a server the daemon's lifetime. A `stdio` server that asks for it keeps the session's lifetime instead, because one process with one stdin cannot serve two sessions.
- A kept connection remembers the configuration it opened under. Once that server's address, command or credential changes, the next session gets a new connection and the old one is closed.

### Subagents

- A child session is stored as a sibling on disk, and its REPORT comes back as the parent's tool result.
- Blocking, async (`wait: false`) and nested spawns all work.
- An async child's permission question goes to whoever watches it, including a watcher that attaches late. The question is withdrawn if the child is killed.
- A child's question waits until it is answered, even when `limits.question_timeout_minutes` is set.
- A child that plan approval would hold is not started. That is a child whose mode has gates and to which plan approval applies. A child has nobody to review its plan.

### Sandbox enforcement

- **One function applies the enforcement layer to every tool subprocess**, Bash included. No tool can reach the host by wrapping a shell around `timeout` to step past seccomp, the rlimits and `no_new_privs`.
- **The one exception** is the container runtime that `Orchestrate` drives. It runs outside the layer, as SECURITY.md describes.
- **The daemon enforces the wall-time deadline itself**, so tools do not depend on coreutils.
- **cgroups v2 supplies the CPU, memory and process-count ceilings** where the host delegates a writable cgroup and every ceiling writes.
- **No delegated cgroup means no cgroup**, and the sandbox posture says so.
- **A partial cgroup refuses the tool.** When a delegated cgroup refuses a ceiling, the tool is refused rather than run under partial limits. A limit the product could not set is never counted as one it has.
- `resolute doctor` reports which configuration is live rather than assuming the better one.

### Mode gates

- Gate locks are enforced in the running agent loop.
- A write-class call at an enforced gate with no DONE declaration is refused, and the model is told why.
- The gate advances on the mode's own token anchors, and a failure rolls it back.
- Every transition is logged.
- The order of gates comes from the mode's layer text, because the manifest has no field that carries an order.

### Prompt library

- The library is SQLite with WAL, stored by default at `prompts/library.db` under the data root. `stores.prompts` can place it elsewhere.
- It supports listing, reading, creating, updating, deleting and searching, plus favorites, usage counts and category management.
- The `/prompt` drawer, the dashboard and the `prompt.*` MCP methods share the one library, each exposing the operations it supports.

### What is not built

Each entry is a decision rather than a gap.

- **`CodeExec` is declared and has no body.** `surface::documented()` keeps a tool without a body out of the generated reference, so it cannot be described as working. The manual names it as a stub the model is never offered.
- **`run::proxied` applies none of the sandbox confinement.** It is the one execution path that does not. Its only caller is the container runtime request in `tools::orchestrate`, which hands confinement to the runtime itself. `run::bounded` applies it in full.
- **Two of the twenty-seven hook event positions cannot fire**, each for a stated reason. `fire_hooks_at` is the only place a position fires, so a hook that `resolute hooks list` reports as enabled really runs at every position that fires, and twenty-five of the twenty-seven do. The two left: `on_cwd_changed` (a session's working directory is fixed before its first turn) and `post_memory_compaction` (memory is not compacted). `resolute hooks list` and `hooks show` name both to the operator and flag a `[hooks.custom]` entry set on either one.

### Hook positions

- **The hook positions are checked against the code.** `tests/hook_position_index.rs` holds `hooks::FIRING_POSITIONS` to the call sites. `tests/hook_event_positions_gate.rs` has one test per position, with `on_cwd_changed` as its control.
- **The file-change position** compares the project at the end of one turn with the start of the next, and only when a hook listens there. What the session's own tools wrote is never reported.
- **The notification position** fires when a tool waits for the operator and when a turn completes.

### Seccomp: kill or `EPERM`

- **Escape-class syscalls kill the process.** The kill classifier routes the escape-class calls to `SECCOMP_RET_KILL_PROCESS`: `mount`, `umount`, `umount2`, `setns`, `unshare`, the three module calls, the two `kexec` calls and `reboot`. `EPERM` alone would already stop the escape; for these calls the process is killed instead.
- **Everything else on the list returns `EPERM`.** That keeps the language runtimes working without crashes.
- **`SIGSYS` is reported as likely, not proven.** A tool that ends by `SIGSYS` is reported as most likely stopped by the filter. A process can send itself that signal, and Resolute asks the host for no kernel audit record that would confirm it.
- `policy::on_violation` is the one function that decides kill or `EPERM`, and SECURITY.md publishes the split per syscall.

### Plugin filesystem permissions

`permissions.filesystem` on a plugin is enforced where the host allows it and reported where it does not.

- At spawn, `FsEnforcement` records which state applied: enforced, unavailable on this host, declared full, installed unconfined, a configured MCP server run unconfined, or a server left unconfined by the operator's `rebel.overrides.server_without_network_enforcement` override.
- Every surface that mentions the plugin reads that record rather than probing again.
- Full enforcement needs a mount namespace. Without one, Landlock still holds a confined plugin's files to its paths.
- The namespace is opportunistic and never required of the host, so it cannot be a guarantee on every machine. Claiming both while delivering one would be worse than delivering neither.

### Native program tools

Native program tools share filesystem confinement.

- **Landlock where namespaces are blocked.** `sandbox::landlock` prepares filesystem rules before fork and installs them in the child before exec. The rules cover the project, declared mounts and session scratch. System executables and the directories on `PATH` are read-only.
- **Evidence calls.** An unasked evidence or verification Bash call gets Landlock rules (`Prepared::for_evidence`) even where namespaces hold. On ABI 3 or newer they add write-file denial for the session's /tmp, the project and granted folders, including special files made after the /tmp scan. Below ABI 3 that call has only the bounded /tmp scan, and doctor says which applies.
- **ABI 3 is the minimum**, because earlier ABIs cannot hold truncation.
- **ABI 4** restricts TCP connects to the daemon's egress bridge port and supplies proxy variables for hostname allowlist checking. UDP, and connections to another host on that port, stay unheld until network namespaces are enabled.
- **ABI 5** also holds device ioctls. **ABI 6** limits signals and abstract UNIX sockets to the tool's own domain.
- **Local sockets.** Where namespaces are blocked, a seccomp filter also refuses creating a local UNIX socket, so a tool cannot reach the operator's desktop, agent or bus sockets by path. A connected stream socket pair stays available. Datagram and sequenced-packet pairs are refused.
- **`io_uring`** is refused wherever the network is closed.
- **The namespace road needs Linux 5.12 or newer**, because read-only paths must cover nested mounts. On an older kernel it is not used.
- **AppArmor.** Packages install a narrow AppArmor profile granting `userns`. Script setup offers it with sudo where AppArmor's restriction is what refuses namespaces, and it can be declined.
- **Rebel Mode keeps both confinement roads.** It removes questions and opens the folder a command needs for that call only. Protected data stays refused.
- **When neither filesystem road holds**, model read verdicts ask, and interpreter code cannot inherit a project-wide Bash grant.
- **A host can allow a namespace and then fail to create it.** That is a third answer, not the second: the session refuses to launch the tool rather than run it unconfined. What is reported is the outcome the holder met, not the probe that predicted it.
- `resolute doctor` states which of the three the host gave, rather than implying the strongest, and carries the failure reason where there is one.

### Verified outside the build

**Release signing** is not verified here. It is not code, and it happens after the build is complete: release artifacts are signed when a release is cut, not in the tree. `crates/resolute/ops/` holds the procedure.

### Testing the sandbox

- **`tests/sandbox_escape_gate.rs` is an escape ledger** a tester can run directly, with one attack per enumerated vector.
- Every attack runs in its own process. Every row ends in one of three states it prints: attacked and refused, attacked and succeeded, or not attacked, with the reason and the script that supplies what is missing.
- **A row that did not attack fails the run.** A ledger that could not try everything cannot exit zero, so it cannot be read as a clean sheet.
- A host that grants no unprivileged user namespace and delegates no pids controller leaves some rows not attacked. `crates/resolute/ops/verify-escape-ledger-in-containers.sh` runs the ledger through the containers that supply them.

## Working on this

**Modules are built in dependency order.** Where a module needs something a later module owns, it usually declares a trait, though some lower modules still call higher ones directly.
