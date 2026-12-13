# Contributing

Resolute is open source under the AGPL v3.0. The source, the tests, the
packaging and the build scripts are all here, and you are free to read them,
run them, fork them and ship your own version under the same license. That is
the point of publishing it.

**We do not take pull requests.** Not for now, and not as a comment on the
quality of anyone's work. Resolute is a small team working to a settled design,
and reviewing outside changes against it carefully costs us more than the
changes save. A repository that accepts patches it cannot review carefully is
worse than one that says plainly that it does not accept them.

So this is a blunt and minimal contribution surface, deliberately.

## What is genuinely useful

**Tell us what broke.** A precise bug report is worth more to this project than
a patch, because it is the thing we cannot produce ourselves: we only have the
machines we have. What helps most is the version (`resolute --version`), what
you ran, what you expected, what happened, and the output of `resolute doctor`,
which reports what the host in front of you actually grants.

The address to send that to is named in the notes for the release you are
running. It is deliberately not written here, because a file in a repository
outlives the channel it names and a report sent somewhere nobody reads is worse
than one nobody wrote. Security reports are the exception and have their own
address, in `SECURITY.md`.

**Tell us where the documentation is wrong.** A document that describes
something the software does not do is a defect, and it is the class we are
worst placed to find.

**Fork it.** The license is there so you can. If you build something on top of
this, we would rather hear about it than review it.

## Security

Do not report a security issue here. `SECURITY.md` has the reporting address,
the response timelines and the safe-harbor statement.
