-- Opaque bearer sessions with short-lived access tokens and rotating refresh tokens.
-- Only SHA-256 digests are persisted; plaintext tokens are returned once.

CREATE TABLE account_sessions (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    device_name VARCHAR(80),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    access_token_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(access_token_hash) = 32),
    access_expires_at TIMESTAMPTZ NOT NULL,
    refresh_expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ,
    CHECK (access_expires_at > created_at),
    CHECK (refresh_expires_at > access_expires_at)
);

CREATE INDEX account_sessions_active_account_idx
    ON account_sessions (account_id, last_seen_at DESC)
    WHERE revoked_at IS NULL;

CREATE TABLE account_session_refresh_tokens (
    token_hash BYTEA PRIMARY KEY CHECK (octet_length(token_hash) = 32),
    session_id UUID NOT NULL REFERENCES account_sessions(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    used_at TIMESTAMPTZ,
    replaced_by_hash BYTEA,
    CHECK (
        (used_at IS NULL AND replaced_by_hash IS NULL)
        OR (used_at IS NOT NULL AND replaced_by_hash IS NOT NULL
            AND octet_length(replaced_by_hash) = 32)
    )
);

CREATE INDEX account_session_refresh_tokens_session_idx
    ON account_session_refresh_tokens (session_id, created_at DESC);

CREATE TABLE account_session_security_events (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    session_id UUID REFERENCES account_sessions(id) ON DELETE SET NULL,
    event_type TEXT NOT NULL CHECK (
        event_type IN ('session.created', 'session.refreshed', 'session.revoked',
                       'session.refresh_reuse_detected', 'session.revoked_others')
    ),
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    metadata JSONB NOT NULL DEFAULT '{}'::JSONB
);

CREATE INDEX account_session_security_events_account_time_idx
    ON account_session_security_events (account_id, occurred_at DESC);
