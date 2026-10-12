# A template's Workflows are followed on the template's page, grouped by template name in the Archive, with no Workflow-to-Workflow comparison

The maintainer runs the same Templates again and again to build vibetrace, and wants to see a Template get more expensive, slower or more fragile, and to tune its steps (model, effort, skills, gates). The place for that is the Template's page: its Workflows tab (`?tab=workflows`) charts the Template's Workflows in launch order (milestone 7c). Nothing compares two Workflows with each other.

- **A series is the Workflows recorded under one template name in the Archive.** `GET /api/projects/{id}/templates/{name}/workflows` reads `workflows.template_name` within the project, whatever the Workflow's `cwd` (the root or a worktree). A template renamed in the repository starts a new series: two different templates are never mixed, and the old name keeps answering as long as it has Workflows (ticket #227, the "no longer in the repository" page).
- **Each Workflow is read through its own frozen template** (`workflows::view`), so a row carries one set of figures per step of *that* template. Steps are matched by id across Workflows, in the browser. A step a Workflow does not have is absent from its row and is a gap in the chart, never a zero: a new step must not look free in the past.
- **`template_changed` compares frozen texts.** A Workflow is flagged when its frozen template text differs, exactly, from the previous Workflow's of the series (`stats::template_changes`); the first has no previous one. The server computes it over the whole series, so the first Workflow of a range that starts mid-series still carries its mark. The charts mark it with a dotted line, to tie a change of cost to a change of the template, which is all they claim.
- **A row is cheap to read and complete.** The figures of a Workflow (cost with its split by token kind and by model, Rework cost, Elapsed, Active and Waiting time) and those of each step and item are the ones the Workflow page gives, computed by the same functions from `llm_calls`, `tool_calls` and `workflow_unit_states` with no re-parse. The browser keeps the last 20 Workflows by default, 50 or all, so the route returns the whole series and the range is a view.
- **No new SSE event and no new table.** The series refreshes on `workflow-change` of its project, on `session-change` (a new LLM call names no project) and on `resync`/reconnect, a read in flight being neither cancelled nor doubled, as the Repository status and the project's Stats. Only the queries on screen are read again.

## Considered Options

1. **Comparing two chosen Workflows side by side** (the roadmap's first plan for milestone 7): rejected. The question is a trend over many Workflows of one Template, which a series answers and a pairwise diff does not; a pair is also a screen of its own to maintain.
2. **Grouping by the template file's path, or by a stored template id**: rejected. The Archive already records the name at launch; a path would split a series between the root and a worktree, and an id would need a migration for nothing.
3. **Matching steps by position**: rejected. Inserting or removing a step would shift every later one onto the wrong row.
4. **Storing a hash of the frozen template to flag changes**: rejected. The frozen text is already stored; comparing it is exact and needs no migration.
5. **Chosen**: group by template name, match steps by id, compare frozen texts, read everything from the derived and user tables the Workflow page already reads.

## Consequences

- Renaming a template, or reusing a name for a different template, shows as one series; the dotted marks are how a change of content is seen. Only the name is a series' identity.
- A frozen template that no longer parses fails the route with `500`, as it fails the Workflow page.
- A Workflow launched before schema v12 has no Status history: its Waiting time is "not recorded" and its gated steps' Rework cost is unknown, as on its own page (ADR 0019).
- The route reads every Workflow of the name at each request, a handful of reads per Workflow. A project with hundreds of Workflows of one template pays for them all; paging is a later decision if it is felt.
