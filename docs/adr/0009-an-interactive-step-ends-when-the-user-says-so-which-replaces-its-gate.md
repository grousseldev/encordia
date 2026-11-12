# An interactive step ends when the user says so, which replaces its gate

An interactive step runs its Source's own interface in a Terminal, started with the step's prompt, model, effort and permissions. vibetrace cannot tell when an interactive Source has finished (ADR 0008), so the step ends only when the user clicks "step done" in vibetrace: its deliverable is then the last Reply of the session's main agent, read from the Archive, and the Terminal is closed. Ending the step is the user's approval of that deliverable, so an interactive step has no gate: the template validation rejects `gate: true` on an interactive step (ADR 0007). Takeover follows the same rule: an autonomous step that failed or waits for its gate is resumed in a Terminal, becomes a step the user ends by hand, and ending it approves it.

## Considered Options

- The step ends when the Source's process exits: quitting the CLI is an ordinary gesture (or a crash), not the end of the work; the step stays waiting and its session can be reopened in a Terminal.
- Keep `gate` on interactive steps, waiting for an approval after "step done": the refusal would have to send the comment back either into the Terminal (where the user could simply have typed it) or through a non-interactive resume of a session the user was driving; two mechanisms for one intent.
- Accept `gate` on interactive steps and ignore it: a silent field, against strict validation.

## Consequences

- The user can click "step done" while the agent is still mid-turn: the deliverable is then the previous Reply. vibetrace shows a live preview of the last Reply next to the button instead of guarding the action.
- This repository's `feature.yaml` drops `gate` from its interactive steps.

Amended by [ADR 0048](0048-the-status-of-a-unit-in-its-step-terminal-follows-its-main-agents-agent-turn-read-from-the-sources-session.md): a unit in its Step terminal is `running` during its Main agent's Agent turn and `waiting` for the user once it has ended; "Step done" is still how the step ends.
