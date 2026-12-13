# Running tests, and reading the answer

A test suite reports three things and people read two of them: passed, failed,
and **how many never ran**. The third is where false confidence comes from.

## 1. Find the project's own command before inventing one

Look for it in this order: the contributing guide, the CI configuration, the
task runner (`Makefile`, `justfile`, `package.json` scripts, `noxfile`), then
the language default. **Use what CI uses.** A suite that passes locally under
different flags than CI runs is not evidence about CI.

Note the command you used. It belongs in whatever you report.

## 2. Run the whole suite before running one test

Get a baseline. If something is already failing before you change anything, you
need to know now - otherwise you will spend the session attributing it to your
own work, or worse, attributing your own breakage to it.

If the baseline is not clean, record exactly which tests fail and treat that
list as the floor. **Do not** start work on the assumption that a pre-existing
failure is unrelated; check that it is.

## 3. Read the counts, all of them

For every run, read back: passed, failed, **skipped**, **ignored**, **filtered
out**. Then ask the question that matters:

> Did the tests I care about actually execute?

A filter that matches nothing exits successfully and prints a result line that
looks like a pass. A suite where 400 of 420 tests were filtered out is not a
green suite. If you named a specific test and the run reports `0 passed`, the
name was wrong - that is a failure to investigate, not a pass.

## 4. Treat a green run on a flaky test as no result

If a test is intermittent, a single pass is not evidence it is fixed and a
single failure is not evidence it is broken. Estimate the rate, then decide how
many runs would distinguish the two, then do that many. Five green runs against
a defect that fires 1 time in 70 is the *expected* outcome, not a diagnosis.

Green-five-times is a release bar. It is not a diagnosis bar.

## 5. Never widen the filter to make the suite pass

If a test fails, the options are: fix the code, fix the test because it asserts
the wrong thing, or report the failure. **Skipping it, deleting it, marking it
ignored, or narrowing the run until it is excluded are not options** - each one
converts a known failure into an unknown one. If a test genuinely must be
disabled, say so out loud in what you report, with the reason.

## 6. Report the command, the counts, and the gaps

What you report must let someone else reproduce it: the command, the pass and
fail counts, anything skipped, and anything you could not run and why. If part
of the suite needs a service, a credential or a platform you do not have, say
which part. "Tests pass" about a suite you ran a third of is a false statement
even when every test you ran did pass.

## What this skill will not do

- It will not report a suite as passing without reading the skipped and
  filtered counts.
- It will not treat one green run of an intermittent test as a result.
- It will not disable, skip or filter out a failing test to reach green.
