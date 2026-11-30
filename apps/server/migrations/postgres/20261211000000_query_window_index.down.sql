DROP INDEX IF EXISTS idx_spans_project_start;
CREATE INDEX idx_spans_project_start ON spans (project_id, start_timestamp);
