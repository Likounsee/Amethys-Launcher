-- Short-lived, one-time proof allowing only the initial MFA bootstrap flow.
-- The token is returned once after email verification; only its digest is stored.

CREATE TABLE account_onboarding_tokens (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    token_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ,
    CHECK (expires_at > created_at),
    CHECK (consumed_at IS NULL OR consumed_at >= created_at)
);

CREATE INDEX account_onboarding_tokens_pending_idx
    ON account_onboarding_tokens (account_id, expires_at)
    WHERE consumed_at IS NULL;

GRANT SELECT, INSERT, UPDATE, DELETE
    ON account_onboarding_tokens TO account_runtime;
