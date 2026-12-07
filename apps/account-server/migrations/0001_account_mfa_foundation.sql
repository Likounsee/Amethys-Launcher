-- Initial account/MFA persistence foundation.
-- Secrets are encrypted or hashed by the application before reaching PostgreSQL.

CREATE TABLE accounts (
    id UUID PRIMARY KEY,
    email_normalized TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'active', 'suspended', 'deletion_pending', 'deleted')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE mfa_credentials (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('totp', 'webauthn')),
    display_name VARCHAR(80) NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending', 'active', 'revoked')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    verified_at TIMESTAMPTZ,
    last_used_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    CHECK (
        (status = 'pending' AND verified_at IS NULL AND revoked_at IS NULL)
        OR (status = 'active' AND verified_at IS NOT NULL AND revoked_at IS NULL)
        OR (status = 'revoked' AND revoked_at IS NOT NULL)
    )
);

CREATE INDEX mfa_credentials_account_status_idx
    ON mfa_credentials (account_id, status);

CREATE TABLE totp_credentials (
    mfa_credential_id UUID PRIMARY KEY
        REFERENCES mfa_credentials(id) ON DELETE CASCADE,
    encrypted_secret BYTEA NOT NULL,
    encryption_key_version TEXT NOT NULL,
    algorithm TEXT NOT NULL CHECK (algorithm IN ('SHA1', 'SHA256', 'SHA512')),
    digits SMALLINT NOT NULL CHECK (digits IN (6, 8)),
    period_seconds SMALLINT NOT NULL CHECK (period_seconds BETWEEN 15 AND 120),
    last_accepted_step BIGINT
);

CREATE TABLE webauthn_credentials (
    mfa_credential_id UUID PRIMARY KEY
        REFERENCES mfa_credentials(id) ON DELETE CASCADE,
    credential_id BYTEA NOT NULL UNIQUE,
    public_key BYTEA NOT NULL,
    sign_count BIGINT NOT NULL DEFAULT 0 CHECK (sign_count >= 0),
    transports TEXT[] NOT NULL DEFAULT '{}',
    backup_eligible BOOLEAN NOT NULL DEFAULT FALSE,
    backup_state BOOLEAN NOT NULL DEFAULT FALSE,
    aaguid UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE mfa_recovery_codes (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    code_hash BYTEA NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    consumed_at TIMESTAMPTZ,
    UNIQUE (account_id, code_hash)
);

CREATE INDEX mfa_recovery_codes_available_idx
    ON mfa_recovery_codes (account_id, created_at)
    WHERE consumed_at IS NULL;

CREATE TABLE mfa_challenges (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    pre_auth_session_id UUID,
    purpose TEXT NOT NULL CHECK (
        purpose IN ('login', 'totp_enrollment', 'webauthn_registration', 'webauthn_assertion', 'recovery')
    ),
    method TEXT NOT NULL CHECK (method IN ('totp', 'webauthn', 'recovery')),
    challenge_hash BYTEA NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ,
    attempts SMALLINT NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    CHECK (expires_at > created_at)
);

CREATE INDEX mfa_challenges_pending_idx
    ON mfa_challenges (account_id, expires_at)
    WHERE consumed_at IS NULL;

CREATE TABLE security_events (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    event_type TEXT NOT NULL,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    request_id UUID,
    metadata JSONB NOT NULL DEFAULT '{}'::JSONB
);

CREATE INDEX security_events_account_time_idx
    ON security_events (account_id, occurred_at DESC);
