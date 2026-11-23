# A step's prompt inlines its skills and puts what sessions share first

Every step of a Workflow runs in its own session (ADR 0006) and pays again for the text it is given. A step's prompt started with the step's own text, then listed its skills as one line ``Read and follow the skill at `<path>`.`` each, so two sessions differed from their first characters on and each read the same `SKILL.md` files with tool calls. The provider's prompt cache works on an identical prefix, so the expected gain was a cache served from one session to another (spec #497, milestone 6p). The manual checks below show that this gain does not happen on OpenCode or Claude Code: the decision stands for another reason (fewer tool calls), and its first aim is not reached.

## Decision

- **The prompt of a step copies the text of its skills** (Inlined skills), in the order of the Template, without their YAML front matter, each under a heading ``# Skill `<path>` ``. A line `# Step` follows the last one when the step has at least one skill.
- **Then the fixed Deliverable instruction** (ADR 0012), then what varies: the step's prompt with its placeholders replaced, the Deliverable description, the items format, `## Input`, `## Deliverables of previous steps`, the worktree instruction and `## Item <id>`.
- **The texts are read from the project's root each time a prompt is built.** An unreadable skill is refused with `422` at launch, Retry, Resume and Takeover, and fails a unit that starts later, with a reason naming the skill.
- Amends the prompt order of ADR 0011 and ADR 0012 without superseding them.
- **Why, after the checks**: the agent no longer spends tool calls reading each `SKILL.md`, and the part that sessions share comes first, which costs nothing and would serve the cache if a Source set a cache breakpoint after it. It is not decided for a cost gain: the checks below measured none.

## Considered options

1. Start a step from a copy of an upstream step's session (`--fork-session`, `--fork`): rejected. oh-my-pi cannot do it, the Claude Code and oh-my-pi adapters would count the copied LLM calls twice, and the cache expires after 5 minutes (a Gate) or when the model changes. The last section reports the figures of a fork of a seed session: it saves about 80 % of the first call on OpenCode and 45 % on Claude Code, but an OpenCode fork keeps the seed's directory, so it does not suit Item worktrees. Still not adopted; it would need its own ADR.
2. Several steps in one session: rejected. It breaks the Step cost, the Gate and the Effort per step (ADR 0006).
3. A context file shared by the Workflow: rejected. It does not reduce the cache write.
4. Measure first: left to milestone 7d.
5. A Template field or a size threshold to keep some skills as paths: rejected.
6. Chosen: inline every skill and put the shared parts first (for the tool calls saved, not for the cache, see Consequences).

## Consequences

- Longer first prompts; fewer tool calls to read `SKILL.md` files.
- **No cost gain from the cache was measured**: the Inlined skills are written to the cache again by each session, on OpenCode and on Claude Code, in one directory and in Item worktrees. The 5 to 15 % of the cost of a Workflow that spec #497 expected is not reached. The figures are below.
- The cache is shared only between sessions of the same model, less than 5 minutes apart, with an identical system prompt, and only up to the last cache breakpoint of the Source (OpenCode: the system messages and the last two messages).
- A skill edited during a Workflow is taken as it is when the next prompt is built.
- The open question of spec #497 about the working directory in the system prompt is answered: it is in OpenCode's, and Item worktrees then share only the tools.
- A later change of the cost aim (a fork of a seed session, a Source moving its cache breakpoints) needs a new check and, for a fork, its own ADR.

## Manual check of the cache sharing

Two OpenCode sessions of the same model, started less than 5 minutes apart, each with a prompt made of the same Inlined skills and a different step part. Figure read: the cache read of the first LLM call of the second session (Archive, LLM calls of the agent).

- **Model**: `anthropic/claude-sonnet-5-5` (OpenCode, effort low).
- **Date**: 2026-11-23.
- **Setup**: two temporary templates (`cache-check-same-dir`, `cache-check-worktrees`), a `plan` step that hands over items `a` then `b` (`b` needs `a`), and a repeated `probe` step whose prompt starts with the text of five `SKILL.md` files (about 21 KB, front matter removed) and ends with `## Item <id>`. `probe` runs in the Workflow's directory in the first template, in one Item worktree per item (`parallel: true`) in the second. Each item starts a few seconds after the end of the previous one. The figures are the first LLM call of the main agent of each item session.

| Case | Item | Input | Cache read | Cache write | Share read from the cache |
| --- | --- | --- | --- | --- | --- |
| Same directory | a | 4 | 12 763 | 6 933 | 64.8 % |
| Same directory | b | 4 | 12 763 | 6 933 | 64.8 % |
| Two Item worktrees | a | 4 | 6 174 | 13 608 | 31.2 % |
| Two Item worktrees | b | 4 | 6 174 | 13 608 | 31.2 % |

The `plan` session of the same Workflow, with a short prompt, wrote 13 299 tokens (then read them in the next run): that is OpenCode's system prompt and tool definitions, before any user text. The run was repeated (two more Workflows five minutes earlier) with the same figures.

**Conclusion**:

- **Same directory**: the 12 763 tokens read are the system prompt and the tools, shared with any session. Item `b` wrote the same 6 933 tokens as item `a`: the Inlined skills, identical at the start of both prompts, were **not** served from the cache. The gain expected from the prompt order is not shown by this check.
- **Item worktrees**: the working directory is in OpenCode's system prompt and differs between worktrees, so only 6 174 tokens are shared instead of 12 763. Item worktrees share less than a single directory, as feared.
- **Cause of the first point**: OpenCode sets its cache breakpoints on the first two system messages and on the last two non-system messages (`applyCaching`, `provider/transform.ts`). The provider's cache finds an entry only at a boundary where an earlier request wrote one. At the first call of a session the only non-system message is the prompt, a single text block: the skills and the part that varies are not separated by any breakpoint, and the end of the message of `b` matches no entry written by `a`. The first system message holds the environment (date, working directory, model, platform), after the tool definitions: this is why only the tools (6 174 tokens) are shared between Item worktrees. Source: OpenCode issues anomalyco/opencode#43507 and #32622, not a reading of the code of the version used here (v2.2.5).
- **What it means for this decision**: with OpenCode, putting the shared text first in one prompt does not make another session read it from the cache, in one directory or in Item worktrees, and putting it in the system prompt would not work in Item worktrees (the working directory comes first). The cost gain expected from the prompt order (5 to 15 % of a Workflow) is not reachable on OpenCode. What remains is the tool calls that no longer read each `SKILL.md`. Claude Code gives the same result (next section). oh-my-pi was not measured.

## Same check on Claude Code

Same templates with `source: claude-code` and the model `claude-sonnet-5-5`, run on 2026-11-23, each item started a few seconds after the end of the previous one. Figures of the first LLM call of the main agent of each item session.

| Case | Item | Input | Cache read | Cache write | Share read from the cache |
| --- | --- | --- | --- | --- | --- |
| Same directory | a | 2 | 12 333 | 21 146 | 36.8 % |
| Same directory | b | 2 | 14 204 | 19 275 | 42.4 % |
| Two Item worktrees | a | 2 | 14 204 | 19 508 | 42.1 % |
| Two Item worktrees | b | 2 | 14 204 | 19 508 | 42.1 % |

**Conclusion**:

- **The Inlined skills are not served from the cache.** In one directory, `b` reads 1 871 tokens more than `a` but still writes 19 275 tokens. The skills are about 6 to 7k tokens (OpenCode wrote 6 933 for the same text): had `b` read them, its cache write would be that much lower.
- **The working directory does not prevent the sharing of what is shared.** In the worktrees, `a` reads 14 204 tokens written by the earlier run in another directory, and `a` and `b` read the same figure. What is shared (Claude Code's system prompt and tools, about 12 to 14k tokens) is shared with or without this decision.
- The cause on Claude Code was not checked. The result is the same as on OpenCode, which fits the same explanation (the skills and the part that varies are one text block, and no breakpoint falls between them).
- **For the decision**: on OpenCode and on Claude Code, the order of the prompt does not give the expected cost gain (5 to 15 % of a Workflow). The decision keeps its other benefit, fewer tool calls to read each `SKILL.md`, and the check should be redone if a Source's cache breakpoints change.

## Check of the rejected option 1: a fork of a seed session

Option 1 above was rejected on reasons, not figures. Two manual checks followed, on 2026-11-23, with `claude-sonnet-5-5` and a "seed" session that holds only the skills (the same text as above, then `Reply ok.`), forked once per item with `claude -p --resume <id> --fork-session` and `opencode run --session <id> --fork`. Figures of the new call of each fork (the first LLM call of the fork for OpenCode, the second for Claude Code, whose fork copies the seed's call first: it is counted twice in the Archive).

| Source | Case | Seed read / write | Fork read / write |
| --- | --- | --- | --- |
| OpenCode | Same directory | 12 763 / 6 828 | 19 591 / 17 (item a and item b) |
| Claude Code | Same directory | 14 204 / 19 389 | 24 438 / 9 245 (item a and item b) |
| Claude Code | Two worktrees | 14 204 / 19 046 | 24 438 / 12 487 (item a and item b) |

For comparison, independent sessions read 12 763 and wrote 6 933 on OpenCode, and read 14 204 and wrote about 19 300 on Claude Code (sections above).

**Conclusion**:

- **OpenCode**: a fork reads the whole history of the seed, skills included, and writes 17 tokens. With the cache prices assumed here (write 1.25 times, read 0.1 times the base price, not read from the Archive), the first call costs about 80 % less, and the seed pays for itself from two forks.
- **Claude Code**: a fork reads about 10 200 tokens more than an independent session and writes about 10 000 fewer: about 45 % less on the first call, worth it from three forks. The reason the read stops at 24 438 tokens, below the 33 600 of the seed, was not found.
- **The `cwd` of a fork on OpenCode is the seed's**: a fork started from a worktree runs its commands and writes its files in the seed's directory (checked with `pwd` and a file written by the fork), not in the worktree. Forks suit items that share a directory, not Item worktrees, where they would edit the repository. OpenCode's working directory in the system prompt would also leave only the tools shared (6 174 tokens) between worktrees.
- **Claude Code**: the forks of the two worktrees recorded the worktree as their `cwd` and read the same 24 438 tokens. Whether their commands and files go to the worktree was not checked.
- Not measured: forks started in parallel, a seed older than the 5 minutes of the cache, oh-my-pi (cannot fork).
- **For the decision**: these figures do not justify replacing this ADR's decision or amending ADR 0006 for now. A fork would help OpenCode items that share a directory and Claude Code items, and would need its own ADR and spec, with the double counting of the copied call fixed in the Claude Code adapter.
