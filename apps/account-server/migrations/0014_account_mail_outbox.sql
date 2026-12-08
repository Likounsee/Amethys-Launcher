-- Durable, encrypted, at-least-once delivery for account ownership proofs.
CREATE TABLE account_mail_outbox (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    message_kind TEXT NOT NULL CHECK (message_kind IN ('verification', 'password_reset', 'email_change')),
    recipient_normalized TEXT NOT NULL CHECK (
        length(recipient_normalized) BETWEEN 3 AND 254
        AND recipient_normalized = lower(recipient_normalized)
    ),
    encryption_key_version TEXT NOT NULL CHECK (
        length(encryption_key_version) BETWEEN 1 AND 64
        AND encryption_key_version ~ '^[A-Za-z0-9_.-]+$'
    ),
    encrypted_token BYTEA CHECK (encrypted_token IS NULL OR octet_length(encrypted_token) BETWEEN 73 AND 256),
    proof_expires_at TIMESTAMPTZ NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'processing', 'delivered', 'dead')),
    attempts SMALLINT NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 12),
    available_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    lease_until TIMESTAMPTZ,
    last_error_code TEXT CHECK (last_error_code IS NULL OR length(last_error_code) <= 64),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    delivered_at TIMESTAMPTZ,
    CHECK (proof_expires_at > created_at),
    CHECK (
        (status = 'processing' AND lease_until IS NOT NULL)
        OR (status <> 'processing' AND lease_until IS NULL)
    ),
    CHECK (
        (status = 'delivered' AND delivered_at IS NOT NULL AND encrypted_token IS NULL)
        OR (status = 'dead' AND delivered_at IS NULL AND encrypted_token IS NULL)
        OR (status IN ('pending', 'processing') AND delivered_at IS NULL AND encrypted_token IS NOT NULL)
    )
);

CREATE INDEX account_mail_outbox_account_idx ON account_mail_outbox (account_id, created_at);

CREATE INDEX account_mail_outbox_pending_idx
    ON account_mail_outbox (available_at, proof_expires_at, created_at)
    WHERE status IN ('pending', 'processing');

CREATE INDEX account_mail_outbox_expiry_idx
    ON account_mail_outbox (proof_expires_at, created_at)
    WHERE status IN ('pending', 'processing');

CREATE INDEX account_mail_outbox_created_idx
    ON account_mail_outbox (created_at);

GRANT SELECT, INSERT, UPDATE, DELETE ON account_mail_outbox TO account_runtime;
