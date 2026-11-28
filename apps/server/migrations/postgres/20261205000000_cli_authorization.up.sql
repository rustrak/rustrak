-- Browser sign-in for the CLI: the code that the consent page hands back to a
-- loopback listener, redeemed once for an API token.

CREATE TABLE cli_authorization_codes (
    code_hash CHAR(64) PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_challenge VARCHAR(128) NOT NULL,
    redirect_uri VARCHAR(2048) NOT NULL,
    -- What the minted token is narrowed to, decided at consent. NULL
    -- project_ids: every project its owner can otherwise reach. read_only
    -- drops every write permission from the token.
    project_ids TEXT,
    read_only BOOLEAN NOT NULL,
    -- Days until the token expires, or NULL for never.
    expires_days INTEGER,
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX idx_cli_authorization_codes_expires ON cli_authorization_codes(expires_at);
