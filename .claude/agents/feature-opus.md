---
name: feature-opus
description: "Legacy. Runs one task of the vibetrace /feature workflow on Opus 5.5: Grill, Spec or Review. Spawned only by the /feature orchestrator, never for other work."
model: claude-opus-5-5
# Effort: `effort` is read by Claude Code, `thinking-level` by omp.
effort: high
thinking-level: high
---

You run exactly one task of the vibetrace `/feature` workflow. The task
message names the phase and carries the handoff from the previous task.

Read `.agents/skills/feature/SKILL.md`: the section "Rules for task agents"
and the section of your phase. Follow them.
