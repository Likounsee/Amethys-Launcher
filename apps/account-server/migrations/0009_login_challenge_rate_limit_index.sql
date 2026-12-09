-- Support bounded account-wide login challenge counting across server replicas.
CREATE INDEX mfa_login_challenges_account_created_idx
    ON mfa_challenges (account_id, created_at DESC)
    WHERE purpose = 'login' AND method = 'totp';
