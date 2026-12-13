# Building a device for Resolute

A device wakes one of the installation's agents over HTTP, through the daemon's device door. This page is the contract a device speaks. Pin the contract `resolute-device/1`, not the daemon build.

### Where the door listens

- The door shares the dashboard HTTP listener, configured by `dashboard.bind`, `dashboard.port` and `dashboard.served_as`. The dashboard's Host and Origin rules also apply.
- Loopback binding accepts only loopback peers.
- A device key is accepted only in two cases:
  - both endpoints are loopback, or
  - the listener address belongs to a Tailscale, WireGuard or ZeroTier interface on this machine, and the peer is in that tunnel's subnet or tailnet address range.
- **Tunnel interfaces are recognized by name.** The name must begin `tailscale`, `wg` or `zt`. A tunnel interface named otherwise is not recognized, so name it with one of those prefixes.
- A LAN source cannot gain admission by targeting a tunnel address. An address in the tailnet range alone is insufficient.
- Ordinary LAN HTTP receives `not_allowed` with a transport explanation before authentication.
- The listener's own HTTPS, which it speaks when bound beyond loopback, does not by itself admit a device key: on a LAN address it is refused like plain HTTP. Neither does remote TLS termination.
- A tunnel gives only named-agent wake authority. It does not make pairing or administration a home action.
- The door is not Telegram's receiver, which remains Telegram's, and it is not MCP, which remains a separate tool protocol.

#### Proxies

- An undeclared headerless loopback proxy is indistinguishable from a direct loopback request: the transport check cannot prove that its end client is local. Declare such a proxy with `dashboard.behind_a_proxy` so hardware requests through it are refused.
- The hardware door refuses any request carrying one of these header names, matched case-insensitively: `X-Forwarded-For`, `Forwarded`, `X-Real-IP`, `X-Forwarded-Proto`, `X-Forwarded-Host`, `X-Forwarded-Port`, `X-Forwarded-Server`, `X-Original-Forwarded-For`, `Via`, `True-Client-IP`, `CF-Connecting-IP`, `X-Client-IP`, or `X-Cluster-Client-IP`.
- It also refuses every hardware request when `dashboard.behind_a_proxy` is true, including a loopback request without forwarding headers.
- That setting applies to the whole shared listener. Connect hardware devices through the direct loopback or an admitted tunnel interface.

### Keys

- The operator runs `resolute devices keys add <name> --agent <agent>` in the project the device serves. The command prints the key once.
- Multiple `--agent` arguments authorize multiple agents.
- Send `Authorization: Device <key>` on every request.
- The key is stored hashed and has no device level. It grants no pairing, shell, memory, permission-answer or administration authority.
- `resolute devices keys list` lists names, state and authorized agents, without secrets.
- `resolute devices keys revoke <name>` revokes the credential. Revocation refuses new authentication and is rechecked by long polls. It does not cancel an admission already in progress or work already admitted.
- Names cannot be reused. To rotate a key, mint a new named key.

### Requests and refusals

- Every POST has one Content-Length and one complete UTF-8 JSON object.
- Chunked requests, duplicate authorization headers, incomplete bodies and malformed JSON are refused.
- The entire head and body have ten seconds. Bodies are at most 8192 bytes.
- Every refusal has an HTTP status and `{code, message, retry_after?}`. A refusal never reports successful admission.

### The device record

- Wake admissions and active-key refusals are written by the shared `device_record.jsonl` writer, under the key's name.
- For an admission or refusal request, an audit-write failure returns `unavailable` rather than promising a record was saved.
- Unrecognizable callers share a bounded anonymous summary, at most once per minute. Their sentinel cannot be a key name, and their summaries are never exposed to a key.
- Revoked-key refusals are likewise summarized at most once per minute, under the revoked key's name.
- A single periodic worker per daemon data root flushes pending counts, even when callers go quiet.
- Summaries give the count and the most recent refusal reason.
- Hardware entries have no device level. Their home or away field comes from the actual peer, using the appliance's existing home-network rules. Later status entries keep the wake's original source. A forwarded request never claims home.
- The record ages out after 90 days. If a trim fails, the new entry is still recorded, the daemon log says so, and the record keeps every entry until a trim succeeds.
- Neither the door nor the key commands offer deletion.
- Status changes record the wake ID and status. They do not copy an answer into this long-lived record: answers remain in the wake state.
- Admission prunes finished rows after the 24-hour window, so a quiet state file can keep an older answer until the next admission.

### Messages

| Message | Request | Successful reply |
| --- | --- | --- |
| POST `/device/v1/hello` | `{contract}` | 200 `{contract, daemon_version, agents, limits}` |
| POST `/device/v1/wake` | `{contract, id, agent, event, detail?, at}` | 202 `{status: accepted\|queued, wake_id}` |
| POST `/device/v1/status` | `{contract, wake_id}` | 200 `{status: queued\|running\|answered\|unanswered\|refused, session_id?, answer?, reason?}`; a field marked `?` is left out when it has no value, never sent as null |
| GET `/device/v1/events?contract=resolute-device/1&after=<cursor>` | No body | 200 `{events, cursor, gap?: {from_cursor}, warnings?, skipped_events?}` |

#### Request fields

- Use exactly `resolute-device/1` in `contract`.
- A wrong-typed field is refused and named.
- `id` contains 1 through 64 characters. A repeat by the same key within 24 hours returns the first admission reply with `duplicate: true`, without another wake.
- A duplicate is recognized after contract and required-field type checks, but before the event length, timestamp freshness and new-admission checks. A retry may resend the original well-formed body unchanged, its `at` included, however late. A malformed or wrong-typed retry is still refused.
- `event` is 1 through 64 ASCII letters, digits, hyphens or underscores.
- `detail` is text of at most 4096 UTF-8 bytes, fenced as untrusted device input.
- `at` is RFC 3339, within five minutes of the machine's clock.
- The key's project is fixed when the key is minted. A request cannot choose another project.

### Limits and the wake queue

`hello.limits` is an object with six fields:

- `wakes_per_minute`: 30 admitted wakes per minute per key.
- `detail_max_bytes`: 4096.
- `body_max_bytes`: 8192.
- `queue_max`: 64 queued or running wakes.
- `queue_scope`: `"agent"`, meaning the 64 are counted per agent.
- `queue_expiry_secs`: 900.

The first four and the last are whole numbers.

- The agent's normal service state, spending and admission rules apply before an admission reply.
- A held wake is explicitly `queued`, not a refusal.
- Status belongs to the key that caused the wake. The answer is the last assistant answer in that wake's session.
- A queued wake lives in the agent's persisted waiting queue. It holds no worker thread and produces no repeated admission messages.
- Queued work survives a daemon restart. A running wake interrupted by a restart becomes refused, with a reason telling the builder to inspect its session before sending another ID.
- A held wake whose record the daemon cannot read when its turn comes is refused with that reason, until the operator repairs the record.

#### Queue expiry

- Queued device wakes expire after 15 minutes and finish refused with a held-too-long reason.
- If the clock moves back before a queued wake's recorded admission time, it is refused because expiry cannot be verified. Send a new ID to retry.
- The queue admits at most 64 queued or running wakes per agent, so an unavailable agent cannot fill another agent's queue.
- While a key has an earlier queued wake, new IDs receive `unavailable` with the actual admission reason. Retrying the same ID remains idempotent.
- `hello` publishes `queue_scope: "agent"` and `queue_expiry_secs: 900`.
- Expiry is checked before admission, status, startup and replay, and by daemon maintenance.

### Events

Each event is an object with `type`, `by` (the key's name), `at` (RFC 3339) and `cursor` (a string), plus the fields of its type:

- `key_added` and `key_revoked`: no more fields.
- `wake_admitted`: `wake_id`, `id`, `agent`.
- `wake_duplicate`: `wake_id`, `id`.
- `wake_status`: `wake`, holding `wake_id`, `status`, and `session_id` and `reason` when they have a value. Never the answer.
- `refusal`: `error`, the `{code, message, retry_after?}` the request was given.
- `refusal_summary`: `count`, and `error`, the most recent refusal.

Events cover only this key's door actions, admitted wakes and status changes. They do not grant a Read level over unrelated work. Other shared-record actions remain private, even if a paired device has the same name as a wake key.

#### Reading events

- Start with `after=0`. Normal URL encoding is accepted for query values.
- Save the returned opaque cursor only after reading the complete reply.
- Long polls return within two seconds, within the same whole-request deadline.
- A page has at most 64 events. Pages deliver the oldest retained events after the cursor.
- When more than 64 await delivery, `gap.from_cursor` names the last consumed record, exactly like `cursor`. Follow either returned cursor to resume at the first undelivered event. An event is never repeated in continuation pages.
- The daemon retains a bounded index of 1024 recent key-scoped cursor positions. A continuation poll seeks directly to the indexed byte offset and reads appended bytes. It does not rescan delivered history.
- An unknown cursor after a restart or index eviction is recovered by one scan. File replacement is detected before an offset is used.
- Retention can expire history. `after=0` starts at the oldest retained row.
- Cursors are scoped by the authenticated key and cannot expose another key's records.

#### Skipped records

- Warnings cover successfully parsed, non-object JSON outcomes. The reply then includes `warnings` (a bounded list of reasons) and `skipped_events` (the number skipped).
- A line or outcome string that does not parse as JSON is skipped without these warnings.
- The returned cursor acknowledges those skipped records, including ones after the last delivered event, so continuation polls do not warn about them again.

### Refusal codes

| Code | HTTP | Meaning |
| --- | --- | --- |
| unsupported_contract | 400 | Contract is not spoken; message names supported versions. |
| bad_request | 400 | Missing, wrong-typed, malformed or stale field, unknown wake ID, framing or method error; message names it. |
| bad_key | 401 | Key absent, unknown or revoked. |
| not_allowed | 403 | Key does not name the agent, source or transport rules refuse the request, or permanent admission state needs operator repair. No automatic retry notice. |
| unknown_agent | 404 | Authorized name has no installed agent. |
| too_large | 413 | Body or detail exceeds its limit. |
| rate_limited | 429 | Per-key rate or bounded wake queue is full; retry_after is seconds. |
| not_armed | 409 | Agent is not in service. |
| over_budget | 409 | Agent is over its spending limit. |
| unavailable | 503 | Daemon cannot admit or durably record the request; retry_after is seconds. |

### The reference device

Run the reference device with standard-library Python:

```sh
export RESOLUTE_DEVICE_KEY='<the printed key>'
python3 crates/resolute/ops/reference-device.py http://127.0.0.1:1776 house
```

- Use `--id` to retry a button delivery, `--event` to name it, and `--detail` for data.
- The script does hello, wake and status polling, then prints the answer.
- It uses no model connection of its own.

### Conformance

Builders run the daemon conformance gate from the repository:

```sh
CARGO_TARGET_DIR=/path/to/your/build-cache cargo test --test device_contract_gate -- --nocapture < /dev/null
```

- The gate uses a real daemon and a local fake model provider. No external model is called.
- It checks the contract and every refusal. It exercises duplicate admission, short bodies, deadlines, rates, anonymous record bounds, transport refusal, event pagination and long polls, and it runs the reference script.
- A passing build alone is not conformance. Check the runtime assertions and the full test result.

#### Tunnel-listener measurement

- To require it, run `sh crates/resolute/ops/verify-device-tunnel.sh` with a private `CARGO_TARGET_DIR`, in a host-network container, on an appliance with a configured Tailscale, WireGuard or ZeroTier interface.
- It fails if that interface cannot be measured.
- The conformance gate verifies listener admission on that local interface. It does not certify a VPN implementation or an off-box encrypted path.

### How a wake runs

- The daemon serializes admission and durable wake-state changes for this data root. Slow storage can delay concurrent requests. The whole-request deadline and the bounded listener queue still apply.
- A device wake is a daemon-owned agent session. It uses the daemon permission broker. An unheld session sends permission questions through the home-device routing, and a wake key cannot answer them.
- **Safety devices.** A session a device woke never acts on a device the operator set to high security in Settings > Devices, on a device call not bound to a configured device record, or on a call outside the limits its server declares. The call is refused without a question.
- **Lockdown.** While lockdown holds, door requests from away are refused `not_allowed`. Home requests keep working. Home attribution uses the dashboard's source rules, and a tunnel remains away. A long poll is rechecked while it waits.
- **Overload.** When the listener is at capacity, it returns HTTP 503 with `code: "unavailable"`, a message and `retry_after: 1` before reading a head or body. The reply also carries the dashboard's `error` and `again` fields. This static overload reply does not authenticate the key or append a per-connection record.

## Browser pairing and launch links

Hardware wake keys are separate from paired browser devices. Browsers use the dashboard protocol.

### Pairing a browser

- A new browser or phone opens the dashboard address and shows a short code.
- An already signed-in dashboard approves the code in Settings > Devices. The new device then supplies the user password.
- On Linux, `resolute devices approve <code>` approves a code and `resolute devices revoke <id>` revokes a device.
- Every approved browser has full operator access after password unlock.
- Paired devices remain approved. There are no device levels or PINs, and every browser enters the user password at each open.

### Launch links

- A printed launch link opens one page once within 10 minutes.
- The first launch-authorized page selects the installation's user password. An existing password verifier is adopted without changing it.
- A launch page that sends a sign-in public key is retained as an approved browser, with last sign-in recorded at that exchange. This happens only once the user password exists: while none exists, the page is paired in the same step that selects the password.
- No device is approved, from a dashboard or with `resolute devices approve`, while no user password exists, because every approved device has full access.
- Browser keys prove an approved device on open or refresh, but the resulting page token is provisional. The user password is always required before calls, streams or device management.
- Tokens remain in memory.

#### Renewing a page

A page opened from a launch link also holds a spare launch token, which renews its page token.

- The spare has no ten-minute expiry of its own.
- The old page token and spare must be presented together from the original source address.
- A renewal also requires password unlock.
- Successful renewal returns a replacement token and its next spare.
- The shared launch store holds at most 64 links.
- Goodbye, sign-out, device removal or a lockdown that suspends the page withdraws its spare.
- A daemon restart loses in-memory launch links. The approved device's key can still obtain a fresh provisional token.

### Wrong passwords

- Three wrong password entries from one place lock sign-in there for thirty minutes. One place is one paired device, the pages opened from one launch link, or this machine's terminal and control socket together.
- Ten wrong entries within thirty minutes from every place together lock every page and paired device. This machine's terminal stays free.
- These holds persist across daemon restarts. The reply carries the seconds remaining, and the page counts down live.
- Only the Linux command `sudo resolute setup credentials` resets the password and clears a hold early. The dashboard prints the exact command: with the binary's absolute path when it is outside sudo's search path (for example `sudo /home/<you>/.local/bin/resolute setup credentials`), and with `RESOLUTE_HOME=` naming the data root when one is set.

### What the user password does

- Changing the password rewraps every registered backup folder key. Reconnect the backup drives first.
- The same password enables and restores backups, including on another machine.
- It approves destructive commands, after showing exactly what runs.
- High-security home devices use ordinary Allow/Deny.

### Lockdown

- An unlocked approved dashboard can start lockdown.
- Lockdown suspends away browsers and their streams and spare renewals, plus away network chat platforms.
- Local Unix-socket and stdio MCP clients remain available.
- The user password lifts lockdown, on the dashboard or with `resolute devices lift` on Linux.
- A hardware wake key cannot pair, approve a permission question or lift lockdown.
- Host and Origin rules, source-address binding, expiry, revocation and the bounded pairing queue continue to apply. Being away does not by itself prevent requesting a pairing code or approving it from an unlocked dashboard.
