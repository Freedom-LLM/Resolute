# Debugging, in order

The order is the method. A cause you have not observed is a guess, and a guess
that sounds mechanical is the most expensive kind.

## 1. Reproduce it before you explain it

Get the failure to happen on demand, and write down the exact command and
conditions that produce it. If you cannot reproduce it, say so and go to step 6
 - **do not** proceed to a fix. A fix for a failure you never saw cannot be
verified, and you will not know whether it worked or whether the failure simply
did not recur.

Record: the command, the environment, and how many attempts out of how many
failed. **A rate is data.** "It fails sometimes" is not.

## 2. Read the whole error, not the first line

Read every line of the output, including the parts that look like noise. Read
the last frame of the stack as well as the first. Truncating output with `head`
and concluding from what is left has produced more false diagnoses than any
other single habit - the answer is very often below the fold.

If the output mentions a file and a line, open that file and that line. Do not
reason about what the code there probably says.

## 3. Find where the observed behavior and the expected behavior diverge

Work inward from the failure, not outward from a theory. Bisect: find one point
where the state is right and one where it is wrong, and narrow between them.
Use whatever the codebase already provides for this - logs, a debugger, a test
harness, an added assertion that you remove afterwards.

State the divergence as two facts: *at this point X is true, at that point X is
false, and nothing between them was supposed to change X.*

## 4. Name the cause only when you have seen the mechanism

Write down the cause in one sentence, and beside it the observation that proves
it. If you cannot write the observation, you do not have the cause - return to
step 3.

**Refused is not timed out, and timed out is not hung.** Distinguishing failure
modes that look alike from the outside is most of the value of this step. Words
that name a mechanism you did not observe are worse than "I do not know yet",
because they end the search.

## 5. Fix the cause, then prove it with the reproduction from step 1

Apply the smallest change that addresses the cause. Then:

- Run the reproduction. It must now pass.
- **Undo your fix and run it again.** It must fail. If it still passes with the
  fix reverted, you did not fix it - something else changed, or your
  reproduction does not reach the defect. This step catches the fix that
  worked for the wrong reason, and it is the one people skip.
- Run the surrounding tests. A fix that breaks a neighbor is not done.

For an intermittent failure, one green run proves nothing. If it failed 1 time
in 50, then 5 green runs is an ordinary outcome for an unfixed defect. Compute
what your observed rate implies about the number of runs you need, and run that
many.

## 6. If you are stuck, report what you know

Say plainly: what you observed, what you ruled out and how, what you could not
reproduce, and what you would need to go further. Do not fill the gap with a
mechanism.

## What this skill will not do

- It will not propose a fix before step 1 succeeds.
- It will not name a cause without the observation beside it.
- It will not accept a passing test as proof unless the reverted fix fails.
