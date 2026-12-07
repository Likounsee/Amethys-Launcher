-- Password credentials are separate from account profile data.
-- Passwords are stored only as Argon2id PHC strings; plaintext is never persisted.

CREATE TABLE password_credentials (
    account_id UUID PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    password_hash TEXT NOT NULL CHECK (length(password_hash) BETWEEN 80 AND 256),
    password_changed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX password_credentials_changed_at_idx
    ON password_credentials (password_changed_at);
