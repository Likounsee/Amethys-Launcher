-- Pending email changes are bound to one account and one new address.
-- Only SHA-256 digests of the one-time verification proofs are persisted.
ALTER TABLE accounts
    ADD COLUMN display_name VARCHAR(80),
    ADD CONSTRAINT accounts_display_name_check
        CHECK (display_name IS NULL OR (
            length(btrim(display_name)) BETWEEN 1 AND 80
            AND display_name !~ '[[:cntrl:]]'
        ));

CREATE TABLE account_email_change_tokens (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    pending_email_normalized TEXT NOT NULL,
    token_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ,
    CHECK (expires_at > created_at),
    CHECK (consumed_at IS NULL OR consumed_at >= created_at)
);

CREATE INDEX account_email_change_account_pending_idx
    ON account_email_change_tokens (account_id, expires_at)
    WHERE consumed_at IS NULL;

CREATE UNIQUE INDEX account_email_change_email_pending_idx
    ON account_email_change_tokens (pending_email_normalized)
    WHERE consumed_at IS NULL;

CREATE INDEX account_email_change_created_idx
    ON account_email_change_tokens (created_at);

GRANT SELECT, INSERT, UPDATE, DELETE
    ON account_email_change_tokens TO account_runtime;
