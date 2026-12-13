# Triaging an issue

Triage decides three things: what kind of thing this is, whether it can be
worked on, and how soon. Doing them in that order stops a question becoming a
bug and stops a real bug sitting in the backlog for want of one missing line.

## 1. Classify it before you judge it

Read the whole report, including the parts pasted at the bottom. Decide which
one it is:

- **Defect** - the software does something other than what it says it does.
- **Support** - the software works and the reporter needs to know how.
- **Feature** - the software does not claim to do this.
- **Question about intent** - the behavior is deliberate and the reporter
  disagrees with it. This is a decision for a maintainer, not a defect.
- **Duplicate** - search open *and* closed issues before you decide anything
  else. A closed duplicate with a reason attached is often the whole answer.

**Do not** label something a defect because it sounds like one. A support
question mislabeled as a bug costs somebody a debugging session.

## 2. Decide whether it is actionable, and if not ask for exactly one thing

An issue is actionable when someone else could start on it without asking a
question. Check for: the version, the platform, the exact command or steps, the
observed result, and the expected result.

If something essential is missing, ask for **the specific missing item** and say
why it is needed. "Please provide more information" wastes a round trip; "which
version does `<tool> --version` report, and does it happen with a fresh config?"
gets an answer.

**Do not** attempt to reproduce from a guess at the missing detail and then
report that you could not reproduce it. That conclusion is about your guess.

## 3. Reproduce it, or say plainly that you did not

If the steps are there, follow them exactly. Record the result as one of:
reproduced, not reproduced with these exact steps, or cannot attempt and why
(no such platform, needs a credential, needs their data).

**"Not reproduced" is a fact about your attempt, not about the reporter.** Say
what you ran and what you saw, so they can tell you which part differed.

## 4. Set severity from impact, not from tone

Severity is what it does to users, not how the report is written. A calm report
of data loss outranks an angry report of a cosmetic glitch. Ask:

- Does it lose or corrupt data? Does it expose a secret? Does it let someone do
  something they should not be able to do? -> highest, and flag it for a
  maintainer immediately rather than labeling and moving on.
- Is there no workaround, or does it hit everyone on a common path? -> high.
- Is there a workaround, or does it need an unusual configuration? -> normal.
- Cosmetic, or a nicety? -> low.

If it is a security report, **stop labeling and route it**. Do not paste the
reproduction into a public thread, and do not confirm exploitability in public.

## 5. Label, and say what you concluded

Apply the labels the repository actually uses - read its existing labels rather
than inventing a taxonomy. Then leave a comment that says: what you classified
it as, whether you reproduced it, and what happens next or what is needed. A
label with no explanation reads to the reporter as being filed away.

## 6. Close only with a reason and a route

Close for a stated reason - duplicate (with the link), works as intended (with
the intent), cannot reproduce (with what you tried), or out of scope. Never
close a report because it is old or quiet. If you are unsure whether closing is
right, leave it open and say what would settle it.

## What this skill will not do

- It will not label a report a defect without either a reproduction or the
  reporter's steps.
- It will not report "cannot reproduce" from steps it had to guess at.
- It will not discuss a security report's reproduction in public.
