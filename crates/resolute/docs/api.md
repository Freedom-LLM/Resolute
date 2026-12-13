# Integrating with Resolute

A program can talk to Resolute through four surfaces, listed in the order most people need them. All four are AGPL, and none of them is private to Freedom LLM.

| Surface | For | Transport |
|---|---|---|
| [MCP server](#1-the-mcp-server) | Letting another agent use Resolute's tools | JSON-RPC 2.0 over stdio or a Unix socket, and HTTP once configured |
| [The event log](#2-the-event-log) | Reading what a session did | JSONL on disk |
| [Daemon protocol](#3-the-daemon-protocol) | Building a client, such as an editor plugin or a UI | JSON over a Unix socket |
| [Plugin host](#4-the-plugin-host-protocol) | Adding a tool | JSON-RPC 2.0 over stdio |

---

## 1. The MCP server

Resolute exposes its own tool surface over the Model Context Protocol. Another agent can then use Resolute's sandbox, classifier, permission pipeline and event log rather than reimplementing them.

**Over stdio**, which is what an MCP client configures:

```console
$ resolute mcp serve
```

This command is a bridge to the daemon's MCP socket.

### What a standard MCP client sees

**A standard MCP client sees Resolute's methods, not its native tools.**

- `tools/list` lists the methods below (`session.start`, `tool.call`, `memory.search` and the rest) as MCP tools.
- A native tool such as Read or Bash is called through `tools/call` with the name `tool.call` and the arguments `{session_id, tool, arguments}`. The answer comes back as text `content` with `isError`.
- The non-standard method `tool.list` returns native tool declarations. It does not reproduce the tool menu of a particular session.
- The declaration list can include CodeExec, which is a stub and cannot execute. It can also include WebSearch when the session has no configured search provider.
- A call is checked against the target session's policy when it runs, and is recorded through that session's tool pipeline.

### Tokens, trust and projects

`memory.search`, `memory.summary`, `prompt.list` and `prompt.get` answer two kinds of token:

- an `operator` token;
- a `limited` token whose `--tools` names `memory` (for the memory methods) or `resolute/prompts` (for the prompt library), for example `resolute mcp server token generate --trust limited --tools Read,memory --projects ./project-a`.

A `monitor` token is refused all four. A refusal is error -32003 and names what the token lacks.

**Memory and projects.**

- Memory reads also require that the canonical project directory be named in the token's owner-issued `--projects PATH...` list.
- A limited token with no project list, including an older token, reads no memory.
- Native `memory` calls through `tool.call` check the target session's actual project for every action.
- A limited native memory call accepts only partition `project`. An omitted partition is forced to `project`, even for an agent session.
- The call's stored memory key must agree with the canonical project checked.

**Changing a token's projects.** Rotation preserves projects. Changing them requires a new token: the operator issues and installs the replacement and revokes the old token. A project refusal names Manual: MCP.

**What a limited token can see.**

- Session listings and live or replayed events for a limited token include only its granted projects, for every tool.
- Replay checks saved session metadata, including that of finished sessions. Each live event checks the token's current grants.
- Missing or unreadable metadata and changed project aliases fail closed. To recover, the operator restores trusted metadata or starts a new session at the canonical project directory, as described in Manual: MCP.

**The prompt library** is global to the data root, and `resolute/prompts` grants reads of that entire library.

### Initializing and authenticating

`initialize` returns `protocolVersion`, `serverInfo`, `capabilities`, the client's `trust` and `categories`, and `source`, the offer of this program's complete source under its license.

The server answers only an authenticated client. Generate a token with `resolute mcp server token generate` and provide `RESOLUTE_MCP_TOKEN` to the bridge. The bridge adds the token to an `initialize` request that has none, and says on stderr when it has none to add.

### Connections from inside a session

- The MCP socket, like the control socket, refuses a connection opened by a tool a session is running, or by anything that tool started, whatever token it presents. The daemon decides this from the kernel's record of the connecting process.
- A tool never sees `RESOLUTE_MCP_TOKEN`. It is taken out of the environment every tool process starts with.

### Who made a call

A tool call an external client makes is recorded in the session's log with `requested_by` naming that client. It names, in order:

1. the relay source its token was generated with (`--relay-source`);
2. its connection number;
3. marked as claimed, the `clientInfo.name` it sent. This is shown as stated and never used to identify the client.

A question a session asks goes first to the operator client subscribed to that session. The session is named in the question and in `_meta.session_id`.

### Serving over HTTP

**Over HTTP**, for a client that is not a child process. The server listens on its Unix socket only, until `http` is in its transports:

```toml
[mcp_server]
transports = ["unix", "http"]
```

```console
$ resolute mcp server start
$ resolute mcp server token generate
$ resolute mcp server clients
```

**Managing tokens.** Tokens are how the HTTP server authenticates.

- Generate one per client.
- Rotate with `token rotate <id>`, and revoke with `token revoke <id>`.
- A revoked token stops working immediately. There is no grace window.
- With a daemon running, each of these commands asks it to reload its tokens and drop any client holding one that is gone. If the daemon does not take the change up, the command says so and exits non-zero. The token change is already written.

**The token is a `token` parameter on `initialize`.**

- Send it in the first JSON-RPC call. The connection then carries the trust it grants for its lifetime.
- A client may also send it as an `Authorization: Bearer` header on the SSE or WebSocket endpoint. When that token is not one of yours, the request is answered 401 at the door, which is where a standard client expects to learn it.
- Any other call made before authenticating is refused with an instruction to send `initialize` with a token, except `ping`, which answers without one.
- Every `tool.call` also takes a `session_id`. `session.start` returns one for a new session, and `session.list` carries the ids of sessions already running. A client that dials the port and calls a tool without one is refused for the missing field rather than for the tool.
- A request whose `Content-Length` is not a number is answered 400, `Malformed HTTP request.`, and nothing in it is read.

**Lockdown.** Lockdown suspends SSE and WebSocket MCP clients, including operator tokens. Each connected client is sent a `server.disconnect` notification naming the lockdown and is closed. A client that connects during lockdown is closed the same way within a moment.

- Operational requests are refused with error -32003. `initialize` and `ping` still answer, subject to the usual authentication and rate checks.
- No new permission questions are sent to these clients, and answers to earlier permission questions are ignored while lockdown holds.
- Local Unix-socket and stdio MCP clients remain available.
- Lift lockdown deliberately with `resolute devices lift` on the machine, or in Settings > Devices from a signed-in page at home. Both ask for the user password. A page used away from home during the lockdown cannot lift it. Changing tokens does not bypass it.

### JSON-RPC requests and replies

**Requests.** Send an object with `jsonrpc: "2.0"`, a nonempty string `method`, and an optional object `params`.

- Missing or null params means an empty object.
- Positional parameters and batches are refused.
- Supply an `id` when you need a response. A missing or null ID makes the request a notification.

**Responses** have `jsonrpc`, `id`, and either `result` or an `error` object with `code` and `message`.

**Initializing.** Initialize with your token before calling authenticated methods. The server returns:

- `protocolVersion`, set to the MCP protocol revision this build speaks;
- `serverInfo`, with `name: "resolute"` and the build's `version`;
- `capabilities.tools.listChanged: false`;
- your `trust`, and the available `categories`.

This implementation reports its protocol version. It does not negotiate a version from the client's offer.

For example, replace the token placeholder with your generated token:

    {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"<protocol revision>","clientInfo":{"name":"editor","version":"1"},"capabilities":{},"token":"<token>"}}

**Errors.** A parse failure has a null response ID. Other errors carry the request's ID when it can be read.

| Code | Meaning |
|---|---|
| -32700 | Invalid JSON |
| -32600 | Invalid request, JSON-RPC version, or batch |
| -32601 | Unknown method |
| -32602 | Invalid or missing parameters |
| -32603 | Internal error |
| -32001 | Rate limited, or 64 external calls are already waiting across the server; retry after one answers |
| -32002 | Authentication required or invalid token |
| -32003 | Forbidden by the client's trust or policy |

### MCP methods

The table lists the accepted requests, including the standard envelope methods.

- `operator`, `monitor` and `limited` are token trust classes. They are separate from the dashboard's Read, Write and Admin levels.
- A row marked All still needs authentication, except `ping`. `initialize` performs authentication.
- A denied trust check returns -32003 naming the method and the client's trust.
- Missing required parameters return -32602. Session, mode and storage failures return -32602 for invalid requests or -32603 for internal failures.
- The project and tool restrictions described above apply in addition to this table.
- Notifications are ignored without executing their method, including `notifications/initialized`. Send a nonnull `id` for an operation you want performed.

| Method | Principal | Parameters and result |
|---|---|---|
| `initialize` | Token authentication | `token` for authenticated transports; optional `clientInfo.name` is claimed display text. Returns the initialization object above, or `authenticated: false`, `device_challenge` and `protocolVersion` when paired proof is needed. Invalid credentials return -32002; admission can refuse with its recorded reason. |
| `ping` | Unauthenticated permitted | Empty parameters; returns `{}`. Connection and rate checks still apply. |
| `roots/list` | All | Empty parameters; returns `roots`, each with file `uri` and `name`, from configured exposed roots. |
| `tools/list` | All | Empty parameters; returns `tools`, each method's `name`, `description` and `inputSchema`, filtered by trust. |
| `tools/call` | Inner method's trust | Required string `name`, a method in this table offered as a tool; optional object `arguments`, absent/null = {}. Unknown names or nonobject arguments return -32602. Success retains the inner result fields and adds text `content` and boolean `isError`. Inner RPC errors remain errors. |
| `session.start` | Operator | Required `project_path` string naming an existing canonical project directory; optional `task` string. Returns `session_id`. This is not the daemon frame: it takes no required `model` and does not honor its mode/run-limit fields. |
| `session.list` | All | Empty parameters; returns `sessions`, filtered to a limited token's projects. |
| `session.attach` | Operator | Required `session_id` string; subscribes to event frames. Returns `session_id`, `subscribed`, `role`, `method`; an existing subscription returns `already: true` instead of role/method. A session that is not running here is picked up again; over a network transport that is refused (`FORBIDDEN`) when the agent it ran as declares a mode that needs Admin, naming the agent and mode and the way that works from the machine. |
| `session.stop` | Operator | Required `session_id` string. Returns `session_id`, `stopped: true`, `closing` (`immediately`, `at_next_turn_boundary`, `withdrawn`). Unknown sessions return -32602. |
| `session.status` | All | Required `session_id` string. Returns the session status, filtered by trust and project grants. |
| `tool.list` | All | Empty parameters; returns native `tools`. Limited tokens see their named tools; this declaration list is not a session menu. |
| `tool.call` | Operator or limited | Required strings `session_id`, `tool`; optional object `arguments`, absent/null = {}. Unknown tools, invalid arguments or a session not accepting external calls return -32602. Token grants and the session pipeline can refuse; success is the pipeline's result. |
| `tool.read_resource` | All, with relay authorization | Required strings `session_id`, `server`, `uri`. Uses the connected servers and relay rule described above; a limited token also needs `resources/read`. Returns the resource pipeline result. |
| `memory.search` | Operator or limited with memory grant | Required strings `project_path`, `query`. Canonical project authorization applies; returns the memory search result. |
| `memory.summary` | Operator or limited with memory grant | Required string `project_path`. Returns the project memory index result. |
| `mode.list` | All | Empty parameters; returns `modes`, `unreadable`. |
| `mode.activate` | Operator | Required strings `session_id`, `mode`. Returns the mode switch result; incompatible, missing or unusable modes are refused. |
| `mode.deactivate` | Operator | Required strings `session_id`, `mode`. Returns the mode switch result. |
| `mode.status` | All | Required string `session_id`. Returns `session_id`, `modes`; limited project grants apply. |
| `chronicle.run` | Operator | Required string `session_id`; optional unsigned `from_seq`, `limit`. Returns the assembled chronicle, using sequence 0 and limit 10000 by default, clamped to 1–50000. |
| `chronicle.why` | Operator | Required string `session_id` and unsigned `seq`. Returns the recorded causal explanation for that event; absent, unreadable or unaccountable events are refused with the reason. |
| `chronicle.export` | Operator | Required strings `session_id`, `to` (absolute file path). Returns `path`, `bytes`, `events`, payload counts, unreadable/truncation and chain fields, `fingerprint`, recording status and `says`. Invalid or occupied destinations are refused; it writes a file and transmits nothing itself. |
| `events.subscribe` | All | Required string `session_id`. Same subscription result as `session.attach`; a nonoperator watches without interactive control. Limited project grants apply to subscription and live events. |
| `events.replay` | All | Required string `session_id`; unsigned `from_seq` = 0, `limit` = 1000, clamped to 1–10000. Returns `session_id`, `from_seq`, `events`, `truncated`, `unreadable`; project and event visibility filters apply. A missing log is -32602. |
| `scoreboard.get` | All | Required string `project_path`. Returns the project scoreboard and history-read diagnostics; limited project grants apply. |
| `scoreboard.history` | All | Required strings `project_path`, `metric`; unsigned `limit` = 50, clamped to 1–10000. Returns those identifiers, `total`, `history` and history-read diagnostics. |
| `prompt.list` | Operator or limited with prompt-library grant | Optional string `category`. Returns `categories`, `prompts`; omission lists the whole library. |
| `prompt.get` | Operator or limited with prompt-library grant | Required `id`, integer or integer string. Returns the prompt, including its `updated_at`; an invalid/missing prompt is -32602. |
| `prompt.create` | Operator | Required strings `name`, `category`, `body`. Returns string `id`. |
| `prompt.update` | Operator | Required `id` and signed integer `updated_at` from a prior read; at least one string `name` or `body`. Returns the updated prompt. Missing or stale version is -32602 and saves nothing. |
| `prompt.delete` | Operator | Required `id` and signed integer `updated_at` from a prior read. Returns string `deleted`. Missing or stale version is -32602 and deletes nothing. |

- Unknown direct methods return -32601.
- A call withheld during lockdown returns -32003, as described above.
- All request methods still meet the global and per-client rate limits.
- Outbound events and permission questions can arrive between responses. A stream-gap notification requires replay from its last delivered sequence.

### What a call goes through

An MCP tool call enters the session's tool pipeline. Applicable sandbox, shell classification, catastrophic-command, budget, hook and permission checks still run. The pipeline records `tool_call` and `tool_result` events.

External calls are made without model context:

- The model classification layer cannot settle an external call.
- Spawn cannot start a child through this path.
- The declared tool list does not guarantee that a listed tool can run in every session.

### Reading another server's resource

`tool.read_resource` takes the strings `session_id`, `server` and `uri`. A read is allowed only when all of these hold:

- The authenticated token's `--relay-source` names an MCP server already connected in that session. The peer's `clientInfo.name` is a claimed display name and does not select that source.
- The target server is also connected.
- An enabled `[[mcp_relay]]` rule from that source to the target allows `resources/read`.
- A `limited` token names `resources/read` in its tools (`mcp server token generate --trust limited --tools Read,resources/read`).

**Limits and records.**

- The read is held to the rule's depth and `result_size_limit`.
- Effective `ask-each` trust is refused, because resource relay has no permission prompt.
- An admitted attempt records an `mcp_relay` event with source, target, URI, depth, result size, duration, and either result or error.
- A successful reply has `success: true`, `server`, `uri` and `result`. An oversized result can be replaced with a stub.

### Depth and cancellation

Relayed calls carry a depth and are refused beyond the rule's limit.

- Tool relay records its depth refusals and its cancellation path.
- Resource relay can refuse before recording an event, including when its depth limit is exceeded.

Do not treat the presence of an `mcp_relay` event as proof that every refused resource request was recorded.

---

## 2. The event log

Every session writes `~/.resolute/sessions/<id>/events.jsonl`: one JSON object per line, append-only.

### Repairing an unfinished last line

The one edit ever made to the log is removing a last line that an interrupted write left unfinished.

- A writer holding the log's lock cuts that line before writing its own record.
- It keeps the cut bytes (the last MiB of them) in `events.jsonl.torn` beside the log, and the session records a write fault naming both files.
- If the bytes cannot be kept, the line is still cut and the fault says they were lost.
- A writer that could not take the lock appends after the unfinished line and cuts nothing.

### The hash chain

Beside the log, `events.chain` records links for the chained portion of the log.

- Its header is `start <n>`, where n is the number of earlier log lines outside that chain.
- Each link has the event sequence number, the SHA-256 of the serialized event line without its trailing newline, and the running hash, separated by spaces.
- Hashes are lowercase hexadecimal.

Each running hash is an HMAC-SHA256 tag under the installation's private key, `session-history.key` in the data root. The initial running hash is derived from the session's authentication record, kept beside the log in `events.auth`. Each next running hash is the tag of `resolute-session-link/1` and a newline, followed by this text, with no trailing newline:

1. the previous running hash, written as its 64 lowercase hexadecimal characters (the text, not the 32 bytes);
2. a newline, then the sequence number;
3. a newline, then the hexadecimal line hash.

`resolute sessions verify <id>` checks the log and chain. Only the installation that holds the key can check a keyed chain. A log written before `events.auth` existed uses the unkeyed form: the initial hash is SHA-256 of `start <n>`, each next hash is SHA-256 of the same text, and the log is treated as imported history.

**Locking and receipts.**

- `events.jsonl.lock` coordinates appenders when its exclusive lock is acquired.
- A lock failure does not stop the event append. The session records a write fault, and a writer without the lock leaves an unfinished last line alone.
- Before each append, the log writes a receipt, `events.pending`, beside it.
- If a stop cuts off the chain entry for the last event, resuming the session adds the missing link from that receipt and says so. Any other gap stays a mismatch.
- A write fault reports a receipt that could not be stored.

Inspect write-fault notices and verification results before relying on the chain.

### Event fields

```json
{"seq":15,"ts":"2020-01-01T00:00:00Z","session":"s_9f2c","type":"model_fallback",
 "model_id":"vendor/model-v1","license_class":"proprietary",
 "payload":{"from_model":"vendor/model-v2","to_model":"vendor/model-v1",
 "reason":"overloaded","http_status":529}}
```

Every event has `seq` (monotonic, never reused), `ts`, `session`, `type` and `payload`.

Contextual fields are present where they apply and **absent**, never null, where they do not:

- **`model_id` and `license_class`** appear only on model events (`model_request`, `model_turn`, `model_retry`, `model_fallback`, `model_change`, `model_chain_exhausted`), once a model is serving.
- **`action_class`** appears on `tool_call`, on the `tool_result` of that call, and on `perm_request`. A shell call whose class waits for the classifier's check, its model included, carries no `action_class` on its `tool_call`. The class is written once it is known, on the `tool_result` of that call and on its `perm_request`.
- **`gate`** appears on every event of a session in a mode once its gate is entered. The message that enters the gate, and the `gate_change` that message records, carry none.
- **`rebel_mode_bypass: true`** appears on `tool_call` and `tool_result` while an active Rebel profile bypasses their ordinary permission path, and is absent otherwise.

**Session ends.**

- A `session_end` whose final state is `failed` carries an `error` in its payload.
- A session killed with a nonempty supplied reason carries `reason_given` in its end event. This includes an unregistered session ended through abandonment.
- The supplied reason also passes to child sessions stopped by the cascading kill, and the daemon log records it.
- A refused kill does not promise a new end event.

**Who changed a mode.** Interactive `mode_change` payloads include `operator`: the local operator name, a paired-device identifier prefixed with `device`, or the MCP connection's label. The MCP label distinguishes token-bound identity from a claimed name. Operator-driven `gate_change` payloads can carry the same field. Earlier events can lack it.

### User messages

A `user_msg` payload carries `turn_start: true` when it opens a turn and `turn_start: false` for a note delivered during a turn.

- This is independent of `from`: an external request can open a turn, while a background answer from the same origin cannot. Earlier events can lack this field.
- A `user_msg` that opens a turn for a chat message handed to a session open in the daemon also carries `chat_ticket`, the number the daemon gave that message. The chat's answer is found by it. Earlier events lack it.

**Messages from a paired chat.**

- A message the paired owner sent from the private chat they paired carries no `from`, because it is the operator's own. It carries `via` with the platform it came through (`telegram`, `discord` or `slack`).
- Each message is checked against the pairing when it arrives.
- A message forwarded into that chat keeps `from: "elsewhere"`.
- A `via` on a message that also has a `from` does not make it the operator's.

Context management uses unmarked operator messages as boundaries and retains ambiguous external history conservatively.

### Other event payloads

- **`project_folder_accepted`** records that the operator ran `resolute session resume <id> --this-folder`. Its `project_folder` is the folder at the session's path when the command ran (`filesystem`, `dev`, `ino`), and `accepted_by` names the operator. A resume compares the folder with the last such event, or with `session_start`'s `project_folder` when there is none.
- **`platform_file_kept`** records the `path` of a file someone sent on a chat platform and the session kept. A later `Read` of that path is fenced as untrusted content, like a file a command downloaded.

### Event timestamps

An event written as it happens also carries `ts_ms`: the same instant as `ts`, in milliseconds since the epoch, and always inside the second `ts` names.

- It is part of the line the hash chain covers.
- It places an event within its second and is never read as a duration. Durations come from `latency_ms`, `duration_ms`, `waited_ms` and `ttft_ms`.
- Lines written before the field existed, and events recorded with an earlier time, carry none.

### Model requests

Each request sent to a model is recorded as a `model_request` before its reply. It carries:

- `request_id`, `model`, `provider`, `attempt` and `fallback`;
- `parameters`: stream, temperature, max tokens, top p, stop and provider extras;
- `message_count`, `input_tokens_estimate`, `tools_offered` and `snapshot`;
- `endpoint`, an opaque hash identity of the adapter and base URL the request went to. The URL itself is not recorded.

The `model_turn`, `model_retry` and `model_fallback` that follow carry the same `request_id`. A `model_turn` whose request was streamed carries `ttft_ms`, the milliseconds from sending to the first token.

**The snapshot.**

- The snapshot keeps each message, tool result, system text and the tool catalog once, as the redacted JSON stored in the session's cache under its SHA-256.
- A request lists only the parts it added after the first `keep` parts of the request at `base_seq`. Every 64th request lists all of its parts, so rebuilding one reads a bounded chain.
- Only what was sent is kept, after the session's redaction. Headers and keys are never part of a request, and an image is kept as its media type, size and digest.
- The parts leave with the session and are exported with it.
- `chronicle.event` on a `model_request` returns the request rebuilt as `request`. It is redacted again, held to the 4 MiB an event is, and names any part that is missing or no longer matches its digest.

### Event types

There are 74 event types across seventeen categories: session lifecycle, user
interaction, model, tool, permission, mode and gate, memory, context management,
skill, sub-agent and agent team, canary, file history, MCP, security, plugin and
hook, project management, and cost. `resolute log <id> --raw` gives you the file;
`resolute validate-schema <path>` checks one against the schema the binary
carries.

**Private-network approval.** `private_network_approval` is a Permission event recorded before Resolute issues a private-network lease for the call. Its required strings are:

- `call_id`;
- `source`: who approved, or `session approval` for a reused approval;
- `scope`: `call` or `session`;
- `host`: the effective destination name or literal;
- `peer`: the pinned address and port;
- `transport`: `Http`, `Https`, `Tcp` or `Ssh`.

A matching event records authorization to try the connection. The tool result reports whether the command succeeded.

**SSH host keys.** SSH host-key questions use the existing `perm_request` and `perm_grant` events.

- The request carries `classifier_layer: "ssh_host_key"`, with the host, pinned address and port, and full key fingerprint in `args_summary`.
- The grant records the decision under the same host-key question call ID.
- A trust decision saves the verified key for a fresh call.

### What you can rely on

- **Nothing is destroyed by context management.** A pruned result is still in the log at its original seq; only the model's view of it changed.
- **A large payload may spill** to a blob file. The event then has `storage: "spilled"` and `blob_hash` in its payload.
  - `storage: "inline"` usually means the content is carried in the event.
  - If there is no space to retain an oversized payload, the inline content is an unstored stub, and the original body cannot be recovered from it. This low-space fallback carries `not_stored: true`: the original content was not filed and cannot be retrieved.

---

## 3. The daemon protocol

The daemon listens on `~/.resolute/resolute.sock`. A client connects, attaches to a session, and exchanges newline-delimited JSON messages with it. This is the protocol `resolute attach` speaks, and it is the whole of what a third-party client needs: there is no second, richer interface. `resolute attach` sends `detach` for its session once its own input has ended and the session is waiting for input. A client may do the same.

### What a connection may do

The control socket does not apply the browser page's watch fence. A shell on the machine acts as its operator.
- It can issue row actions, such as kill, from another shell.
- Input and keys still require this connection to be attached to the target session, and interactive input requires the controlling role.
- `rebel.on`, `mode.set`, `mcp_reconnect`, `session.attach_file` and `deploy` to `device:<id>` from the control socket need neither attachment nor control.
- `model.set` and `answer` need this connection to be attached and to hold control, as `input` does.

A dashboard page normally must watch a session before acting on it or reading its content. The exceptions do not grant interactive control:
- End, kill, forget, pin and rename are row actions that do not require that attachment.
- `canary.act` with `stop` or `stop_job` needs the page to watch the session the canary belongs to while that session is running. A canary whose session has ended or is not running may be stopped from any page, and `seen` never needs the watch.
- Status, event replay, grants and chronicle reads can access ended sessions with terminal metadata.
- Chronicle reads and permission decisions can also follow descendants of the session the page watches, up to 64 generations.

`rebel.on`, `mode.set`, `model.set`, `mcp_reconnect`, `session.attach_file` and `deploy` to `device:<id>` need the page to hold interactive control of the session, as `input` does. Otherwise they are refused, naming the client that holds control.

Project and settings reads from a page are fenced:
- Page reads of `project.board`, `project.log`, `project.report` and `project.settings` require a listed project with an existing absolute directory. An unlisted folder is refused with a Projects-page remedy.
- The data root cannot be a project.
- `skills` takes no folder: it returns the installed skills, with `not_loaded` naming any that could not be loaded.
- An unlocked page reads settings values in full.
- A coordinator already asking a question refuses `project.ask`, so the new request cannot be mistaken for its answer. Open the coordinator, answer it, then retry.

### Who may connect

Access to the socket is limited, and the daemon checks who is connecting:
- The socket is mode `0600`, or `0640` when that is configured by `file_permissions`.
- A socket supplied by systemd keeps the unit's `SocketMode`, which is `0600` in the shipped unit.
- The daemon checks the available kernel peer credentials and refuses a UID different from its own. Run the client as the user who owns the daemon: group access to the socket is not enough to pass that UID check.
- The daemon also refuses a connection opened by a tool it is running, or by a descendant of that tool, even with the same UID. It identifies the connecting process from kernel peer credentials and process ancestry, not from an identity the client supplies. An unknown process lineage is refused too.
- A tool refusal names the owning session and is recorded in the daemon log.

Run integrations from your own shell, outside the tool process. A tool that needs configuration, secrets or another session changed must report the required change for you to make.

### The dashboard and MCP listeners

The dashboard and the optional MCP TCP listeners authenticate.
- The dashboard is enabled by default and uses a launch token. Its bind address is loopback unless changed. Set `dashboard.enabled = false` to disable it.
- Browser tokens and spare launch links are bound to the TCP peer IP that signed in.
- A printed link is exchanged at `POST /api/hello` with `launch`.
- A page opened from a printed link renews there with both `launch` (its spare) and `token` (its old page token). One atomic exchange replaces the old page and returns a fresh `token` and `launch`.
- A spare lasts while its page lives, has no printed-link expiry, and works only once with its owning token. `POST /api/bye`, token revocation and a lockdown (for pages away from home) withdraw it.
- Bound beyond loopback, the dashboard speaks HTTPS on its port, unless `dashboard.tls = "off"` and `dashboard.plain_http_on_the_network = true` are both set. A plain request there from this machine or from a permitted Tailscale, WireGuard or ZeroTier peer is served as plain HTTP; one from any other machine is redirected to the `https://` address with no token in the answer. A page token it carried in `X-Resolute-Token` is revoked, since it crossed the network in clear text, and the daemon log says so without printing it.

Browser requests also follow the manual's Host, Origin and proxy rules:
- An Origin naming an address (loopback, or numeric with no declared proxy) uses the port the listener holds.
- An Origin naming a host by name uses the same effective port as Host.
- A loopback Origin also uses the scheme the request arrived over.
- Over HTTPS, every Origin uses `https`.

See the manual's dashboard sign-in section before integrating a browser or proxy.

### Message shapes

The dashboard uses the daemon message shapes below through its authenticated browser transport. The Unix control socket uses those shapes directly. MCP uses JSON-RPC rather than these daemon frames. Start the MCP server with `resolute mcp server start`, or set `mcp_server.enabled = true` to start it whenever the daemon starts.

Message shapes are in `src/daemon/protocol.rs`, which is the normative definition.
The important ones:

### Page HTTP routes

These routes use ordinary HTTP, not WebSocket or SSE.
- POST requests need an `Origin` naming this dashboard's scheme, host and port. All requests meet the Host and proxy policy.
- The page token goes in `X-Resolute-Token`. It is bound to the sign-in's TCP peer address.

Transport refusals are separate from daemon `error` frames:
- A missing or unknown token, or a wrong address, is 401 with JSON `error`.
- An unavailable session surface is 503.
- A wrong method is 405 with `Allow`. An unknown path is 404.
- A Host the dashboard does not answer to is 403 with a JSON `error` naming the fix.
- A POST to `/api/` or an upgrade with a missing or invalid Origin returns 403 with a JSON `error` explaining the dashboard address or the named TLS-front remedy. Any other request with an invalid Origin gets an empty 403, and one with no Origin is not refused for it.
- Refused JSON has `error`. `again: true` means a retryable sign-in or pairing condition.

| Path | Method and principal | Request and response |
|---|---|---|
| `/api/hello` | POST; printed link or paired-device proof | Launch request: string `launch`; renewal also sends string `token` owning the spare. Returns `token`, `launch`. A launch request (not a renewal) may also send `sign_in_key` and `label`: a malformed key is 400 and leaves the link unspent; otherwise, outside a lockdown and once a user password exists, the page is paired with full access and the answer adds `device_id`, which then signs in by key as below. While no user password exists, no page is paired: the answer adds `pairs_with_the_password:true` instead, and the page sends the same `sign_in_key` and `label` with `password_setup` (or with `unlock`, when the password was set at the machine meanwhile), whose answer adds `device_id`. Paired legacy enrollment sends `device` and optional `sign_in_key`; subsequent key sign-in sends `device_id` to get `nonce`, `expires_in`, then `device_id`, `nonce`, `signature` and optional `sign_in_key` with the same Origin/source binding. Successful paired sign-in returns `token`, `this_device`. A spent nonce can return 403 with `again: true`; an unpaired or retired credential returns 403 with `paired: false`; transient enrollment/storage failure is 503 with retry advice. A missing launch link returns 403 naming the printed-link remedy. A printed link that was already used, lapsed after ten minutes, or was pushed out by newer links returns 403 saying which; one this daemon has no record of (printed before the daemon last started, changed when it was copied, or used or lapsed too long ago to remember) returns 403 saying that union. Each names `resolute dashboard` for a new link. An address mismatch is 401. |
| `/api/call` | POST; authenticated page at the request's level | Body is one daemon client object from the table below, not JSON-RPC. Returns `{"messages":[...]}`, including synchronous replies/errors; asynchronous frames arrive on the stream. It rechecks device admission, lockdown, page level and attachment/control. Invalid endpoint settings can be HTTP 400 before dispatch. |
| `/api/stream` | GET; authenticated page | Returns `application/x-ndjson`: daemon frames separated by newlines, with blank heartbeat lines. One stream per page: a second is 409 with an explanatory `error`. Lockdown is 403; revocation/lockdown closes an existing stream. A transport disconnect releases stream/control ownership; renew through the page's spare rather than treating the stream as a second sign-in. |
| `/api/bye` | POST; page token, including a retained disconnected page | Closes the page, releases its attachment and withdraws its spare. Returns `{"closed":true}`. |
| `/api/pair` | POST; new device admitted by Host/Origin policy | Optional strings `label`, `sign_in_key`. Returns `pairing`, `code` for approval on an already signed-in dashboard. PIN public keys are ignored. The existing bounded queue, ten-minute expiry and per-address waiting limits apply; a full queue or the per-address limit is 429 with `again: true`. A lockdown refuses away requests. |
| `/api/pair/wait` | POST; pending pairing handle | String `pairing`. Returns `approved:false`, or `approved:true`, `device_id` and, only for legacy-secret enrollment, `device`. Gone pairings are 410 (a pairing withdrawn for a nearer request says so and to ask for a new code), a busy record is 503 with retry advice, and other record failures are 500. |
| `/api/certificate` | GET; anyone the Host check admits | No token. Returns `fingerprint`, the SHA-256 of the certificate this listener serves as colon-separated uppercase hex, or `null` when it serves plain HTTP, and `algorithm` `"SHA-256"`. The pairing page and Settings, Access show it beside the instruction to compare the browser's own certificate details with what `resolute dashboard` or `resolute doctor` prints on the machine itself; this route's answer proves nothing by itself, since whatever answers in the machine's place can relay it unchanged. |
| `/api/file` | GET; unlocked page at Read | Query strings `session` and `offer`, each exactly once. Sends the file the session offered as an attachment (`Content-Disposition`, its media type, `no-store`), within the request deadline; an unknown offer, a missing field or an invalid session name is 400 with JSON `error`. Lockdown is 403. |
| `/api/upload` | POST; unlocked page at Write | Query strings `session` and `name`, each exactly once; the body is the file. At most 32 MiB per upload (the session's attachment ceiling); an incomplete body, an unusable name or a full session is 400 with JSON `error` and nothing written. Returns the kept file's record. Lockdown is 403. |
| `/api/devices` | POST; provisional or unlocked browser | Object with string `action`. Provisional tokens may only inspect password status, select the initial password or unlock. Other actions require the user password to have been verified for this page. Success is an action object. A failed `password_setup` or `unlock` returns 403 with password status and `message`; a failed `password_change` or `lift`, and an invalid action, return 400 with `error`. |

Device actions use strings unless noted. A hello token is provisional: calls, streams and device management require password unlock.
- The hello reply and `password_status` carry `password_set`, `password_required`, `locked_seconds`, `password_shortest` (the fewest characters a user password may have), and, for an unlocked page or a page on the machine itself, `reset_command` (the `sudo` command that runs `resolute setup credentials`).
- A failed `password_setup` or `unlock` returns 403 with `message` plus those status fields. A wrong password on `password_change` or `lift` returns 400 with `error`.
- A refused `password_setup` also carries `refused`:
  - `password_already_set`: unlock, or reset a forgotten password on Linux.
  - `browser_already_paired`, with this browser's `device_id`: no password exists yet, but a paired browser may not choose it. Remove the browser with `resolute devices revoke <id>` (no sudo needed), then open a fresh `resolute dashboard` link in a browser that is not paired.
- Three wrong entries from one paired device, or from the pages of one launch link, hold that one for 1800 seconds. `locked_seconds` is the longer of that page's own hold and the hold on every page.
- Ten wrong entries counted across every place within 1800 seconds hold every page.
- Only the Linux reset command clears a hold early.
- Approved devices have full access after unlock. Legacy level fields are inert compatibility data.
- Device PIN keys are not accepted. The refusal explains password unlock and device removal.

| Device action | Fields and successful result |
|---|---|
| `password_status` | No extra fields; returns password status, even for a provisional token. |
| `password_setup` | `password`, optional `sign_in_key` and `label`; first launch page only, while no verifier exists; returns `unlocked:true`, and `device_id` when the page was paired in this step. |
| `unlock` | `password`, and for a launch page that is not paired yet optional `sign_in_key` and `label`; approved browser or launch page; returns `unlocked:true`, and `device_id` when the page was paired in this step. |
| `password_change` | `password`, `new_password`; checks current password and rewraps every registered backup folder key; returns `changed:true`. |
| `list` | Approved devices in `paired`, waiting pairings in `waiting` (each with `code`, `label`, `from` and `expires_in`), `this_page`, `user_password`, `locked_down`, `home_device` and `notice`. |
| `approve` | `code`; returns `paired` label. No level or password beyond sign-in. No code is approved while no user password exists, here or with `resolute devices approve`. |
| `revoke` | `id`; returns `revoked` label. |
| `home` | `id`; returns `home_device` label. |
| `level`, `enroll`, `clear` | Not supported; the operator can remove a device in Settings > Devices. |
| `lockdown` | No extra fields; returns `locked_down:true` and withdraws affected spares. |
| `lift` | `password`; during a lockdown, answered only for a page at home that was not used away from home during it; returns `locked_down:false`. |

`needs_user_password:true` on a `perm.request` frame means any answer but denial needs the user password in the `typed` field of `perm.decide`.
- The dashboard's field for it asks the browser not to fill a saved password (`autocomplete="new-password"`). A browser may still offer one, so the password is typed for the action shown.
- `confirm:true` without that flag keeps the type-back phrase.
- The daemon checks the password and the broker requires verified approval. A type-back phrase or a connector's bare approval cannot authorize it.
- The page shows `whole`, the exact command.
- High-security home-device approval is ordinary Allow/Deny and never uses a device PIN.

GET and HEAD serve `/`, `/index.html`, `/assets/index.js`, `/assets/index.css`, `/assets/cinzel-700-latin.woff2`, `/OFL.txt` and `/LICENSE-react.txt` without a page token, subject to Host/Origin policy. HEAD omits the body. Asset access grants no daemon authority.

### Device-key HTTP messages

The same listener routes `/device/` separately from page tokens.
- Requests use an owner-issued device key in `Authorization: Device <key>`, contract `resolute-device/1`, and the key's allowed agents and project.
- They require a direct loopback interface or a permitted Tailscale, WireGuard or ZeroTier interface, whether or not the listener speaks TLS. Proxies are refused.
- During lockdown they work only from home.
- Bodies are JSON objects of at most 8192 bytes.
- Refusals use JSON `code` and `message`. They name a bad, unknown or revoked key, an unsupported contract, invalid fields, a disallowed agent or transport, oversized input, rate or queue limits, or unavailable records.

| Path | Request and reply |
|---|---|
| `/device/v1/hello` | POST with string `contract`; returns `contract`, `daemon_version`, `agents`, `limits` (wake rate, detail/body limits, queue scope/size/expiry). |
| `/device/v1/wake` | POST with strings `contract`, `id` (1–64 characters), `agent`, `event` (up to 64 ASCII letters/digits/underscore/hyphen), `at` (RFC3339 within five minutes); optional string `detail` up to 4096 bytes. Returns 202 with `status` (`accepted` or `queued`) and `wake_id`; duplicate IDs within a day return the original reply plus `duplicate:true`. A key can have only one held wake; the rate is 30 wakes/minute/key and queue ceiling 64/agent. |
| `/device/v1/status` | POST with strings `contract`, `wake_id`; returns `status` and, when present, `session_id`, `answer`, `reason`. Only that key's wake can be read. |
| `/device/v1/events` | GET with query `contract`, `after` (default 0), each at most once; use the returned cursor, with `replay:` also accepted before its digits. Uses the same device key. Returns `events`, `cursor`, optional `warnings`/`skipped_events`, and `gap` with `from_cursor` when more events remain; the long poll lasts at most two seconds. |

### Wire rules

#### Framing and errors

Each control-socket message is one JSON object followed by a newline. `type` is a required string. This protocol has no JSON-RPC envelope, request ID or negotiated version handshake.
- Send `{"type":"version"}` to read the daemon's build version.
- An unknown request or response type reports a version mismatch and tells you to restart the daemon, so both ends use the same build.
- Blank lines are ignored.
- A line that is not valid UTF-8 closes the connection without a reply.
- Malformed JSON, nonobjects, missing required strings, invalid enum values and invalid hex produce an `error`. The connection can continue after these errors.
- An overlong message produces an error and closes the connection. The socket's bounded-line limit is 1048576 bytes, and its reader allows a terminating newline after that payload bound.

Unknown fields do not become arguments.
- Nonempty, nonnull fields the parser does not read are named in `ignored_fields` in the reply's `data`, when a reply is sent. Scalar reply data is then wrapped as `value` alongside `ignored_fields`.
- Ignored nulls, empty strings and empty arrays are not listed.
- A successful request that sends no reply gets no such acknowledgment.

#### Field values

- Required text must be a JSON string. An empty string passes parsing, but that does not make it operationally valid.
- Optional text fields ignore nonstring values unless a stricter rule is listed.
- Boolean flags accept only booleans. Absence and null use the listed default.
- String arrays keep string elements and ignore other elements.
- For attach and resize, `cols` defaults to 80 and `rows` to 24. Positive unsigned dimensions are capped at 1000. Missing, invalid, negative and zero dimensions use the default.
- Hex fields encode bytes as pairs of hexadecimal digits, without a prefix.
- Start's `max_turns` and `timeout_sec` accept whole numbers from 0 to 4294967295. Absence and null mean unset.
- Start's mode, skills, agent and filesystem-read patterns are top-level fields, not an `asked` object.
- `setting.set` and `secret.set` require string `value`. Send an empty string to clear the setting.

#### Permission answers

Permission answers are trimmed and read without case sensitivity. Replies spell them `once`, `deny`, `session`, `folder` and `always`.
- `once`, `y` or `yes` approves the one call.
- `deny`, `n` or `no` denies it.
- `session` or `s` keeps a grant for the one file the question named: the `grant_scope` its `perm.request` carried. A client that sends only `session` keeps the one file.
- `folder` or `f` keeps the wider `folder_scope` the request carried, the folder that file is in. A request whose `folder_scope` is empty or absent takes `folder` as `session`.
- `always` or `p` keeps a standing grant for the folder the question named. It is saved in the user configuration, so later sessions inherit it. It is accepted only for a question whose scope is a named folder and that is not a confirm-only command.
- `session`, `folder` and `always` all need Admin, as a grant for the session does.

`typed` carries a requested confirmation phrase. `reason` carries your explanation; it does not set the identity of the deciding connection.

### Client messages

A control-socket connection acts as the local operator. The page levels below apply to browser calls. An unlocked page and every approved device act at Admin, so today these levels never refuse a dashboard page; they are the contract each call is checked against.
- Every row also requires its wire `type`.
- Fields not marked required are optional.
- Bounds and parsing rules are given under Wire rules above.
- Invalid optional unsigned values in event replay and chronicle are treated as absent.

A page-level refusal uses an `error` frame with `message`. These refusals point to the manual and an owner remedy, and the HTTP call can still be 200 with that frame inside `messages`.
- The refusal tells the operator to unlock an approved dashboard with the user password. Where a command on the machine can do the same, it names that command.

Other refusals also use `error`:
- Parsing failures: a missing string says the field is required, a wrong type says it is sent as text, and an unknown message type names the daemon version and the restart remedy.
- A watch or control refusal names the required attachment or the client holding control.
- An unknown session or an operational failure returns its reason, rather than a success reply.

Rows marked Context need a level that depends on the request:
- `perm.decide` needs Read for deny, Write for once and Admin for a standing grant. A once approval of a catastrophic command, syscall-filter waiver or calendar deletion also needs Admin.
- `mode.set` needs Write, unless that direction loosens its mode policy (including activating Rebel), which needs Admin.
- `setting.set`, `setting.set_list` and `project.setting.set` need Write for declared work, display, context, memory, skill, reporting and scan settings and for selected retry and notice settings, and Admin otherwise. Schema and project-layer validation still apply.
- `deploy` needs Write for `device:<id>`, and Admin otherwise.
- `mcp` needs Read for status and clients, and Admin for start, stop and reload_tokens.
- `store` needs Read for listed read actions, Admin for deletion and automation writes, and Write otherwise.
- `provider.reach` needs Write for a blank or configured address, and Admin otherwise.

Other level rules:
- A Read page attaching a session that is not running needs Write to restart it.
- A page cannot use `dashboard` to mint a launch link.
- `agent.wake` belongs only to the control socket.

| Wire type | Page level | Payload |
|---|---|---|
| `session.start` | Write | Required strings: `project_path`, `model` (`""` starts on the configured model, or the agent's own). Optional boolean `detach` = false. Optional boolean `terminal` = false, read from clients on the control socket: true asks for terminal rendering and the `terminal.preamble` frame; such a client that leaves it out gets plain output, and any value that is not a boolean is refused. Pages and paired devices do not send it. Optional strings: `task`, `resume`, `mode`, `agent`. String arrays `yes_fs_read`, `skills` = []. Optional bounded integers: `max_turns`, `timeout_sec`. Needs Write; Admin from a page or device when `mode` names a mode that needs Admin to turn on (or no installed mode), when `mode` is absent and the agent it starts as (`agent`, or the agent the `resume` session ran as) declares such a mode in its manifest, or when `yes_fs_read` is not empty. |
| `session.attach` | Read | Required string `session_id`. `view`: `rendered` (default) or `events`. Optional dimensions `cols`, `rows`. Optional boolean `terminal`, as for `session.start`. A session that is not running here is started again, which needs Write from a page or device, and Admin when the agent it ran as declares in its manifest a mode that needs Admin to turn on, the same as `session.start` with `resume`. |
| `input` | Write | Required strings `session_id`, `text`; optional unique `input_id` (1–128 bytes, no control characters or reserved `daemon:` prefix). A trusted refusal echoes this ID; clients remove only a queued copy with that ID. |
| `answer` | Write | Required strings `session_id`, `text`; boolean `secret` = false; optional whole number `question`, the number status gave the question this answer was typed for. Answers the question the session is asking (an AskUser question, an MCP server's question, a slash command's chooser or type-back); this connection must be attached to the session, and the answer is refused when no question is open, when it names a question that is no longer the open one (the session has asked another since), or when `secret` is true and the question does not ask for a secret. An answer naming no question is taken as before. |
| `keys` | Write | Required strings `session_id`, `bytes` (hex); boolean `typed` = false, true when the bytes were typed at a keyboard and relayed, so a question drawn a moment before they arrived does not take them as its answer. |
| `resize` | Read | Required string `session_id`; optional dimensions `cols`, `rows`. Ignored, with no error, from a client that does not hold interactive control. |
| `perm.decide` | Context | Required strings `session_id`, `call_id`, `answer`; optional strings `typed`, `reason`. For a destructive question (`confirm:true`), non-denial requires the user password in `typed`; the daemon verifies it and permits only one-call approval. The old typed phrase and device PIN signatures are not accepted. High-security home-device questions use ordinary Allow/Deny with no password. |
| `rebel.on` | Admin | Required strings `session_id`, `typed`. Requires the page to watch and control the live session; the local control socket acts as its operator. `typed` must be `REBEL` (surrounding whitespace accepted). Returns `confirmation` without a duplicate chat notice. The session thread applies activation even during a permission wait; ordinary pending calls proceed under `rebel_profile`, while destructive password confirmations remain pending. Ended sessions refuse. |
| `detach` | Read | Required string `session_id`. Detaching another client, the one that holds control, needs Write; a page at Read may detach only itself. |
| `turn.stop` | Write | Required string `session_id`. From the client in control of a session it is watching, stops the running turn as Ctrl-C does in the terminal that started it: open questions are withdrawn and the turn's tools are stopped. The session stays open and waits for the next message. |
| `control.take` | Write | Required string `session_id`. From a client watching the session, takes control from the client that holds it, which goes on watching and is told so. |
| `end` | Write | Required string `session_id`. |
| `kill` | Write | Required string `session_id`; boolean `force` = false; optional string `reason`. |
| `grant.revoke` | Write | Required string `session_id`; `grant_id` is an unsigned integer or a string. |
| `mcp_reconnect` | Write | Required strings `session_id`, `server`. |
| `list` | Read | Boolean `all` = false. With `all`, a session known only from its log is listed with `session_id`, `state`, `state_said`, `project`, `model`, `fell_back_to`, `turns`, `started`, `last_activity` and `not_whole`. |
| `latest` | Read | Required string `project_path`. |
| `status` | Read | Required string `session_id`. |
| `version` | Read | No payload fields. |
| `daemon.status` | Read | No payload fields. |
| `agent_sessions` | Read | Required string `agent`. |
| `agent.wake` | Admin | Required strings `project_path`, `agent`, `source`; JSON `args`. Runs an installed agent's wake in the daemon; accepted on the control socket only. `source` is `external` (`producer`, `about`), `file` (`skill`, `path`), `message` (`from`, `priority`), `hook` (`hook`, `event`), `cron` (`expression`), `platform` (`platform`, `chat_id`, `text`, `resume`), `task` (`index`, `task_id`) or `waiting`, with the `args` keys named. |
| `dashboard` | Read | No payload fields. |
| `modes` | Read | String `session_id` = ""; empty lists installed modes without session activation. |
| `plugins` | Read | No payload fields. |
| `skills` | Read | No payload fields. |
| `waiting` | Read | No payload fields. Asked by a window as it opens. |
| `canaries` | Read | No payload fields. |
| `canary.act` | Write | Required strings `canary_id` and `action`. `seen` needs string `through`, the `at` of the newest alert the owner was shown: alerts up to it stop waiting, and a later one still waits. The mark never moves back. `stop` stops that canary by its id and tells its session; a canary that is not watching is refused. `stop_job` stops the background job an active canary watches, on behalf of the session it belongs to. Needs Write. |
| `projects` | Read | No payload fields. |
| `project.board` | Read | Required string `project_path`, the absolute path of the project's folder. |
| `project.add` | Write | Required strings `project_path`, `title`. Optional string `parent`: a goal's card id; without it the card is a goal. String `detail` = "". `checks` = []: each a string or an object with string `text` and boolean `person` = false; a card under a goal needs at least one and a goal takes none. String array `blocks` = []: the cards this one holds up. |
| `project.assign` | Write | Required strings `project_path`, `card`. Optional object `owner` with strings `kind` (`agent` or `person`) and `name`; absent or null takes the card back. Optional string `session_id`, the session doing the card. |
| `project.check` | Write | Required strings `project_path`, `card`; required unsigned integer `index` (from 0); boolean `passed` = true; string `proof` = "". A check marked `person` is passed only from the operator's side. |
| `project.note` | Write | Required strings `project_path`, `text`. Optional string `card`. String `kind` = `note`: `note`, `ask`, `ruling`, `handoff` or `drop`. String array `options` = [] and optional string `to`, for an `ask` only. Optional unsigned integer `answers`: the `seq` of the open `ask` or `ruling` this answers. |
| `project.report` | Read | Required string `project_path`; exactly one of string `card` or unsigned integer `shift` (0 is the newest). |
| `project.log` | Read | Required string `project_path`. Optional unsigned integers `before` (a `seq`: records older than it) and `limit` = 200, from 1 to 1000. |
| `project.ask` | Write | Required strings `project_path`, `text`: what you want done, for the project's coordinator. |
| `project.settings` | Read | Required string `project_path`. |
| `project.setting.set` | Context | Required strings `project_path`, `key`, `value`; send an empty `value` to clear the key from the project's settings. |
| `project.create` | Write | String `name`, a plain folder name, required unless `path` is sent; string `path`, an existing folder to make a project where it lies; string `template` = `none`: `none`, `code`, `research` or `writing`. At the folder of a removed project it brings back that project's id and private memory, which takes Admin: under Write it is refused. At the folder of a closed project it is refused and names `project.reopen`. |
| `project.coordinator` | Write | Required strings `project_path` and `session_id`: a session running in that folder, made the project's coordinator. |
| `project.close` | Write | Required string `project_path`. |
| `project.reopen` | Write | Required string `project_path`, a closed project. |
| `project.remove` | Write | Required string `project_path`. |
| `project.delete.plan` | Read | Required string `project_path`. |
| `project.delete` | Admin | Required strings `project_path`, `name`, the folder's name typed by the person deleting it, and `plan`, as `project.delete.plan` gave it. |
| `project.move` | Admin | A page only: the control socket refuses it, changing nothing. Required strings `project_path`, the folder Resolute holds for the project (a page sends `project_id` and the daemon fills it in), `to`, the folder's new full path, and `password`, the user password. |
| `project.copy.new` | Write | Required strings `path`, a folder the `projects` reply lists under `copies`, and `name`, the new project's name. |
| `project.accept` | Admin | A page only: the control socket refuses it, changing nothing, as it does `project.move`. Required strings `project_id`, `project_path` and `identity`, as the `projects` reply lists them under `needs_the_operator` (`id`, `path`, `identity`), and `password`, the user password. |
| `directory.check` | Write | Required string `path`. |
| `providers` | Read | No payload fields. |
| `models` | Read | No payload fields. |
| `model.catalog` | Admin | String `provider` = `openrouter`, a provider key. Needs Admin, as `model.add` does. Reads that provider's model list at the address and with the key `model.add` would use for it. |
| `model.add` | Admin | Required string `id`, the provider's model id. String `provider` = `openrouter`, a provider key as `resolute models add --backend` takes it; optional string `name`; optional whole number `window`, the context window in tokens. Needs Admin. Adds the model as `resolute models add` does; an id with spaces or control characters, or starting with `-`, is refused, as is one the command refuses. Any other field, such as `config_key` or `license_class`, is refused and nothing is added. |
| `model.set` | Write | Required strings `session_id`, `model`, an exact model id. Needs Write, as typing `/model` does, and the page must hold interactive control of the session, as typed `input` must. An id with whitespace or a control character is refused before anything else. The switch is sent as the page's own typed line, so it is checked again at the page's level when the session reads it: a device lowered below Write while a turn runs does not switch the model when the turn ends. |
| `agents` | Read | No payload fields. |
| `chat.answering` | Admin | Boolean `on` = false. Turns on or off whether the install's own agent answers chat (its index row reads paused while off), the same switch as `resolute agent pause <name>` and `resolute agent resume <name>` with the name own. It takes effect at once, without a daemon restart. |
| `agent.shared_memory` | Admin | Required string `agent`, an installed agent's name; boolean `reads` = false. Turns on or off whether that agent reads the operator's shared memory (`user` and `feedback`), the same setting as `resolute agent access grant\|revoke <name> --shared-memory`. |
| `session.forget` | Admin | Required string `session_id`. |
| `session.pin` | Write | Required string `session_id`; boolean `pinned` = false. |
| `session.rename` | Write | Required string `session_id`; string `label` = "". |
| `session.attach_file` | Write | String `session_id` = ""; required strings `name`, `bytes` (hex). |
| `settings` | Read | String array `keys` = []. |
| `setting.set` | Context | Required strings `key`, `value`. |
| `setting.set_list` | Context | Required string `key` (`platforms.allowed_chat_ids` or `platforms.allowed_user_ids`) and `values`, an array of strings; an empty array clears the list. |
| `secret.set` | Admin | Required strings `key`, `value`. |
| `platform.pair` | Admin | Required string `platform`: `telegram`, `discord` or `slack`; optional boolean `add_another` defaults false. Creates a ten-minute, single-use private-chat pairing credential; never a chat tool. Successful pairing replaces that platform's previous owners and the chat IDs pairing added, unless `add_another` is true. The operator follows the Telegram link or copies the Discord/Slack line into the bot DM to prove their chat. Refused in lockdown. |
| `platform.pair.status` | Admin | Required string `platform`: `telegram`, `discord` or `slack`. Lists the current paired accounts and whether a pairing code is pending. |
| `platform.unpair` | Admin | Required string `platform`; optional string `conversation` selects one paired account. Omit it or send null to unpair every account of that platform. Cancels that platform's pending code and removes only chat IDs pairing added. Optional boolean `reset`, only with no `conversation` and only when the record cannot be decoded: it sets the damaged record aside and removes that platform's private chats from `platforms.allowed_chat_ids`, since pairing may have added any of them; group chats stay. Without `reset`, a damaged record is refused and nothing is removed. |
| `deploy.targets` | Read | No payload fields. |
| `deploy` | Context | Required strings `session_id`, `platform`; string `destination` = "". |
| `automation.test` | Admin | Required signed 64-bit integer `id`. |
| `backup.status` | Admin | No payload fields. Admin only. |
| `backup.now` | Admin | No payload fields. Admin only; invokes the same checks as scheduled backups. |
| `backup.configure` | Admin | Every field is required: boolean `enabled`; strings `time` (HH:MM UTC), `folder` (absolute path), `password` (user password); string array `days`, every element a string ([] schedules nothing, ["every"] every day, or mon through sun); unsigned integers `keep` (at least 1), `max_size` (bytes, 0 unlimited). Admin only. Validates all values and requires the password before enabling. |
| `update.status` | Read | No payload fields. |
| `update.install` | Admin | No payload fields. |
| `provider.reach` | Context | Required string `provider`; strings `base_url`, `api_key` = "". Needs write for a blank `base_url` or one already configured, and admin for any other address. |
| `provider.save` | Admin | Required string `provider`, a key from `providers` or a new name, which adds a provider of your own under a key made from it; strings `base_url`, `api_key` = ""; boolean `create` defaults to false only when absent; when present it must be true or false, and null is refused without saving a provider. True asks only for a new provider of your own under a key made from `provider`, and is refused when that name is already on the list. With no `api_key`, saving an address other than the one the provider's kept key was given for is refused and nothing is saved, so that key is never sent to the new address; send the key the new address takes. |
| `session.grants` | Read | Required string `session_id`. |
| `session.events` | Read | Required string `session_id`; optional unsigned integer `from_seq`, default 0 in the handler. |
| `chronicle.steps` | Read | Required string `session_id`; optional unsigned integers `from_seq`, `limit`; optional boolean `gaps` (when true the reply also names the sequence gaps in the whole log, which costs a read of the log); the handler defaults to sequence 0 and 2000 events, and clamps the limit to 1–10000. |
| `chronicle.event` | Read | Required string `session_id` and unsigned integer `seq`. |
| `mode.set` | Context | Required strings `session_id`, `mode`; boolean `activate` = true. |
| `mcp` | Context | Required string `action`: `start`, `stop`, `status`, `clients`, or `reload_tokens`. |
| `mcp.network` | Admin | Administrator only. Required string `action`: `list`, `connections`, `disconnect`, `release`, `revoke`, `approve`, `pair_key`, `unpair_key`, `unblock`, `enable`, `disable`, `plain_warning`, `plain_confirm`, `plain_disable`, `add_interface`, `remove_interface`, `add_range`, or `remove_range`. Optional string `value`, empty by default. Approve/pair_key take a token ID, space, and exact IP/public-key hex; plain_confirm takes the fresh warning nonce; token actions take an ID; unblock takes an address or IPv6 /64; trusted-network actions take a name or private CIDR. Plain access needs the owner warning and one-use confirmation; a scalar write cannot grant consent. |
| `store` | Context | Required strings `store`, `action`; optional object `args` = {}; nonobjects use {}. |


### Server messages

Every frame has a string `type`, spelled as below. The table lists the fields each frame emits, and says where a field is nullable. A client must handle notifications and session frames interleaved with replies.

| Wire type | Payload |
|---|---|
| `attached` | Strings `session_id`, `role`, `state`. Role is `interactive` or `read_only`. Sent again, with the new role, when control moves to or away from this client: free control goes to the attached client at the highest level that can type, and a client below Write is always `read_only`. |
| `event` | String `session_id`; JSON `event`. |
| `output` | String `session_id`; string `bytes` encoded as hex. On attach, the first `output` frame replays at most the last 256 KiB, cut at a line boundary, preceded by a notice line when older output was dropped. |
| `terminal.preamble` | String `session_id`; string `bytes` encoded as hex. Current bracketed-paste, input-field and status setup for a newly attaching rendered terminal client that did not see the live header. Render as terminal setup, not replayed transcript. Not sent to event-view or nonterminal clients. |
| `closed` | Strings `session_id`, `state`, `reason`. |
| `perm.request` | Strings `session_id`, `call_id`, `tool`, `summary`, `whole`, `classification`, `sandbox`, `grant_scope` (what a `session` answer keeps: for a question about one file, that file), `folder_scope` (what a `folder` answer keeps, the folder that file is in; empty when the question offers no folder), `kind`, `heading` (the question's title, such as `PERMISSION REQUIRED (3 reads batched)`); string arrays `facts`, `details`; boolean `confirm`. |
| `perm.resolved` | Strings `session_id`, `call_id`, `answer`, `settled_by`; answer is `once`, `deny`, `session`, `folder` or `always`. `settled_by` names who answered, or reads `Resolute: <reason>` when the question was withdrawn, which is reported as `deny`. |
| `reminder` | Signed integers `event_id`, `fires_at`, `starts_at`; strings `title`, `location`; nullable signed integer `snooze_lead`. Times are Unix seconds. |
| `state` | Strings `session_id`, `state`. |
| `session.changed` | String `session_id`. |
| `sessions.changed` | No payload fields. |
| `store.changed` | String `store`. |
| `daemon.restart` | `state` (`scheduled`, `waiting`, `restarting`), optional Unix-seconds `at`, array `waiting_for` containing `session` and optional `agent`, and optional `why`. Restart waits for turns, readable session logs and backup completion. |
| `settings.changed` | String array `keys`; string `revision`, which names the state of `config.toml` the change left. The reply to the write that caused it carries the same `revision`, so the page that made the write can tell its own change from one made elsewhere. Both leave `revision` out when another settings change is still being announced. |
| `project.changed` | String `project_path`. Sent to every dashboard page after an action is added to that project's log, and when its coordinator's state or last turn changes. |
| `device.seen` | Strings `device`, `label`, `network`. Sent to every page but the device's own when a paired device signs in from a network it was not seen on before (`home`, `this machine`, or the /24 or /64 it came from); the record holds `new network <network>`. |
| `backup.notice` | Object `status`, containing the backup status after a scheduled attempt, including a low-space notice. Sent to connected pages. |
| `update.available` | Strings `version`, `current`. Sent to every page once per version when `[update] mode` is prompted and the daily check finds a newer release; the page asks whether to install it, and `update.install` does. |
| `reply` | JSON `data`, whose shape depends on the request. |
| `error` | String `message`, processed by the daemon redactor, and an optional string `reason`, a short machine word naming the kind of refusal, omitted when there is none. A client decides on `reason`, never on the words of `message`, and a client that knows no `reason` reads `message` as before. The one reason sent is `refused_connection`: the daemon refused this connection because of the process that opened it. |
| `notice` | String `message`. It is sent either to the clients attached to one session, about that session, or to every page, about the daemon itself: the configuration stopped or started reading again, the schedule could not be read, and the like. A notice about one session carries `session_id` and a page draws it in that session's conversation; one without `session_id` is about the daemon, and a page shows it in its notice banner. |
| `text.delta` | `session_id`, String `text`, Boolean `reset`. The words of the model's answer as the session's terminal shows them while they stream, after the same redaction, sent to the session's event clients. A page draws them as one provisional answer; `reset` true withdraws what was sent, and the recorded `model_turn` replaces it. It is not kept in the session log. |
| `said` | Strings `session_id`, `text`; boolean `answer_is_secret`. Optional `kind`; `input_not_sent` carries the refused message's `input_id`. Other kinds and ordinary text omit `input_id`. Text is processed by the daemon redactor. |

Server frames must carry every field the current writer emits:
- Permission questions require `whole`, `facts`, `details`, `kind`, `heading` and `confirm`.
- `said` requires `answer_is_secret`.
- Reminder frames require `location`.
- Event and reply payloads must be present.

A malformed frame is refused. Restart the client and the daemon so both use the same build.

### Successful operation results

The fields below are inside a reply's `data` unless a row names another frame. Inventory and store results depend on the selected feature or action, so `data` is not one fixed schema. A failure generally sends an `error` with a message. Some replies instead report an unavailable or refused outcome in their data, as listed below.

| Request | Result or frames |
|---|---|
| `session.start` | `session_id`, boolean `detached`, and, for a start waiting for a slot, `queued_behind` and `admission_notice`. Nondetached starts also send `attached`; detached starts do not. A `task` the session cannot take (its agent has an update held) is an `error`, and the session the start made is ended, not left waiting with no task; a resumed session is left as it was, waiting for input. |
| `session.attach` | Sends `attached` with role and state, then view-specific session frames. No generic success reply. |
| `input, keys, resize` | No generic success reply. Session frames carry later progress. |
| `answer` | No generic success reply; the answer is passed to the session, whose frames carry what follows. A refused answer sends `error`. |
| `perm.decide` | `call_id` and `decided`, the answer as sent, spelled as under Wire rules. The answer applied can be narrower: `folder` on a question with no folder scope is kept for the session, and a `session` or `folder` answer to a question that asks every time is taken for this call only. A refused decision sends `error`. |
| `detach` | Sends `closed`, not a generic reply. The session can continue. From the control-socket connection attached to a session that has just ended, it sends that session's `closed` with its final state, not an error. |
| `turn.stop` | `stopped` (session ID). Every other client watching the session is sent a `notice`. A session not working on a turn sends `error`. |
| `control.take` | `in_control` (session ID). The client in control before is sent `attached` with role `read_only` and a `notice`; this client is sent `attached` with role `interactive`. A terminal that lost control takes it back with Enter, and a terminal that attaches while a page holds control is offered the same. |
| `end` | `ended` (session ID), `closing` (`immediately`, `at_next_turn_boundary`, or `withdrawn` for a session still waiting for a place). |
| `kill` | `killed` (session ID); abandoning an unregistered session also returns `abandoned_from`. |
| `grant.revoke` | `revoked` (grant ID normalized to a string). |
| `list` | `sessions`, `unreadable`, `marks_unread`. Each session carries `first_words`: the first six words of its first message, at most 48 characters plus an ellipsis when shortened, redacted, or null when it has none; `first_words_via`, the chat platform (`Telegram`, `Discord` or `Slack`) when the first message came through one, including the operator writing through a paired platform, else null; and `first_words_from`, where those words came from when they are not the operator's (`agent`, `hook`, `resolute`, `elsewhere`), else null; the page names a session by its `label`, else by these. |
| `latest` | Nullable `session_id`. |
| `version` | String `version`, and `source`: the license and where this program's complete source is published. |
| `daemon.status` | The daemon status object, including `config_path`, the configuration file the daemon reads (a `run` whose file differs is refused), `held_out`, a list of sentences: each session log this binary cannot read, and each store the daemon holds out, until that store opens again, and `tool_cgroups`, what the daemon's own cgroup lets it hold its tools to: `{"enforced": "full"}`, `{"enforced": "partial", "missing": [...]}` naming the controllers among `cpu`, `memory` and `pids` that are not delegated, or `{"enforced": "none", "why": "..."}`. |
| `agent_sessions` | Integer `open` count. |
| `agent.wake` | An object whose `kind` is `worked`, `unworked`, `woke`, `over_budget`, `not_armed`, `refused` or `no_manifest`, with that outcome's fields, or `null` for a `waiting` wake with nothing queued. A `platform` wake answers with kind `reply` (`session`, `text`, `fresh`) or `silent` (`session`, `reason`, `fresh`), or with `not_armed`, `refused` or `no_manifest`. An agent that refuses the wake is a reply of kind `refused`; an `error` is sent only when the daemon cannot run the request. |
| `dashboard` | `url`, `bind`, `port`, `how`, `home` (the home-network address it also listens on, or null), `home_unfound` (why `dashboard.bind = "home"` found none, or null), `fingerprint` (the SHA-256 of the certificate it serves, or null over plain HTTP) and `reissued` (null, or why a new certificate was made); an inactive dashboard returns an error. |
| `status` | The registered session row and permission, readout, usage, and gate fields described below. A detached session the daemon no longer holds answers with the row saved for it, `worker_running: false` (the mark of such a row), and `not_whole`, null unless its log could not be read whole, when it says what was not read; a session that is neither returns an error, except to a control-socket connection attached to it, which gets `worker_running: false` with the final `state`, or `not_running` saying why. |
| `mcp_reconnect` | The session MCP reconnect result; the handler waits up to 60 seconds. |
| `store` | The selected store/action result. Successful write actions also broadcast `store.changed`. |
| `modes` | `installed`, `active`, `unreadable`. Each installed mode carries `name`, `summary`, `version`, `activate_level` and `deactivate_level`; the two levels name the device level the server requires for that direction. |
| `mode.set` | The mode switch result. With `mode: "rebel"` and `activate: false`, waits up to five seconds for the off to apply before the session's next tool call. A successful off reports `changed: true`, including when the active indicator is `Rebel`. A timeout sends an error; the off stays queued while the session waits on its model or a tool already running, and the session log records the mode change when it lands. The reply carries `session_id`, `mode`, boolean `changed` (false when the session already had the mode in that state) and `modes`, the session's active modes. Any other switch waits up to ten seconds for the session to take it, then sends an error. |
| `session.grants` | `session_id`; `grants`, each with `id` (a whole number), `tool`, `scope` and `granted_at`; `unreadable_lines`. `grant.revoke` takes that `id` as sent, a number or its digits as a string. |
| `session.events` | `events`, `older`, `unreadable`; at most 400 events. |
| `chronicle.steps` | `session_id`, `steps`, `gaps`, `unreadable_lines`, `chain`, and `next_seq` when the window was cut short. `gaps` is empty unless the request sends `gaps: true`; then each entry names missing sequence numbers with `after_seq`, `before_seq` and `missing`. Each step has `seq` (its first event), `seqs` (every event folded into it: a tool call with its result, a question with its answer), `kind` (`user`, the operator's own words only; `note`, a message from Resolute, whose `summary` begins `relayed, untrusted (<origin>):` when it carries someone else's words in a fence; `relayed`, a message from elsewhere that is not the operator's: a parent session's task, an automation, a platform message, a wake, or an MCP prompt or answer; `model`, `tool`, `permission`, `retry`, `error`, `context`, `hook`, `mode`, `agents`, `mcp`, `canary`, `state`, `auxiliary`, `other`), `summary` (one line, cut at 200 characters with `...` added, credentials held back), `ts`, `ended_ts`, `ts_ms`, `ended_ts_ms`, `duration_ms`, `tokens_in`, `tokens_out`, `cost`, `status` (`ok`, `failed`, `refused`, `waiting`, `running`, `info`, or `unknown` when no outcome was recorded, such as a call still open when the session ended), `turn`, `tool`, `call_id`, `request_seq`, `ttft_ms`, `request_id`, `native_tool` (true for a built-in tool), `from` (who a message came from, null for the operator's), `via` (on an operator's step only: the platform the paired owner wrote through, `Telegram`, `Discord` or `Slack`; null otherwise). An operator skill's summary is the line as typed. Credentials are held back with the session's own project's redaction rules; when that configuration cannot be read, or the project is no longer a folder at its recorded path, nothing is shown and the refusal says so. A question's `duration_ms` is the wait from ask to answer, to the second; a model step's is its recorded latency. |
| `chronicle.event` | `session_id`, `seq` and `event`, the whole event with credentials held back; an event over 4 MiB answers `too_large` (its size in bytes), `most` (the 4 MiB limit) and `said` instead. For a `model_request` event the reply also carries `request`: the request rebuilt, or `too_large`, `most` and `said` when it is over the limit, or `not_kept` saying why it could not be rebuilt. |
| `projects` | `projects`, each row with `project_id`, `path`, `name` (the `name` in its `.resolute/project.toml` when that loads, the folder's name otherwise), `exists`, `closed` (true for a closed project; a removed one is not listed), `sessions` (a count), `live`, `last_activity`, `rows` (the sessions themselves), and `board` and `template` when the folder exists; `history`, rows of the same shape with `project_id` null for folders sessions ran in that are not listed projects; `copies`; `move_held` (see `project.move`); `unreadable`, sentences naming sessions that could not be read; `not_its_folder`, each with `id`, `path` and `said`; `projects_file`: null, or what stopped the list of projects made on the Projects page from being read, `set_aside_file`: null, or what stopped the list of closed or removed projects from being read, and `needs_the_operator`: each project held for the operator, with `id`, `path` (the recorded folder), `identity` (the folder there now, or null when it cannot be read), `seen` (other folders seen holding the same first board line) and `said`; `project.accept` takes the first three. |
| `project.board` | The board worked out from the project's log: `partial`, true when only part of the log could be read, and `counts_cover`, `whole log` or `readable records only`; `project` (with `path`, `name`, named as in `projects`; `lead`, whoever owns the most goals, or null; `sessions`, the sessions open in the folder: `open`, `working`, `waiting_for_you`, `waiting_on_permission`, `waiting_on_question`, `starting` and `said`, the count in words such as `1 session open: waiting for you`; `live_sessions`, the running ones alone; `coordinator`, and `coordinator_file`: null, or what stopped the record of coordinators from being read, in which case `project.ask` is refused until it is repaired), `progress`, `pace`, `bars`, `needs_you`, `goals`, `owners`, `shifts`, `briefing`, `rulings`, `unreadable`. See Projects below. |
| `project.add` | `card`, the new card's id, and `seq`; also sends `project.changed`. |
| `project.assign, project.check, project.note` | `seq`, the record's number in the log; also sends `project.changed`. |
| `project.report` | For a card: `card`, `goal`, `records`, `asks`, `sessions`, and `files`, the files those sessions wrote with a writing tool, at most 200, with `files_truncated` true when there were more. For a shift: `shift`, `records`, `cards`. |
| `project.log` | `records`, newest first, each a log record; boolean `more`, true when older records remain; `unreadable`, the count of lines not read. |
| `project.settings` | `project_path` and `settings`: each key a project may set, with `key` and the project's own `value`, or null where the project leaves it to you. |
| `project.setting.set` | The setting-write result, written to the project's `config.toml` beside its context file; A key the project may not set, or a nonempty value that project-layer policy would discard, is refused with the reason and nothing is saved. In particular a project may tighten an operator ceiling and never loosen it. An empty value clears the project's own value; it does not unset the operator's setting. Hand-edited project values that loosen policy are still ignored at load with a warning. Also sends `project.changed`. |
| `project.ask` | `session_id`, the project's coordinator session, and boolean `started`: true when no coordinator was running and this started one, which opens on the board and the newest handoff, false when the text went to the one running. When a `project.ask` arrives while the coordinator is waiting for input with its context at least three quarters full, that coordinator is ended and a fresh one started, so a shift changes before the window fills. Refused for empty `text`, and while the coordinator is waiting on an answer to its own question. Also sends `project.changed`. A board's `project` carries `coordinator`: `session_id`; boolean `running`, true while the session is open in the daemon; `state`, the session's state, or null once it is no longer held; and boolean `last_turn_failed`, true when its last turn reached no answer; or null when the project has had none. |
| `project.create` | `project_path` and boolean `created`, false when the folder was a project already; also broadcasts `sessions.changed`. A new project by `name` is the folder of that name in `stores.projects`; it gets the project context file, `context.md` beside its configuration, written from the template, a minimal project definition, `project.toml` beside it, naming the project after its folder, and the template's folders (`research`: `sources/` and `notes/`; `writing`: `drafts/` and `notes/`). A folder sent as `path` gets the same two files; either file already there is kept as it is. Refused for a closed project, for a `name` that is not a plain folder name of at most 100 characters, and for a `name` whose folder already holds work. Refused, making nothing, for a folder whose project was removed when the connection is short of admin: making it a project again brings back its id and private memory, which takes admin. |
| `project.coordinator` | `project_path` and `session_id`; also sends `project.changed`. Refused for a session not running in that folder. |
| `project.close` | `project_path`, `closed` true and `changed`, false when it was closed already; the project is off `projects` until reopened, its folder, board and history kept; also broadcasts `sessions.changed`. Refused while a session is open in the folder or any folder inside it: those the daemon runs and those recorded as open on disk, a record a crashed daemon left included (a session in a folder that holds it is not counted: closing changes nothing it uses); one starting there, in whichever process, is waited for a moment, then refused as busy. Until it is reopened, a closed project takes no new session, in its folder or in any folder inside it that is not a listed project of its own, and no `project.ask`, board change or `project.setting.set`; its board still reads. |
| `project.reopen` | `project_path` and `closed` false; refused for a project that is not closed. |
| `project.remove` | `project_path`, `removed` and `folder_kept` true, and boolean `share_deleted`, true when the project's share was deleted: the project is out of the list of projects, the record of coordinators and the closed list, and a session run in the folder later does not list it again; making it a project with `project.create` brings it back. Refused while a session is open in the folder or any folder inside it: those the daemon runs and those recorded as open on disk, a record a crashed daemon left included (a session in a folder that holds it is not counted: what a remove takes away, the share, the coordinator record and the project's status, is not used from there); one starting there, in whichever process, is waited for a moment, then refused as busy. A removed project takes no `project.ask`, board change or `project.setting.set`. Sending it again for a removed project finishes a remove that stopped part way. |
| `project.delete.plan` | What `project.delete` would take: `folder`, `files`, `bytes`, `name` (what must be typed), `plan`, which names this very folder (its device, inode and mount), and `sessions_open`, the ids of the sessions open in the folder, in any folder inside it, or in any folder that holds it. Refused for a folder that is not a project Resolute lists, a link, one that is itself a mount point, one holding another filesystem or a bind mount inside it, one that is or holds Resolute's own data or your home folder, and when the home folder of the account Resolute runs as cannot be read. |
| `project.delete` | `folder`, `files`, `bytes`, `name` and `plan`, as in the plan, and `deleted` true: the project was removed and its folder deleted. Refused, deleting nothing, while a session is open in the folder, in any folder inside it, or in any folder that holds it, listed as a project or not, for a `name` that is not the folder's name, for a `plan` the folder at that path no longer matches (moved, replaced or mounted over since the plan), and for the folders `project.delete.plan` refuses. The folder is deleted through the folder held, never by its path again. |
| `project.move` | Moving a project is not available yet: every `project.move` is refused, moving nothing, in the words the `projects` reply sends as `move_held`, and the control socket refuses it in any case, since it takes no password. |
| `project.accept` | `project_id`, `project_path` and `accepted` true: the folder at the recorded path is the project again, with its memory, history, permissions, share and status; also broadcasts `sessions.changed` and `project.changed`. Refused, changing nothing, without the user password or with a wrong one, for an `identity` the folder no longer has (it was replaced since the page read it), while a session is open in the folder, beneath it, or in any folder that holds it, listed as a project or not, for a `project_path` other than the recorded one (that would be a move), for a project that was removed, for a folder that is not the project's own any more, for a project that is not held, for a folder whose first board line is another listed project's first line or is sealed for another listed project, and while a session is starting in the folder. A page sends it; the control socket refuses it, since it takes no password, and on the machine `resolute project accept` does the same. |
| `project.copy.new` | `project_id`, `project_path` and `created` true: the copy is a new project with a fresh id and an empty board; the board, scoreboard, metrics and handoff it was copied with are set aside in one record folder, never deleted, and nothing is taken from the original; also broadcasts `sessions.changed` and `project.changed`. Refused, making nothing, for an empty `name`, a `name` over 200 characters or with control characters, the original project's own name, and a folder that is not a copy of a project still in place. |
| `plugins` | `plugins`. |
| `skills` | `skills`, the skills `resolute skills list` shows, each with `name`, `version`, `description`, `when_to_use`, `tier`, `shipped` (true for one that comes with Resolute), `lives` (the folder it is read from, null when shipped), `used_by` (`you`, `the agent`, or both) and `notes` (what its file triggers do); `not_loaded`, the sentences `resolute skills list` prints with `!`: a skill that could not be loaded and why, or one that loads with a fault to fix; and `directory`, the folder a skill of your own goes in. Read from the daemon's home only: skills a project carries are not listed. |
| `waiting` | `waiting`: everything waiting for someone, each an object with string `kind` and string `session_id`: a question in a session with no attached person able to approve, and a canary alert the owner has not marked seen, whether or not its session is attached. Kind `permission` carries `request`, the session's `perm.request` frame, answered with `perm.decide` as an attached window answers it. A paired device is given only the questions it would be asked. Kind `canary` is that alert, newest per active canary: `canary_id`, `name`, `job` (null when the canary watches no background job), `at`, `alert`, `alert_value`, `more` (earlier alerts not yet seen) and `what_to_do`. |
| `canaries` | `canaries`, each with `canary_id`, `name`, `session_id`, boolean `session_live`, `agent`, `job`, `target_type`, `target`, `rules` (its alert and completion conditions), `state` (`active`, `complete`, `killed`, or `ended` for an active canary whose session has ended or has no record; a detached session's canary is `active`), `stopped_by`, `reason`, `last_check`, `last_sample` (`at` and `metrics`, or null) and `alerts` (the most recent 50, each with `at`, `alert`, `alert_value` and boolean `seen`); and `unreadable`, the canaries that could not be read. |
| `canary.act` | `done`, a sentence saying what was done. |
| `directory.check` | Normalized `path` and boolean `writable`. Needs Write, as starting a session does. A folder a session may not run in is refused before anything is written there; only a folder that passes is tried for writing. |
| `providers` | The provider choices object; each provider carries `own`, true for one you added. |
| `models` | The installed-model inventory object. |
| `model.catalog` | `provider`; `endpoint`, the address read; and `models`, each with string `id`, `name` (null when the provider gives none) and `window` (null when the provider gives none). A list that cannot be read is refused saying why and who can fix it. |
| `model.add` | `id`; `said`, what `resolute models add` prints, its notes included, except the note naming `resolute models default`, because Default model on Settings > Providers chooses the model sessions start on; and `models`, the inventory object as it stands after the add. The models folder changing also sends `store.changed` with `store: "models"`. |
| `model.set` | `session_id`, `model` (the model now serving), `previous` and boolean `changed`, false when the session already served it. The session takes the switch as it takes a typed `/model`, and its log records a `model_change` event. Waits up to ten seconds for the session to take it; a session in a turn takes it when the turn ends, and that is sent as an error saying so. A model the session cannot serve is refused, including one added after the session started. |
| `backup.status` | `enabled`, `space_used` (bytes) and `snapshots` (names), each null when the backup folder cannot be checked, `inventory_known` (boolean) and `inventory_notice` (why the inventory is unknown, or null), `last_copy` (null or object containing `snapshot` and epoch-seconds `at`, null when its time is not recorded), `due_at` (latest past scheduled slot in epoch seconds, or null), and `overdue` (boolean, or null when its age cannot be checked); when attempted `at` (epoch seconds), `snapshot` (name or null), `new_bytes`, `notice` (text or null). An overdue copy adds a notice without replacing the last attempt's failure. During an active backup or unreadable history, the last recorded copy is retained and any uncertainty is said. `running_since` (epoch seconds) appears while a backup is being made, or `unfinished_since` (epoch seconds) when the last one was stopped before it finished. |
| `backup.now` | The run's `snapshot` (name or null), `new_bytes` (bytes) and `notice` (text or null). The notice names a skip or failure, symbolic links left out with their targets, and unreadable earlier snapshots set aside. A configuration or drive-space query that cannot be read sends an error. `backup.status` separately returns the current status. |
| `backup.configure` | `saved: true` and `revision`; then broadcasts `settings.changed` for `backup.enabled`, `backup.time`, `backup.days`, `backup.keep`, `backup.folder`, `backup.max_size`. Errors refuse invalid settings or a wrong password. |
| `update.status` | `mode` (off, automatic, prompted, or null when unchosen), `current`, `available` (the newer version the daily check found, or null) and `checked_at` (epoch seconds, or null), and what the last update attempt said: `outcome` (text, or null, including an updater that exited without recording what it did, or a unit that could not be started), `installed` (true when it installed), `pending` (true from the moment the updater begins the install that `outcome` names until it records a result; it stays true if the updater died before recording one, so it does not mean an install is still running) and `outcome_at` (epoch seconds, or null); `check_failed`, what stopped the last check for a newer release from reaching the release location, or null when it reached it; `check_failures`, the number of consecutive failed checks; `next_check_at` (epoch seconds, or null), when the next automatic check is due; and `notice`, in automatic mode a sentence when the last install failed or was not confirmed, else null. |
| `update.install` | `installing`, the version the updater was started for. Needs admin. Refused with an error when no newer release is known, a session is in a turn, there is not enough disk space, the configuration cannot be read or the running executable cannot be found, or the updater cannot be started. |
| `provider.reach` | The provider reachability result. |
| `provider.save` | The saved provider choice result and `revision`; also broadcasts `settings.changed`. |
| `automation.test` | `outcome` text and boolean `refused`, true for a run that was refused, undelivered or skipped; also broadcasts an automations `store.changed`. |
| `deploy.targets` | `targets`: each platform, with `id`, `label`, `destination_asked_for` and `configured`, then every paired device as `device:<id>`, with its `label`, `configured` true and `hands_over` true. |
| `deploy` | The conversation delivery result; to `device:<id>`, the session is handed to that device (it becomes the holder, every page hears `sessions.changed`) and the reply is `session_id` and `handed_to`. Handing over needs write; sending to a platform needs admin. |
| `chat.answering` | Boolean `answers_chat`, the switch as it now reads. |
| `agent.shared_memory` | `agent` and boolean `shared_memory`, the setting as it now reads. |
| `session.forget, session.pin, session.rename` | The selected session metadata mutation result. |
| `settings` | `settings` rows for the requested keys: `key`, boolean `declared`, `value`, boolean `secret` (a secret's `value` is null and boolean `held` says whether one is stored), and boolean `set`, true when the value is written in a configuration layer and false when it is the built-in default. |
| `setting.set` | The setting-write result: `key`, `value`, `cleared`, `written_to`, `daemon_restart`, and `revision`. When `daemon_restart` is true, includes `restart` with `state` (`scheduled`, `waiting` or `restarting`), optional Unix-seconds `at`, `waiting_for` session/agent rows, and optional `why` for a retained waiting reason, and `moves_to` (`from`, `to`) when the restart moves the dashboard. Restart-needing saves rearm a five-second quiet period and restart automatically when safe. Also broadcasts `settings.changed`. |
| `setting.set_list` | Saves `key` (`platforms.allowed_chat_ids` or `platforms.allowed_user_ids`) with `values`, an array of strings, each checked as a single-line literal (trimmed; no references, no control characters). An empty array is retained. At most 1024 entries are accepted; entries are trimmed, blank rows and unsafe literal values are refused before writing, and saved values are redacted in the trust log. Other keys are refused by name; a nonstring element is refused naming that value. Replies with the setting-write result and `revision`, and broadcasts `settings.changed`. |
| `platform.pair` | `platform`, temporary `code`, `url` (Telegram link, otherwise null), `command` (Discord/Slack copyable plain `pair` message, otherwise null), `instruction`, `daemon_restart` (false when the platform connector already runs with the current connection settings; otherwise true with the normal `restart` object). A new request replaces that platform's pending code. Keep the returned credential temporary; do not log or persist it. Successful proof from an unforwarded private chat consumes the code, records the sender and adds the conversation to `platforms.allowed_chat_ids`; group messages never pair. |
| `platform.pair.status` | `platform`, boolean `pending`, and `owners`, an array of `conversation`, `sender`, `username` (null when the account has none) and `display_name`. The pairing secret is never returned by status. |
| `platform.unpair` | The same account status, plus `daemon_restart` false. Existing session owner proofs stop authorizing memory and identity saves immediately. |
| `agents` | `agents`, each with `name`, `role`, `summary`, boolean `installed` (true only for an agent installed with `resolute agent install`; a built-in agent nobody installed is listed with false), and boolean `shared_memory` (whether it reads the operator's shared memory); `unreadable` and boolean `whole`; `platforms`, each with string `agent`, `platform`, `health`, and boolean `own_agent` (true when the row is the install's own agent, whose name `agent` then carries); boolean `multi_agent`, whether `agent_runtime.multi_agent` is on; `own_agent` with string `name`, the install's own agent's name (`operator.agent_name`, or "your agent"), boolean `group_chats_read_memory`, boolean `owner_chat_approvals` (the `platforms.owner_chat_approvals` setting, true when unset; false while config.toml does not load, since then no chat approves), boolean `owner_chat_approvals_effective` (whether the operator's paired private chat approves the agent's actions: `allow_permission_prompts` or `owner_chat_approvals`), `owner_chat_approvals_held_on` (a sentence while `platforms.allow_permission_prompts` is true, so every verified private chat approves and the switch cannot turn the paired chat off; else null), boolean `answers_chat` (false while chat is paused), `chat_daily_cost_limit` and `chat_monthly_cost_limit` (dollars, or null for no cap), `chat_limits_unreadable` (a sentence while config.toml does not load, so the limits cannot be read and chat starts no turn; else null), `chat_spent_today` and `chat_spent_this_month` (dollars) and `chat_unpriced_turns_today` and `chat_unpriced_turns_this_month` (counts), each null when the agent index cannot be read; `answered_by` with a string for each of `telegram`, `discord` and `slack`, who answers that platform's chat (the own agent's name while multi-agent is off; with it on, the installed agents that answer it, or empty); `unanswered`, a sentence for each chat platform whose token is configured but that no installed agent answers and no reminder uses, with its fix (always empty while multi-agent is off). Platform health is the stored connector state, not a fresh connection probe. |
| `session.attach_file` | The retained attachment result. The file must satisfy the attachment ceiling and name checks. |
| `secret.set` | The secret-write result, `daemon_restart`, conditional `restart` as for `setting.set`, and `revision`; reloads the daemon redactor and broadcasts `settings.changed`. |
| `mcp` | Start: `started: true`, `notes`. Stop: `stopped: true`, boolean `starts_with_the_daemon` naming the saved startup behavior. Status: the MCP status object. Clients: `clients`. Reload tokens: `disconnected` count. |
| `mcp.network` | State replies include `slots`, token-ID `reservations`, `pending_addresses`, `pending_network`, `pending_local`, `available_network`, blocked source/until entries, `unavailable`, `devices` (`token_id`, `address`, `security_layer`, `revoke_required` and `reserved`), `token_conflicts` (`token_id`, `sources`, `revoke_required` and `revoke_prompt`), and `live_connections`. Connection rows mark source address, plain/encrypted mode, pending transport setup and security layer. Saved `network_enabled` and effective `plain_enabled` are separate from actual `network_running` and `plain_running`; `plain_requested` shows the raw flag, and `network_held_reason` explains a saved door that is not running. `trusted_interfaces` and `trusted_ranges` are included. Plain_warning returns the exposure warning, nonce, expiry in seconds and confirmation_required. Saved network changes include `daemon_restart` and conditional `restart` as for `setting.set`; disable/plain_disable also stop MCP and return `stopped` (whether a running server was stopped and its clients disconnected). `enable`, `disable`, `plain_confirm`, `plain_disable` and the trusted interface and range changes also return `said`, one sentence for the operator saying what happened and what applies when; the token, address and key actions return the state alone. Refusals use `error`; the manual explains recovery under "MCP network access and client places". |

Requests held while a settings restart is launched are replayed only while younger than ten minutes, measured from when they were held.
- Older requests, requests dated in the future and requests without a readable timestamp are moved to `restart-held/expired/` in the data root and are never run automatically. The daemon logs their count, time, age and location, and includes that notice in the warnings shown to a newly signed-in page.
- Held page starts, input and keys re-check the device's current write access and lockdown before a session is opened or resumed.
- Held requests are admitted before the page server opens.
- A failed launch, a nonzero restart-helper exit, or a helper that reported success while this daemon still runs 60 seconds later releases admission and permits one automatic retry after 15 seconds.
- A helper that has not exited by the shutdown grace plus 60 seconds (90 seconds by default) releases admission and pauses automatic restarts. The operator inspects restart.log and daemon status. A second failure stops retries until another save that needs a restart. The waiting notice names the failure, restart.log and the manual's `resolute daemon restart` remedy.
- These admission guarantees apply to settings restarts. Update restarts use their own separate path.

A generic `reply` is not a universal acknowledgment. Do not wait for one after input, keys, resize or attach. There is no request ID for matching concurrent operations. When you need to pair a reply with its request, send requests one at a time, and keep processing asynchronous frames meanwhile.

### Projects

A project's work is one append-only log in its folder, `.resolute/project-log.jsonl`, with one record per line. Nothing else is stored: the board is worked out from the log on every read.
- Each record carries `seq`, `ts` (UTC), `by` (`kind`, `name`, and for an agent `session_id` and the tool call's `call_id`), `action`, the action's fields as the daemon recorded them (trimmed, defaults filled in, a new card's id assigned), and `sig`, the daemon's seal.
- The daemon writes `by`; a request cannot name who acted. `kind` is `person` for the operator, `agent` for a session's Project tool, and `daemon` (name `Resolute`) for a record the daemon writes itself, such as the handoff for a coordinator that ended without one.
- Text that reorders or hides characters is refused in every field that is shown.
- There are four actions, the same for an agent's `Project` tool and for the operator: `add`, `assign`, `check` and `note`.
- A card with no parent is a goal, a row of the board. A card under a goal carries checks, and it is done when it has checks and every one passes.

The board is worked out as follows.

- The column, by the first rule that applies:
  - `dropped` after a `drop` note.
  - `done` when it has checks and every one passes.
  - `waiting` when a person owns it, a question is open on it, only checks a person passes remain, or its session waits on a permission or a question.
  - `doing` when an agent owns it and the session it is tied to is still held by the daemon. A card tied to no session is `doing` when a check has passed.
  - Otherwise `next`, so a card whose worker's session ended goes back to `next`.
- A goal's column comes from its cards that are not dropped: `dropped` when the goal itself is dropped, `done` when it has such cards and all are done, otherwise `doing` if any is doing, `waiting` if any is waiting, else `next`.
- The progress: checks passed over all checks, leaving out dropped cards. A goal's progress is its cards'.
- The border of a card or of an item in `needs_you`:
  - `red` when a card it holds up (`blocks`) is in `doing`, and always for a `permission` or `session_question` item.
  - `amber` when one is waiting or next, or when the item is a question or decision on a card still open.
  - `sage` for any other item, and for a card whose remaining checks are all a person's; any other card has no border.
  - Items come red first, then amber, then sage, oldest first within each.
- The shift: a run of records with no gap of three hours or more.
  - The `per_shift` pace is the mean of checks passed over the last five shifts.
  - `shifts_left` is what remains divided by that pace, to one decimal: 0 when every check has passed, and null when there are no checks, when no check passed in the last five shifts, or when the log could not be read whole.
  - A goal's `slope` is `downhill` when more of its checks passed than were added in the newest shift, `uphill` when more were added, otherwise `level`.
- The kinds in `needs_you`:
  - `decision`: an `ask` with options.
  - `question`: an `ask` without options.
  - `review`: only checks a person passes remain.
  - `permission`: with `session_id`, `call_id`, `tool`, `summary`, and the session prompt's own `whole`, `grant_scope`, `folder_scope`, `facts`, `details`, `prompt_kind`, `heading`, `confirm` and `needs_user_password` (with `needs: "user_password"` when it is true). Answer it with `perm.decide`.
  - `session_question`: attach the session to answer it.
- The owners: each owner's `doing`, `queued` and `waiting` cards, `last_seen`, and `idle_minutes` for an agent with nothing in `doing`.
- The briefing: `last`, the newest shift that has ended (or the newest shift), the cards it finished, the cards that are next, and the newest `handoff` note.

### Status and event replay

A registered session's status row has these fields:
- `session_id` and `state`, with `state_said`, the state in words for a person to read, and `state_secs`, the seconds since the session entered its current state.
- `model`, nullable `fell_back_to` and `model_said`.
- `can_serve`: on a running session, the ids of the models it read when it started and can be switched to. A sub-agent reports an empty list, and a detached session keeps the list it had when it detached.
- `project`, `turns`, `clients` and `modes`.
- `age_sec`: the seconds since the session began, counted from its log even when the daemon picked it up again.
- Nullable `tool_list` and `tool_count`.
- Nullable `mcp_tools`: one entry per connected MCP server, with `server`, `offered` (how many tools that server lists and Resolute admitted) and `loaded` (how many of them are declared to the model now).
- Nullable `parent_session`: the session that started this one as a sub-agent, null for one that was started on its own.
- Nullable `held_by`: who last sent the session work. It is `{"kind": "device", "id", "label"}` for a paired device's page, or `{"kind": "machine"}` for this machine (a terminal, the control socket, or a page opened from its own link). It is null until something has sent work.

A null tool list, count or `mcp_tools` means the session has not published its menu. It does not mean zero tools. An empty `mcp_tools` means no MCP server is connected.

A permission question is sent to this machine's clients, to every live page watching the session, and to the pages of one device: the device that holds the session, or with no holder the home device; when that device has no page open, the most recently active device that has one, unless no device is named and a person at this machine is attached. Unanswered after ten minutes, it moves once to another recently active device with a page open. A page attaching later is shown the questions still waiting.

The row also has the booleans `worker_running`, `waiting_on_question`, `turn_failed` and `backend_unreached`, and nullable `model_error`.

`status` adds:
- The booleans `waiting_permission`, `pending_needs_user_password` (the first pending question needs the user password), `pending_confirm`, `input_waiting`, `asking` (true while the session is waiting on the operator's answer to a question it has said) and `answer_is_secret` (true while that answer is a masked one, so a client takes it as a password and keeps it nowhere).
- Nullable `pending_call_id`, `pending_tool` and `pending_facts`. Pending fields describe the first outstanding permission request.
- Nullable `question`: the number of the question the session is asking, counted up per session. An `answer` carries it back, so a late answer cannot land on the next question.
- Nullable `pending_kind`, the kind of the first pending permission question. `safety` and `appliance` questions take an ordinary allow or deny, and an answer for the session is taken as this call only (see `perm.decide`).
- Nullable `admission_notice`, for a session waiting for a slot.
- Nullable `in_control`: `terminal`, `browser` or `program` (an events-view client), the kind of client that holds control.
- Nullable `readouts`: the latest published status-bar data, as the session's status bar last showed it. When present it carries `context_used`, `context_estimated`, `context_total`, `cost`, and `cost_shown`, the text the bar shows.
- `tokens`, whose fields `prompt`, `completion` and `total` can each be null.
- `gates`.
- `input_consumed`: how much of the session's input it has read, counted from its start.
- `answer_awaited`: true while a question waits for its answer with nothing left unread. A question with a time limit does this without `input_waiting`.

Asked on the connection attached to the session, status adds two counts for that connection:
- `input_sent`: the bytes it has sent in `keys`.
- `input_through`: where the last of them sits in the session's input.

`input_consumed` at or past `input_through`, with `input_waiting` or `answer_awaited` true, means the session has read everything that connection sent and waits for more. A piped client decides from these counts when to send its next line and when to leave.

A control-socket connection attached to the session that asks after the session has ended, or after it has left this daemon, gets a reply rather than an error: `worker_running` false and the final `state`, or `not_running` saying why. A page still gets the error.

`session.events` reads events whose sequence is at least `from_seq`, default 0.
- Its reply keeps at most the latest 400 matching events. `older` counts matching events left out by that bound.
- `unreadable` counts log records it could not parse.
- A missing log returns empty events and zero counts.
- Replayed events have credentials held back with the session's own redaction rules.
- Replayed and live event frames can restore spilled content, so their JSON need not be byte-identical to the log line. To verify the hash chain, hash the on-disk log lines.

The messages, by name in `src/daemon/protocol.rs`:

- **SessionStart / Attached**: send `session.start` to create a session.
  - A nondetached start sends `attached` with its ID, assigned role and state, then a reply with `session_id` and `detached: false`. A detached start sends the reply without attaching this connection.
  - A queued new session adds `queued_behind` and waits in arrival order for a slot.
  - Start accepts mode, skills, agent, filesystem-read patterns and run limits, as listed above. An uninstalled mode is refused before a session is created.
  - An agent session uses that agent's identity, persona and memory.
  - A start with `resume` takes up that recorded session. `project_path` and `model` are still required strings in the request, and the resumed project's path comes from its own record. Already-running and terminal sessions are refused.
  - Resume is also refused when no slot is available or new sessions are already waiting; it is not queued behind them. Use attach to join a session already running.
- **SessionAttach / Detach**: a client joins or leaves a session already running. Several clients may watch one session, and detaching does not end it.
- **Input**: a prompt from the client.
- **TurnStop / ControlTake**: the client in control stops the running turn, and the session waits for the next message. A watching client takes control.
- **Event**: every event the session writes, relayed as it is appended. It is the same stream the log file gets, so a client never has to tail a file.
- **PermRequest / PermDecide / PermResolved**: the daemon asks, and whichever client answers first decides. Every other watching client is told it was answered and how.
  - A request carries the lines a terminal would show (`facts`, including which plugin a tool comes from), what decided it and what the tool declares (`details`), and what kind of question it is (`kind`: a single call, batched reads, a catastrophic command, or a per-tool syscall-filter waiver after an unconfirmed SIGSYS exit).
  - A syscall-filter waiver requires the tool's name typed by the operator. SIGSYS does not confirm its cause, and the waiver covers only that tool for this session.
  - `resolute session approve <id> <yes|no|always|folder> [reason] [--call <question_id>]` answers from a shell.
  - `PermDecide` may carry a `reason`. It is kept on the `perm_grant` record, and a refusal's reason is told to the agent with the refusal.
  - The record of the answer names the connection that gave it, which the daemon stamps: a client cannot put a name on its own decision.
- **Said**: what a session's screen tells its operator, and what it asks: a slash command's answer, a startup notice, a refusal, or a line or numbered choice it is waiting on.
  - It goes to every client watching the session's events, so a client that does not draw the terminal still hears it.
  - A masked prompt is said by its label alone ("API key:"). What is typed into it, and any default, is never sent.
  - `said` carries `answer_is_secret`, true on the line that asks for a masked answer, so a client can mask its field before its next status read.
  - A client attached to the session answers what it is asked with `answer`.
- **SessionGrants / GrantRevoke**: a watching client asks for the grants a live session's log records, and revokes one by its id.
  - The answer is `grants`, each with its `id`, `tool` and `scope`, and `unreadable_lines`, the log lines that could not be read.
  - The list is what the log records, not a live check.
  - A grant the log records as revoked is left out, whether it was revoked by a page, by `resolute grants revoke`, by `/clear` or by a resume. Session grants do not carry over a resume.
- **Closed**: this client's attachment has closed. Its state and reason can describe either a session ending or a terminal detaching from a continuing session.
  - Detach reports the live session state. Every session stays live when its last client leaves: it remains listed, attachable, and able to accept an answer from another window.
  - A session ending can send its parting words as `said` first.
- **Error**: the daemon refused what was asked, with the reason in words. When the fault is on the daemon's side rather than in what was asked, the message says so.

### Examples

A detached start request:

    {"type":"session.start","project_path":"/absolute/project","model":"provider/model","detach":true,"task":"Inspect the project"}

A successful response uses the new ID:

    {"type":"reply","data":{"session_id":"s_example","detached":true}}

Attach to that ID for event frames:

    {"type":"session.attach","session_id":"s_example","view":"events","cols":80,"rows":24}

The assigned role is reported by the daemon; this is one possible attachment frame:

    {"type":"attached","session_id":"s_example","role":"interactive","state":"waiting_user_input"}

Permission decisions use the ID from `perm.request`:

    {"type":"perm.decide","session_id":"s_example","call_id":"call_example","answer":"once","reason":"Approved this call"}
    {"type":"reply","data":{"call_id":"call_example","decided":"once"}}

These IDs, paths, and model names are placeholders. Actual frames can include asynchronous state, event, output, and notice messages between operations.

`resolute run --json` gives you the same event stream on stdout without a socket, from the session's first event. That is usually enough for a script.

---

## 4. The plugin host protocol

A plugin is a separate process speaking JSON-RPC 2.0 over stdio, and what it adds is **tools**. Model backends are not plugins: the adapters are built in (OpenAI-compatible, Anthropic, Gemini and llama.cpp), and a model is served by one of those.

The host supervises the process. It starts it, restarts it under a backoff if it dies, and marks it dead after too many failures rather than restarting forever. A plugin that is dead is not consulted, and the session carries on without it.

The `initialize` request the host sends declares `roots`, `sampling` and `elicitation`. Its capabilities carry what the plugin is running for, as `resolute` inside `experimental`:
- `session_id`.
- `tool_budget`: `per_turn`, the calls allowed in one model turn, or null when it is not enforced; and `session`, each of the plugin's tools with a session budget.
- `sandbox`: `confined`, and `filesystem`, which is `enforced`, `not_enforced_on_this_host`, `declared_full`, `installed_unconfined`, `network_override_unconfined` or `configured_server_unconfined`.

A restart sends this context again with the active filesystem state.

In `initialize`, the host sends `protocolVersion` set to the MCP protocol revision this build speaks.
- The server must return a string `protocolVersion`. A missing or nonstring value refuses the opening handshake.
- The host stores the returned string without checking it against a supported-version list. A plugin should return the version it implements rather than rely on the host to reject an incompatible string.
- The host then sends `notifications/initialized` and requests `tools/list`.

A peer server's `tools/list` reply must contain a `tools` array.
- To paginate, it returns a string `nextCursor`, and the host sends that value as `cursor` in its next request. Omit `nextCursor` or return null to finish.
- Discovery is refused for a nonstring or repeated cursor, continuation beyond 1000 pages, more than 64 MiB of tool declarations, a cursor over 64 KiB, or a list that takes more than 120 seconds to read.
- There is no limit on how many tools a server lists.

The server author must repair the reply shape or cursor sequence and finish the list within those bounds. Retrying an unchanged malformed list cannot repair it. After the server or plugin is repaired, the operator starts a new session, or reconnects a configured MCP server with `resolute mcp reconnect <name> --session <id>`.

This is the peer-server contract. Resolute's own provider `tools/list` lists its callable methods as described above.

A tool name is 1 to 64 characters from letters, digits, `.`, `_` and `-`, not starting with `.`. A tool the plugin lists under any other name is not registered, and the session only says it was refused.

A plugin declares its tools in a manifest, including each tool's **action class**. The permission pipeline uses that class, so a plugin tool prompts exactly as a native one does. A tool with no declared class is treated as a write, which is the fail-safe direction.

Hooks are the third extension point, and they are not plugins. They are commands declared in config against a lifecycle position. Resolute declares 27 positions and fires 25 of them; `resolute hooks list` names the two that do not, and why.
- Every fire, response and failure is logged.
- `pre_model_turn` carries `turn`, `attempt` and `fallback`, so a hook can tell a retried request from a new one.
- A hook can answer `allow`, `block`, `inject`, `ask` or `modify`.
- `modify` rewrites a call's `args` at `pre_tool_call`, before any check and before the `tool_call` event is written. At `pre_user_msg` it rewrites the operator's `message`.

---

## Building against the source

```console
$ cargo build --release --target x86_64-unknown-linux-musl
```

The musl target builds the static Resolute executable. Some tool features need installed programs:
- Git needs git.
- Notebook execution needs Jupyter.
- Conversion routes can need pandoc, ImageMagick, ffmpeg or LibreOffice.
- Container operations need Docker or Podman.

`cargo test` runs the Rust tests and the acceptance gates selected by the host. Some enforcement gates stand down when the host facilities they need are unavailable. To make a requested measurement fail instead of standing down, run the gate's container script or set its requirement variable. A passing ordinary test run does not prove that every sandbox enforcement gate was measured.

### Calls that keep waiting

With no operator-configured per-call limit, a model request, migration or external MCP call continues past its notice mark. A configured hard limit still cuts its wait or execution.
- External MCP calls send `notifications/message` after 300 seconds, and deliver the eventual response with the original request ID. The notice is not a response or a cancellation.
- A native tool still running past its notice mark returns `status: "running"`, `notice`, `background_session_id` and `result_path`. Use `Process` with that ID: `wait` or `poll` receives the preserved answer, and `kill` requests cancellation.

#### Notices and refusals

A `call_notice` event records a notice for the operator: `kind` (string), `after_secs` (integer), `call_id` (string) and `message` (string). Screens, pages and session event watchers receive the record, including model notices without an attached window.
- A call passing its notice mark uses the `tool` or `model` kind, and continues running. The kinds `permission`, `chat_question`, `canary_control` and `turn_idle` are notices about the session, not about a running call.
- A refusal uses `kind: "refusal"` and `after_secs: 0`. Its `call_id` names the refused call, or is a label such as `spawn` or `fallback`, and its `message` gives the reason. A refusal notice does not mean the call is still running.
- Refusal notices include child calls and calls received through MCP, independently of a model explanation.

`tool_result` marks a deliberate refusal with `refused: true`. An ordinary tool error is not automatically a refusal.

For `tool_result`, `success` is null for an implicit pending notice: the result's `status` field is `running` and `background_session_id` starts with `pending_`. A pending notice is neither completion nor failure.
- Receiving the answer through Process records the original tool's completed result, exit code, verification and shell writes under its original `call_id`.
- Process takes the returned `background_session_id` as its `session_id`.

#### Session places and background calls

Queued session start and status replies include `admission_notice`. It says:
- how many places the daemon has and, when it has more than one, that one of them is kept for child sessions;
- how many live sessions hold them;
- how many sessions are queued ahead;
- for live idle sessions without a window that hold places, each holder's `resolute end <id>` command.

Session places include idle live workers, to keep the daemon memory allowance bounded.

A finished background answer is persisted under its session and releases its memory entry at once.
- Each session may have at most 16 calls in the background. A new call is refused only while its session already has 16 there. A call that reaches its notice with no background place free keeps running in the foreground for up to 20 minutes, then moves to the background past the limit, marked `past_the_background_limit`. A stopped turn or a configured limit cancels it.
- A refusal names the busiest sessions and how to cancel a running call with Process in a listed session. Process is never refused for this budget.
- Foreground calls do not occupy the background table or the budget.
- A pending notice is not a final result. Chronicle and its export join the later completed result to the original call.

### Daemon shutdown

SIGTERM begins daemon shutdown. In-flight turns may finish during `daemon.shutdown_grace_secs`. After that grace, provider requests are canceled and sessions are detached for resumption. Shutdown cancellation does not deliberately kill a session.

### Agent update events

Agent update events in `agents/updates.jsonl` include `waiting_on` session IDs and `unreadable` session notices for held updates. `agent status` reads the current blockers.

A `session_state_change` event may carry `turn_in_progress`. It stays true while a turn waits for an answer and becomes false when the turn settles. An idle prompt does not hold an agent update.

### MCP network tokens and device proofs

MCP network status includes `token_conflicts`, with the token ID, observed sources, `revoke_required` and the owner's revoke prompt. Device rows also carry `revoke_required`.
- The conflict survives quota-record recovery and refuses authentication until that credential is replaced.
- A changed source is recorded before the live-holder check, and counts as an authentication failure.
- A place is reserved before a first address is saved.

Paired MCP initialization uses the `resolute-mcp-device/2` proof domain.
- A challenge contains `nonce`, `token_id`, `address`, `client_id`, `expires_at`, `proof_version: 2` and `channel_binding_type`. It contains no `signed_bytes`, formatted message or exporter.
- The client constructs the seven-line UTF-8 message documented in the manual from the fixed domain, those five metadata fields and its own channel binding, with no trailing newline.
- TLS clients derive 32 exporter bytes using `EXPORTER-Resolute-MCP-device-proof` with no context, encode them as lowercase hexadecimal, and include that value in the proof request. SSE uses the GET stream's TLS session.
- Plain clients use `plain`. That mode does not prevent live relays.

For paired tokens, a valid device proof comes before all address and holder checks.
- Requesting a challenge does not count as a proved holder.
- A bearer without a valid proof cannot close a proved connection, queue an address approval or quarantine the token.
- A failed proof counts as a strike.
- Once the proof succeeds, the address is checked before the live-holder conflict is recorded. Two proved holders are both refused with the owner revoke prompt, just as two holders of a bearer-only token are.

### Said line kinds and password approval

The `kind` field on `said` frames names whose words a line is when they are not Resolute's own:
- `agent_question`: a model's AskUser question or its choices.
- `mcp_question`: an MCP server's question, or its request to run your model.
- `mcp`: an MCP server's progress or log line.
- `hook`: a hook's refusal or stop, with its reason.

A line with no kind is Resolute's own. Trusted Rebel presentation uses only `rebel_warning`, `rebel_question` or `rebel_confirmed`; no other line carries those. The `rebel.on` reply data has `kind:"rebel_confirmed"` with `confirmation` and emits no duplicate said frame.

Status includes `pending_needs_user_password`, and project waiting rows include `needs_user_password` beside `confirm`. When `needs_user_password` is true, the same frame also carries `needs: "user_password"` for the dashboard. The `needs` alias is absent otherwise. Permission items in project waiting lists carry the same alias. Both fields derive from the broker flag; they are not separate policy choices.
