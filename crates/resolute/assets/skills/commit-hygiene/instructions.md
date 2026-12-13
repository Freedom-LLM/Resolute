# Commits

A commit is a unit of reasoning, not a save point. The diff says what changed;
the message has to say why, because in six months the diff will still be
readable and the reason will not.

## 1. Read what you are about to commit

`git status` and `git diff --staged` first, every time. The Git tool takes nine
commands - `status`, `log`, `diff`, `branch`, `add`, `commit`, `checkout`,
`merge`, `stash` - and refuses everything else, so anything below that is not one
of those nine is a shell command and goes through the permission pipeline. You are
looking for three things:

- **Files you did not mean to touch** - a stray formatter run, a debug print, a
  scratch file, a lockfile you did not intend to update.
- **Secrets** - a key, a token, a `.env`, a credential in a fixture. Once
  pushed, it is compromised whether or not you revert it.
- **Unrelated changes** - see step 2.

## 2. One reason per commit

If the message needs the word "and" to describe the change, it is probably two
commits. Split them: stage by hunk if you have to. A reviewer can reason about
"fix the off-by-one in the parser"; nobody can reason about "fix the parser,
rename a module, bump a dependency and reformat".

The exception worth naming: a change and the test that proves it belong
**together**. A commit that adds a rule without its test lets the rule regress
silently, and a commit that adds a test without its rule is red.

## 3. Write the message for the person who is confused

Structure: a subject line that says what changed, then a blank line, then the
part that matters - **why**, and what would go wrong without it.

- Subject: imperative, specific, and under about 72 characters. "Fix crash on
  empty config" not "Fixes" and not "Update handler.rs".
- Body: the reason. If you fixed a bug, say what the bug did - the observable
  symptom, not the mechanism alone. If you made a judgment call, say what you
  chose and what you rejected. If there is a constraint that made the obvious
  approach wrong, that sentence is the most valuable thing in the commit.

**Do not** restate the diff in prose. "Changed `foo` to `bar` in three files" is
already in the commit. What is not in the commit is why `bar`.

## 4. Match the repository's conventions

Read the last twenty commit messages before writing yours. If the project uses
Conventional Commits, use them. If it references issues in a particular form,
use that form. If it requires a sign-off or a trailer, include it. Consistency
here is worth more than your preference.

## 5. Never rewrite shared history, and never commit unasked

- **Do not** `push --force` to a shared branch, `rebase` published commits, or
  amend a commit somebody else may have pulled, unless explicitly asked.
- **Do not** commit or push because a task felt finished. Commit when it is
  asked for, or when the repository's own workflow requires it.
- If you are on the default branch and about to commit substantive work, branch
  first.

## 6. Verify what you actually committed

After committing, `git log -1 --stat`. Check the file list is what you intended
and the message reads the way you meant. A commit is cheap to fix in the next
five seconds and awkward to fix later.

## What this skill will not do

- It will not commit a change and an unrelated change together to save a step.
- It will not write a message that only restates the diff.
- It will not force-push, amend published history, or commit without being asked.
