-- Track the short lifetime of an unconfirmed TOTP enrollment.
-- The provisioning URI/secret is never persisted; only the encrypted seed is stored.

ALTER TABLE mfa_credentials
    ADD COLUMN enrollment_expires_at TIMESTAMPTZ;

-- Any legacy pending TOTP setup receives an expiry based on its creation time.
UPDATE mfa_credentials
SET enrollment_expires_at = created_at + INTERVAL '5 minutes'
WHERE kind = 'totp'
  AND status = 'pending'
  AND enrollment_expires_at IS NULL;

ALTER TABLE mfa_credentials
    ADD CONSTRAINT mfa_pending_totp_requires_expiry
    CHECK (kind <> 'totp' OR status <> 'pending' OR enrollment_expires_at IS NOT NULL);

CREATE INDEX mfa_totp_pending_enrollment_expiry_idx
    ON mfa_credentials (enrollment_expires_at)
    WHERE kind = 'totp' AND status = 'pending';

ALTER TABLE mfa_credentials
    ADD CONSTRAINT mfa_active_has_no_enrollment_expiry
    CHECK (status <> 'active' OR enrollment_expires_at IS NULL);
