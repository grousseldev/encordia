-- Synthetic OpenCode v2 database for the Agent turn (ADR 0048): no real path,
-- prompt, code or secret. One root session per end or continuation fact of
-- the Main agent's turn, loaded into an empty SQLite database like the other
-- OpenCode fixtures (no binary `.db` is committed). Epoch milliseconds,
-- T0 = 1790000000000.
--
--   ses_turn_ended        `finish` of `stop`, then an `idle` row (`succeeded`)
--   ses_turn_in_progress  a tool call with no result: a message with no
--                         `completed`, after a `tool-calls` one
--   ses_turn_mid_text     text in the middle of a turn: `finish` of
--                         `tool-calls` on a message holding text and a tool
--   ses_turn_error        `finish` of `error`, no `idle` row
--   ses_turn_interrupted  the user interrupted the agent (Esc): `finish` of
--                         `error` with an `aborted` error, no `idle` row
--   ses_turn_prompt       a Prompt after an end of turn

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

INSERT INTO `session_v2` (`id`, `project_id`, `parent_id`, `slug`, `directory`, `title`, `version`, `time_created`, `time_updated`)
VALUES
  ('ses_turn_ended', 'prj_demo', NULL, 'calm-ended', '/Users/demo/code/turns-app', 'A turn that ended', '2.0.28', 1790000000000, 1790000005000),
  ('ses_turn_in_progress', 'prj_demo', NULL, 'busy-tool', '/Users/demo/code/turns-app', 'A tool with no result', '2.0.28', 1790000100000, 1790000105000),
  ('ses_turn_mid_text', 'prj_demo', NULL, 'chatty-tool', '/Users/demo/code/turns-app', 'Text in the middle of a turn', '2.0.28', 1790000200000, 1790000203000),
  ('ses_turn_error', 'prj_demo', NULL, 'broken-model', '/Users/demo/code/turns-app', 'A turn that ended on an error', '2.0.28', 1790000300000, 1790000303000),
  ('ses_turn_interrupted', 'prj_demo', NULL, 'cut-short', '/Users/demo/code/turns-app', 'A turn the user interrupted', '2.0.28', 1790000500000, 1790000503000),
  ('ses_turn_prompt', 'prj_demo', NULL, 'next-question', '/Users/demo/code/turns-app', 'A Prompt after an end of turn', '2.0.28', 1790000400000, 1790000407000);

INSERT INTO `session_message` (`id`, `session_id`, `type`, `seq`, `time_created`, `time_updated`, `data`)
VALUES
  ('msg_n01', 'ses_turn_ended', 'user', 1, 1790000001000, 1790000001000,
   '{"time":{"created":1790000001000},"text":"Say hello.","files":[],"agents":[]}'),
  ('msg_n02', 'ses_turn_ended', 'assistant', 2, 1790000002000, 1790000004000,
   '{"time":{"created":1790000002000,"completed":1790000004000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic"},"content":[{"type":"text","text":"Hello."}],"finish":"stop","cost":0.001,"tokens":{"input":10,"output":2,"reasoning":0,"cache":{"read":0,"write":0}}}'),
  ('msg_n03', 'ses_turn_ended', 'idle', 3, 1790000004100, 1790000004100,
   '{"time":{"created":1790000004100},"outcome":"succeeded"}'),

  ('msg_p01', 'ses_turn_in_progress', 'user', 1, 1790000101000, 1790000101000,
   '{"time":{"created":1790000101000},"text":"Run the build.","files":[],"agents":[]}'),
  ('msg_p02', 'ses_turn_in_progress', 'assistant', 2, 1790000102000, 1790000103000,
   '{"time":{"created":1790000102000,"completed":1790000103000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic"},"content":[{"type":"tool","id":"toolu_ls1","name":"bash","executed":false,"state":{"status":"completed","input":{"command":"ls"},"content":[{"type":"text","text":"Cargo.toml"}],"metadata":{}},"time":{"created":1790000102100,"ran":1790000102200,"completed":1790000102900}}],"finish":"tool-calls","cost":0.001,"tokens":{"input":10,"output":2,"reasoning":0,"cache":{"read":0,"write":0}}}'),
  ('msg_p03', 'ses_turn_in_progress', 'assistant', 3, 1790000104000, 1790000104000,
   '{"time":{"created":1790000104000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic"},"content":[{"type":"tool","id":"toolu_build1","name":"bash","state":{"status":"running","input":{"command":"make build"},"metadata":{}},"time":{"created":1790000104100,"ran":1790000104200}}]}'),

  ('msg_m01', 'ses_turn_mid_text', 'user', 1, 1790000201000, 1790000201000,
   '{"time":{"created":1790000201000},"text":"Check the tests.","files":[],"agents":[]}'),
  ('msg_m02', 'ses_turn_mid_text', 'assistant', 2, 1790000202000, 1790000203000,
   '{"time":{"created":1790000202000,"completed":1790000203000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic"},"content":[{"type":"text","text":"Let me run them."},{"type":"tool","id":"toolu_test1","name":"bash","state":{"status":"completed","input":{"command":"make test"},"content":[{"type":"text","text":"ok"}],"metadata":{}},"time":{"created":1790000202100,"ran":1790000202200,"completed":1790000202900}}],"finish":"tool-calls","cost":0.001,"tokens":{"input":10,"output":4,"reasoning":0,"cache":{"read":0,"write":0}}}'),

  ('msg_e01', 'ses_turn_error', 'user', 1, 1790000301000, 1790000301000,
   '{"time":{"created":1790000301000},"text":"Say hello.","files":[],"agents":[]}'),
  ('msg_e02', 'ses_turn_error', 'assistant', 2, 1790000302000, 1790000303000,
   '{"time":{"created":1790000302000,"completed":1790000303000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic"},"content":[],"finish":"error","error":{"type":"unknown","message":"The model is overloaded."},"cost":0,"tokens":{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}}}'),

  ('msg_i01', 'ses_turn_interrupted', 'user', 1, 1790000501000, 1790000501000,
   '{"time":{"created":1790000501000},"text":"Refactor the module.","files":[],"agents":[]}'),
  ('msg_i02', 'ses_turn_interrupted', 'assistant', 2, 1790000502000, 1790000503000,
   '{"time":{"created":1790000502000,"completed":1790000503000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic"},"content":[{"type":"text","text":"Let me look at"}],"finish":"error","error":{"type":"aborted","message":"Step interrupted"},"cost":0.001,"tokens":{"input":10,"output":3,"reasoning":0,"cache":{"read":0,"write":0}}}'),

  ('msg_q01', 'ses_turn_prompt', 'user', 1, 1790000401000, 1790000401000,
   '{"time":{"created":1790000401000},"text":"Say hello.","files":[],"agents":[]}'),
  ('msg_q02', 'ses_turn_prompt', 'assistant', 2, 1790000402000, 1790000404000,
   '{"time":{"created":1790000402000,"completed":1790000404000},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic"},"content":[{"type":"text","text":"Hello."}],"finish":"stop","cost":0.001,"tokens":{"input":10,"output":2,"reasoning":0,"cache":{"read":0,"write":0}}}'),
  ('msg_q03', 'ses_turn_prompt', 'idle', 3, 1790000404100, 1790000404100,
   '{"time":{"created":1790000404100},"outcome":"succeeded"}'),
  ('msg_q04', 'ses_turn_prompt', 'user', 4, 1790000406000, 1790000406000,
   '{"time":{"created":1790000406000},"text":"Now say goodbye.","files":[],"agents":[]}');
