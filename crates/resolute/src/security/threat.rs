#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vector {
    pub name: &'static str,
    pub source: &'static str,
    pub summary: &'static str,
    pub mitigation: &'static str,
    pub implemented_in: &'static str,
}

pub static VECTORS: &[Vector] = &[
    Vector {
        name: "Filesystem escape",
        source: "Tool writes outside project dir",
        summary: "File tools are held to the project by path checks, and native programs run in a mount namespace or under Landlock.",
        mitigation: r##"#### Confinement layers

- Path resolution and descriptor-relative placement protect direct file-tool writes.
- Native programs run in project mount namespaces where available. This needs Linux 5.12 or newer, so that read-only paths cover nested mounts.
- When namespaces are blocked or the kernel is older, native programs run under Landlock ABI 3 or newer instead.
- Under either layer, a native program can reach the project, explicit grants and session scratch.
- An explicit grant is an exact existing file, or a `/**` directory by its real path. A narrower pattern is never widened to an ancestor, and a root replaced or linked after approval loses the grant.
- System paths and the directories on the daemon's `PATH` are read-only, unless the operator approves a write to that folder.
- Other writes remain confined to the project and explicit grants. Operator files outside the declared read scope remain outside that reach.
- Doctor names the active layer and how to enable namespaces.

#### The enclosing repository

- For a project nested in a repository, the enclosing worktree and its repository metadata are lent read-only to the Git tool.
- The lend applies only when the enclosing `.git` belongs to this account or root, a `.git` file leads to metadata that points back at the work tree, and the place is not protected.
- The Git tool refuses every write from a project nested in a repository, and treats a `.git` entry that does not lead to a readable repository the same way.
- Git write-path checks constrain changes to the project.
- This extra scope does not extend to other tools.

#### Checks that run without a question

- A read or check that runs without a question also runs under Landlock where namespaces hold.
- On ABI 3 or newer, that adds write-file denial for the session's /tmp, the project and granted folders, including special files made after the session's /tmp was scanned.
- Below ABI 3 it has the bounded /tmp scan alone, and Doctor says which applies.

#### Local sockets

- With the sandbox on, tools cannot create a local UNIX socket, in namespace mode or in fallback mode.
- A readable runtime directory or folder grant therefore cannot open the operator's desktop, agent or bus sockets by path.
- A connected stream socket pair stays available.
- The operator must run commands needing a local service in their own terminal.

#### Other boundaries

- Operator package migrations run in the agent's own folder, which they may write. Beyond it they are explicitly granted only their named memory partition.
- When neither filesystem layer holds, model read verdicts ask, and a project-wide Bash grant does not cover interpreter-run code.
- The container runtime Orchestrate drives uses its containers as its boundary.
- Rebel Mode removes questions, not confinement. The folder a command needs outside the project is opened for that call only, and protected data stays refused.

#### Credential files inside the project

- Credential files inside the project remain project content. Programs and native tools read the real files, including with the sandbox disabled.
- Without confinement, this lifts reads of project credentials. Writes, deletes, moves and copying credentials out still require approval.
- Before recording or model contact, Resolute checks the discovered credential files and folders for changes.
- Parsed values are cached by path, modification time, size and file identity. Unchanged files are not reread, and new files and rotations refresh the cache.
- Redactions apply to the model, the event log, Chronicle request snapshots and session records carried by backups.
- Previously loaded values stay withheld after rotation or removal.

#### Which values are collected

- Only values under secret-shaped keys such as KEY, SECRET, TOKEN, PASSWORD, PRIVATE, CREDENTIAL and AUTH are collected, along with private-key bodies, netrc and pgpass passwords and raw key/token files.
- Common abbreviated and camelCase key endings, including pass, pwd and key, are recognized. The ending sk is recognized only as a separate word, as in STRIPE_SK.
- Public and publishable keys are excluded.
- Private-key bodies are collected whatever their field name.
- Named secret and token JSON files also contribute ordinary payload fields, excluding public structural metadata.
- Kubernetes Secret data and stringData fields are collected with arbitrary names.
- Structured files contribute secret fields: kubeconfig tokens and client-key-data, service-account private keys, and values marked sensitive in Terraform state.
- Existing-file paths and braced shell variable or command substitutions are references.
- Bare dollar-prefixed values and single-quoted literals are held.
- Multiline secrets also contribute trimmed lines of at least eight characters.
- Fields ending in PATH, FILE, DIR or PREFIX stay visible, and existing-file references are excluded.
- Ordinary settings such as hostnames, environments, resource types, account types, public certificates and public service URLs remain visible.
- Known common placeholder values such as password, localhost, production and postgres are excluded even under a secret-shaped key.
- An exact redaction.allow entry also exempts a project value and its URL-encoded forms.
- Values shorter than eight characters are not added as known secrets. Existing pattern redaction can still recognize their surrounding format. Use longer credentials when they must be withheld.

#### Which files are read

- Recognized names include `.env` and `.env.*`, `.envrc`, named credential/secret/token files, private-key files including `.pem`, `kubeconfig`, `terraform.tfstate`, `*.tfvars` and `service-account*.json`.
- Names containing an example, sample or template component are excluded.
- The credential scan skips dependency, build and test-data folders (node_modules, .venv, venv, site-packages, target, vendor, dist, build, __pycache__ and testdata), Git metadata and Resolute's own records.
- A credential link is read only when it resolves safely inside the project, outside excluded folders and private data.
- Unreadable folders, external links, non-regular files and oversized, binary or unparseable credentials are skipped, with a process warning that some values may remain visible.
- Collection prioritizes .env-like files.
- Collection stops at 8 MiB per file, 32 MiB total, 200000 visited entries, 64 folder levels or 4096 distinct values.
- YAML aliases and excessive nesting are not scanned.
- Retention keeps its existing values when the session reaches 4096 values or 32 MiB. It reports the overflow and continues recording and model requests, and additional values may remain visible.
- To collect a reduced set, the operator reduces active credential files or uses external credential storage, then starts a new session.

#### Sharing a project

- A project share examines the same secret fields, and refuses only files holding collected values, naming the file.
- This includes versions present only in history.
- A credential file over 8 MiB, or one that is not UTF-8 text or cannot be parsed, is not examined, and is shared without a warning.
- Public certificates, non-secret configuration and excluded dependency/test fixtures can be shared.
- To share a refused project, remove held values from the shared content and included history, or share a current state without them.

#### What redaction does not cover

This is exact-value redaction. It is not a guarantee about:

- transformed or encoded output;
- a value a program prints in pieces, in part or respaced (a prefix, a suffix, cut columns, a separator between its characters), which can show the value to the model;
- a pattern search whose match count confirms guesses about a value;
- renamed credential files, screenshots or unknown common words;
- a program sending a credential over permitted network egress.

Use external credential storage for secrets that must never be available to project programs or the model:

- Keeping a secret out of the project is that control, and redaction is not.
- The protected list covers the operator's credentials outside projects and Resolute's own data.
- Keep secrets a session must not see outside the project folder."##,
        implemented_in: "tools::paths, tools::call, tools::beneath, sandbox::spawn, sandbox::landlock, cli::doctor",
    },
    Vector {
        name: "Network exfiltration",
        source: "Tool sends data to attacker",
        summary: "Where the host allows a network namespace, native tool programs reach the network only through an egress bridge that checks resolved addresses.",
        mitigation: r##"#### The egress bridge

- Network namespaces force native tool programs through the resolved-address-checking egress bridge.
- Public internet is open by default, and private addresses are closed by default.
- The operator can explicitly authorize an address and port in the egress allowlist.

#### Private-network leases

- A supported confined foreground Bash call can also ask for a lease bound to a private peer's address, port and transport.
- Resolute records the approval before issuing the lease, and dials only the pinned address.
- A lease cannot reach this machine's addresses, loopback, or protected cloud metadata endpoints.
- The terminal and dashboard can approve HTTP, HTTPS and TCP for the session, for up to eight hours.
- SSH-family calls, and approvals in paired private chats, cover one call.

#### SSH

- SSH uses a restricted agent relay and checks the server against trusted host keys.
- An unknown or changed host key stops the action and asks separately.
- Trusting a key requires the terminal or an Admin dashboard. Chats can only deny.
- Saving a key requires a fresh approved call to run the action.

#### Without network namespaces

- Landlock ABI 4 or newer restricts TCP connects to the daemon bridge port and supplies proxy variables.
- UDP, and another host on that port, remain unheld.
- `io_uring` is refused wherever a tool's network is closed, so it cannot be used to connect around the filter.
- Older ABIs do not enforce egress.
- Doctor and startup notices name these limits, and offer `resolute setup` for stronger isolation.

#### What the egress controls mean, in three cases

- **Where an unprivileged network namespace is allowed and the sandbox is on**, the egress bridge puts every confined tool subprocess in one and hands back a door the daemon holds. A tool reaches the network only through that door: that is enforcement.
- The container runtime Orchestrate drives is the exception to the bridge. Orchestrate commands run only in containers with networking off, so the egress allowlist has nothing to check there.
- An Orchestrate build also runs with networking off, but the container runtime itself fetches a missing image the build names, and any ADD URL, from any host. With `[network] egress_allowlist` set, a Podman build runs offline and a Docker build is refused.
- An exec into a session's container whose network mode is anything but `none` is refused.
- **Where the kernel refuses a namespace**, native tool programs use Landlock ABI 3 or newer for filesystem access. ABI 4 or newer restricts TCP connects to the daemon bridge port, whose proxy checks the effective destination policy, and creating a local UNIX socket is refused, while connected socket pairs stay available.
- In that case UDP, and another host on the bridge port, remain unheld. Older kernels do not hold egress, and the permission prompt still applies.
- **Where you have set `sandbox = false`**, the bridge is off by your own decision, and the same is true.
- In all three cases, the daemon's own calls to your model provider and your chat platforms are not held to `egress_allowlist`.
- Where the bridge is not in force, `egress_allowlist` is checked only against destinations a command names to a recognized network client or as a `scheme://address`. Any other program, including a project's own, reaches whatever it dials.
- That unchecked reach covers TCP and UDP with the sandbox off, on Landlock ABI below 4, or with seccomp only. On the Landlock ABI 4 path it covers UDP.
- On default Ubuntu 24.04, native tool programs use Landlock to protect operator files when supported. `resolute setup` offers an optional AppArmor profile to enable namespace isolation for complete network confinement.
- `resolute setup` offers that profile only for a binary installed where nothing but root can change it, since the profile is attached by path.
- `resolute doctor` reports which case is in force on the host in front of you, on its `Network egress` row.

#### Credentials in arguments and in the environment

- Before Bash (including background jobs), a hook command or a configured stdio server starts, recognized credentials in its arguments are refused, unless the operator explicitly allows the pattern match.
- Known credential values remain refused.
- Arguments are readable by other local accounts, so credentials belong in approved private files or the server's environment.
- Every program a tool runs, a stdio server and a hook command included, is given only a fixed set of non-secret variables from the daemon's environment, the names the operator lists under `[tools] environment` (the proxy settings by default), and what Resolute or the server's own configuration sets for it.
- An unlisted key exported in the shell that started the daemon is therefore not inherited by a tool.
- At startup the daemon log names each variable held back, without its value. Credential variables, agent, bus and display socket addresses, and a few internal variables are always held back and are not named.

#### Input to running jobs

- Text typed into a running job with Process is checked as a Bash command is, line by line, with lines continued by a trailing backslash joined.
- Rebel never suppresses the input question for an existing job whose filesystem is unheld.
- The job retains its actual launch boundary across session sandbox toggles.
- This conservative check also asks for input to unconfined non-shell jobs.
- A job with held filesystem access keeps the existing permission behavior."##,
        implemented_in: "security::egress, security::bridge, security::injection, sandbox::netns, sandbox::landlock, sandbox::redaction, sandbox::environment",
    },
    Vector {
        name: "Process escape",
        source: "Tool spawns processes",
        summary: "Tools run under seccomp and no_new_privs, and in their own PID namespace where the host provides one.",
        mitigation: r##"- With the sandbox on, a tool that runs a program runs under seccomp and no_new_privs.
- Where the host provides namespaces, it also runs in its own PID namespace with every capability but CAP_NET_BIND_SERVICE dropped, and sees the process tree of that namespace rather than the host tree; where it does not, tools share this machine's process tree.
- The file tools run inside the daemon, and the container runtime Orchestrate calls runs without these.

#### Cleanup

- What a session's tools leave running is marked as the session's.
- A normal end reaps it, except a background job and what that job started.
- A session kill or a daemon stop attempts to end tracked jobs and attributed descendants.
- A process that drops its session marker before the daemon observes it may remain unattributed.
- Failure to inspect or stop a recorded process is reported, and is not taken as proof that it ended.
- What a daemon that died left running is found through recorded tool lifetimes and stopped at the next start.
- A record that cannot be acted on is kept and named.

#### Canary rules

- A canary rule can pause or stop only a job of the session that set it, through that session's own tool permissions.
- A rule on a reading the machine cannot make, such as a temperature sensor it does not have, is never met.
- A pause or stop a rule makes is recorded with the rule's name from the canary record, which a model cannot supply.

#### Signals

- Stop signals go through a process handle bound to the recorded process. Where the handle cannot be used, the start time is checked just before a numbered signal.
- Pause and resume signal the job's process group by number, after its start time and group are checked.
- On a kernel without process handles (before Linux 5.3), the start time is checked just before the signal, and the session's sandbox line and doctor say so.
- Doctor says which applies on this host.
- The container verification does not exercise the older-kernel start-time fallback. Measure it on a kernel without process handles before relying on that path."##,
        implemented_in: "sandbox::seccomp, sandbox::spawn, sandbox::kill, sandbox::recovery",
    },
    Vector {
        name: "Privilege escalation",
        source: "Tool gains root",
        summary: "An unprivileged user namespace and no_new_privs keep a setuid program from raising privilege.",
        mitigation: r##"- Where the host provides namespaces, a tool that runs a program runs in an unprivileged user namespace.
- With the sandbox on, it runs with PR_SET_NO_NEW_PRIVS, so a setuid program in the tree raises no privilege."##,
        implemented_in: "sandbox::spawn",
    },
    Vector {
        name: "Kernel exploit",
        source: "Tool exploits kernel",
        summary: "A seccomp blacklist and the user namespace limit the kernel attack surface a tool reaches.",
        mitigation: r##"- With the sandbox on, a seccomp blacklist applies. What the syscall filter blocks lists it.
- Where the host provides namespaces, the user namespace a tool that runs a program is held in limits the kernel attack surface it reaches."##,
        implemented_in: "sandbox::seccomp",
    },
    Vector {
        name: "Symlink attack",
        source: "Tool follows symlink outside project",
        summary: "Writes walk each path component relative to a held descriptor, without following links.",
        mitigation: r##"- Symlink resolution in the permission system covers a tool's own path arguments.
- A path that writes without going through it is covered where it writes: direct agent-selected writes, snapshot restore, conversion parent creation and conversion placement.
- Each of these holds the project root and walks every descendant component descriptor-relatively, without following links.
- The project root itself is opened as the session found it, so a project that is a link, or sits below one, is written where the link leads.
- Coverage is per path, not a property of the product."##,
        implemented_in: "tools::paths, tools::snapshot, tools::beneath",
    },
    Vector {
        name: "MCP server compromise",
        source: "External server is malicious",
        summary: "Trust levels and permissions govern what the agent asks of a server, and only a plugin's server installed confined runs confined.",
        mitigation: r##"- Trust levels and the permission pipeline govern what the agent may ask a server to do.

#### Confinement is per server

- Confinement is per server, and it is not the ordinary case.
- A server an operator declares in config.toml is started unconfined, at the daemon's own UID, with no cgroup, no syscall filter and no egress door.
- Such a server can read the configuration, the credential file, the grant store and every session log, and open any socket, without asking the agent for anything. The permission pipeline never sees it, the way it never sees a plugin.
- Only a server a plugin provides, and that was installed confined, runs under seccomp with its declared egress enforced where the host supports the network bridge and its declared filesystem scope enforced. A confined server whose confinement this host cannot build is not started.
- Without an enforced network namespace, a confined server needing the egress bridge is not started.
- Only when the bridge cannot be set up does rebel.overrides.server_without_network_enforcement = allow in user configuration permit an explicitly unconfined launch with full account access.
- Startup and plugin status name that override.
- A supported host keeps confinement even if the fallback override is still set, and tells the operator it was not needed.
- Project and system configuration cannot authorize it.
- A server declaring no network keeps its syscall-enforced denial without the bridge.

#### What Doctor reports

- The `Configured server confinement` Doctor row counts configured stdio servers and says that they run unconfined by operator policy.
- The row names a hook or stdio server whose script or start folder sits inside a project listed on the Projects page, which agents can write.
- For a configured server, no confined form is offered.
- Doctor covers configured servers; plugin status separately reports the runtime enforcement state of plugin-provided servers.

#### What a server can offer the model

- Each tool is bounded: 8 KiB for a description and 32 KiB for an input schema.
- A tool past a bound, or with a name that is not a safe identifier, is not registered and cannot be called by name.
- A tool list that repeats a cursor, runs past 1000 pages or 64 MiB, carries a cursor over 64 KiB, or takes over 120 seconds is refused.
- How many tools a server offers is not limited.
- Above 32 tools in a session, the model finds them with FindTools, whose results pass the same session filter and description fence as declarations.
- A request carries at most 64 server tools.
- A call to a listed tool not yet found takes the same permission path as any other.
- A name no server listed is refused before anything is sent.

#### Calls and credentials

- A provider error sent back for a server's sampling request is redacted first.
- A standing grant answers a server's tool call only for the call's own class, and only when its pattern names no location, because an MCP call names no path.
- A remote server's `auth_token` or OAuth access token is sent only over https or wss, or over plain http or ws to a loopback address.
- A credential for any other plain address is refused before a request is sent."##,
        implemented_in: "mcp::client, mcp::stdio, sandbox",
    },
    Vector {
        name: "Skill injection",
        source: "Malicious skill instructions",
        summary: "Signing assigns a trust tier, an unverified skill is fenced and never auto-loads, and no skill bypasses permissions or confinement.",
        mitigation: r##"- Signing verifies package contents and assigns a trust tier.
- `install` refuses a package whose contents do not match, and an unverified one unless --allow-unverified is given and the operator types the package name to confirm. Signing does not gate admission otherwise.
- A skill directory placed by hand is admitted.
- In the operator's own skills folder, a hand-placed skill is labeled local.
- A skill a project carries unsigned is unverified. It is not offered to the model and reaches it only fenced as data. It never replaces a more trusted installed copy, but it does take the place of a built-in skill of the same name, and the session's start notices say so.
- Trust, `model_invocable` and declared path triggers decide automatic loading.
- An unverified skill does not auto-load.
- Instructions from any admitted skill still cannot bypass tool permissions or confinement.
- A skill's declared filesystem area is checked against where each path really leads, after its links are resolved."##,
        implemented_in: "skills::install, skills::eligibility, tools::call, sandbox",
    },
    Vector {
        name: "Resource exhaustion",
        source: "Tool exhausts system resources",
        summary: "cgroups v2 ceilings apply to each tool process, where the host delegates a writable cgroup.",
        mitigation: r##"- cgroups v2 resource limits apply to each tool process, where the host delegates a writable cgroup.
- A tool's memory ceiling is capped at the session memory budget when one is set. Nothing caps the total of a session's tools running at once.
- A host that delegates no controller is supported, and says so on the doctor row.
- A host that delegates a controller and then refuses a ceiling refuses to start the tool at all, so a limit the product could not set is never a tool running without it.
- Inside a confined tool's namespace the cgroup control files are read-only, for a plugin granted the whole filesystem too, so a tool cannot raise its own ceilings.
- Command discovery has a 4 MiB accounting budget for parsed text and candidates.
- Exhaustion is refused before execution by default, and the classifier override does not raise the independent argument and network reader's budget.
- The command-discovery accounting budget is not a wall-clock deadline."##,
        implemented_in: "sandbox::cgroup, sandbox::run, sandbox::catastrophic, security::injection",
    },
    Vector {
        name: "Daemon takeover",
        source: "Tool connects to the daemon to change settings, secrets or other sessions",
        summary: "The control socket and the MCP socket refuse any connection from a session's tool process tree.",
        mitigation: r##"- The control socket and the MCP socket both refuse a connection opened by a tool a session is running, or by anything that tool started, whatever the client says or presents.
- The daemon reads the connecting process from the kernel and places it against the tools it is running.
- The MCP token variable, and the variables that name the operator's desktop, agent and bus sockets, are removed from the environment of every tool process, even when the operator lists them.
- A tool therefore holds neither the credential the MCP socket asks for nor the address of another local service.
- Credential and approval changes refuse a recorded tool process tree before dispatch.
- MCP token generation, rotation and revocation also require the operator's own terminal.
- Token and device-key writers repeat the guard at their library boundary.
- The operator can make these changes from their own terminal, outside a session's tool tree.
- Both checks place a process by where it came from.
- With `sandbox = false` a tool runs as the operator's account. It can change these files without `resolute`, or hand a command to the user service manager or an open terminal multiplexer, which starts it outside the tool tree where neither check sees it.
- Keep the sandbox on wherever the MCP server is enabled."##,
        implemented_in: "daemon::accept, mcp::listen, sandbox::run, sandbox::environment",
    },
    Vector {
        name: "Lost or stolen device",
        source: "A paired phone, tablet or laptop is in someone else's hands",
        summary: "Every page needs the user password, wrong guesses are held per place, and lockdown suspends access away from the machine.",
        mitigation: r##"#### The user password

- Every approved browser has full access after entering the installation's user password.
- A paired browser remains approved and, like every browser, enters the user password at each open.
- A launch link authorizes first password selection.
- Every browser open or refresh requires the user password before calls or streams are served.
- Reconnecting a dropped stream, or renewing the token in that same open page, preserves its unlock through page-scoped in-memory capabilities.
- A new tab or browser cannot inherit the unlock from the device identity.
- The same password protects backups and lifts lockdown.
- Changing the password rewraps every registered folder key. If one folder cannot be rewritten, the folders already rewritten are put back, and any folder that could not be put back is named.
- A project organizes work, rather than limiting an approved operator's access.

#### Wrong entries

- Three wrong entries from one place hold every user-password act from that place, for thirty minutes, on disk.
- A place is one paired device, the pages of one launch link, or this machine's terminal and control socket together.
- Ten wrong entries from every place within thirty minutes hold every page and device, while this machine stays free.
- Only the operator's Linux `sudo resolute setup credentials` reset, in the exact form the dashboard prints, clears a hold early.

#### Devices, page tokens and launch links

- The dashboard approves new-device short codes and removes approved devices.
- A page's token and its spare launch link are accepted only from the address the page signed in from.
- A page closed without saying bye keeps its spare launch link renewable from that address, with that page's own token.
- That lasts until the daemon restarts, the page says bye, a lockdown withdraws it from a page away from home, or it is pushed out of the 64 launch links the daemon holds.

#### Lockdown

- Any signed-in dashboard can start lockdown, suspending devices and network chat platforms away from the machine.
- Local Unix-socket clients remain available.
- Lockdown suspends SSE and WebSocket MCP clients, including operator tokens: each such connection is told and closed when the lockdown starts.
- A connection opened while lockdown holds is closed the same way, and a call it was waiting on is not answered.
- Until a connection closes, its operational requests are refused, while protocol initialization and ping still answer under their usual authentication and rate checks.
- An SSE or WebSocket MCP client acts at most at write whatever its token. A mode switch that needs admin, such as turning on Rebel Mode, is therefore refused there, as is picking up a stopped session whose agent declares such a mode.
- No new permission questions are sent, and answers to earlier permission questions are ignored.
- Local Unix-socket and stdio MCP clients remain available.

#### Proxies

- An undeclared proxy or tunnel on this machine or on its home network that adds no forwarding header is indistinguishable from a page opened there, and can receive its home authority.
- So every browser behind it counts as home until `dashboard.behind_a_proxy` is set.
- A proxy on the home network that names the dashboard by a loopback address is treated as away.
- This setting is an operator responsibility, not automatic proxy detection.

#### The Canaries view

- The Canaries view a page reads shows each canary's target, reason and rules through its session's redactor.
- A web target's userinfo, query and fragment are withheld.
- In a web target, a path beyond `/` is replaced by `/...`, and an `@` beyond the host withholds the address.

#### Browser sign-in

- Browser sign-in uses a fresh device- and Origin-bound nonce signed with the device's own key.
- A submitted nonce is consumed before verification, so a captured completed sign-in cannot be replayed.
- Enrolling the device's own key retires its older secret.
- The same key is taken again until the page that enrolled it is heard from, so a lost answer does not unpair the device.
- Within that window a captured enrollment can be replayed, which HTTPS prevents.
- A hello for a device id the daemon does not know is answered like any other. Nothing is written to disk; its decoy entry is held in memory, expires after 60 seconds, and is the first dropped when a quota fills.
- One direct source address holds at most 16 waiting sign-ins, with at most four per device/source, 32 per device and 1024 overall.
- Proxied pages skip the per-address nonce quota and keep four pending sign-ins per device. All proxied pages share one quota of 64 in its place, and the 32-per-device and 1024-overall limits still apply.
- On a page served over HTTPS, or on the machine, in a browser with Web Cryptography and IndexedDB, the sign-in key is a non-extractable key.
- No page script can read that key out, though a script running on the page can use it while it runs.
- Elsewhere the key is kept in the browser's site storage, and the page's Access section says so.
- Plain HTTP still permits active relay and reading.
- The hardware device-key door is separate.

#### The device record

- What each device changes is appended to a record no page can erase.
- Each append normally drops entries older than 90 days.
- A failed trim keeps the older entries, and is reported in the daemon log.
- Copy the record elsewhere if a longer trail is required.

#### HTTPS for the dashboard

- When the dashboard listens on anything but loopback, it speaks HTTPS by default.
- Its certificate is an ECDSA P-256 certificate this machine makes for itself at the first start that needs one, valid for ten years.
- The certificate names the loopback names, the addresses the listener answers on, the names in `dashboard.served_as`, the machine's hostname and hostname.local.
- It is made again only when a name it must carry is missing or it no longer verifies.
- The daemon log and `resolute dashboard` say when it is made again, because each new one makes browsers warn again.
- The private key is mode 0600 in the data root, and is refused if another account owns it or can read it.
- The key stays on the machine: no backup or export carries it, with or without secrets.
- Nothing vouches for the certificate but its fingerprint, which `resolute dashboard`, `resolute doctor`, the pairing page and Settings show.
- A browser's first-visit warning is accepted safely only after comparing the fingerprint it shows with the one printed on the machine.
- Someone who answers in the machine's place before that comparison can relay the page.
- A plain HTTP request on the HTTPS port is answered with a redirect to the https address that carries no token.
- A page token that such a request carried was still sent in clear, so the daemon revokes it, and its log says so without printing it.
- These stay plain HTTP: a page on this machine (loopback to loopback), the dashboard bound to loopback, and a request arriving over a tunnel interface from that tunnel's range, which the tunnel is trusted to encrypt. A tunnel interface is one whose name starts with tailscale, wg or zt, as Tailscale, WireGuard and ZeroTier name theirs; a tunnel with another name is not recognized.
- `dashboard.tls = "off"` on a network address is refused unless the owner also sets `dashboard.plain_http_on_the_network = true`.
- The daemon log repeats that consent at every start, and `resolute doctor` shows it yellow."##,
        implemented_in: "daemon::levels, daemon::home_network, daemon::devices, daemon::device_record, daemon::browser, daemon::credentials, daemon::dashboard_tls",
    },
    Vector {
        name: "Acting on the house",
        source: "A model, or an instruction injected into what it reads, tries to unlock a door, open a garage, switch an alarm or camera off, or run an appliance",
        summary: "Each smart-home device has a low or high security record, and a high device is asked about on every call.",
        mitigation: r##"- Physical asks follow the named device's low/high security record in smart_devices.json, changed in Settings > Devices.
- Only the operator's configured MCP binding selects the name. A plugin's claimed type or call arguments cannot select a low record.
- High devices receive ordinary Allow/Deny for every call, without a PIN or password.
- Neither Rebel Mode nor a grant answers for a high device.
- Low devices skip the physical question, while other permission checks still apply.
- A call to a low device is asked as for a high one when its server declares no readable limits, its schema changed since approval, or the arguments fall outside the declared limits. Past its frequency allowance a call is asked or refused.
- A missing or unbound record defaults to high.
- A malformed, duplicate or unreadable record refuses the action with a repair instruction.
- Device tiers and their HTTP/CLI actions are not supported.
- Hardware-woken sessions and their descendants cannot act on high devices.
- An unknown origin fails closed for high actions, and causal-root burst limits remain.
- Agent home access remains separately checked.
- Write, Edit, Patch and Snapshot restore cannot change smart_devices.json, through the native operator-file guard.
- Bash is outside this guard, and depends on active filesystem confinement.
- An operator with direct account access can change the file.
- Native Wi-Fi integration is not provided, so an unbound device stays high.
- Unknown or misbound devices require the operator to repair the binding in Settings > Devices, not a model-supplied name."##,
        implemented_in: "daemon::physical_devices, session::turn, tools::call, sandbox::tiers, daemon::perm",
    },
    Vector {
        name: "A substituted release",
        source: "Someone who controls the release host, the network path to it, or the folder the binary is in offers a binary that is not a release",
        summary: "An update installs only a binary signed by an unrevoked embedded release key whose checksum matches.",
        mitigation: r##"- A TLS root added through SSL_CERT_FILE widens who counts as the network path to the release host, and can control the unsigned latest-version answer.

#### Installing an update

- An update installs a binary only when its minisign signature is from one of the build's embedded, unrevoked release keys and its checksum matches.
- The embedded keys are the ordered previous, current and next keys, and the verifying key is named.
- A key an authenticated revocation has retired does not verify.
- A build with no key installs nothing.
- The address is https only, and at most five redirects to absolute https addresses are followed.
- An update is complete only when the installed bytes read back as the ones verified.
- A binary in a folder this account cannot write is never replaced.
- The placed binary's digest is checked before it is run.

#### Rollback and recovery

- The replaced binary is kept, and put back when the new daemon is not running that file and answering within a minute.
- A rollback is complete only when the restored bytes match the saved copy and, when a daemon was running, the old daemon answers again.
- An update cut short before its new daemon was confirmed leaves a recovery record beside the binary.
- The next daemon start, `resolute update` or `resolute update check` then puts the previous binary back, or completes the outcome the check had already decided.

#### Packages

- The .deb and .rpm packages are built only from a binary the trusted release verifier accepts.
- The binary's signature must be from an unrevoked key of the release key set.
- The packager does not run the candidate before verifying it."##,
        implemented_in: "update::release, update::apply, update::service, daemon::updates",
    },
    Vector {
        name: "A backup taken away",
        source: "Someone who takes the drive or folder backups are written to reads it, changes it, or offers it back for a restore",
        summary: "Every piece of a backup is sealed with AES-256-GCM under a key that the user password seals.",
        mitigation: r##"- Every piece of a backup, its list of files included, is sealed with AES-256-GCM under a key that is itself sealed under the user password.
- The piece's name is bound in, so a copy read away from the machine shows no path or content.
- A changed, swapped or missing piece is refused by name.

#### Restore

- Preflight authenticates selected members before destination writes of restored file contents.
- Restore setup can create lock or progress records.
- Chunks are authenticated again while writing, so corruption after preflight can leave a partial restore.
- A partial restore is reported as partial, and is resumable only for the same snapshot.
- A restore refuses while a daemon is running on the data root it would replace.

#### What stays on the machine

- The key the daemon backs up with unattended, and the generated Telegram webhook secret, stay on the machine and are never in a backup or an export.
- The shared archive policy also leaves user-password verifiers, approved-device records, backup metadata and installed skill approvals on their original machine.
- Import and restore drop those records, even from older archives.
- Default output excludes the configured MCP TLS private identity and its hard-link aliases.
- An export with secrets may carry that private identity.
- Public signing keys remain portable, and are disclosed before plain-import confirmation.
- These are specific exclusions, not a claim that every arbitrary credential file is recognized."##,
        implemented_in: "backup, daemon::backups, daemon::credentials, daemon::dashboard_tls",
    },
    Vector {
        name: "Hook command",
        source: "A command the operator configured or approved runs on their machine",
        summary: "Hook declarations belong to the operator alone, other hooks are shown before they run, and a hook that can stop an action fails closed unless the operator sets fail_open = true on it.",
        mitigation: r##"- A hook declared in configuration runs with the operator's own access, rather than inside the confinement a tool process gets.
- The file that declares one is therefore the operator's alone: a write tool is refused it, and a project's own copy is not read.
- A hook a package declares is shown in full before that package installs, unless it is core-verified.
- A skill's skill_loaded hook that was not approved at install is shown in full and asked about the first time the skill loads in a session. That applies when the skill was placed by hand, or its command changed since.
- The answer holds for that session, and a refusal loads the skill without the hook's output.
- Skill-loaded hook commands use the session's Bash tool pipeline and its active permission and confinement policy.
- Configured lifecycle hooks do not use that confined tool path.
- No hook is on the tool surface, so the model cannot call one.
- The operator's own hooks on pre_tool_call and pre_bash_command do fire around the model's calls.
- Each fire is recorded as a hook_fired event carrying what the hook answered, or the reason it did not answer. If the session's event log cannot be written, that fire goes unrecorded.
- A hook at a position where it can stop an action fails closed: one that does not answer stops the action, unless the operator's entry for it sets fail_open = true."##,
        implemented_in: "hooks::runner, contribution::approval, session::turn",
    },
];

pub fn vector(name: &str) -> Option<&'static Vector> {
    VECTORS.iter().find(|v| v.name == name)
}

pub fn published_section() -> String {
    let mut out = String::from(THREAT_MODEL_INTRO);
    for v in VECTORS {
        out.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            v.name, v.source, v.summary, v.implemented_in
        ));
    }
    for v in VECTORS {
        out.push_str(&format!("\n### {}\n\n{}\n", v.name, v.mitigation));
    }
    out.push_str(SECTIONS);
    out.push_str(&published_syscall_blacklist());
    out.push_str(PROMPT_LIMIT);
    out
}

const THREAT_MODEL_INTRO: &str = r##"
## Threat model

The agent is the threat surface. A model instructs it, and that model may produce adversarial output:

- prompt injection from tool results, or from what a canary watches;
- malicious skill instructions;
- a compromised MCP server.

The sandbox must therefore contain tool execution even when the agent is compromised.

The table summarizes each threat vector. A subsection for each vector follows it with the detail.

| Vector | Source | Mitigation | Implemented in |
|---|---|---|---|
"##;

const SECTIONS: &str = r##"
## Folder permission identity

A folder grant is pinned to the folder that was approved, by its filesystem id and inode.

### What is pinned

- Folder grants retain the approved filesystem id and inode in configuration and grant serialization.
- Bash mounts and native Read, Write and Edit checks require that same folder, for wildcard and exact scopes.
- Exact-file scopes pin the nearest existing parent directory, so atomic file replacement within the approved folder remains usable.
- A newly created closer parent directory requires approval before that permission is reused.
- Approval captures identity before the question, and checks it again after the answer.
- Native folder answers inside a project keep their canonical location.
- Batched read answers retain pins until each call uses them.
- Configuration narrowing and grant serialization retain each restricted scope and its approved folder identity.
- Loading a configuration retains the saved filesystem id and inode.
- For folder grants, the filesystem id and inode are retained; birth time is not retained.

### Scopes and Always

- Exact-file and narrow-pattern scopes can be approved for the call or session.
- Always remains limited to concrete folder scopes.
- The operator can choose Always for a concrete folder scope to pin its current safe folder in configuration.
- Relative templates remain inert. Always for a concrete canonical folder saves that approved scope alongside them.
- An unusable saved scope falls back to an exact-file question, and a notice naming the row and its actual cause.

### Older rows

- Legacy concrete relative, exact-file and narrow-pattern rows without an identity ask again, without widening their scope.
- Global no-location policy rows retain their existing behavior.
- Legacy device/inode rows remain inert until the operator approves them again. Always saves the new pin.

### Limits

- The project and grant checks use one filesystem-id reader.
- A zero or unavailable filesystem id falls back to the raw device number, which can still require approval after renumbering.
- A reboot or remount that renumbers devices does not invalidate a grant whose filesystem id and inode are unchanged.
- A folder whose filesystem id or inode differs requires the operator to approve its current safe directory again.
- A deleted folder recreated with the same filesystem id and inode is not distinguished by this pin. Inode reuse is a residual limitation.
- Filesystem id and inode matching is the folder identity check. It does not establish a project's stable identity or authorize a project move.

## Cost and destructive-command boundaries

### Cost

- Operator sessions and their spawned children have no cost limit.
- Named agents have shared daily and monthly cost budgets when their manifests declare them.
- Chat answered by the install's own agent stops once it has spent `platforms.chat_daily_cost_limit` or `platforms.chat_monthly_cost_limit`, when either is set.
- Resource ceilings and tool call budgets are separate controls.
- An in-flight call can exceed the remaining cost allowance before its final cost is known.
- An agent's counted spending is kept under the data root, outside every agent's own folder, when the agent is uninstalled.
- That spending is restored when an agent of that name is installed again, so reinstalling does not reset a budget.
- A spending override is never carried over, and must be granted again.

### Disk writes

- Disk-write coverage combines command classification with the active filesystem boundary, including Landlock when namespaces are unavailable.
- The shell readers judge plain command shapes and known disk-device destinations, ask about unsupported shapes and do not decode disguises.
- Unreadability alone is a hard refusal only for a network command whose destination or execution source cannot be checked under an explicitly configured egress allowlist.
- Readable root and home deletion floors and ordinary filesystem, credential and network refusals remain in force.
- A destructive command whose operand or option cannot be read requires the user password, including under Rebel with a saved allow.
- A find whose own options cannot be read is asked as an unreadable program.
- These checks are not a complete semantic analysis of arbitrary programs.
- Namespace mounts hide ungranted devices, and the fallback Landlock policy restricts filesystem access where supported.
- A disabled sandbox, unsupported filesystem isolation or an explicit grant to a device changes that boundary.
- The command classifier alone is not a universal disk-write prohibition.

## Verification scope

The sandbox escape ledger attempts an attack on every threat vector above and records a verdict for each.

- A ledger pass covers only its selected attempts under the reported host conditions.
- The kernel-exploit row exercises selected syscall-filter refusals, not a general kernel-vulnerability test.
- The container drive requires a usable namespace/tool tree and delegated cpu, memory and pids controllers; a preflight refusal is not a measured attack.
- A diagnostic run with relaxed prerequisites cannot establish the missing enforcement.
- Review the actual row verdicts and host prerequisites, and measure the intended release and deployment conditions, before relying on coverage.

### The release build

The published release is a static musl build. The ordinary test sweep runs a glibc build, and the musl-specific checks run in the container scripts. These differences touch the controls above:

- Host names resolve from /etc/hosts and DNS only, without the system's name-service modules, so the egress checks see what that resolver answers.
- An account known only to the system's account lookup is found through `getent`.
- A program without a `#!` line is refused the same way on both builds.
- Folder birth times are read through statx on both builds.

## Provider checks from a page

- A page at Write may ask the daemon to check a listed provider endpoint or an address already configured by the owner.
- Checking another address requires Admin, so a Write page cannot choose arbitrary addresses on the owner's network for the daemon to probe.
- A check sends only the key supplied for that check, never the stored provider key.
- The refusal names the manual's Checking an address procedure for the owner.

## Bash when the sandbox is disabled

With the sandbox disabled, Bash still gets an automatic filesystem boundary where Landlock ABI 3 or newer is available.

### The automatic boundary

- With sandbox disabled, every Bash call without an operator answer recorded for that call gets an enforced filesystem-only Landlock boundary on ABI 3 or newer.
- This includes allowlisted calls, with Rebel either on or off, and unanswered background Bash.
- The layer permits the project, session scratch, explicit filesystem grants and existing system runtime reads.
- PATH entries that expose protected places are dropped.
- The project rule does not hide credential-named files inside the project.
- The boundary does not change HOME, TMPDIR, seccomp or network policy, and closes inherited non-stdio descriptors at exec.
- A failed decision-time probe or ruleset build asks the operator.
- Without ABI 3, the operator must turn the sandbox on when namespaces are available, or run setup and doctor to establish confinement. An explicit answer may instead authorize that call as configured.
- A build or installation failure at launch refuses the command, with no unconfined retry.

### Hard links

- The automatic boundary is a directory boundary, not file ownership.
- A file that a process outside the boundary hard-links into the project is read through it.
- With the sandbox on, only programs outside Resolute can do that.
- With the sandbox off, it also includes every command you approved, which runs unconfined and could read that file directly anyway.
- A command inside the boundary cannot create such a link.
- A hard link already present when Resolute checks the command makes it ask.

### Sockets and work handed off

- It does not close local Unix sockets: a call inside it can still connect to the daemon's control socket, where the daemon refuses any process in a session's tool tree.
- A call can hand work to the user service manager or an open terminal multiplexer, which starts it outside both the boundary and the tool tree; keep the sandbox on wherever this matters.

### Calls the operator answered

- Calls the operator explicitly answered retain the configured sandbox-off execution.
- Such an answered call runs as the same account outside the boundary, and can read the daemon's environment through /proc.
- A key in the shell that started the daemon can therefore reach it. Keep secrets out of the daemon's environment by starting it from its unit.
- A process inside the automatic boundary cannot read the daemon's or another host service's environment through `/proc/<pid>/environ`.
- Their own environment remains subject to the existing environment policy.
- When the automatic boundary is unavailable, the question names another process's protected data and environment reach.
- The daemon remains dumpable, because doctor inspects its executable through /proc.
- Arbitrary other same-uid programs are outside this tool boundary.

### Code that runs later

- Project writes can prepare code that runs later outside a tool's boundary.
- For example, a command can copy an executable into `.git/hooks`; the operator's later Git invocation may execute it without Resolute's confinement.
- This applies with the sandbox enabled too.
- The operator must review repository hooks and other executable project changes before running them from their own shell.
- Filesystem confinement is not a promise that writable project content is safe to execute later.

## What a canary reads

- What a canary reads from a web address or a watched file reaches the model only as fenced data.
- A live or resumed session records it in the taint ledger by what the canary watches.
- An agent woken after its session ended records it as an untrusted task.
- A later call naming an address, path or command from it therefore normally needs a permission question.
- Rebel Mode can suppress the ordinary taint prompt; the taint ledger is not independent containment.
- A session a canary wakes with nobody attached runs under its own mode and permissions.
- A question it asks waits for the owner for `limits.question_timeout_minutes`, or 10 minutes when that is not set.
- The question is then denied as unanswered, and the session lets go of its place.
- An agent's wake is unattended, so its questions are refused.

## MCP network access

### Listening

- Network access is off until the owner switches it on.
- The door listens only on the home network and the VPN interfaces and ranges the owner names.
- A public source address is refused.
- Connections are encrypted where the device supports it, and plain connections are allowed only after the owner confirms the warning.

### Tokens

- A token is bound to the address it first signed in from, and is refused elsewhere until the owner approves.
- One live connection is allowed per token, and two holders of one token are both refused.
- Where the device supports it, a device-held key proves possession on every connection.

### Limits and bans

- A source that is banned, untrusted or already has an unfinished handshake is refused before transport negotiation.
- One source holds at most one unfinished handshake and eight connections per transport.
- Each transport holds at most 256 connections.
- Three failures within ten minutes ban that address for an hour.
- An IPv6 /64 is banned only after failures from three of its addresses, and that ban can take the whole home network.
- Loopback addresses are never banned by address.
- Reservations and bans survive a restart.
- A reservation for a token that no longer exists is released at start.
- A loopback connection is counted by the account that opened it, as the local socket is.

## Limited MCP clients

### Project grants

- A limited token's memory reads, session listings, live events and replay are held to its owner-issued canonical project grants.
- A limited client's memory.search and memory.summary read only the named project's partition, never an agent's.
- The stored memory key must match the canonical project checked.
- Missing metadata, missing directories and redirected project paths refuse access.
- A token without project grants reads no memory.
- Rotating a token preserves its grants.
- To change a token's projects, the operator issues and installs a replacement token, then revokes the old one, as described in the manual's MCP section.
- `roots/list` returns only canonical exposed roots in a limited token's project grants. Operator and monitor clients retain the configured root view.
- Non-UTF-8 canonical project paths cannot identify a limited grant, and are refused.
- The prompt-library grant reads the whole library under the data root; projects do not partition that library.

### Tools and messages

- The tools allowlist remains required.
- The allowlist is checked against the tool a call names.
- A granted tool that runs other tools (Spawn, Orchestrate, Bash, CodeExec, Process) reaches whatever the session's own permissions allow. Grant those to a limited token only as you would grant the session itself.
- A message a token's call sends from an operator session goes out as the operator and is asked.
- Under Rebel Mode that message is not asked, and the queued message records that no one approved it individually.
- These service-token grants do not assign device levels: every approved browser has full operator access after password sign-in.

## A kept record of changes to security controls

Resolute keeps a permanent record of every change it makes to a security control.

- Every change made through Resolute's commands or the dashboard to a setting that decides a control is written to the daemon log, and appended to `security-changes.jsonl` under the data root, one JSON line each with the time it was made.
- Those settings are the sandbox, the Rebel Mode overrides for irreversible commands, network, plugins, hooks, grants, secrets, file permissions, the MCP servers this machine runs and the MCP server it offers, the Bash allowlist, the allowed and disallowed tools, who on a chat platform may drive an agent or answer its permission questions, where the page listens, and what redaction leaves in.
- Every publisher key added, replaced or removed, and every spending override granted to an agent, is recorded the same way.
- A change made from a paired device names that device.
- The daemon log is deleted on its retention schedule. This file is not, and is kept until the operator removes it.
- If a line cannot be appended, the daemon log says so.
- A hand edit of the configuration file, or a change another program makes to it, is not recorded here.
- A standing permission saved by an Always answer to a permission question is recorded in that session's events, not here.
- Turning Rebel Mode on or off in a session is recorded in that session's events as a mode_change, not here.

## Sign-in, approvals and local recovery

### The user password and pages

- There is one user password backed by the installation's password verifier.
- A launch link permits first password selection.
- A newly approved browser still enters the password, and every open or refresh asks again.
- Reconnecting or renewing the same open page keeps its unlock.
- The page token and single-use spare are held only in that document's memory, bound together and to its address, and checked against revocation and lockdown.
- A new page cannot inherit the unlock from a paired device.
- Password change or Linux reset advances the verifier generation, and relocks existing pages, including on renewal.
- A stolen unlocked browser still has full access. A password is not protection from an active compromised signed-in page.
- Use HTTPS, and compare the certificate fingerprint on the machine.

### Devices

- Pairing uses a short code approved by an already signed-in dashboard.
- Approved device pairs retain their approval.
- Devices with a stored watch-only record receive a one-time full-access notice with Remove.
- Remove an approved device in Settings.

### Wrong-password holds

- These entries are counted where they are typed: dashboard sign-in, password change (dashboard and `resolute setup credentials`), destructive password approvals, accepting a held project (page and terminal), removing a project by its id (terminal), lockdown lift, and backup configuration/CLI initialization and forgetting.
- Three wrong entries from one place hold that place for thirty minutes, persisted on disk.
- Ten from every place together within thirty minutes hold every page and paired device, while this machine's terminal stays free.
- A place is one paired device, the pages of one launch link, or this machine's terminal and control socket together.
- A spare link or renewal keeps its place, and a device signing in again keeps its own.
- Only the operator on this machine makes a new launch link, and only a signed-in page or this machine's terminal approves a new device, so someone without the password cannot make new places to buy attempts.
- A lost device can therefore hold only itself, not the owner's other pages.
- The cost is a ceiling of ten guesses in thirty minutes across all places, instead of three.
- The correct password clears its place's unheld count, but cannot clear an active hold.
- A backup-key-locked password recheck verifies a concurrent change without spending a second allowance.
- Only the Linux recovery below clears a hold early.
- While every page and paired device is held, an automatic restart after a settings save waits for that hold to end, and an update's restart is refused, because the restarted daemon would lock every open page. The page says why. A hold on a single place does not delay a restart.

### Backups and offline guessing

- Offline backup-folder decryption is outside the installation counter.
- Anyone holding a copy can make offline guesses at the rate the key derivation permits.
- Protection depends on that derivation and on password strength, with a twelve-character minimum for the user password.
- Choose a strong password, and keep folders copied off the machine protected.
- Password changes rewrap all registered backup folder keys.
- Disconnected folders keep recovery pending and are named, rather than silently losing access.

### Changing and recovering the password

- Changing the password requires the CURRENT password.
- The current password is rechecked under the key locks before replacement.
- A stale password, or an existing person key that cannot be opened, refuses the change.
- Forgotten-password recovery requires effective uid 0, through the `sudo RESOLUTE_HOME=<data root> resolute setup credentials` command every refusal prints, with resolute's full path where sudo's search path would not find it.
- Recovery resets the installation of the account that ran sudo (its home's `.resolute`, or the same RESOLUTE_HOME for a custom data root), with all registered drives connected.
- Root recovery preserves the existing data owner's file access.
- When a Projects person key exists, Linux recovery asks for its earlier password, and rewraps that key when it is supplied.
- Leaving it blank resets sign-in only, and preserves the sealed key. A replacement identity needs fresh project invites.

### The attended guard

- Credentials setup and `resolute dashboard` launch-link minting use the shared attended guard.
- Piped credentials are refused.
- Kernel tool cgroups, plus recorded process ancestry and lifetime, identify tool trees even after an environment variable is removed and a pseudo-terminal is created.
- RESOLUTE_TOOL_OWNER and a TTY alone are not boundaries.
- A process outside recorded ancestry, a compromised same-account daemon, or root is outside this guard. It is not general account isolation.

### Restarts

- A restart locks every open page, which then asks for the user password again on its lock screen.
- A request a page made while the daemon was restarting is replayed only within 600 seconds.
- A replayed request is rechecked for lockdown and for the access its sender now holds, including the access a file-reading grant or a mode in a held start needs.
- An expired request is kept for seven days for review, and then removed.

### Where the password is asked

- Resolute asks for the user password only in its own password fields and at the terminal.
- Its password fields are the lock screen, an approval card that shows the command, and the settings, lockdown, backup and project forms that need it.
- It never asks for the password in the chat, so a chat message that does is not from Resolute and is not to be answered.

### Lockdown

- Lockdown can be started from a signed-in dashboard.
- Lifting it requires the password at home from an unsuspended device, or the local CLI.
- An away or suspended device's unlock or lift is refused before password verification, and spends no attempt.
- Forwarding headers and tailnet peers count as away.
- Headerless local and home-network proxies remain the residual described under Lost or stolen device; set dashboard.behind_a_proxy for them.
- Local Unix-socket operator access remains available.
- Network chat and streaming clients are suspended, and are not a mechanism to recover access remotely.

### Commands that need the user password

- The broker's needs_user_password flag marks only Recursive delete root, Recursive delete home, Force-format, DD to disk, Mass system chmod, Delete user account, Unreadable destructive command, Unreadable command authority and Hidden destructive interpreter code.
- Hidden destructive interpreter code is a destructive body handed to an interpreter where the command itself does not show it, such as through a forwarding shell function or standard input.
- The question for each of these shows exactly what runs, and checks the user password.
- A piped Screen route refuses instead of accepting a phrase.
- An Unreadable destructive command needs the password when a named destructive operation has an unresolved operand or unsupported command shape.
- Unreadable command authority needs it when an unresolved executable or command prefix runs without filesystem confinement.
- Both retain the raw command in their question, and require the password in ordinary mode and Rebel, including with a saved `allow`.
- The operator can rewrite the command into a supported literal form, or deny it.
- Other type-backs retain their literal phrase.
- High-security physical-device asks remain ordinary Allow/Deny.

### Under Rebel Mode

- Under Rebel, a saved `allow` override no longer skips the password for Mass system chmod, Force-format, DD to disk or Recursive delete home. It acts as `confirm`, the settings no longer offer it, and a written `allow` is refused.
- `blocked` still refuses them.
- Recursive delete root, Fork bomb and Shutdown/reboot still honor a saved `allow` under Rebel.
- Normal-mode catastrophic refusals and Rebel confirmations differ.
- The classifier is not semantic analysis of arbitrary code.
- The operator changes posture through the mode controls and operator-only Rebel overrides.

### Turning Rebel on

- rebel.on needs the session's control and an Admin-capable principal, validates REBEL exactly as /rebel does, and refuses ended or unreachable sessions.
- The session thread applies it even while a question is pending, records mode_change with the operator, and updates bypass/status.
- Only eligible pending ordinary questions resolve as not_asked/rebel_profile.
- Password, identity, high-security and retained confirmation questions stay asked.
- The reply carries the confirmation once.
- rebel_warning, rebel_question and rebel_confirmed are structured kinds, not text matching.
- A local trusted control-socket client can request the same activation.
- Typed REBEL is deliberate consent, not protection against an already authorized malicious local client.
- Turning Rebel off reaches live sub-agent descendants.
- Turning Rebel off is not rollback of work already done.

## Internet access and program grants

### Destinations

- The absence of `[network] egress_allowlist` opens public destinations on every port, including 25.
- An explicit [] admits no destinations through the allowlist.
- An unreadable configuration gives no egress.
- Only operator configuration can set a standing destination policy.
- A recorded operator approval can open an eligible private-network call, subject to any active skill fence.
- These addresses are closed by default: private, loopback, link-local, unspecified, IPv4 broadcast, CGNAT, site-local IPv6, 192.0.0.0/24, and cloud host/metadata addresses including 168.63.129.16.
- Checks use resolved addresses, reject this machine's current interface addresses including public IPv4/global IPv6, and pin the checked address before connecting.
- A permitted hostname alone leaves its private DNS answer closed.
- An eligible call needs private-network approval, or explicit authorization of the literal IP and port.
- The search provider the operator configured in `[web.search] base_url` is reached on this machine or the private network when it is written as a literal address or `localhost`.
- A search provider written as a hostname is held to the same private-answer check.
- Interface enumeration fails closed.
- NAT hairpin access through a router's public address cannot be identified from local interfaces. Use an explicit destination restriction or host firewall when that route must be closed.

### Recording and scope

- In a session, WebFetch and tool bridge attempts record session/call, host, port, address and refusal decision, without URL paths or bodies.
- A connection a session cannot record is refused before dialing, with a structured stderr/service-journal fallback.
- Public access is not exfiltration prevention: a compromised model may send data to a public recipient if its permissions allow.
- Namespace/Landlock limitations, UDP and the fallback bridge-port gap remain as stated under Network exfiltration.
- sandbox=false removes confinement.
- Provider inference and chat-platform daemon transports are separate from tool egress.
- Auxiliary WebSearch respects the effective tool policy.

### Session program grants

- Session program grants cover only a small literal allowlist of non-command-running programs.
- Each program other than the shell built-ins echo, printf, pwd, true, false and test must be found on the launch PATH, or for Git at /usr/bin/git, in a root-owned system utility directory that neither its group nor others can write, along the resolved path too.
- Each must be given safe arguments (printf's `-v` and `%n` are refused).
- These conditions are checked at both offer and reuse.
- Interpreters, wrappers, deleting/copying programs, command-running options and dynamic shell text do not acquire this scope.
- A grant answers eligible questions, not arbitrary code or private-network access.
- Review or revoke grants in the session's permission controls or CLI.

### Git reads

- Git returns to this scope only for guarded literal status/log/diff/show/branch/tag/rev-parse reads.
- Native Git, Snapshot state inspection and single literal Bash/Process Git reads use /usr/bin/git with GIT_CONFIG_COUNT/KEY/VALUE overrides bound at launch.
- These reads run with no filesystem monitor, hooks, pager, external diff, textconv or recursive submodules, and no optional locks.
- A no-subprocess/no-network seccomp layer blocks helpers even when repository configuration changes after preparation, including under a general sandbox waiver.
- A read requiring a helper fails.
- Compound or wrapped reads, and Git writes, keep ordinary execution questions.
- If the guarded launcher or syscall filter is unavailable, the read is refused rather than falling back to an unguarded read.
- Doctor and setup identify Git missing from the host PATH, and missing host isolation. They do not check /usr/bin/git itself. An installation with Git only elsewhere cannot silently use it: these guarded reads fail instead.
- These controls do not make executing project tests safe.

## Managed tools and search

### Managed tools

- Managed dependencies live in the data root's tools/ directory.
- Descriptor-relative no-follow preparation checks ownership, permissions and root identity.
- An approved installer receives a writable private staging copy.
- Publication replaces the shared folder only after review, while ordinary calls see it read-only.
- No neighboring secrets or system package directory is lent.
- Package programs inherit the session's confinement, resource and egress policy.
- The installer still executes third-party code, and persists it into later sessions. Approval is not a package audit.
- The operator installs missing system dependencies with the command Doctor or setup names.

### The managed-install guard

- The release's managed-install guard appends tools bins after the system PATH, keeps system Python packages ahead of the user site, and prevents user-site .pth startup hooks outside the installer.
- Literal pip --user, python -m pip --user, and global npm install/update/uninstall use the named tools-folder approval.
- That approval grants no other destinations, and no dynamic or fetched shell text.
- Installs remain asked under Rebel.
- Installs are refused after untrusted content is on the session's taint ledger; use a fresh session.
- Installs are staged in a private copy, and published only after a second review question naming the added executables and startup hooks.
- The question and result disclose added executables and startup hooks, with separate approval for a system-name collision.
- Only the literal install forms receive this review.
- Common alternative install spellings, and a command that sets the managed user base or npm prefix, are refused before they run.
- Installs reached through a shell or command wrapper, a variable, interpreter code or a notebook remain held only by the read-only boundary, which sandbox = false removes.
- Where that boundary is not in force, a tool launch is not given the tools folder as its Python user base or npm prefix, so such an install lands outside the shared folder.
- An explicitly selected installed program remains third-party code, and sandbox=false cannot supply the read-only or reach boundaries.
- Inspect or remove managed packages through the tools folder and the operator terminal.
- A shared install changes code available to future sessions, even when it cannot shadow system programs.

### Search

- Automatic search prefers an explicitly configured provider, then OpenRouter search when the model/provider and existing key support it, otherwise a detected local SearXNG, otherwise best-effort DuckDuckGo HTML.
- The local probe is limited to 127.0.0.1:8888.
- The probe checks generator metadata and the listening socket's kernel owner (same effective uid or root) at discovery, and checks the owner again before a query.
- The probe is not trust in any page on that port. A same-account or root malicious listener is still outside the ownership check.
- Public provider and fallback queries disclose the query to that service.
- Results remain untrusted content, and may be unavailable.
- WebSearch reports the engine. Automatic search through OpenRouter charges its usage to the session or agent; a configured provider's usage is not counted.
- OpenRouter requests Exa with at most five results. Its price is not a verified fixed quote.
- Change provider with /web-config, use operator [network] egress_allowlist to restrict destinations, or install SearXNG locally.

## Memory, identity and platform files

### Memory partitions

- Operator sessions without a project use the shared partition; project sessions can use shared plus project memory.
- Agent sessions read the shared shelf only when the operator explicitly grants shared-memory access to that installed agent, and they never write it.
- Without that grant, an agent session's memory searches and lists omit the shared shelf.
- The operator decides what belongs on the shared shelf. Use project- or agent-specific memory and compartment controls for material that must not be shared.
- A memory note grants no authority.

### Recall

- Recall runs only for the operator's own prompts, not wakes, platform delivery or agent messages.
- The model picker is redacted, stoppable, charged and logged, with bounded selection and a ranked fallback.
- Recalled topic, description and body are fenced as Agent data.
- Writer-supplied text is never an authoritative heading.
- A memory this installation's agents saved, recalled or read with the Memory tool does not mark the session as holding untrusted content, so the identity and managed-install paths stay open.
- The addresses and paths in such a memory are still recorded, and a command that acts on one raises the same permission question as content from outside.
- Taint can require a permission question but is not independent containment, and Rebel can suppress ordinary taint prompts.

### identity.md and protected files

- identity.md affects every session's system text.
- Settings > General > Identity edits it.
- The operator's memory identity action always asks, including under Rebel, and refuses once the session holds untrusted content.
- Named agents cannot write it.
- Native Write/Edit/Patch and Snapshot restore refuse identity.md, the protected memory store and smart_devices.json, like operator config and secrets.
- The device record is changed in Settings > Devices.
- The memory/identity path guard and the device-record guard recognize the configured data root and conventional .resolute ancestors.
- This native path guard does not inspect Bash: only the active filesystem sandbox prevents shell writes into the data root.
- With confinement absent, Rebel asks for operator approval whenever the command touches protected data or its reach is unknown.
- On confined hosts, existing Rebel behavior and explicit grants still apply.
- Direct same-account access is not excluded by a file-tool rule.

### Page uploads and downloads

- Page uploads and downloads remain authenticated and session-bound.
- File names reject separators, `..`, NUL and line breaks.
- A session retains at most 128 files and 32 MiB, so one upload is at most 32 MiB.
- Attached files are kept in the session's working folder under `.resolute/attachments/<session id>/`, which holds a `*` .gitignore.
- The daemon makes each folder there, and each file, beneath held descriptors without following a link (O_NOFOLLOW per level, the file O_CREAT|O_EXCL).
- The daemon never replaces an existing file, and reserves disk on the volume it writes the file to.
- The file is kept in the session's folder in the data root instead, and the notice says so, when the working folder is read-only, missing, unwritable or itself a link, when there is a link on the way, or when a .gitignore there holds anything but `*`.
- In the data root, the session's own Read, Grep and Convert source reach it without a question.
- The 128-file / 32 MiB ceiling counts both places together, including files the agent wrote into the attachments folder.
- Attachments in the working folder are reachable by confined commands like any project file, and are not in Resolute backups or exports.
- Removing the session removes them without following a link.
- Downloads require an offer from that session, and recheck path identity and hard-link aliases.
- Downloads preserve only a fixed raster/audio/video preview MIME allowlist. Other files download as application/octet-stream, so active HTML/SVG/XML/scripts are not rendered inline.
- Declaring a MIME type is not proof of safe content.

### Files from chat platforms

- Telegram, Discord and Slack inbound files are fetched only for platforms.allowed_user_ids, or the peer of a private conversation in platforms.allowed_chat_ids.
- That is checked at fetch, using the recorded sender, for polling, webhook and restart-waiting work.
- Unlisted senders' files are not fetched.
- Fetch follows lockdown and pause checks, uses only fixed platform file hosts over HTTPS or the operator's configured API base, follows no redirect, and carries a bot token only where required.
- An operator-provided API base deliberately changes that host and transport trust boundary.
- Declared and streamed sizes are bounded at 32 MiB per file. A file is kept only within the session's remaining ceiling, with the same upload-name and storage rules.
- These files are kept under a from-platform/ subfolder of the session's attachments.
- Every session reads any file under such a folder as untrusted content, whether by its path, through a link, or in a search of a folder holding one (looked for within a bounded walk).
- That decision is recorded in the session log, so a replay after a restart keeps it.
- The mark is by place. A move out of the folder by another session, a hard link or a copy is not marked where it lands, which is the general limit of path-based marks.
- Offers attach only in a private conversation with an allowed person. Groups get a dashboard or session pointer.
- Platform-specific send ceilings apply. An allowed family member without dashboard access needs the private conversation.
- Change these identities and destinations in operator platform settings.
- An allowed recipient can copy a delivered file. Platform storage and compromise are outside Resolute's containment.

### Chronicle request snapshots

- Chronicle model-request snapshots keep redacted message and tool payloads in the session cache, source-marking non-operator user-role content.
- Images retain metadata and digests, not image bytes.
- Request headers and provider keys are not request-message fields.
- Recognized-secret redaction is not a promise that arbitrary confidential prose is removed.
- The cache survives cabinet clearing, travels with session backups and exports, and lasts until the session is removed. Protect the data root and exports accordingly.
- Snapshot storage failure is reported without stopping the model turn.

## Chat-platform control and approvals

### Admission

- A chat sender is admitted only in a conversation listed in allowed_chat_ids, and there when listed in allowed_user_ids, or as the peer of a private conversation when no user list is set. In the operator's paired private chat, only the paired owner is admitted.
- Private means a Telegram positive id, a Slack D... channel or a Discord DM.
- A sender's own words are unfenced in a private conversation, or anywhere when the sender is on allowed_user_ids.
- Forwarded text is always fenced.
- Set allowed_user_ids and allowed_chat_ids in the operator's platform settings.
- Admission does not protect against a compromised allowed account, or turn forwarded content into operator instructions.

### Approvals

- Approvals may be given only in the operator's paired private chat on any of the three including a Discord DM, or in a Telegram or Slack private conversation when platforms.allow_permission_prompts is on, never in an unpaired Discord DM or a group; a deny counts anywhere.
- A deny still needs an admitted sender in a conversation on allowed_chat_ids, and counts only in the conversation the question was asked in, a group included.
- The paired chat approves the agent's actions whenever platforms.owner_chat_approvals (default on) or platforms.allow_permission_prompts is on.
- The paired owner is rechecked on every approval press, so another sender in that conversation cannot approve.

### Memory and identity writes

- Memory and identity writes from a chat need more than admission: the operator's own private chat must be paired with a one-time code from Settings or setup.
- The code is used once, within ten minutes, unforwarded, and on Telegram from the person the chat belongs to.
- The paired owner is rechecked on every memory or identity tool call, and every approval press for one, so unpairing revokes it at once.
- A group or unpaired chat never writes.

## Project identity and moving a project

A project is what Resolute's own list holds, not what a folder says about itself.

### The project id

- Each project has a random id kept only in the data root's projects.json, never inside the project, because a session's tools can write anywhere in the project.
- A `.resolute/` folder, a board, a project.toml or an id written into the folder makes nothing a project.
- The id holds the project's share, its closed or removed status, and the board's seal.
- The seal signs every board line together with the project's id, so a board copied into another folder neither verifies there nor makes that folder a project.

### How the list knows a project's folder

- The list records each project's folder: its filesystem, inode and, where the filesystem keeps it, the time the folder was made.
- The list also records the first line of the project's board, which is written when the project is made, so a project with no card yet is known by its board as well as its folder.
- A different folder later made at a project's path, holding no copy of the board, is neither. It is not that project, and gets none of its share or status.
- Rewriting the board does not take the project away from its own folder.
- Session history remains keyed by path: a different folder later made at that path can see that history.
- Folder grants are pinned to the approved folder (see Folder permission identity).

### Held projects

- Where the folder at a project's path holds its board but is not the recorded folder, the project is held for the operator. That covers a folder restored, copied back, on another disk, or replaced by a session in an enclosing project.
- While a project is held, no folder acts as it, and New project and a move refuse at every path.
- The folder is named, and so is any other folder seen holding the same first line.
- The operator ends the hold with Accept on the Projects page or `resolute project accept`, each of which asks for the user password.
- The command runs only on the operator's own terminal, never from a pipe.
- The password is the barrier, not the terminal check, since another process of the same account can bring up that prompt. The command therefore prints the id, folder and identity before it asks.
- A process in a session's tool tree is refused before the prompt.
- A session's tool command that names the command is asked about with the typed confirmation, in Rebel Mode too.
- Accepting carries the identity the list showed. It refuses if the folder has changed since, or while a session is open in it, beneath it, or in any folder that holds it, listed as a project or not.
- The operator can also end the hold by moving the folder now at the path aside and the original back.
- Removing the entry by its id is refused while it is held.
- Otherwise removal asks for the user password the same way: on the operator's own terminal only, never from a pipe, refusing a process in a session's tool tree before the prompt.
- A session in an enclosing project can put a nested project on hold at will; that leaks nothing.

### Projects listed before folders were recorded

- A project listed by a release that recorded no folder is recorded once, at the first read of the list by this release, from the folder at its path.
- That happens only when its board is its own: none yet, sealed for its id, or a first line from before ids that no other listed project's folder and no folder a session ran in holds.
- Where the filesystem keeps a folder's birth time, the folder must also not have been born after the first session recorded in it.
- Otherwise the project is held.
- A project whose folder was missing at that read is held when a folder holding its board appears later, unless its birth time is older than the first session there.
- Boards written before ids existed keep verifying for the project they were given an id with.
- Two projects that both existed before the upgrade, one holding a copy of the other's earlier board, cannot be told apart by the seal.

### Copies and moves

- Resolute never moves a project by itself.
- A folder holding a known project's board at an unknown path is only suggested as a move, or named as a copy.
- The Projects page makes a copy a new project of its own, with a fresh id and a fresh board. It sets the copied board and project records aside, and takes nothing from the original.
- The copy keeps its own secrets.toml, which is the original's.
- Moving a project is not available: `resolute project move` refuses, with nothing changed, because a move would leave history and permissions keyed by the old path.
- Folder grants, agents' project access and limited tokens stay with the place that was approved.

### Coordinators

- The coordinator is held by the project id in coordinators.json.
- A removed project, or a folder that is not its own, has no coordinator.
- coordinator-project-claims.json freezes the owner of each legacy row present at capture whose key exactly names a held folder.
- An unmatched alias is never resolved into a different owner.
- A later or unowned row stays unassigned. It is reported once per process, with the exact key the operator can preserve and remove while Resolute is stopped.
- Conflicting records are preserved for operator repair.
- Display reads first settle the project list if needed, and that settling can take the claims writer lock.
- Once the list is settled, display reads take no coordinator or claims writer lock, and preserve both files.
- Migration belongs to assignment and removal.
- When neither coordinator record nor ownership journal exists, list changes create neither ownership file nor lock.
- Removal by id clears its coordinator and captured legacy rows.
- Ownership-bookkeeping failures refuse coordinator access without failing project-list changes.

### Project memory

- Project memory is held by the project id under `memory/_projects/<id>`.
- A folder without a held id, or one whose project is removed, uses only shared memory.
- New project can reactivate the removed id and its private shelf.
- Legacy shelves migrate only to their recorded original owner.
- Conflicting copies are preserved for the operator to reconcile while Resolute is stopped.

## Session control and own bookkeeping

### Control

- Control follows the authenticated principal, not whether its view looks like a terminal or dashboard.
- A page must be able to drive the named session.
- Read-only viewers cannot answer or steal its control.
- Local control socket clients remain trusted within the operator account, subject to the recorded tool-tree refusal.
- Structured input_not_sent carries the exact input_id supplied by the page, or assigned by the daemon (daemon: prefix) when the page sends none.
- Only that queued copy may be removed.
- Text-identical notes and AskUser messages carry no such signal.
- This is message correlation, not an authorization boundary.

### Undo

- Snapshot writes lists this session's recorded writes.
- Undo targets the session's own newest file write or a chosen sequence, uses the operator CLI's checks, and records file_restored.
- A file changed since the recorded write is refused. Overwriting that edit belongs to the operator.
- Undo is not itself another write to undo.
- Undo cannot reverse external tool side effects, or arbitrary Bash changes that were not recorded.
- Outside Rebel it asks for the restore.
- The operator can use resolute undo to review the same history.

### Reminders, events and memory topics

- An agent reminder is not exempt as own bookkeeping. Outside Rebel it uses ordinary write approval.
- A session holds at most ten future or repeating reminders, at least five minutes ahead and apart.
- Updates recheck the merged time and caps.
- These bounds do not cap every possible way a model spends time or uses tools.
- A session may update or delete its own unchanged event without a fresh question only while the whole-event fingerprint matches what it last wrote.
- An operator's intervening edit removes that exemption, so ordinary mode and grant rules apply.
- Own memory-topic changes likewise require a new or self-written topic with its last-written content unchanged.
- Removing someone else's topic uses ordinary permission rules.
- Taint and other permission checks still apply, and named-agent restrictions remain.
- Manage events and reminders through Schedule and calendar controls, inspect own write history with Snapshot writes, and revoke permissions or stop the session when necessary.
"##;

pub fn published_syscall_blacklist() -> String {
    use crate::sandbox::policy;

    let mut out = String::from(SYSCALL_FILTER_INTRO);
    for (name, _) in policy::BLOCKED_SYSCALLS {
        let why = policy::block_reason(name).unwrap_or_default();
        let outcome = match policy::on_violation(name) {
            policy::OnViolation::Kill => "Killed (`SIGSYS`)",
            policy::OnViolation::SoftError => "`EPERM`",
        };
        out.push_str(&format!("| `{name}` | {why} | {outcome} |\n"));
    }
    out.push_str(SYSCALL_FILTER_BEYOND_THE_TABLE);
    out
}

const SYSCALL_FILTER_INTRO: &str = r##"
## What the syscall filter blocks

With the sandbox on and the filter not waived, a seccomp filter is applied to every confined tool process. It is the same filter cited above as the mitigation for process escape and for kernel exploits.

- It is a **blacklist**: the calls below, and the few named after the table, are refused, and everything else is allowed.
- File I/O, process management, networking, memory and the language runtimes therefore work normally, without an allowlist maintained against every syscall the kernel adds.
- Most refused calls return **`EPERM`** rather than killing. The tool gets an errno it can report, and the operator sees a failed tool rather than a process that vanished.
- Returning `EPERM` is what keeps debuggers, profilers and the language runtimes working.
- The escape-class calls in the last column are the exception: they kill the process with `SIGSYS`.

### When a tool is killed with SIGSYS

- **SIGSYS is not proof that the filter killed the process.** A tool can send itself that signal, or another process can send it.
- The question states that the cause is not confirmed.
- The operator can choose to retry this tool without its syscall filter by typing its name.
- This waiver lasts for this tool in this session.
- Other tools keep their filters, and filesystem confinement, rlimits, cgroup ceilings, no_new_privs and egress keep their existing enforcement state.
- The setuid and setgid guard stays too: a mode change, a new node or a created file that asks for those bits is refused, and `openat2` reports `ENOSYS` so a program falls back to a checked open.
- The retry may still fail, because the signal's cause is unknown.
- When it reports a SIGSYS kill, Resolute names the signal and offers the waiver, and the waiver question names the controls that stay on.
- It does not name which call was refused: that needs kernel audit logging Resolute does not require of the host.

### Blocked calls

| Syscall | Why it is blocked | If a tool calls it |
|---|---|---|
"##;

const SYSCALL_FILTER_BEYOND_THE_TABLE: &str = r##"
Which of these the filter can enforce depends on the architecture the binary was built for. `resolute doctor` reports it for the machine in front of you, rather than assuming this table is met.

### Beyond the table

- The filter also answers `clone3` with `ENOSYS`, so runtimes fall back to `clone`.
- It refuses a `clone` that would create a namespace with `EPERM`.
- A tool with no network refuses the socket calls and the three `io_uring` calls.
- In both namespace and fallback mode, it refuses creating a local UNIX socket, and any local socket pair other than a connected stream pair.
- A read folder grant or readable runtime directory does not grant connections to sockets inside it.
- This socket rule also applies when the ordinary syscall filter is waived. An operator who needs a local service must run that command in their own terminal.
- A tool that shares the host's IPC namespace is refused the System V shared-memory, message-queue and semaphore calls, by a separate guard when the ordinary filter is waived.
- A tool in a private IPC namespace keeps those calls.
- The standard filter also refuses a `chmod`-family call, a `mknod`, and a creating `open`, `openat` or `creat` whose mode sets the setuid or setgid bit.
- It answers `openat2` with `ENOSYS`, so callers fall back to `openat`.
- Every filter kills a call made under another architecture or the x32 ABI.
- Calls outside these checks are allowed.
"##;

pub const PROMPT_LIMIT: &str = r##"
## What the permission prompt covers

The permission prompt gates what the **agent** asks for: every tool call the model makes, including calls to tools a plugin provides. It is not containment for the plugin's own process.

### Unconfined plugins

- A plugin is an executable the operator installed.
- Started **unconfined**, it runs with the operator's full access and at the daemon's own UID.
- It can read the config, the session log and the grant store, and it does not have to ask the agent to do anything.
- The prompt is not a boundary against that, and it is not described as one.

### Plugin restarts check installation identity, not live bytes

- A session keeps the install record and package directory generation it began with.
- Within that generation, an unconfined plugin's changed code, caches or state are accepted for its relaunch in that session.
- A new session checks the recorded file set.
- A legacy unconfined installation's first discovery records additional regular files as found at upgrade, with a notice. This is compatibility acceptance, not proof of installation or publisher verification.
- Later additions or changes refuse.

### Known limit: the final check is not pinned through execution

- Execution opens paths after that check, so a concurrent replacement in that interval remains a race.
- Closing it requires a protected execution generation covering the program, its script and imports, not just a manifest or one executable descriptor.
- Confined packages are read-only where the host enforces their filesystem isolation.

### A prompt names what the call is about to touch

- Each tool declares which of its arguments an operator most needs to see before approving it.
- The prompt is built from those, rather than from whichever argument happens to sort first.
- A container call leads with the host paths it would mount.
- A file call leads with the path it would change, ahead of the one it reads.
- A call that declares nothing worth naming gets no summary, rather than a misleading one.
- Where the summary is longer than the prompt's budget, it is cut at whichever end identifies the call least.
- A command keeps its head, because the verb and the first thing it acts on are what name it.
- A path keeps its tail, because the file is what names it.
- Either way the truncation is marked.

### A literal in a command can steer the classifier model's read

- The model is shown the command text with its quoted data.
- A model read is honored only with the filesystem held inside the read-only Evidence boundary, after every deterministic stop (the catastrophic-command stop and the Bash text checks).
- Where that boundary is not available, the operator is asked.

### Confinement is what makes the prompt meaningful for third-party code

- A plugin installed confined runs under seccomp, and under a mount namespace where the host provides one.
- `exec_subprocess = false` is enforced by the syscall filter: a new process is refused, threads are not.
- Declared network access goes through the egress bridge where the host can run one.
- `network_domains` narrows the session allowlist to the hosts the plugin declared.
- A confined server needing the bridge is not started when the host cannot provide an enforced network namespace or bridge setup fails.
- The operator can repair namespace support with `resolute doctor` and `resolute setup`.
- Only when the bridge cannot be set up does the user's config.toml setting `rebel.overrides.server_without_network_enforcement = "allow"` permit an unconfined launch with full account access, which startup and plugin status explicitly name.
- A supported host keeps confinement even if the fallback override is still set, and tells the operator it was not needed.
- Project and system configuration cannot authorize it.
- A server declaring no network retains its syscall-enforced denial without the bridge.
- `resolute doctor` reports which of those is true on the machine in front of you, and `resolute plugins status` states it per plugin, so Resolute never implies a limit it is not applying.
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_policy_names_current_controls_their_limits_and_operator_repairs() {
        let text = published_section();
        for fact in [
            "## Sign-in, approvals and local recovery",
            "CURRENT password",
            "RESOLUTE_TOOL_OWNER and a TTY alone are not boundaries",
            "## Internet access and program grants",
            "absence of `[network] egress_allowlist`",
            "NAT hairpin",
            "GIT_CONFIG_COUNT",
            "## Managed tools and search",
            "same effective uid or root",
            "## Memory, identity and platform files",
            "shared partition",
            "allowed_user_ids",
            "## Chat-platform control and approvals",
            "when no user list is set",
            "never in an unpaired Discord DM or a group; a deny counts anywhere",
            "so another sender in that conversation cannot approve",
            "daemon: prefix",
            "## Session control and own bookkeeping",
            "whole-event fingerprint",
            "input_id",
        ] {
            assert!(text.contains(fact), "missing security control or residual: {fact}");
        }
        for pattern in crate::sandbox::catastrophic::USER_PASSWORD_PATTERNS {
            assert!(text.contains(pattern), "password pattern is undocumented: {pattern}");
        }
        let house = vector("Acting on the house").unwrap().mitigation;
        assert!(house.contains("smart_devices.json") && house.contains("Settings > Devices"));
        assert!(!house.contains("tier Resolute's own list"));
    }

    #[test]
    fn the_policy_says_orchestrate_commands_run_only_where_networking_is_off() {
        let published = published_section();
        assert!(published.contains("Orchestrate commands run only in containers with networking off, so the egress allowlist has nothing to check there.") && published.contains("whose network mode is anything but `none` is refused"), "the network-exfiltration row does not say that Orchestrate execs only where networking is off");
    }

    #[test]
    fn the_policy_says_what_the_allowlist_checks_off_the_bridge_and_that_a_literal_can_steer_the_classifier_model() {
        let published = published_section();
        assert!(published.contains("Where the bridge is not in force, `egress_allowlist` is checked only against destinations a command names to a recognized network client") && published.contains("reaches whatever it dials"), "the network-exfiltration row does not say what the allowlist checks where the bridge is not in force");
        assert!(published.contains("A literal in a command can steer the classifier model's read") && published.contains("read-only Evidence boundary") && published.contains("the operator is asked"), "the policy does not name the classifier model residual and when a model read is honored");
    }

    #[test]
    fn every_vector_the_policy_publishes_is_enumerated() {
        assert_eq!(VECTORS.len(), 15);
        for name in [
            "Filesystem escape",
            "Network exfiltration",
            "Process escape",
            "Privilege escalation",
            "Kernel exploit",
            "Symlink attack",
            "MCP server compromise",
            "Skill injection",
            "Resource exhaustion",
            "Daemon takeover",
            "Lost or stolen device",
            "Acting on the house",
            "A substituted release",
            "A backup taken away",
            "Hook command",
        ] {
            assert!(vector(name).is_some(), "{name}");
        }
    }

    #[test]
    fn every_vector_names_a_source_a_mitigation_and_where_it_lives() {
        for v in VECTORS {
            assert!(!v.source.is_empty(), "{}", v.name);
            assert!(!v.summary.is_empty(), "{}", v.name);
            assert!(!v.mitigation.is_empty(), "{}", v.name);
            assert!(!v.implemented_in.is_empty(), "{}", v.name);
        }
    }

    #[test]
    fn the_skill_row_does_not_describe_signing_as_an_admission_gate() {
        let row = vector("Skill injection").unwrap();
        for fact in [
            "does not gate admission",
            "placed by hand is admitted",
            "labeled local",
            "does not auto-load",
            "cannot bypass tool permissions or confinement",
        ] {
            assert!(row.mitigation.contains(fact), "missing `{fact}`: {}", row.mitigation);
        }
    }

    #[test]
    fn the_filesystem_row_does_not_claim_a_mount_boundary_on_every_host() {
        let row = vector("Filesystem escape").unwrap().mitigation;
        for fact in [
            "direct file-tool writes",
            "descriptor-relative placement",
            "Landlock ABI 3 or newer",
            "Doctor names the active layer",
        ] {
            assert!(row.contains(fact), "missing `{fact}`: {row}");
        }
        assert_eq!(
            row.contains("Native programs run in project mount namespaces"),
            crate::sandbox::NATIVE_TOOLS_RUN_IN_A_MOUNT_NAMESPACE,
            "the row and the build disagree about whether the tools a session runs have a \
             mount namespace: {row}"
        );
    }

    #[test]
    fn the_process_row_does_not_claim_a_pid_namespace_for_the_tools_a_session_runs() {
        let row = vector("Process escape").unwrap().mitigation;
        assert!(
            !row.starts_with("PID namespace")
                && row.contains("where it does not, tools share this machine's process tree")
                && row.contains("Doctor says which applies"),
            "the threat model says every tool is held in a PID namespace on every host: {row}"
        );
    }

    #[test]
    fn the_symlink_row_describes_the_paths_that_hold_the_boundary() {
        let symlink = vector("Symlink attack").unwrap().mitigation;
        for fact in [
            "direct agent-selected writes",
            "conversion parent creation",
            "a project that is a link, or sits below one, is written where the link leads",
            "Coverage is per path",
        ] {
            assert!(symlink.contains(fact), "missing `{fact}`: {symlink}");
        }
    }

    #[test]
    fn the_mcp_row_names_the_surface_that_reports_configured_servers() {
        let mcp = vector("MCP server compromise").unwrap().mitigation;
        for fact in [
            "Configured server confinement",
            "configured stdio servers",
            "no confined form is offered",
            "plugin status separately",
        ] {
            assert!(mcp.contains(fact), "missing `{fact}`: {mcp}");
        }
    }

    #[test]
    fn every_blocked_syscall_is_published_with_its_reason() {
        use crate::sandbox::policy;
        let published = published_syscall_blacklist();
        assert!(!policy::BLOCKED_SYSCALLS.is_empty());
        for (name, why) in policy::BLOCKED_SYSCALLS {
            assert!(
                published.contains(&format!("| `{name}` |")),
                "{name} is on the syscall blacklist and not in the published table"
            );
            assert!(
                published.contains(why),
                "{name} is published without the reason `block_reason` gives"
            );
        }
    }

    #[test]
    fn the_published_table_says_which_calls_kill() {
        use crate::sandbox::policy;
        let published = published_syscall_blacklist();
        for (name, why) in policy::BLOCKED_SYSCALLS {
            let outcome = match policy::on_violation(name) {
                policy::OnViolation::Kill => "Killed (`SIGSYS`)",
                policy::OnViolation::SoftError => "`EPERM`",
            };
            assert!(
                published.contains(&format!("| `{name}` | {why} | {outcome} |")),
                "{name} is published with the wrong outcome"
            );
        }
        assert!(
            published.contains("Killed (`SIGSYS`)"),
            "no call is published as killing"
        );
        assert!(
            published.contains("| `EPERM` |"),
            "no call is published as a soft error"
        );
    }

    #[test]
    fn control_a_syscall_the_filter_allows_is_not_published_as_blocked() {
        let published = published_syscall_blacklist();
        for allowed in ["openat", "execve", "socket", "clone", "mmap"] {
            assert!(
                !published.contains(&format!("| `{allowed}` |")),
                "{allowed} is allowed by the filter and is published as blocked"
            );
        }
    }

    #[test]
    fn the_published_table_says_nothing_about_this_particular_machine() {
        let published = published_syscall_blacklist();
        assert!(
            published.contains("resolute doctor"),
            "the reader has to be pointed at where the host-specific answer is"
        );
        for claim in ["on this host", "this build blocks", "not covered"] {
            assert!(!published.contains(claim), "{claim}");
        }
    }

    #[test]
    fn the_blacklist_reaches_the_published_document() {
        let md = super::super::disclosure::security_md("example.org");
        assert!(md.contains("## What the syscall filter blocks"), "{md}");
        assert!(md.contains("| `ptrace` |"), "{md}");
    }

    #[test]
    fn no_vector_is_listed_twice() {
        let mut names: Vec<&str> = VECTORS.iter().map(|v| v.name).collect();
        let before = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), before);
    }

    #[test]
    fn a_network_mcp_client_is_closed_at_lockdown_and_held_below_admin() {
        let row = vector("Lost or stolen device").unwrap().mitigation;
        assert!(row.contains("each such connection is told and closed when the lockdown starts"));
        assert!(row.contains("acts at most at write whatever its token"));
    }

    #[test]
    fn the_dashboard_row_says_what_vouches_for_its_certificate_and_where_its_key_stays() {
        let text = vector("Lost or stolen device").unwrap().mitigation;
        assert!(text.contains("fingerprint") && text.contains("comparing"), "the row does not say the fingerprint is all that vouches for the certificate");
        assert!(text.contains("no backup or export carries it"), "the row does not say the key stays on the machine");
        assert!(text.contains("dashboard.plain_http_on_the_network = true"), "the row does not name the owner's consent for plain HTTP");
    }

    #[test]
    fn a_headerless_local_proxy_is_an_explicit_residual() {
        let text = published_section();
        assert!(text.contains("An undeclared proxy or tunnel on this machine or on its home network that adds no forwarding header is indistinguishable from a page opened there"));
        assert!(text.contains("every browser behind it counts as home until `dashboard.behind_a_proxy` is set"));
        assert!(!text.contains("An undeclared loopback proxy"));
    }

    #[test]
    fn a_page_closed_without_a_bye_keeps_its_spare_renewable_and_says_until_when() {
        let text = published_section();
        let held = crate::daemon::browser::LAUNCH_LINKS_HELD.to_string();
        assert!(text.contains("A page closed without saying bye keeps its spare launch link renewable"), "{text}");
        assert!(text.contains(&format!("pushed out of the {held} launch links the daemon holds")), "{text}");
        assert!(text.contains("A page's token and its spare launch link are accepted only from the address the page signed in from."), "the control failed: the published row no longer reads as one sentence");
    }

    #[test]
    fn operator_cost_is_distinct_from_resource_and_agent_limits() {
        let text = published_section();
        assert!(text.contains("Operator sessions and their spawned children have no cost limit"));
        assert!(text.contains("Named agents have shared daily and monthly cost budgets"));
    }

    #[test]
    fn disk_write_protection_names_both_layers_and_their_limits() {
        let text = published_section();
        assert!(text.contains("Disk-write coverage combines command classification with the active filesystem boundary"));
        assert!(text.contains("including Landlock when namespaces are unavailable"));
        assert!(text.contains("not a complete semantic analysis of arbitrary programs"));
    }

    #[test]
    fn process_cleanup_admits_an_unobserved_marker_loss() {
        let row = vector("Process escape").unwrap().mitigation;
        assert!(row.contains("A process that drops its session marker before the daemon observes it may remain unattributed"));
        assert!(!row.contains("daemon stop ends all of it"));
    }

    #[test]
    fn a_pid_namespace_is_not_described_as_an_empty_process_tree() {
        let row = vector("Process escape").unwrap().mitigation;
        assert!(row.contains("sees the process tree of that namespace"));
        assert!(!row.contains("sees no other process"));
    }

    #[test]
    fn the_enclosing_repository_lend_is_read_only_and_git_only() {
        let row = vector("Filesystem escape").unwrap().mitigation;
        assert!(row.contains("the enclosing worktree and its repository metadata are lent read-only to the Git tool"));
        assert!(row.contains("does not extend to other tools"));
    }

    #[test]
    fn the_canary_address_policy_hides_every_nonroot_path() {
        let row = vector("Lost or stolen device").unwrap().mitigation;
        assert!(row.contains("a path beyond `/` is replaced by `/...`"));
        assert!(row.contains("an `@` beyond the host withholds the address"));
    }

    #[test]
    fn proxied_sign_in_quotas_are_not_called_per_address() {
        let row = vector("Lost or stolen device").unwrap().mitigation;
        assert!(row.contains("Proxied pages skip the per-address nonce quota and keep four pending sign-ins per device"));
    }

    #[test]
    fn configured_hooks_and_skill_loaded_commands_are_distinguished() {
        let row = vector("Hook command").unwrap().mitigation;
        assert!(row.contains("Skill-loaded hook commands use the session's Bash tool pipeline"));
        assert!(row.contains("Configured lifecycle hooks do not use that confined tool path"));
    }

    #[test]
    fn the_ledger_is_not_published_as_universal_exploit_coverage() {
        let text = published_section();
        assert!(text.contains("A ledger pass covers only its selected attempts under the reported host conditions"));
        assert!(text.contains("not a general kernel-vulnerability test"));
        assert!(text.contains("a preflight refusal is not a measured attack"));
    }

    #[test]
    fn discovery_accounting_is_not_a_runtime_deadline() {
        let row = vector("Resource exhaustion").unwrap().mitigation;
        assert!(row.contains("The command-discovery accounting budget is not a wall-clock deadline"));
    }

    #[test]
    fn process_input_names_the_actual_job_filesystem_boundary() {
        let row = vector("Network exfiltration").unwrap().mitigation;
        assert!(row.contains("Rebel never suppresses the input question for an existing job whose filesystem is unheld"));
        assert!(row.contains("A job with held filesystem access keeps the existing permission behavior"));
        assert!(!row.contains("and is always asked"));
    }

    #[test]
    fn canary_taint_is_not_a_prompt_guarantee_in_rebel_mode() {
        let text = published_section();
        assert!(text.contains("Rebel Mode can suppress the ordinary taint prompt"));
    }

    #[test]
    fn backup_preflight_is_not_described_as_an_atomic_restore() {
        let row = vector("A backup taken away").unwrap().mitigation;
        assert!(row.contains("Preflight authenticates selected members before destination writes"));
        assert!(row.contains("corruption after preflight can leave a partial restore"));
        assert!(!row.contains("before anything is written"));
    }


    #[test]
    fn an_agent_cost_budget_is_not_a_prepaid_per_call_ceiling() {
        let text = published_section();
        assert!(text.contains("An in-flight call can exceed the remaining cost allowance before its final cost is known"));
    }

    #[test]
    fn a_confined_server_needs_network_enforcement_or_the_users_explicit_override() {
        let row = vector("MCP server compromise").unwrap().mitigation;
        assert!(row.contains("declared egress enforced where the host supports the network bridge"));
        assert!(row.contains("a confined server needing the egress bridge is not started"));
        assert!(row.contains("rebel.overrides.server_without_network_enforcement = allow in user configuration"));
        assert!(row.contains("Project and system configuration cannot authorize it"));
        assert!(row.contains("A supported host keeps confinement even if the fallback override is still set"));
    }

    #[test]
    fn the_git_lend_keeps_repository_metadata_read_only() {
        let row = vector("Filesystem escape").unwrap().mitigation;
        assert!(row.contains("the enclosing worktree and its repository metadata are lent read-only to the Git tool"));
        assert!(!row.contains("lent read-write"));
        assert!(row.contains("a `.git` entry that does not lead to a readable repository"));
        assert!(row.contains("Git write-path checks constrain changes to the project"));
    }

}
