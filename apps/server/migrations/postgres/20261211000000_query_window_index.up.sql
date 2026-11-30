-- The Queries tab and the overview's slowest queries read a window's
-- database spans. Through idx_spans_project_start they fetched every span of
-- the window from the table; with what they read carried by the index, an
-- index-only scan answers them. The same index, wider, rather than one more,
-- which cost 4% of transaction ingest (services::queries). See the SQLite
-- migration of the same version for the measurements.
--
-- A database span keeps its transaction's environment from now on; the ones
-- grouped before take it from their transaction, through `transaction_id`,
-- which is why it is carried too. They are not rewritten: an UPDATE of 12M
-- spans had not finished after 30 minutes.
DROP INDEX IF EXISTS idx_spans_project_start;
CREATE INDEX idx_spans_project_start
    ON spans (project_id, start_timestamp)
    INCLUDE (query_group, duration_ms, environment, transaction_id);
