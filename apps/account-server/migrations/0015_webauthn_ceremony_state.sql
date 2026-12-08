-- WebAuthn ceremony state is strictly server-side and one-use. The
-- webauthn-rs serialization feature is used only for this PostgreSQL store.
ALTER TABLE mfa_challenges
    ADD COLUMN challenge_state JSONB;

CREATE INDEX mfa_challenges_webauthn_pending_idx
    ON mfa_challenges (account_id, created_at)
    WHERE method = 'webauthn' AND consumed_at IS NULL;

COMMENT ON COLUMN mfa_challenges.challenge_state IS
    'Server-only webauthn-rs ceremony state; never expose or accept this value from clients.';
