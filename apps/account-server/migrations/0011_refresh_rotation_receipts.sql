-- Short-lived encrypted responses make a refresh rotation safely retryable
-- after a committed transaction whose HTTP response was lost.
CREATE TABLE account_session_refresh_receipts (
    refresh_token_hash BYTEA PRIMARY KEY
        REFERENCES account_session_refresh_tokens(token_hash) ON DELETE CASCADE
        CHECK (octet_length(refresh_token_hash) = 32),
    request_id UUID NOT NULL,
    session_id UUID NOT NULL REFERENCES account_sessions(id) ON DELETE CASCADE,
    key_version VARCHAR(64) NOT NULL,
    ciphertext BYTEA NOT NULL CHECK (octet_length(ciphertext) BETWEEN 41 AND 4096),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,
    CHECK (expires_at > created_at),
    UNIQUE (session_id, request_id)
);

CREATE INDEX account_session_refresh_receipts_expiry_idx
    ON account_session_refresh_receipts (expires_at);

REVOKE UPDATE ON account_session_refresh_receipts FROM account_runtime;
GRANT SELECT, INSERT, DELETE ON account_session_refresh_receipts TO account_runtime;
