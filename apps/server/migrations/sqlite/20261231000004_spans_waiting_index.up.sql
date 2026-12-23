-- An OpenTelemetry span names its parent and not its segment, and often
-- arrives before the root that tells which it is (#523). When that root is
-- stored, the spans waiting for it are found here by their parent
-- (digest::processors::segment).
--
-- Partial: a span leaves the index once it has its segment, and a Sentry
-- SDK's spans, which come with one, are never in it.
CREATE INDEX idx_spans_waiting
    ON spans (project_id, trace_id, parent_span_id_int)
    WHERE transaction_id IS NULL
      AND segment_id IS NULL
      AND segment_id_int IS NULL
      AND parent_span_id_int IS NOT NULL;
