# Cutting a release

A release is the one operation that is hard to take back. Everything below is
ordered so that the irreversible steps come last and each one is verified before
the next begins.

Tagging, pushing and publishing are not among the nine commands the Git tool
takes - `status`, `log`, `diff`, `branch`, `add`, `commit`, `checkout`, `merge`,
`stash` - so each of them is a shell command and goes through the permission
pipeline. That is the point: nothing here should happen that the operator has not
allowed.

## 1. Freeze and check the tree

- The working tree is clean. `git status` must be empty - an artifact built from
  uncommitted changes cannot be rebuilt by anyone, including you.
- You are on the intended branch, at the intended commit, and it is the same
  commit CI went green on. Check the CI result for **that commit**, not for the
  branch.
- The full test suite passes locally as well, with the counts read: skipped and
  filtered-out tests are not passing tests.

**Stop here if any of these is false.** Nothing downstream fixes a release cut
from the wrong commit.

## 2. Settle the version and the changelog before the tag

- The version in the manifest, the lockfile, and anywhere else it is written
  must agree. Grep for the old version to find the copy you forgot.
- Decide the increment from what actually changed: a behavior change that
  breaks a caller is a major, however small the diff.
- The changelog entry says what changed for a **user**, not what changed in the
  code, and names every breaking change explicitly with what to do instead.
- Read the release notes for anything that names a command, flag or file. If it
  does not exist in this build, it is a lie shipped in the release.

## 3. Build the artifact, then verify the artifact

Build exactly what will be published. Then check the thing you built, not the
tree you built it from:

- Its reported version is the version you intended. Run it and ask it.
- It has the properties you claim: the right target, statically linked if that
  is the promise, the expected size within reason.
- **Install it somewhere clean and use it.** A fresh container, a fresh user, no
  existing config. This is the step that catches the missing asset, the absent
  default, and the dependency that was only on the build machine.
- If the release is signed, verify the signature with the public key a user
  would use, not with the private key that made it.

## 4. Know the rollback before you publish

Write down, before shipping: how a user reverts to the previous version, and how
you unpublish or supersede this one if it is bad. If the answer is "we cannot",
that is a fact to decide on now rather than discover later.

## 5. Publish in the order that can be interrupted

Tag, push the tag, publish the artifact, then announce. In that order, because
each step is recoverable until the announcement - and an announcement pointing
at an artifact that is not there yet is the one mistake users see.

Never move an existing tag. If a tag is wrong, cut a new version.

## 6. Verify from the outside, then announce

Install from the published location the way a stranger would - the documented
install command, on a machine with nothing on it. Confirm the version. Only then
announce.

## What this skill will not do

- It will not tag or publish from a dirty tree, or from a commit CI has not
  passed.
- It will not verify a release by checking the source tree instead of the built
  artifact.
- It will not announce before the artifact is installable from its published
  location.
- It will not move or reuse an existing tag.
