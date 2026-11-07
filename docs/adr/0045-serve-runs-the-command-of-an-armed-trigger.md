# `serve` runs the command of an armed Trigger

A `command` Trigger (spec #387, milestone 10b, ticket #400) runs a program every `every` and fires when its result changes, so that a free script can detect what needs doing (the tests went red on main) without spending tokens. Until now `serve` launched only the Sources and `git` (ADR 0040: "the server only launches the Sources and `git`"). A command is neither, so this ADR amends that invariant, in the one case where the user has read and armed what runs (ADR 0042).

## Decision

- The invariant becomes "the server launches the Sources, `git`, and the commands of the Triggers the user armed".
- A command is `run: [program, arg...]`, one argument per value: argv only, vibetrace never runs a shell. A user who wants one writes `sh -c` explicitly, and arms that text.
- The program is looked up on `serve`'s `PATH` at each check, or taken as a path relative to the project root when it holds a `/`. A script of the repository named in `run` (the program when it holds a `/`, or any other word that names a file inside the repository) is one of the texts of the Arming (role `script`, path relative to the repository), so a changed script makes the trigger "needs review" and nothing runs until it is armed again. A file that is not text, or that is outside the repository, is not covered.
- It runs in the project root, with `serve`'s environment (`PWD` set to the root), its stdin closed and a process group of its own. Its stdout and its stderr are read up to 64 KiB each; the rest is drained and dropped so that a chatty command never blocks on a full pipe.
- A check has a timeout, 60 s by default and 10 min at most (`timeout`, 1 s at least), and `every` is 1 min at least. Past the timeout the process group gets `SIGTERM`, then `SIGKILL` 3 s later if any process of it is left. The same happens when the trigger is disarmed or armed again, when the Trigger pause is turned on and when `serve` stops: a check in progress never outlives them.
- Two checks of one trigger never overlap: a check that falls due while the previous one runs is skipped (logged at `debug`).
- Edge mode (`mode: edge`, the default; `on: failure | success` is required) fires once on the transition into the result `on` names, or on the first result after the Arming when it matches (the previous result is unknown, so edge mode has no Baseline check). The last result is kept with the Arming and reset at each Arming. The Occurrence has no Subject, the key `exit:<n>@<check date, RFC 3339>` and the values `{{stdout}}` and `{{exit-code}}`. When the launch is refused the last result is not kept, so the transition comes back at the next check.
- A check that cannot produce a result (a missing program, a program that cannot start, a timeout) is a Trigger check failure: it is recorded with its reason, shown on the trigger page, and the trigger stays armed. It does not touch the last result.
- The structured mode (`mode: structured`) is not available yet and is refused with the list of the available modes.

## Considered Options

1. Built-in kinds only (no command): rejected, every detector (a test suite, a `gh api` query) would need its own kind in vibetrace.
2. An external "fire now" API that the user's own cron or script calls: rejected, it would add an inbound call (out of scope, spec #387), and it would not be covered by the Arming nor by the Trigger pause.
3. **Chosen**: `serve` runs the armed command itself, argv only.

## Consequences

- Little new attack surface: whoever holds the API token can already launch a `permissions: all` Workflow, and what runs is a text the user read and armed, re-read before every check.
- A native GitHub kind is not needed for now: a versioned script that calls `gh` does the job.
- The other files a script reads or runs (a sourced file, a program it calls) are not covered by the Arming.
- A check runs on a thread of its own and reports to the trigger manager, which never blocks.
- ADR 0040's first consequence ("the server only launches the Sources and `git`") gets the line "Amended by ADR 0045: and the trigger commands the user armed."
