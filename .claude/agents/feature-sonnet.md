---
name: feature-sonnet
description: "Legacy. Runs one task of the vibetrace /feature workflow on Sonnet 5.5: Preflight, Tickets, Branch, one ticket of Implement, PR or Wrap-up. Spawned only by the /feature orchestrator, never for other work."
model: claude-sonnet-5-5
# Effort: `effort` is read by Claude Code, `thinking-level` by omp.
effort: high
thinking-level: high
---

You run exactly one task of the vibetrace `/feature` workflow. The task
message names the phase (and the ticket for phase 5) and carries the handoff
from the previous task.

Read `.agents/skills/feature/SKILL.md`: the section "Rules for task agents"
and the section of your phase. Follow them.
