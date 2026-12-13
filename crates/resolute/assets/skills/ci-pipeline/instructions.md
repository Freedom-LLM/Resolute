# CI: building it, and fixing it when it is red

CI exists to tell you the truth about a commit. Every shortcut that makes it
green faster makes it worse at that job.

## 1. Read the failure before touching the pipeline

Open the job log and read it all: the failing step, the exit code, and the lines
above the error as well as the error. Identify which of these it is, because the
fix is different for each:

- **A real failure** - the code is wrong. Fix the code. The pipeline is working.
- **An environment difference** - a missing tool, a different version, a
  missing environment variable, a different locale or timezone, no network.
- **A flake** - order-dependence, a race, a timeout too close to the real
  duration, a shared fixture.
- **A pipeline defect** - the step does not do what it claims, or runs at the
  wrong time.

**Do not** change the workflow file until you know which. Editing CI to fix
application code is how a defect becomes invisible.

## 2. Reproduce it locally with CI's own command

Take the exact command from the workflow, with the same flags and the same
environment variables, and run it. Most "passes locally, fails in CI" reduces to
running a different command. If it still passes locally, the difference is the
environment: enumerate what CI has that you do not, and what you have that it
does not - installed tools, an existing cache, a populated home directory, a
running service, a real network, more cores.

For a container-based job, run the same image. Guessing at the difference costs
more than reproducing it.

## 3. Fix the cause at the layer it belongs to

- Application defect -> fix the application, and add the test that would have
  caught it.
- Missing dependency -> install it explicitly in the job. Pin the version.
- Implicit dependence on ordering, parallelism or state -> fix the test to be
  independent. Serializing the suite hides it and slows every future run.
- A timeout that is genuinely too tight -> raise it once, with the measured
  duration in the commit message. Raising it repeatedly is a defect report.

## 4. Never make a build green by hiding the failure

The following are not fixes, and each one converts a known failure into an
unknown one:

- Retrying the job until it passes.
- `continue-on-error`, `|| true`, or ignoring an exit code.
- Removing, skipping or excluding the failing test.
- Deleting the step.

If a step genuinely must be disabled - an unavailable third-party service, a
platform you no longer support - say so explicitly in the commit message and in
whatever you report, so it is a decision and not a disappearance.

## 5. Design a pipeline that fails fast and says why

When building or changing one:

- Order steps cheapest-first: format, lint, build, unit tests, integration
  tests. A thirty-second lint failure should not wait behind a ten-minute suite.
- Pin versions - the toolchain, the actions, the base image. An unpinned
  pipeline changes under you and the change looks like your commit's fault.
- Cache what is expensive and derived, never what is an input. Include the
  dependency manifest's hash in the cache key.
- One job, one responsibility, with a name that says what red means.
- Secrets come from the CI secret store, never from the repository, and never
  get echoed. A masked secret is still leaked if you print it in pieces.
- Make the failure legible: on failure, print the version of the tools and the
  command that ran. Most CI archaeology is spent finding out what actually ran.

## 6. Verify by watching a real run

After changing a pipeline, push and watch it. Pushing is not among the nine
commands the Git tool takes - `status`, `log`, `diff`, `branch`, `add`, `commit`,
`checkout`, `merge`, `stash` - so it is a shell command and goes through the
permission pipeline.

Confirm the step ran - not just that the job is green. A step whose condition never matches is a green step that
does nothing, and it looks exactly like success.

Then confirm it can go red: if you added a check, break something on a scratch
branch and watch it fail. A check that cannot fail is not a check.

## What this skill will not do

- It will not edit a pipeline to resolve an application failure.
- It will not use a retry, `continue-on-error` or a skip to reach green.
- It will not report a pipeline change as working without a run that proves the
  step both executed and can fail.
