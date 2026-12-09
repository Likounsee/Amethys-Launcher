-- Enforce handle-change cooldown in the database, not only in the desktop client.
ALTER TABLE account_profiles
    ADD COLUMN last_handle_changed_at TIMESTAMPTZ;

CREATE INDEX account_profiles_visibility_idx
    ON account_profiles (profile_visibility, lower(handle));
