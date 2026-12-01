-- The token that created this one, when a token did (#688). Revoking it
-- revokes this one too, and so on down: automation that rotates a token
-- cleans up everything it minted with it.
ALTER TABLE auth_tokens ADD COLUMN parent_token_id INTEGER REFERENCES auth_tokens(id) ON DELETE CASCADE;
-- How many tokens up the chain goes, capped so a cascade always reaches the
-- bottom (SQLite gives up 1000 levels down and rolls the revocation back).
ALTER TABLE auth_tokens ADD COLUMN depth INTEGER NOT NULL DEFAULT 0;
CREATE INDEX idx_auth_tokens_parent ON auth_tokens(parent_token_id);
