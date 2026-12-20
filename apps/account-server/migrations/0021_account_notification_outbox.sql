-- Durable queue for non-secret account security and important-notice emails.
CREATE TABLE account_notification_outbox (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    notification_kind TEXT NOT NULL
        CHECK (notification_kind IN ('device', 'security', 'notice')),
    recipient_override TEXT CHECK (
        recipient_override IS NULL OR (
            length(recipient_override) BETWEEN 3 AND 254
            AND recipient_override = lower(recipient_override)
        )
    ),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'processing', 'delivered', 'dead')),
    attempts SMALLINT NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 12),
    available_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    lease_until TIMESTAMPTZ,
    last_error_code TEXT CHECK (last_error_code IS NULL OR length(last_error_code) <= 64),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    delivered_at TIMESTAMPTZ,
    CHECK (
        (status = 'processing' AND lease_until IS NOT NULL)
        OR (status <> 'processing' AND lease_until IS NULL)
    ),
    CHECK (
        (status = 'delivered' AND delivered_at IS NOT NULL)
        OR (status IN ('pending', 'processing', 'dead') AND delivered_at IS NULL)
    )
);

CREATE INDEX account_notification_outbox_pending_idx
    ON account_notification_outbox (available_at, created_at)
    WHERE status IN ('pending', 'processing');
CREATE INDEX account_notification_outbox_account_idx
    ON account_notification_outbox (account_id, created_at DESC);

GRANT SELECT, INSERT, UPDATE, DELETE
    ON account_notification_outbox TO account_runtime;
