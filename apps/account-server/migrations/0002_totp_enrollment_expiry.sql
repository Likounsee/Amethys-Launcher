-- Track the short lifetime of an unconfirmed TOTP enrollment.
-- The provisioning URI/secret is never persisted; only the encrypted seed is stored.

ALTER TABLE mfa_credentials
    ADD COLUMN enrollment_expires_at TIMESTAMPTZ;

CREATE INDEX mfa_totp_pending_enrollment_expiry_idx
    ON mfa_credentials (enrollment_expires_at)
    WHERE kind = 'totp' AND status = 'pending';

ALTER TABLE mfa_credentials
    ADD CONSTRAINT mfa_active_has_no_enrollment_expiry
    CHECK (status <> 'active' OR enrollment_expires_at IS NULL);
