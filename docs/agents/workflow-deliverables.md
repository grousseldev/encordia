# Measuring the stability of workflow deliverables

The steps of this repository's templates follow the `workflow-step` skill:
a deliverable starts with `Statut : …`, holds fixed sections, is written in
French and stays short. This query measures how well the real deliverables
follow it, per template and step, from the Archive.

Run it read-only (safe while `serve` runs). The Archive is
`<data dir>/vibetrace/vibetrace.db` (macOS:
`~/Library/Application Support/vibetrace/vibetrace.db`). Set `since` to
compare before and after a change of the templates or skills (the date of
the commit that changed them).

```bash
sqlite3 -readonly -column -header "$HOME/Library/Application Support/vibetrace/vibetrace.db" "
WITH d AS (
  SELECT w.template_name AS template, s.step_id AS step, s.deliverable AS text
  FROM workflow_steps s JOIN workflows w ON w.id = s.workflow_id
  WHERE s.status = 'done' AND s.deliverable IS NOT NULL
    AND w.template_name IN ('feature-spec', 'feature-impl', 'improvement', 'bugfix')
    AND w.started_at >= '2026-11-13'
  UNION ALL
  SELECT w.template_name, i.step_id || ' (item)', i.deliverable
  FROM workflow_items i JOIN workflows w ON w.id = i.workflow_id
  WHERE i.status = 'done' AND i.deliverable IS NOT NULL
    AND w.template_name IN ('feature-spec', 'feature-impl', 'improvement', 'bugfix')
    AND w.started_at >= '2026-11-13'
)
SELECT template, step, count(*) AS runs,
  min(length(text)) AS min_len, CAST(avg(length(text)) AS INT) AS avg_len,
  max(length(text)) AS max_len,
  round(100.0 * sum(text LIKE 'Statut :%') / count(*)) AS pct_status,
  round(100.0 * sum(text LIKE '% les %' OR text LIKE '% est %' OR text LIKE '% une %')
        / count(*)) AS pct_fr
FROM d GROUP BY template, step ORDER BY template, step;"
```

## Reading it

- `pct_status`: share of deliverables that start with the status line.
  Expected 100, except `feature-spec/spec`, whose deliverable is the single
  line `#<n> <url>` read by the `spec-to-impl` trigger.
- `pct_fr`: rough share written in French (common French words). Expected
  close to 100; short deliverables (a branch, an issue line) may read 0.
- `min_len` to `max_len`: the spread of one step's deliverables. A ratio
  above about 3 between them, on a step with no verdict, means its shape is
  not fixed enough: tighten the step's skill or `deliverable` text.
- `implement` is reported twice: the step (all its items together, as the
  next steps receive it) and `implement (item)`, one row per ticket.

Baseline before the `workflow-step` skills (all runs up to 2026-11-12):
`pct_status` 0 everywhere; `pct_fr` 12 to 100 depending on the step; the
preflight from 365 to 2 054 characters, the review from 2 742 to 6 967, the
`feature-spec` spec from 56 to 2 973 for a one-line deliverable.
