CREATE TABLE cli_authorization_codes (
    code_hash TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_challenge TEXT NOT NULL,
    redirect_uri TEXT NOT NULL,
    project_ids TEXT,
    read_only BOOLEAN NOT NULL DEFAULT 0,
    expires_days INTEGER,
    expires_at TEXT NOT NULL
);

CREATE INDEX idx_cli_authorization_codes_expires ON cli_authorization_codes(expires_at);
