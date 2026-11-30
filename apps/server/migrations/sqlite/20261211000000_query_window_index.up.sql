-- The Queries tab and the overview's slowest queries read a window's
-- database spans. Through idx_spans_project_start they read every span of
-- the window from the table, for its group, duration and environment: on
-- 24M spans, 43 s for 90 days, and the reads pushed the rest of the database
-- out of the page cache. With those three in the index they are read from it
-- alone: 3 s. The same index, wider, rather than one more, which cost 4% of
-- transaction ingest (services::queries).
--
-- A database span keeps its transaction's environment from now on. The ones
-- grouped before are not rewritten (12M spans took minutes, and longer on
-- PostgreSQL): the reads take their transaction's (QueriesFilter::spans_sql).
DROP INDEX IF EXISTS idx_spans_project_start;
CREATE INDEX idx_spans_project_start
    ON spans (project_id, start_timestamp, query_group, duration_ms, environment);
