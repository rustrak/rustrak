DROP INDEX IF EXISTS idx_auth_tokens_parent;
ALTER TABLE auth_tokens DROP COLUMN depth;
ALTER TABLE auth_tokens DROP COLUMN parent_token_id;
