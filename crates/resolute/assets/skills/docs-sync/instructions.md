# Keeping documentation true

Documentation has one failure mode that matters: it says something that is not
true. Everything else - thin, terse, unpolished - costs a reader a minute. A
false claim costs them the afternoon and their trust in the rest of the page.

## 1. Find the claims, not the prose

Read the documentation looking specifically for statements that can be **checked
against the build**:

- Commands, subcommands and flags.
- Configuration keys, their defaults and their accepted values.
- File and directory paths.
- Environment variables.
- Version numbers and minimum requirements.
- Output the reader is told to expect.

These are the claims. The surrounding explanation is not the risk.

## 2. Check every claim against the software, not against your memory

For each one, verify it the way a reader would:

- Run the command with `--help`. Does the flag exist? Does it still take an
  argument?
- Grep the source for the configuration key. **Is it read by anything?** A key
  that is declared and never read is worse than an undocumented one, because
  the reader will set it and believe it took effect.
- Check the path exists, or is created by the thing that claims to create it.

**Do not** confirm a claim by finding it repeated elsewhere in the docs. Two
documents agreeing with each other is not evidence about the code.

## 3. Delete what is false; do not annotate it

When a claim is stale, remove or correct it. **Do not** add "note: this may no
longer apply", and do not leave the old paragraph beside the new one. Two
contradicting answers is the state the reader cannot recover from - with one
wrong answer they at least find out quickly.

If a feature was removed, remove its documentation and say so in the changelog.
Documentation for something that does not exist is the worst case: the reader
tries it, it fails, and they cannot tell whether they are doing it wrong.

## 4. Follow the instructions yourself, from the start

For anything that reads as a procedure - an install guide, a quickstart, a
tutorial - execute it, in order, on a machine or container with nothing on it.
Not the parts you doubt. All of it.

This is the step that finds the prerequisite nobody wrote down, because the
author already had it installed. It is also the only way to catch a step that
works only in a directory that already has state in it.

## 5. Fix every place a fact is written, and prefer one place

Grep for the old name, the old flag, the old default - everywhere, including the
README, the changelog's forward-looking entries, examples, comments in shipped
configuration files, and error messages in the code. A rename that misses one
call site is a bug; a rename that misses one document is a support question that
recurs forever.

Where a fact has to appear twice, prefer generating one from the other, or add a
check that they agree. Two hand-maintained copies of one number will diverge.

## 6. Say what you checked and what you could not

Report which claims you verified and how, and which you could not - a command
needing a credential, a platform you do not have, a step requiring hardware.
An unchecked claim left in the document is fine if it is known to be unchecked
and not fine if it is presented as verified.

## What this skill will not do

- It will not confirm a documented flag or key from another document instead of
  from the software.
- It will not leave a stale claim in place with a caveat attached.
- It will not report a procedure as correct without executing it end to end.
