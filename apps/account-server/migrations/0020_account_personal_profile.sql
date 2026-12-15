-- Minimal personal profile data collected during onboarding.
-- Keep an age band rather than an exact birth date to reduce sensitive data retention.
ALTER TABLE accounts
    ADD COLUMN first_name VARCHAR(80),
    ADD COLUMN last_name VARCHAR(80),
    ADD COLUMN age_band TEXT,
    ADD CONSTRAINT accounts_first_name_check
        CHECK (first_name IS NULL OR (length(btrim(first_name)) BETWEEN 1 AND 80 AND first_name !~ '[[:cntrl:]]')),
    ADD CONSTRAINT accounts_last_name_check
        CHECK (last_name IS NULL OR (length(btrim(last_name)) BETWEEN 1 AND 80 AND last_name !~ '[[:cntrl:]]')),
    ADD CONSTRAINT accounts_age_band_check
        CHECK (age_band IS NULL OR age_band IN ('under_13', '13_15', '16_17', '18_plus')),
    ADD CONSTRAINT accounts_personal_profile_complete_check
        CHECK (
            (first_name IS NULL AND last_name IS NULL AND age_band IS NULL)
            OR (first_name IS NOT NULL AND last_name IS NOT NULL AND age_band IS NOT NULL)
        );

GRANT UPDATE (first_name, last_name, age_band) ON accounts TO account_runtime;
