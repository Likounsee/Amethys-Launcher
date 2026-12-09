-- One-time password reset proofs. Only SHA-256 token digests are stored.
CREATE TABLE account_password_reset_tokens (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    token_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ,
    CHECK (expires_at > created_at),
    CHECK (consumed_at IS NULL OR consumed_at >= created_at)
);

CREATE INDEX account_password_reset_pending_idx
    ON account_password_reset_tokens (account_id, expires_at)
    WHERE consumed_at IS NULL;

CREATE INDEX account_password_reset_created_idx
    ON account_password_reset_tokens (created_at);

GRANT SELECT, INSERT, UPDATE, DELETE
    ON account_password_reset_tokens TO account_runtime;
