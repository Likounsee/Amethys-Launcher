-- The migration role owns the schema; the HTTP runtime role receives only
-- application data access and never schema ownership/DDL privileges.

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'account_runtime') THEN
        RAISE EXCEPTION 'required PostgreSQL role account_runtime does not exist';
    END IF;
END
$$;

GRANT USAGE ON SCHEMA public TO account_runtime;

GRANT SELECT, INSERT, UPDATE, DELETE ON
    accounts,
    mfa_credentials,
    totp_credentials,
    webauthn_credentials,
    mfa_recovery_codes,
    mfa_challenges,
    security_events,
    account_sessions,
    account_session_refresh_tokens,
    account_session_security_events
TO account_runtime;

ALTER DEFAULT PRIVILEGES IN SCHEMA public
    GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO account_runtime;
