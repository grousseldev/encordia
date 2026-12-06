# The status of a unit in its Step terminal follows its Main agent's Agent turn, read from the Source's session

A unit in its Step terminal (an interactive step, an interactive item, a Takeover, a Terminal reopened by "Reopen terminal") has been `waiting` for the user from the moment its Terminal opened until "Step done" (ADR 0009), even while the agent worked on the step's prompt for twenty minutes. The user could not tell from encordia whether the agent worked or waited for them, the Workflow was shown `waiting` the whole time, and the "user" cause of the Waiting time (ADR 0019) counted the agent's own work as time spent waiting for the user. Yet the three Sources already write, in their own session, when each Agent turn ends; the adapters threw that fact away (spec #424, milestone 6o, which corrects 6b).

## Decision

- **A unit in its Step terminal is `running` during the Agent turn of its Main agent and `waiting` (for the user) once that turn has ended.** It alternates as the user and the agent talk. No new Step status is added; autonomous steps do not change.
- **The signal is a fact the Source writes in its own session**, read by each adapter into the common model as `Agent.turn` (`in_progress`, `ended`, or unknown) with one pure "last fact of the agent decides" rule in `encordia-core`, then handed to the engine in memory with the Session change. The facts, per Source:

  | Source | End of an Agent turn | Turn still in progress |
  |---|---|---|
  | Claude Code | `message.stop_reason` is `end_turn`, `max_tokens` or `stop_sequence`, a user line `[Request interrupted…`, a `system` line of subtype `turn_duration`, or the output of a local command such as `/cost` (a user line starting with `<local-command-stdout>` or `<local-command-stderr>`: no model call follows) | a Prompt, a `tool_result`, or a `stop_reason` of `tool_use` (including on a `text` block) |
  | oh-my-pi | `stopReason` is `stop`, `aborted` or `error` | `toolUse`, or a Prompt |
  | OpenCode | a `session_message` row of type `idle` (`outcome` `succeeded` or `failed`), or `finish` of `stop` or `error` | `finish` of `tool-calls`, a message without `time.completed`, or a Prompt |

- **A Subagent launched by a tool leaves the turn in progress** (its Tool call has no result yet); **a background Bash task lets the turn end**.
- **"Unknown" is treated as ended**: a Source that writes no recognised fact gives `waiting`, the 6b behaviour, so a unit is never stuck `running`.
- A Step terminal **opened with the prompt starts `running`**, **without a prompt `waiting`**. The Source exiting or the Terminal closing gives `waiting`.

## Considered Options

1. **A marker asked of the agent** in its Reply, or a status in its deliverable: rejected. It depends on the model obeying, the agent is silent while it works and when interrupted, it costs tokens, and the deliverable is only the *last* Marked reply.
2. **Chosen**: the end of turn the Source writes in its own session, read by the adapters.
3. **The `idle|busy` `status` of `~/.claude/sessions/<pid>.json`**: rejected. Non-public format (ADR 0005), can stay stale (a `busy` frozen for weeks was seen), one Source only; OpenCode has no state file and oh-my-pi's says nothing about it.
4. **The PTY's activity**: rejected. Arbitrary threshold, already rejected by ADR 0019.
5. **A derived column in the Archive** (migration v20): rejected. No route reads it.
6. **The engine re-reading the Archive every second**: rejected. Costly, and a duplicate of indexing.

## Consequences

- A unit and its Workflow alternate `running` ↔ `waiting`.
- The Status history has one row per switch.
- The "user" Waiting time no longer counts the agent's work, with no recomputation of the past (amends ADR 0019): a past Workflow keeps its single "user" interval.
- The step still ends with "Step done": encordia now knows a turn has ended, still not that the step is finished (amends ADR 0009 without replacing it).
- The delay comes from Watching (about 2 s).
- A change of a Source's format brings back the 6b behaviour.
- The rules "the unit is in its Step terminal", the priority of `resume_action` and the exclusion of such a unit from Conflict resolution follow from it.
- A first step towards milestone 3's live status of agents, which this ADR does not decide: `Agent.turn` exists for every agent but only the Main agent's is used, and nothing displays it.

Amended by the follow-up of #431: a Terminal opened without a prompt (a Takeover, "Reopen terminal", the `ReopenTerminal` action of Resume) records how many turn facts its session holds. The engine ignores an `in_progress` Agent turn for that unit, in a Session change as in the replay of an Agent turn seen before the session was linked to the unit, until a Session change reports more facts: a session that stopped in the middle of an Agent turn (a Stop, a crash) no longer turns the unit `running` while nobody works. The count lives in memory with `main_agent_turn` on the Session change, never on SSE nor in the Archive. A Terminal opened with a prompt is unchanged.
