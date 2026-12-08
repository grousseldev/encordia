---
date: 2026-03-01
kind: change
refs: [PR#10, issue#8]
areas: [core, parser]
milestone: 13
unknown_key: ignored
---
Rewrote the parser to be pure.

## Why

Tests needed no disk.

## Watch out

Keep it free of I/O.
