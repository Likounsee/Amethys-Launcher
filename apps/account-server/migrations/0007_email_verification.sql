-- Email ownership verification for pending account registrations.
-- Only a SHA-256 digest of the one-time bearer token is persisted.

ALTER TABLE accounts
    ADD COLUMN email_verified_at TIMESTAMPTZ;

CREATE TABLE account_email_verification_tokens (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    token_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ,
    CHECK (expires_at > created_at),
    CHECK (consumed_at IS NULL OR consumed_at >= created_at)
);

CREATE INDEX account_email_verification_pending_idx
    ON account_email_verification_tokens (account_id, expires_at)
    WHERE consumed_at IS NULL;

CREATE INDEX accounts_email_verified_idx
    ON accounts (email_verified_at)
    WHERE email_verified_at IS NOT NULL;

-- The runtime role must be able to consume verification tokens, but never
-- alter the schema. Keep this explicit even though migration 0004 also sets
-- default table privileges for the migration owner.
GRANT SELECT, INSERT, UPDATE, DELETE
    ON account_email_verification_tokens TO account_runtime;
