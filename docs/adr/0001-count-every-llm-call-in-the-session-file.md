# Count every LLM call in the session file, not only the active branch

oh-my-pi session files are an `id`/`parentId` tree: abandoned `/tree` branches and history before a compaction stay in the file, but the source hides them from the model's context. vibetrace counts tokens and cost for every assistant message in the file, whatever branch it sits on, because vibetrace measures what was consumed and billed, not what the model sees. This also means an adapter never has to walk the tree to find the active path.

## Consequences

A session's totals in vibetrace can be higher than what oh-my-pi reports for its current context. Sessions created by `/fork` or `/branch` copy earlier entries into a new file, so the same LLM calls show up in both sessions; de-duplicating across sessions is left to the multi-session index (milestone 1).
