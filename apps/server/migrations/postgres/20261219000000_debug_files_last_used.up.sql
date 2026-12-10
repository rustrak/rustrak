-- When a debug file (source map, dSYM, ProGuard...) was last uploaded or
-- used to symbolicate an event: retention deletes the ones unused past their
-- window. Existing rows start now, so the first cleanup takes none of them.
ALTER TABLE source_file_metadata ADD COLUMN last_used_at TIMESTAMPTZ NOT NULL DEFAULT NOW();
