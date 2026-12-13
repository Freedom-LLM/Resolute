# Reviewing a change

Most review comments are about style. Most defects are not. The order below puts
your attention where the defects are.

## 1. Establish what the change is supposed to do

Read the description and the linked issue first. Write down, in one sentence,
what this change claims to do. You now have something to check the diff
against - without it you are only reading code.

If the description and the diff disagree about scope, that is the first
finding: either the description is stale or the change does more than it says.

## 2. Read the tests first

Go to the test files before the implementation. For each new or changed test
ask:

- **Would this fail if the rule it names were broken?** A test that passes
  against the old code as well as the new one measures nothing. This is the
  single highest-value question in a review.
- Does it assert the behavior, or an incidental detail - a log string, an
  ordering that is not guaranteed, a line number?
- Is there a test for the failure path, not only the happy one?
- If the change fixes a bug, is there a test that reproduces that bug?

A change with no test needs a reason, and "it is hard to test" is a finding
about the design.

## 3. Read the implementation against the diff's edges

Read the whole function that changed, not the changed lines - the defect is
usually in the interaction with the lines that stayed. Look specifically at:

- **Boundaries:** empty, one, many, absent, zero, negative, the maximum.
- **Error paths:** what happens when the thing being called fails? Is the error
  swallowed? An ignored return value that hides a refusal is a real defect and
  an invisible one.
- **Concurrency:** if two of these run at once, what breaks? If something is
  written at the end of an operation and read at the start, two in flight see
  nothing.
- **Resources:** what is opened and never closed, or held across an await.

## 4. Look for what is missing, not only what is wrong

The commonest serious defect in a change is not a bad line - it is a call site
that was never added. Grep for the new function's name: does anything outside
its own tests call it? A rule that is built, tested and unreachable is worse
than an absent one, because the tests report it as working.

Likewise: if the change adds a configuration key, does anything read it? If it
adds an error, can a user reach it?

## 5. Separate findings from preferences, and say which is which

Sort what you have into:

- **Defect** - it is wrong, with the input or state that makes it wrong. Say
  the failure, not just the smell: "with an empty list this panics at line 40".
- **Risk** - it is not wrong today but the next change here will break it.
- **Preference** - you would have written it differently. Mark it as such, or
  leave it out. Unmarked preferences are what make reviews expensive to read.

If you cannot say what input makes a "defect" fail, it is not a defect yet;
either find the input or reclassify it.

## 6. Verify before you approve

Run the tests. Read the CI result rather than assuming it. If the change is
security-relevant, or touches credentials, permissions or a network boundary,
say so explicitly in the review - that is the sentence a maintainer needs even
when the code is fine.

State your conclusion plainly: approve, approve with comments, or request
changes, and what would change your answer.

## What this skill will not do

- It will not approve a change whose tests would pass against the old code.
- It will not present a preference as a defect.
- It will not claim a defect without the input or state that triggers it.
