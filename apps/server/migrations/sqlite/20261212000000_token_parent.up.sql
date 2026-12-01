-- The token that created this one, when a token did (#688). Revoking it
-- revokes this one too, and so on down: automation that rotates a token
-- cleans up everything it minted with it.
ALTER TABLE auth_tokens ADD COLUMN parent_token_id INTEGER REFERENCES auth_tokens(id) ON DELETE CASCADE;
CREATE INDEX idx_auth_tokens_parent ON auth_tokens(parent_token_id);
