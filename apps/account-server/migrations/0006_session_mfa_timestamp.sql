-- Persist the MFA verification time in trusted server-side session state.
-- Refresh-token rotation must not modify this timestamp.

ALTER TABLE account_sessions
    ADD COLUMN mfa_authenticated_at TIMESTAMPTZ;

UPDATE account_sessions
SET mfa_authenticated_at = created_at
WHERE mfa_authenticated_at IS NULL;

ALTER TABLE account_sessions
    ALTER COLUMN mfa_authenticated_at SET NOT NULL;
