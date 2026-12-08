-- Shared, privacy-preserving password-login rate-limit state.
-- Digests are HMAC-SHA256 values; raw email addresses and IP addresses are never stored.

CREATE TABLE account_login_rate_limit_keys (
    subject_kind TEXT NOT NULL CHECK (subject_kind IN ('email', 'ip')),
    key_id TEXT NOT NULL CHECK (length(key_id) BETWEEN 1 AND 32),
    digest BYTEA NOT NULL CHECK (octet_length(digest) = 32),
    last_seen_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (subject_kind, key_id, digest)
);

CREATE TABLE account_login_rate_limit_attempts (
    attempt_id UUID NOT NULL,
    subject_kind TEXT NOT NULL CHECK (subject_kind IN ('email', 'ip')),
    key_id TEXT NOT NULL CHECK (length(key_id) BETWEEN 1 AND 32),
    digest BYTEA NOT NULL CHECK (octet_length(digest) = 32),
    created_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (attempt_id, subject_kind, key_id)
);

CREATE INDEX account_login_rate_limit_attempts_window_idx
    ON account_login_rate_limit_attempts (subject_kind, digest, created_at DESC);

CREATE INDEX account_login_rate_limit_keys_expiry_idx
    ON account_login_rate_limit_keys (last_seen_at);

CREATE INDEX account_login_rate_limit_attempts_expiry_idx
    ON account_login_rate_limit_attempts (created_at);


-- The HTTP runtime may update rate-limit state but never alter its schema.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'account_runtime') THEN
        RAISE EXCEPTION 'required PostgreSQL role account_runtime does not exist';
    END IF;
END
$$;

GRANT SELECT, INSERT, UPDATE, DELETE ON
    account_login_rate_limit_keys,
    account_login_rate_limit_attempts
TO account_runtime;
