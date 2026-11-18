# vibetrace takes the user to a directory with a Directory command it copies, never by opening an application or running a shell

To take the user to a directory, vibetrace shows and copies a Directory command (spec #371): `cd <path>`, the path left bare when it only holds `A-Za-z0-9/._-+@%:,=` and otherwise put in POSIX single quotes with each `'` written `'\''`, with no `--` and no trailing newline, so pasting it does not run it. vibetrace never opens an application on the user's machine and never runs a shell.

- The first place is the Workflow directory, in the "Directory" line of the Workflow page header: an icon button opens a hand-made popover (`CopyCommand`) with the command and a Copy button (`navigator.clipboard.writeText`, "Copied" for 2 s, a failure message and no `execCommand` fallback).
- vibetrace does not check that the directory exists: `cd` reports it.
- Web only: no route, no API field, no Archive migration.

## Considered Options

1. **Chosen**: copy a `cd` command, web only.
2. An "Open in terminal" route that launches the machine's terminal application (`open -a Terminal` on macOS; nothing standard on Linux, so a `serve --terminal-app` setting or `$TERMINAL`): rejected. An API route would launch a program that is neither a Source nor `git`, which widens the attack surface (only the token and the `Origin`/`Host` checks stand in front of it), and it would depend on the platform.
3. A shell in a vibetrace Terminal: rejected. It goes against the rule that a Terminal runs a Source's interface and never a shell.

## Consequences

- The invariant "the server only launches the Sources and `git`" holds. Amended by [ADR 0045](0045-serve-runs-the-command-of-an-armed-trigger.md): and the trigger commands the user armed.
- A `vscode://file/<path>` link next to the Directory command button (spec #491) is allowed: the browser hands it to the OS, so the server still runs only Sources, `git` and armed Trigger commands.
- Nothing depends on the platform, and no server code changes.
- The user has one more step: pasting.
- Quoting is a web rule (`cdCommand`), the only shell-quoting rule in the project. A `\` inside quotes under fish is an accepted edge case.
- Options 2 and 3 stay open questions. Reopening them means amending this ADR.
