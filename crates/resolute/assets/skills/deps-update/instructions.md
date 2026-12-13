# Updating dependencies

A dependency update is somebody else's code change landing in your project. It
deserves the same treatment as any other change: know what it does, land it
separably, and prove it.

## 1. Establish the baseline first

Run the full test suite before touching anything and record the result. If the
suite is not clean now, you will not be able to attribute the next failure. Note
the current versions - `git diff` on the lockfile afterwards is your record of
what actually moved.

## 2. Find out what is available and why it matters

List the outdated dependencies with the tooling the ecosystem provides. Then
sort them, because they are not the same job:

- **Security advisories** - take these first, and take them even if the bump is
  a major. Check whether your project actually reaches the vulnerable code path;
  that changes the urgency, not the decision.
- **Patch and minor** - routine.
- **Major** - a breaking change by declaration. Each one is its own piece of
  work.
- **Direct vs transitive** - a transitive dependency you cannot bump directly
  needs its parent bumped, or an explicit override. An override is a thing to
  record, because it will outlive your memory of why.

## 3. Read the changelog before you apply the bump

For anything above a patch, read the release notes between your version and the
target. You are looking for: removed or renamed APIs, changed defaults, a raised
minimum language or runtime version, and behavior changes that are not API
changes. **The last kind is the dangerous one** - it compiles, the tests pass,
and it does something different.

If there is no changelog, that is information about the dependency. Say so.

## 4. Update in separable steps

Do the patch and minor bumps together - they are individually uninteresting and
collectively one commit. Do **each major on its own**, with its own commit and
its own test run, so a bisect can find it later.

**Do not** run the update-everything command and commit the result. A single
commit that moves forty dependencies is unattributable and unrevertable: you
cannot back out the one that broke without backing out the thirty-nine that
did not.

## 5. Prove it, and prove more than the test suite

After each step: build, run the full suite, and read the counts. Then check the
things a test suite does not:

- **The lockfile changed the way you expected.** Read the diff. An unexpected
  transitive jump is the story, not a detail.
- **The license of anything new.** A dependency that arrives under a license the
  project cannot use is a problem no test will report.
- **New transitive dependencies.** Ask whether the package now pulls in
  something you would not have chosen.
- **Build artifact size and startup**, if either matters to the project.

## 6. Stop when it stops being an update

If a major bump needs application changes, that is a piece of work with a
design decision in it, not a chore to push through. Land the bump and its
changes together or not at all, and say what changed and why. **Do not** work
around a breaking change by pinning to the last version that worked and leaving
it undocumented - write the reason down where the pin is.

If a bump cannot be applied - an unresolvable conflict, an abandoned
dependency, a platform that no longer builds - report it plainly with what you
tried. That is a finding worth having.

## What this skill will not do

- It will not apply a bulk update-everything and commit the result as one change.
- It will not apply a major bump without reading what changed between versions.
- It will not silence a conflict with an undocumented pin or an override with no
  recorded reason.
