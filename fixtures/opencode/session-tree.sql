-- Synthetic OpenCode v2 database: no real path, prompt, code or secret.
--
-- The two tables below are created as OpenCode v2 (2.0.x) creates them,
-- without the foreign key of `session_v2` to OpenCode's `project` table
-- (the tests never read it). Load this file into an empty SQLite database;
-- no binary `.db` is committed.
--
-- What it holds (epoch milliseconds, T0 = 1790000000000):
--   ses_root_priced    a root with two models, every kind of Prompt, a
--                      recorded cost of 0, a streaming call, a message of an
--                      unknown type and a record whose `data` is not JSON
--   ses_child          a descendant of ses_root_priced that no tool call names
--   ses_root_unpriced  a root with a call that has tokens and no `cost`
--   ses_orphan         a session whose parent does not exist: a root
--   ses_root_tools     a root with a completed tool, a tool error, a running
--                      tool, a tool still streaming its input, a user shell
--                      command (done, then running) and three compactions
--                      (running, failed and completed with tokens)
--   ses_root_agents    a root with a nested subagent: ses_agent_explore (spawned
--                      by a `subagent` tool call), which spawned
--                      ses_agent_reader the same way, and ses_agent_loose, a
--                      child that no tool call names
--   ses_fork           a fork of ses_root_priced, created at T0 + 600 s:
--                      its first three messages are copies made by the fork
--                      (dated before it, as in the original), then its own
--                      two messages

CREATE TABLE `session_v2` (
  `id` text PRIMARY KEY,
  `project_id` text NOT NULL,
  `workspace_id` text,
  `parent_id` text,
  `fork_session_id` text,
  `fork_boundary` text,
  `slug` text NOT NULL,
  `directory` text NOT NULL,
  `path` text,
  `title` text,
  `version` text NOT NULL,
  `share_url` text,
  `summary_additions` integer,
  `summary_deletions` integer,
  `summary_files` integer,
  `summary_diffs` text,
  `metadata` text,
  `cost` real DEFAULT 0 NOT NULL,
  `tokens_input` integer DEFAULT 0 NOT NULL,
  `tokens_output` integer DEFAULT 0 NOT NULL,
  `tokens_reasoning` integer DEFAULT 0 NOT NULL,
  `tokens_cache_read` integer DEFAULT 0 NOT NULL,
  `tokens_cache_write` integer DEFAULT 0 NOT NULL,
  `revert` text,
  `permission` text,
  `agent` text,
  `model` text,
  `time_created` integer NOT NULL,
  `time_updated` integer NOT NULL,
  `time_idle` integer,
  `time_viewed` integer,
  `idle_outcome` text,
  `time_compacting` integer,
  `time_archived` integer,
  `time_suspended` integer,
  `resume_attempts` integer DEFAULT 0 NOT NULL
);
CREATE INDEX `session_v2_project_idx` ON `session_v2` (`project_id`);
CREATE INDEX `session_v2_parent_idx` ON `session_v2` (`parent_id`);

CREATE TABLE `session_message` (
  `id` text PRIMARY KEY,
  `session_id` text NOT NULL,
  `type` text NOT NULL,
  `seq` integer NOT NULL,
  `time_created` integer NOT NULL,
  `time_updated` integer NOT NULL,
  `data` text NOT NULL,
  CONSTRAINT `fk_session_message_session_id_session_v2_id_fk` FOREIGN KEY (`session_id`) REFERENCES `session_v2`(`id`) ON DELETE CASCADE
);
CREATE UNIQUE INDEX `session_message_session_seq_idx` ON `session_message` (`session_id`,`seq`);

INSERT INTO `session_v2` (`id`, `project_id`, `parent_id`, `slug`, `directory`, `title`, `version`, `cost`, `tokens_input`, `time_created`, `time_updated`)
VALUES
  ('ses_root_priced', 'prj_demo', NULL, 'quiet-river', '/Users/demo/code/opencode-app', 'Add a health endpoint', '2.0.28', 99.5, 777, 1790000000000, 1790000020000),
  ('ses_child', 'prj_demo', 'ses_root_priced', 'brave-lake', '/Users/demo/code/opencode-app', 'Look at the routes', '2.0.28', 0, 0, 1790000006000, 1790000009000),
  ('ses_root_unpriced', 'prj_demo', NULL, 'calm-field', '/Users/demo/code/opencode-app', NULL, '2.0.28', 0, 0, 1790000100000, 1790000105000),
  ('ses_orphan', 'prj_demo', 'ses_gone', 'odd-hill', '/Users/demo/code/other-app', NULL, '2.0.28', 0, 0, 1790000200000, 1790000201000),
  ('ses_root_tools', 'prj_demo', NULL, 'tidy-forest', '/Users/demo/code/opencode-app', 'Check the build', '2.0.28', 0, 0, 1790000400000, 1790000410000);

INSERT INTO `session_v2` (`id`, `project_id`, `parent_id`, `fork_session_id`, `fork_boundary`, `slug`, `directory`, `title`, `version`, `cost`, `tokens_input`, `time_created`, `time_updated`)
VALUES
  ('ses_fork', 'prj_demo', NULL, 'ses_root_priced', 'msg_r02', 'wild-meadow', '/Users/demo/code/opencode-app', 'Add a health endpoint (fork)', '2.0.28', 0, 0, 1790000600000, 1790000607000);

INSERT INTO `session_message` (`id`, `session_id`, `type`, `seq`, `time_created`, `time_updated`, `data`)
VALUES
  ('msg_r01', 'ses_root_priced', 'user', 1, 1790000001000, 1790000001000,
   '{"time":{"created":1790000001000},"text":"Add a health endpoint.","files":[],"agents":[]}'),
  ('msg_r02', 'ses_root_priced', 'assistant', 2, 1790000002000, 1790000005000,
   '{"time":{"created":1790000002000,"streamed":1790000004900,"completed":1790000005000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic","variant":"medium"},"content":[{"type":"reasoning","text":"Plan the endpoint first.","state":{"signature":"c2ln"},"time":{"created":1790000002100,"completed":1790000002900}},{"type":"reasoning","text":"","state":{"signature":"c2ln"},"time":{"created":1790000003000}},{"type":"text","text":"I will add it to the router."}],"snapshot":{"start":"aaaa","end":"bbbb","files":[]},"finish":"stop","rawFinish":"end_turn","cost":0.0123,"tokens":{"input":120,"output":80,"reasoning":40,"cache":{"read":4000,"write":300}}}'),
  ('msg_r03', 'ses_root_priced', 'synthetic', 3, 1790000006000, 1790000006000,
   '{"time":{"created":1790000006000},"text":"Remember to run the tests.","description":"A reminder"}'),
  ('msg_r04', 'ses_root_priced', 'system', 4, 1790000007000, 1790000007000,
   '{"time":{"created":1790000007000},"text":"The date is Monday.","description":"Date update"}'),
  ('msg_r05', 'ses_root_priced', 'skill', 5, 1790000008000, 1790000008000,
   '{"time":{"created":1790000008000},"skill":"sk_review","name":"review","text":"Review the diff before answering."}'),
  ('msg_r06', 'ses_root_priced', 'assistant', 6, 1790000009000, 1790000012000,
   '{"time":{"created":1790000009000,"completed":1790000012000},"agent":"build","model":{"id":"claude-haiku-5-5","providerID":"anthropic"},"content":[{"type":"text","text":"Done."}],"finish":"stop","cost":0,"tokens":{"input":30,"output":10,"reasoning":0,"cache":{"read":4300,"write":0}}}'),
  ('msg_r07', 'ses_root_priced', 'idle', 7, 1790000012100, 1790000012100,
   '{"time":{"created":1790000012100},"outcome":"succeeded"}'),
  ('msg_r08', 'ses_root_priced', 'model-switched', 8, 1790000013000, 1790000013000,
   '{"time":{"created":1790000013000},"model":{"id":"claude-haiku-5-5","providerID":"anthropic"},"previous":{"id":"claude-sonnet-5-5","providerID":"anthropic"}}'),
  ('msg_r09', 'ses_root_priced', 'hologram', 9, 1790000014000, 1790000014000,
   '{"time":{"created":1790000014000},"text":"A message type OpenCode may add later."}'),
  ('msg_r10', 'ses_root_priced', 'assistant', 10, 1790000015000, 1790000015000,
   'this data is not json'),
  ('msg_r11', 'ses_root_priced', 'user', 11, 1790000016000, 1790000016000,
   '{"time":{"created":1790000016000},"text":"Now stream something.","files":[],"agents":[]}'),
  ('msg_r12', 'ses_root_priced', 'assistant', 12, 1790000017000, 1790000017500,
   '{"time":{"created":1790000017000},"agent":"build","model":{"id":"claude-haiku-5-5","providerID":"anthropic"},"content":[{"type":"text","text":"Streaming"}]}'),
  ('msg_c01', 'ses_child', 'user', 1, 1790000006100, 1790000006100,
   '{"time":{"created":1790000006100},"text":"List the routes.","files":[],"agents":[]}'),
  ('msg_c02', 'ses_child', 'assistant', 2, 1790000006200, 1790000009000,
   '{"time":{"created":1790000006200,"completed":1790000009000},"agent":"general","model":{"id":"claude-haiku-5-5","providerID":"anthropic"},"content":[{"type":"text","text":"Two routes."}],"finish":"stop","cost":0.001,"tokens":{"input":10,"output":5,"reasoning":0,"cache":{"read":0,"write":0}}}'),
  ('msg_u01', 'ses_root_unpriced', 'user', 1, 1790000101000, 1790000101000,
   '{"time":{"created":1790000101000},"text":"Explain the build.","files":[],"agents":[]}'),
  ('msg_u02', 'ses_root_unpriced', 'assistant', 2, 1790000102000, 1790000103000,
   '{"time":{"created":1790000102000,"completed":1790000103000},"agent":"build","model":{"id":"gpt-5-mini","providerID":"openai"},"content":[{"type":"text","text":"It is a cargo workspace."}],"finish":"stop","tokens":{"input":200,"output":50,"reasoning":25,"cache":{"read":0,"write":0}}}'),
  ('msg_u03', 'ses_root_unpriced', 'assistant', 3, 1790000104000, 1790000105000,
   '{"time":{"created":1790000104000,"completed":1790000105000},"agent":"build","model":{"id":"gpt-5-mini","providerID":"openai"},"content":[{"type":"text","text":"And a web app."}],"finish":"stop","cost":0.0004,"tokens":{"input":210,"output":20,"reasoning":0,"cache":{"read":150,"write":0}}}'),
  ('msg_o01', 'ses_orphan', 'user', 1, 1790000200500, 1790000200500,
   '{"time":{"created":1790000200500},"text":"Who is my parent?","files":[],"agents":[]}'),
  ('msg_t01', 'ses_root_tools', 'user', 1, 1790000400500, 1790000400500,
   '{"time":{"created":1790000400500},"text":"Check the build.","files":[],"agents":[]}'),
  ('msg_t02', 'ses_root_tools', 'assistant', 2, 1790000401000, 1790000405000,
   '{"time":{"created":1790000401000,"completed":1790000405000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic"},"content":[{"type":"text","text":"Let me read the manifest."},{"type":"tool","id":"toolu_read1","name":"read","executed":false,"state":{"status":"completed","input":{"path":"Cargo.toml"},"content":[{"type":"text","text":"[workspace]\nmembers = [\"crates/*\"]"}],"metadata":{"truncated":false}},"time":{"created":1790000401500,"ran":1790000401600,"completed":1790000402000}},{"type":"tool","id":"toolu_bash1","name":"bash","executed":false,"state":{"status":"error","input":{"command":"cargo build"},"error":{"type":"unknown","message":"bash: cargo: command not found"}},"time":{"created":1790000402500,"ran":1790000402600,"completed":1790000403000}}],"finish":"tool-calls","cost":0.02,"tokens":{"input":300,"output":60,"reasoning":0,"cache":{"read":0,"write":0}}}'),
  ('msg_t03', 'ses_root_tools', 'shell', 3, 1790000406000, 1790000406500,
   '{"time":{"created":1790000406000,"completed":1790000406500},"shellID":"sh_status","command":"git status --short","status":"exited","exit":0,"output":{"output":" M Cargo.toml\n","cursor":14,"size":14,"truncated":false}}'),
  ('msg_t04', 'ses_root_tools', 'shell', 4, 1790000407000, 1790000407000,
   '{"time":{"created":1790000407000},"shellID":"sh_watch","command":"tail -f build.log","status":"running"}'),
  ('msg_t05', 'ses_root_tools', 'compaction', 5, 1790000408000, 1790000408000,
   '{"time":{"created":1790000408000},"status":"running","reason":"manual","summary":"","recent":""}'),
  ('msg_t06', 'ses_root_tools', 'compaction', 6, 1790000408500, 1790000408600,
   '{"time":{"created":1790000408500},"status":"failed","reason":"auto","error":{"type":"unknown","message":"summary too long"},"cost":0.001,"tokens":{"input":50,"output":0,"reasoning":0,"cache":{"read":0,"write":0}}}'),
  ('msg_t07', 'ses_root_tools', 'compaction', 7, 1790000409000, 1790000409500,
   '{"time":{"created":1790000409000},"status":"completed","reason":"auto","model":{"id":"claude-haiku-5-5","providerID":"anthropic"},"summary":"The user asked to check the build; cargo is missing.","recent":"Check the build.","cost":0.003,"tokens":{"input":900,"output":150,"reasoning":10,"cache":{"read":0,"write":0}}}'),
  ('msg_t08', 'ses_root_tools', 'assistant', 8, 1790000410000, 1790000410000,
   '{"time":{"created":1790000410000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic"},"content":[{"type":"tool","id":"toolu_grep1","name":"grep","state":{"status":"running","input":{"pattern":"TODO"},"metadata":{}},"time":{"created":1790000410100,"ran":1790000410200}},{"type":"tool","id":"toolu_write1","name":"write","state":{"status":"streaming","input":"{\"path\":\"notes.t"},"time":{"created":1790000410300}}]}');

-- ses_root_agents: a root that spawned ses_agent_explore with a `subagent`
-- tool call; ses_agent_explore spawned ses_agent_reader (a nested subagent)
-- the same way; ses_agent_loose is a child of the root that no `subagent`
-- tool call names (it keeps its parent and has no type or description).
INSERT INTO `session_v2` (`id`, `project_id`, `parent_id`, `slug`, `directory`, `title`, `version`, `time_created`, `time_updated`)
VALUES
  ('ses_root_agents', 'prj_demo', NULL, 'busy-harbor', '/Users/demo/code/agents-app', 'Map the repository', '2.0.28', 1790000500000, 1790000530000),
  ('ses_agent_explore', 'prj_demo', 'ses_root_agents', 'swift-owl', '/Users/demo/code/agents-app', 'Map the modules', '2.0.28', 1790000502000, 1790000508000),
  ('ses_agent_reader', 'prj_demo', 'ses_agent_explore', 'keen-fox', '/Users/demo/code/agents-app', 'Read the manifest', '2.0.28', 1790000504000, 1790000506000),
  ('ses_agent_loose', 'prj_demo', 'ses_root_agents', 'idle-heron', '/Users/demo/code/agents-app', NULL, '2.0.28', 1790000510000, 1790000515000);

INSERT INTO `session_message` (`id`, `session_id`, `type`, `seq`, `time_created`, `time_updated`, `data`)
VALUES
  ('msg_a01', 'ses_root_agents', 'user', 1, 1790000500500, 1790000500500,
   '{"time":{"created":1790000500500},"text":"Map the repository.","files":[],"agents":[]}'),
  ('msg_a02', 'ses_root_agents', 'assistant', 2, 1790000501000, 1790000530000,
   '{"time":{"created":1790000501000,"completed":1790000530000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic"},"content":[{"type":"tool","id":"toolu_sub_explore","name":"subagent","executed":false,"state":{"status":"completed","input":{"agent":"explore","description":"Map the modules","prompt":"List every crate."},"content":[{"type":"text","text":"Three crates."}],"metadata":{"sessionID":"ses_agent_explore"}},"time":{"created":1790000501500,"ran":1790000501600,"completed":1790000509000}},{"type":"text","text":"The repository has three crates."}],"finish":"stop","cost":0.02,"tokens":{"input":500,"output":60,"reasoning":0,"cache":{"read":0,"write":0}}}'),
  ('msg_e01', 'ses_agent_explore', 'user', 1, 1790000502100, 1790000502100,
   '{"time":{"created":1790000502100},"text":"List every crate.","files":[],"agents":[]}'),
  ('msg_e02', 'ses_agent_explore', 'assistant', 2, 1790000502200, 1790000508000,
   '{"time":{"created":1790000502200,"completed":1790000508000},"agent":"explore","model":{"id":"claude-haiku-5-5","providerID":"anthropic"},"content":[{"type":"tool","id":"toolu_sub_reader","name":"subagent","executed":false,"state":{"status":"completed","input":{"agent":"general","description":"Read the manifest"},"content":[{"type":"text","text":"A workspace."}],"metadata":{"sessionID":"ses_agent_reader"}},"time":{"created":1790000503000,"ran":1790000503100,"completed":1790000506500}}],"finish":"stop","cost":0.002,"tokens":{"input":80,"output":20,"reasoning":0,"cache":{"read":300,"write":0}}}'),
  ('msg_g01', 'ses_agent_reader', 'user', 1, 1790000504100, 1790000504100,
   '{"time":{"created":1790000504100},"text":"Read Cargo.toml.","files":[],"agents":[]}'),
  ('msg_g02', 'ses_agent_reader', 'assistant', 2, 1790000504200, 1790000506000,
   '{"time":{"created":1790000504200,"completed":1790000506000},"agent":"general","model":{"id":"claude-haiku-5-5","providerID":"anthropic"},"content":[{"type":"text","text":"A workspace."}],"finish":"stop","cost":0.001,"tokens":{"input":40,"output":10,"reasoning":0,"cache":{"read":100,"write":0}}}'),
  ('msg_l01', 'ses_agent_loose', 'user', 1, 1790000510100, 1790000510100,
   '{"time":{"created":1790000510100},"text":"Check the lockfile.","files":[],"agents":[]}'),
  ('msg_l02', 'ses_agent_loose', 'assistant', 2, 1790000510200, 1790000515000,
   '{"time":{"created":1790000510200,"completed":1790000515000},"agent":"general","model":{"id":"claude-haiku-5-5","providerID":"anthropic"},"content":[{"type":"text","text":"It is up to date."}],"finish":"stop","cost":0.0005,"tokens":{"input":20,"output":5,"reasoning":0,"cache":{"read":50,"write":0}}}');

-- ses_fork: copies of ses_root_priced's first messages (dated before the
-- fork), then the fork's own two messages.
INSERT INTO `session_message` (`id`, `session_id`, `type`, `seq`, `time_created`, `time_updated`, `data`)
VALUES
  ('msg_f01', 'ses_fork', 'user', 1, 1790000001000, 1790000600000,
   '{"time":{"created":1790000001000},"text":"Add a health endpoint.","files":[],"agents":[]}'),
  ('msg_f02', 'ses_fork', 'assistant', 2, 1790000002000, 1790000600000,
   '{"time":{"created":1790000002000,"completed":1790000005000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic"},"content":[{"type":"reasoning","text":"Plan the endpoint first.","state":{"signature":"c2ln"},"time":{"created":1790000002100,"completed":1790000002900}},{"type":"text","text":"I will add it to the router."}],"finish":"stop","cost":0.0123,"tokens":{"input":120,"output":80,"reasoning":40,"cache":{"read":4000,"write":300}}}'),
  ('msg_f03', 'ses_fork', 'shell', 3, 1790000005500, 1790000600000,
   '{"time":{"created":1790000005500,"completed":1790000005600},"shellID":"sh_copied","command":"ls","status":"exited","exit":0,"output":{"output":"Cargo.toml\n","cursor":11,"size":11,"truncated":false}}'),
  ('msg_f04', 'ses_fork', 'user', 4, 1790000601000, 1790000601000,
   '{"time":{"created":1790000601000},"text":"Use a JSON body instead.","files":[],"agents":[]}'),
  ('msg_f05', 'ses_fork', 'assistant', 5, 1790000602000, 1790000606000,
   '{"time":{"created":1790000602000,"completed":1790000606000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic"},"content":[{"type":"text","text":"The endpoint now answers with JSON."}],"finish":"stop","cost":0.002,"tokens":{"input":50,"output":25,"reasoning":0,"cache":{"read":4300,"write":0}}}');
