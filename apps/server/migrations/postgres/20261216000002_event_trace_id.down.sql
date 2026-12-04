DROP INDEX IF EXISTS idx_events_project_trace;
ALTER TABLE events DROP COLUMN trace_id;
