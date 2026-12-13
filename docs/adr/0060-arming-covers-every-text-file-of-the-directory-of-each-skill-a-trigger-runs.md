# Arming covers every text file of the directory of each skill a Trigger runs

Spec #439. ADR 0042 made Arming the user's review of everything an armed Trigger runs, but recorded as a consequence that "the files of a skill directory other than `SKILL.md` are not part of Arming". That gap now matters: the workflow skills of this repository ship scripts that steps run with `permissions: all` (`preflight.sh`, `check.sh`, `cleanup.sh`, which removes worktrees and deletes branches), and a `SKILL.md` tells the agent to follow reference files (`REFERENCE.md`, `tests.md`). A `git pull` that changed one of them left the Trigger `armed`, so its next Firing ran code nobody had reviewed on this machine. ADR 0045 already closes this for a command Trigger's own script.

## Decision

- **Supersedes** the consequence "The files of a skill directory other than `SKILL.md` are not part of Arming" of ADR 0042. The rest of ADR 0042 stands.
- **Scope: the whole directory.** For each skill of the launched template's steps (and of an agent Trigger), every text file of its directory, recursively, is an Arming text of role `skill-file`, with its path relative to the repository, after the skill's `SKILL.md` (role `skill`), in path order. Detecting the files a `SKILL.md` refers to would mean parsing prose, so none is guessed.
- **Left out**, as for `script` texts (ADR 0045): a file that is not UTF-8 text, and a file or a link that resolves outside the repository. A link back to a directory already visited is followed once.
- **Same state rule.** The change, the addition or the removal of any of these files is a difference of `encordia_core::arming::trigger_state`: the Trigger is `needs_review`, and the fingerprint covers them.
- **Size limit by reference.** ADR 0042 counted on armed texts under 100 KB per Arming. A skill such as one with a 30 KB reference or a 37 KB script can pass it. The Arming never refuses. The texts are summed in text order, each weighing what the detail sends for it (its current text, its armed text and its diff patch). A `skill-file` whose weight would push the total past 100 KB is sent without content and does not count; the next ones are judged the same way, so a smaller later file can still be sent in full. The texts of the other roles are always sent in full and count toward the total. A text sent without content is only referred to in the trigger detail and in the `arm` answer (`content_omitted: true`, no content, and a diff that keeps its status and line counts but has no patch, `null` when the text did not change). The fingerprint and the armed texts still hold the full content. The dialog lists such a file by its path and its status, with a "Load content" button that calls `GET /api/projects/{id}/triggers/{name}/text?path=<path>`, which answers the whole text with its diff. That route only answers a path the detail lists.
- **Migration.** Every existing Arming has no `skill-file` text, so after the upgrade every armed Trigger whose skills have such files becomes `needs_review` once, and is armed again from the dialog. The first comparison does not ignore the new texts: the point is that the user reads them. The Archive schema does not change (`trigger_texts` holds any role).

## Considered Options

1. Only the files `SKILL.md` refers to: rejected, a reference is prose and cannot be detected reliably.
2. A hard cap that refuses to arm: rejected, a legitimate skill would then be impossible to arm.
3. Ignore the new texts at the first comparison, to avoid the one-time `needs_review`: rejected, it would keep the gap open for the scripts already shipped.
4. **Chosen**: the whole directory, with over-limit texts sent by reference and loaded on demand.

## Consequences

- A teammate's `git pull` that touches a skill script or reference no longer runs unreviewed.
- A skill directory with many large files makes a long dialog; the limit keeps the payload bounded, not the review.
- A file that a script reads from outside its skill directory (a program it calls, a sourced file elsewhere) is still not covered.
- ADR 0042's consequence gets the line "Superseded by ADR 0060: the other text files of a skill directory are part of Arming."
