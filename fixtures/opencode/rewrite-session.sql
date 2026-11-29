-- `real-session.sql` with one change (spec #504): the main agent's
-- `subagent` tool call lasts 10 minutes longer (the subagent's last LLM call
-- and its end are 10 minutes later), and the main agent's last LLM call
-- comes after it and writes the whole context again (cache read 0, cache
-- write 57181 instead of read 56111, write 1070): a Cache rewrite after a
-- long tool, as OpenCode's 5-minute Cache lifetime makes happen. Its
-- recorded cost, and the totals of the main session, follow the new tokens
-- at the session's model prices. Everything else is the real session,
-- anonymized. Load this file into an empty SQLite database; no binary `.db`
-- is committed.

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

INSERT INTO `session_v2` (`id`, `project_id`, `workspace_id`, `parent_id`, `fork_session_id`, `fork_boundary`, `slug`, `directory`, `path`, `title`, `version`, `share_url`, `summary_additions`, `summary_deletions`, `summary_files`, `summary_diffs`, `metadata`, `cost`, `tokens_input`, `tokens_output`, `tokens_reasoning`, `tokens_cache_read`, `tokens_cache_write`, `revert`, `permission`, `agent`, `model`, `time_created`, `time_updated`, `time_idle`, `time_viewed`, `idle_outcome`, `time_compacting`, `time_archived`, `time_suspended`, `resume_attempts`)
VALUES
  ('ses_eca9d340dffeYAQbLGdj5EybWf', 'prj_demo', NULL, NULL, NULL, NULL, '<redacted 11 chars>', '/Users/demo/code/real-opencode-session', '', '<redacted 18 chars>', '2.0.28', NULL, NULL, NULL, NULL, NULL, NULL, 0.047239625, 14, 998, 126, 0, 126748, NULL, NULL, 'build', '{"id":"claude-haiku-5-5","providerID":"anthropic"}', 1791897029675, 1791897697838, 1791897697841, 1791897697841, 'succeeded', NULL, NULL, NULL, 0),
  ('ses_eca9c6154ffefqdgXyNN3ObI5i', 'prj_demo', NULL, 'ses_eca9d340dffeYAQbLGdj5EybWf', NULL, NULL, '<redacted 14 chars>', '/Users/demo/code/real-opencode-session', '', '<redacted 27 chars>', '2.0.28', NULL, NULL, NULL, NULL, NULL, NULL, 0.010394609999999999, 14, 1235, 245, 195921, 61552, NULL, NULL, 'general', '{"id":"claude-haiku-5-5","providerID":"anthropic","variant":"default"}', 1791897083591, 1791897694894, 1791897694897, NULL, 'succeeded', NULL, NULL, NULL, 0);

INSERT INTO `session_message` (`id`, `session_id`, `type`, `seq`, `time_created`, `time_updated`, `data`)
VALUES
  ('msg_13562cbf7001eVVCmL5EzV10ez', 'ses_eca9d340dffeYAQbLGdj5EybWf', 'user', 4, 1791897029700, 1791897029701, '{"time":{"created":1791897029700},"text":"<redacted 16 chars>","files":[],"agents":[]}'),
  ('msg_13562cc58001vgZtDtQXU2FL5f', 'ses_eca9d340dffeYAQbLGdj5EybWf', 'assistant', 7, 1791897029728, 1791897032013, '{"time":{"created":1791897029728,"streamed":1791897031990,"completed":1791897032012},"agent":"build","model":{"id":"claude-sonnet-5-5","providerID":"anthropic","variant":"medium"},"content":[{"type":"text","text":"<redacted 194 chars>"}],"snapshot":{"start":"<redacted 40 chars>","end":"<redacted 40 chars>","files":[]},"finish":"stop","rawFinish":"end_turn","cost":0.0324555,"tokens":{"input":4,"output":84,"reasoning":0,"cache":{"read":0,"write":12643}}}'),
  ('msg_13562d54f00107D7K4DSYWtHOB', 'ses_eca9d340dffeYAQbLGdj5EybWf', 'idle', 12, 1791897032015, 1791897032015, '{"time":{"created":1791897032015},"outcome":"succeeded"}'),
  ('msg_13563949a001UU1OrQmhl01xo7', 'ses_eca9d340dffeYAQbLGdj5EybWf', 'model-switched', 14, 1791897080986, 1791897080988, '{"time":{"created":1791897080986},"model":{"id":"claude-haiku-5-5","providerID":"anthropic"},"previous":{"id":"claude-sonnet-5-5","providerID":"anthropic","variant":"medium"}}'),
  ('msg_13563948b001pgfFFAM0KRQ5RW', 'ses_eca9d340dffeYAQbLGdj5EybWf', 'user', 17, 1791897081019, 1791897081020, '{"time":{"created":1791897081019},"text":"<redacted 81 chars>","files":[{"data":"<redacted 159048 chars>","mime":"<redacted 10 chars>","source":{"type":"<redacted 3 chars>","uri":"<redacted 74 chars>"},"name":"<redacted 9 chars>","mention":{"start":43,"end":53,"text":"<redacted 10 chars>"}}],"agents":[]}'),
  ('msg_1356394c9001BK3ThcJdGK7Z51', 'ses_eca9d340dffeYAQbLGdj5EybWf', 'assistant', 18, 1791897081040, 1791897694917, '{"time":{"created":1791897081040,"streamed":1791897083565,"completed":1791897694916},"agent":"build","model":{"id":"claude-haiku-5-5","providerID":"anthropic","variant":"default"},"content":[{"type":"reasoning","text":"","state":{"signature":"<redacted 1324 chars>"},"time":{"created":1791897081877,"completed":1791897082542}},{"type":"tool","id":"toolu_01Hd83hT1PzpkZDEZSbUkUWh","name":"subagent","executed":false,"state":{"status":"completed","input":{"agent":"general","description":"<redacted 27 chars>","prompt":"<redacted 393 chars>"},"content":[{"type":"text","text":"<redacted 1552 chars>"}],"metadata":{"sessionID":"ses_eca9c6154ffefqdgXyNN3ObI5i","status":"completed","truncated":false}},"time":{"created":1791897082547,"ran":1791897083554,"completed":1791897694900}}],"snapshot":{"start":"<redacted 40 chars>","end":"<redacted 40 chars>","files":[]},"finish":"tool-calls","rawFinish":"tool_use","cost":0.007218774999999999,"tokens":{"input":4,"output":283,"reasoning":126,"cache":{"read":0,"write":56111}}}'),
  ('msg_13563cb0b001XEN3dtSpUhNqu8', 'ses_eca9d340dffeYAQbLGdj5EybWf', 'assistant', 27, 1791897694928, 1791897697839, '{"time":{"created":1791897694928,"streamed":1791897697812,"completed":1791897697838},"agent":"build","model":{"id":"claude-haiku-5-5","providerID":"anthropic","variant":"default"},"content":[{"type":"text","text":"<redacted 1502 chars>"}],"snapshot":{"start":"<redacted 40 chars>","end":"<redacted 40 chars>","files":[]},"finish":"stop","rawFinish":"end_turn","cost":0.007457825,"tokens":{"input":2,"output":620,"reasoning":0,"cache":{"read":0,"write":57181}}}'),
  ('msg_13563d671001nCSviuqKd7Jvcy', 'ses_eca9d340dffeYAQbLGdj5EybWf', 'idle', 32, 1791897697841, 1791897697841, '{"time":{"created":1791897697841},"outcome":"succeeded"}'),
  ('msg_135639ec9002yr2mi5WvFRfZMq', 'ses_eca9c6154ffefqdgXyNN3ObI5i', 'user', 4, 1791897083601, 1791897083602, '{"time":{"created":1791897083601},"text":"<redacted 440 chars>"}'),
  ('msg_135639ed4001IML6SIrtBo6ba5', 'ses_eca9c6154ffefqdgXyNN3ObI5i', 'assistant', 5, 1791897083611, 1791897084697, '{"time":{"created":1791897083611,"streamed":1791897084659,"completed":1791897084696},"agent":"general","model":{"id":"claude-haiku-5-5","providerID":"anthropic","variant":"default"},"content":[{"type":"tool","id":"toolu_017yVTBwEmYZ3PZwfnfbSgkJ","name":"read","executed":false,"state":{"status":"completed","input":{"path":"<redacted 67 chars>"},"content":[{"type":"text","text":"<redacted 55490 chars>"}],"metadata":{"truncated":true}},"time":{"created":1791897084335,"ran":1791897084652,"completed":1791897084675}}],"snapshot":{"start":"<redacted 40 chars>","end":"<redacted 40 chars>","files":[]},"finish":"tool-calls","rawFinish":"tool_use","cost":0.0014694,"tokens":{"input":4,"output":89,"reasoning":0,"cache":{"read":0,"write":11396}}}'),
  ('msg_13563a320001iB2IG3YMPvA5Fp', 'ses_eca9c6154ffefqdgXyNN3ObI5i', 'assistant', 12, 1791897084710, 1791897086421, '{"time":{"created":1791897084710,"streamed":1791897086385,"completed":1791897086420},"agent":"general","model":{"id":"claude-haiku-5-5","providerID":"anthropic","variant":"default"},"content":[{"type":"reasoning","text":"","state":{"signature":"<redacted 1092 chars>"},"time":{"created":1791897085609,"completed":1791897085938}},{"type":"tool","id":"toolu_019sSFjpf6YYMSpxEuBLA8nA","name":"read","executed":false,"state":{"status":"completed","input":{"path":"<redacted 67 chars>","offset":878,"limit":400},"content":[{"type":"text","text":"<redacted 28479 chars>"}],"metadata":{"truncated":true}},"time":{"created":1791897085940,"ran":1791897086380,"completed":1791897086398}}],"snapshot":{"start":"<redacted 40 chars>","end":"<redacted 40 chars>","files":[]},"finish":"tool-calls","rawFinish":"tool_use","cost":0.002780785,"tokens":{"input":2,"output":134,"reasoning":71,"cache":{"read":11396,"write":20513}}}'),
  ('msg_13563a9dc001Knke4pESxmH3Iu', 'ses_eca9c6154ffefqdgXyNN3ObI5i', 'assistant', 21, 1791897086433, 1791897087686, '{"time":{"created":1791897086433,"streamed":1791897087650,"completed":1791897087685},"agent":"general","model":{"id":"claude-haiku-5-5","providerID":"anthropic","variant":"default"},"content":[{"type":"tool","id":"toolu_01QyiQK2A9FMdVMCGrqWELy6","name":"read","executed":false,"state":{"status":"completed","input":{"path":"<redacted 67 chars>","offset":1278,"limit":400},"content":[{"type":"text","text":"<redacted 22061 chars>"}],"metadata":{"truncated":true}},"time":{"created":1791897087265,"ran":1791897087644,"completed":1791897087664}}],"snapshot":{"start":"<redacted 40 chars>","end":"<redacted 40 chars>","files":[]},"finish":"tool-calls","rawFinish":"tool_use","cost":0.001681665,"tokens":{"input":2,"output":134,"reasoning":0,"cache":{"read":31909,"write":10363}}}'),
  ('msg_13563aecd001NVUcx9wT987K84', 'ses_eca9c6154ffefqdgXyNN3ObI5i', 'assistant', 28, 1791897087698, 1791897089548, '{"time":{"created":1791897087698,"streamed":1791897089515,"completed":1791897089547},"agent":"general","model":{"id":"claude-haiku-5-5","providerID":"anthropic","variant":"default"},"content":[{"type":"reasoning","text":"","state":{"signature":"<redacted 1228 chars>"},"time":{"created":1791897088680,"completed":1791897089044}},{"type":"tool","id":"toolu_019AHLDXdRcyLcfDzQcE23tq","name":"read","executed":false,"state":{"status":"completed","input":{"path":"<redacted 67 chars>","offset":1678,"limit":300},"content":[{"type":"text","text":"<redacted 19145 chars>"}],"metadata":{"truncated":true}},"time":{"created":1791897089049,"ran":1791897089505,"completed":1791897089524}}],"snapshot":{"start":"<redacted 40 chars>","end":"<redacted 40 chars>","files":[]},"finish":"tool-calls","rawFinish":"tool_use","cost":0.00165517,"tokens":{"input":2,"output":135,"reasoning":88,"cache":{"read":42272,"write":8966}}}'),
  ('msg_13563b6140016mUnAnioxfeOyK', 'ses_eca9c6154ffefqdgXyNN3ObI5i', 'assistant', 37, 1791897089561, 1791897090962, '{"time":{"created":1791897089561,"streamed":1791897090932,"completed":1791897090961},"agent":"general","model":{"id":"claude-haiku-5-5","providerID":"anthropic","variant":"default"},"content":[{"type":"tool","id":"toolu_01SBNYGpXCG6dxfpbWGZVnJZ","name":"read","executed":false,"state":{"status":"completed","input":{"path":"<redacted 67 chars>","offset":1978,"limit":400},"content":[{"type":"text","text":"<redacted 5962 chars>"}],"metadata":{"truncated":false}},"time":{"created":1791897090565,"ran":1791897090926,"completed":1791897090942}}],"snapshot":{"start":"<redacted 40 chars>","end":"<redacted 40 chars>","files":[]},"finish":"tool-calls","rawFinish":"tool_use","cost":0.00156308,"tokens":{"input":2,"output":134,"reasoning":0,"cache":{"read":51238,"write":7868}}}'),
  ('msg_13563bb98001VeEbmuFysTUKKp', 'ses_eca9c6154ffefqdgXyNN3ObI5i', 'assistant', 44, 1791897690974, 1791897694895, '{"time":{"created":1791897690974,"streamed":1791897694873,"completed":1791897694894},"agent":"general","model":{"id":"claude-haiku-5-5","providerID":"anthropic","variant":"default"},"content":[{"type":"reasoning","text":"","state":{"signature":"<redacted 1272 chars>"},"time":{"created":1791897691922,"completed":1791897692087}},{"type":"text","text":"<redacted 1468 chars>"}],"snapshot":{"start":"<redacted 40 chars>","end":"<redacted 40 chars>","files":[]},"finish":"stop","rawFinish":"end_turn","cost":0.0012445099999999999,"tokens":{"input":2,"output":609,"reasoning":86,"cache":{"read":59106,"write":2446}}}'),
  ('msg_13563caf1001Oigny5ErnKc8C6', 'ses_eca9c6154ffefqdgXyNN3ObI5i', 'idle', 51, 1791897694897, 1791897694897, '{"time":{"created":1791897694897},"outcome":"succeeded"}');
