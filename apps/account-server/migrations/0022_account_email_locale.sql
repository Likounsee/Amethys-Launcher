-- Persist the account's email locale and use it when the durable outbox delivers.
ALTER TABLE account_profiles
    ADD COLUMN preferred_locale TEXT NOT NULL DEFAULT 'fr-FR'
    CHECK (preferred_locale IN (
        'fr-FR', 'fr-BE', 'fr-CH', 'fr-CA',
        'en-US', 'en-GB', 'en-CA',
        'es-ES', 'es-MX',
        'de-DE', 'de-CH',
        'it-IT', 'pt-BR'
    ));

GRANT SELECT, UPDATE ON account_profiles TO account_runtime;
