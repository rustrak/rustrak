-- Two-factor sign-in with an authenticator app (TOTP, RFC 6238). A row
-- exists only once the user confirmed a code: the secret of a setup in
-- progress stays in the server-side session. `last_step` is the time step of
-- the last code accepted, so one code cannot be used twice.
CREATE TABLE user_totp (
    user_id INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    secret TEXT NOT NULL,
    last_step BIGINT,
    enabled_at TIMESTAMPTZ NOT NULL
);

-- One-time codes for when the authenticator is lost. Only their SHA-256 is
-- stored; a used code keeps its row with `used_at` set. They hang off the
-- enrollment, not the user: no code can exist, or be left behind, without
-- the `user_totp` row it backs up.
CREATE TABLE user_recovery_codes (
    id SERIAL PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES user_totp(user_id) ON DELETE CASCADE,
    code_hash CHAR(64) NOT NULL,
    used_at TIMESTAMPTZ
);

CREATE INDEX idx_user_recovery_codes_user_id ON user_recovery_codes(user_id);
