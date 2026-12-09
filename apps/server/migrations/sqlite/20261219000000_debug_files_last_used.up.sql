-- When a debug file (source map, dSYM, ProGuard...) was last uploaded or
-- used to symbolicate an event: retention deletes the ones unused past their
-- window. Existing rows start now, so the first cleanup takes none of them.
-- SQLite adds no column with a computed default: every write sets it.
ALTER TABLE source_file_metadata ADD COLUMN last_used_at TEXT;
UPDATE source_file_metadata SET last_used_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now');
