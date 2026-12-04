-- The trace an error was sent in (contexts.trace.trace_id), so a trace can
-- count its errors as it counts its logs, spans and metrics. Rows stored
-- before keep NULL: their payload is compressed and is not read back here.
ALTER TABLE events ADD COLUMN trace_id VARCHAR(64);
CREATE INDEX idx_events_project_trace ON events(project_id, trace_id) WHERE trace_id IS NOT NULL;
