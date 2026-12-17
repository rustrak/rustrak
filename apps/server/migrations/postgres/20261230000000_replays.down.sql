ALTER TABLE projects DROP COLUMN replay_hydration_error_issues;
ALTER TABLE projects DROP COLUMN replay_rage_click_issues;
DROP TABLE IF EXISTS replay_urls;
DROP TABLE IF EXISTS replay_traces;
DROP TABLE IF EXISTS replay_tags;
DROP TABLE IF EXISTS replay_clicks;
DROP TABLE IF EXISTS replay_segments;
DROP TABLE IF EXISTS deleted_replays;
DROP TABLE IF EXISTS replays;
