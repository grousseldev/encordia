-- Synthetic OpenCode `credential` table with one Claude OAuth credential:
-- no real account and a visibly fake token. Load this file into an empty
-- SQLite database; no binary `.db` is committed. `expires` is in epoch
-- milliseconds; a test changes it with an UPDATE.

CREATE TABLE `credential` (
  `id` text PRIMARY KEY,
  `integration_id` text,
  `label` text NOT NULL,
  `value` text NOT NULL,
  `connector_id` text,
  `method_id` text,
  `active` integer,
  `time_created` integer NOT NULL,
  `time_updated` integer NOT NULL
);

INSERT INTO `credential` (`id`, `integration_id`, `label`, `value`, `active`, `time_created`, `time_updated`)
VALUES (
  'cred_demo_other', 'openai', 'OpenAI key • 00000000',
  '{"type":"api","key":"sk-fake-NOT-A-REAL-KEY-other"}',
  1, 1790000000000, 1790000000000
);

INSERT INTO `credential` (`id`, `integration_id`, `label`, `value`, `active`, `time_created`, `time_updated`)
VALUES (
  'cred_demo_claude', 'anthropic', 'Claude OAuth • 00000000',
  '{"type":"oauth","refresh":"sk-ant-ort01-FAKE-REFRESH-NOT-A-REAL-TOKEN","access":"sk-ant-oat01-FAKE-ACCESS-NOT-A-REAL-TOKEN","expires":1893456000000}',
  1, 1790000000000, 1790000000000
);
