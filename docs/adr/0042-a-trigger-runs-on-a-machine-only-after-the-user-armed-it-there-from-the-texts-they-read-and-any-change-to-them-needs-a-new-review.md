# A Trigger runs on a machine only after the user armed it there, from the texts they read, and any change to them needs a new review

A Trigger (spec #387, milestone 10) is a file of the repository, shared with the team, that launches a Workflow without anyone clicking Run. If a `git pull` could start running a new rule, or a rule whose template or skills changed, whoever pushes to the repository could run unread prompts with `permissions: all` on every teammate's machine. So a Trigger does nothing on a machine until its user **arms** it there, and what they armed is what runs.

## Decision

- **Arming is per machine and from the web only.** `POST /api/projects/{id}/triggers/{name}/arm` stores the texts the user accepted, each with its role and its path in the repository: the trigger file, the launched template, the `SKILL.md` of each skill of the template's steps (once each, `.agents/skills/` before `.claude/skills/`, as `template check` looks them up) and, later, the command script (10b) and the agent's skills (10c). It stores with them the **local choice** of where the Workflows run: the project's root, one of its worktrees, or a new Workflow worktree from a Start point (ADR 0032), which is made at each launch and not at Arming. There is no CLI command (ADR 0024).
- **Only the current version is kept.** Re-arming replaces the armed texts (under 100 KB per Arming on this repository) and keeps the consumed keys, the Firings and the pending Occurrences. Disarming drops the texts and the pending Occurrences and keeps the keys and the Firings, so arming again never replays what was handled.
- **The fingerprint is the ordered list of (role, path, text).** The state of a Trigger is a pure rule (`encordia_core::arming::trigger_state`) of the file now (present, valid) and the texts armed against the texts an Arming would accept now:
  - `unarmed`: never armed here, or disarmed;
  - `armed`: every text is what was armed, byte for byte;
  - `needs_review`: anything differs, a skill added or removed or a path moved included. No check runs and nothing fires until it is armed again;
  - `invalid`: the file has errors (ADR 0044). It is not checked and cannot be armed. Once fixed, it is `armed` again only if the texts are exactly those armed, else `needs_review`;
  - `removed`: the file is gone. The Arming row stays, flagged, with the history; a file written again under that name is a new, unarmed Trigger.
- **The texts are compared, not their hash.** The detail route gives a short stable hash of the current fingerprint (FNV-1a 64 bits as 16 hexadecimal digits, hand-written, each field ended by the byte `0xff` which is never in UTF-8, so moving a character from one field to the next changes it). It is not a security measure. The arm request sends it back, and the answer is `409` when the files changed between opening the dialog and confirming, so the user never arms texts they did not see. A Start point that is not clean is a `409` too.
- **The arming dialog reads a per-file diff,** armed text against current text, from a pure line diff (`encordia_core::diff::line_diff`: the common start and end are trimmed, a longest-common-subsequence table gives the edits, three lines of context, written as a unified patch in the `FileDiff` shape) so the web renders it with the existing `DiffFiles`. A first Arming shows every file as added. Past 4 million table cells the lines in common at the start and end are kept and the rest is shown as removed then added: the diff stays correct and the work bounded.
- **A file that disappears disarms the trigger,** as the listing or the detail sees it, in the same request: the Arming row is flagged `removed`, its texts and pending Occurrences are dropped, its keys and Firings stay readable. A project root that cannot be read at all (moved away, an unmounted drive) says nothing of its files, so nothing is disarmed for it. A text that cannot be read (a `SKILL.md` that is not UTF-8) makes the trigger invalid: the user cannot arm what they cannot be shown.
- **`trigger-change {project_id, name}`** is sent on `GET /api/events` for every state change the routes make; the manager adds the Firings and the checks later.

## Considered Options

1. Arming in the repository (a committed list of armed triggers): rejected, the shared file is exactly what must not decide what runs on another machine.
2. Arming by a hash only, texts not kept: rejected, the user could not be shown what changed, only that something did.
3. Keeping every armed version: rejected, only the current one is compared and shown, and it costs space for nothing.
4. A cryptographic hash: rejected, nothing here defends against an attacker: the texts themselves are compared, and the hash only tells the server which version the user read.
5. An external diff library or `git diff --no-index`: rejected, a new dependency or a process for about a hundred lines of pure code, and the Arming must work for a project that has no git repository.
6. A Workflow worktree made at Arming: rejected, each launch needs a clean checkout of the armed ref as it is then, and one worktree would be shared by Workflows that run at the same time.
7. **Chosen**: arming per machine on the texts read, compared as texts, with a fingerprint hash to guard the request.

## Consequences

- A teammate who arms the same Trigger launches their own Workflows: the dialog says so, nothing coordinates it (known limit).
- The files of a skill directory other than `SKILL.md` are not part of Arming. Superseded by ADR 0060: the other text files of a skill directory are part of Arming.
- Nothing launches because of this decision alone: the routes arm and disarm, and the manager that evaluates armed Triggers comes with the Firing tickets.
- A Workflow-end Trigger whose Workflow ended while the Trigger needed review or the pause was on is not caught up (spec #387).
