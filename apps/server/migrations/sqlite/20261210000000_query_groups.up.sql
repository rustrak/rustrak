-- A database span's query shape (services::query_shape), for the Queries
-- tab. The span keeps the shape's 8-byte group; the text is stored once per
-- project. Metadata only on the spans table: a nullable column, no default.
ALTER TABLE spans ADD COLUMN query_group BIGINT;

CREATE TABLE IF NOT EXISTS query_shapes (
    project_id  INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    query_group BIGINT NOT NULL,
    shape       TEXT NOT NULL,
    PRIMARY KEY (project_id, query_group)
);
