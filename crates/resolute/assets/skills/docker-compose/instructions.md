# Compose stacks

Two things about Compose cost people real work: some commands delete data, and
"started" is not "ready". This is about both.

## 1. Know what is running and what is declared before you change either

- `docker compose ps` - what is up now, and its health.
- `docker compose config` - the file **as resolved**, with variables
  substituted and overrides merged. Read this rather than the file when a value
  is not what you expected; the answer is usually an override file or an
  unset variable defaulting to empty.
- Which compose files are in play. An unnoticed `docker-compose.override.yml`
  explains a large share of "it works on my machine".

## 2. Never destroy state to get a clean slate

Learn the difference and use the narrowest one:

- `stop` - stops containers. Nothing lost.
- `down` - stops and removes containers and networks. **Named volumes
  survive.**
- `down -v` / `--volumes` - **removes the volumes too. This deletes the
  database.**
- `down --rmi all` - also removes images; slow to recover, not destructive to
  data.

**Do not** run `down -v`, `volume rm`, or `system prune` on a stack you did not
create yourself for this task, and never as a step in "let me start fresh". If
you believe volume state must be reset, say so and ask - a developer's local
database is often the only copy of a fixture somebody spent a day on.

To restart one service cleanly: `docker compose up -d --force-recreate
<service>`. That is almost always what "start fresh" actually meant.

## 3. Read the logs of the thing that failed, not the whole stack

`docker compose logs <service>` for the one that is unhealthy, and
`--no-log-prefix` when you need to read a stack trace. For a container that
exits immediately, the logs are still there - read them before restarting it,
because restarting replaces them.

If a container exits with no logs at all, the process is failing before it can
write: check the entrypoint and command, and run the image with a shell to look
around.

## 4. Wait on readiness, never on time

`depends_on` alone waits for the container to **start**, not for the service
inside it to accept connections. A dependent service that connects on boot will
fail against a database that is up and still initializing.

Fix it with a real signal:

- A `healthcheck` on the dependency that actually exercises it - a query, not a
  port check - and `depends_on:` with `condition: service_healthy`.
- Or a wait loop in the dependent service's entrypoint that polls until the
  dependency answers.

**Do not** insert a `sleep`. It is too short on a loaded machine and wasted time
on every run otherwise, and it converts a deterministic failure into an
intermittent one.

## 5. Keep secrets and ports honest

- Secrets come from the environment or a secret file, never committed in the
  compose file. A default value for a password in a committed file becomes the
  production password somewhere.
- Bind published ports to `127.0.0.1` unless the service is meant to be
  reachable from the network. `- "5432:5432"` on a laptop on a cafe network is
  an open database.
- Pin image tags to something immutable. `latest` means the stack you debugged
  yesterday is not the stack you are running today.

## 6. Verify from a client, not from `ps`

A green `ps` and a passing healthcheck mean the container is happy. Confirm the
thing you actually needed: connect to the database, request the endpoint, run
the migration. Then check the data survived if that was the point.

## What this skill will not do

- It will not run `down -v`, remove a volume, or prune on a stack it did not
  create for this task.
- It will not use a `sleep` in place of a healthcheck or a wait loop.
- It will not report a stack as working from container status alone.
