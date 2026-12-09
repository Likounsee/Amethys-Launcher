-- Social profile and platform-agnostic gaming data foundation.
-- External platform credentials are never stored in plaintext. Provider access is
-- optional; Amethys-native profiles and friendships work without integrations.

CREATE TABLE account_profiles (
    account_id UUID PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    handle TEXT NOT NULL,
    bio TEXT NOT NULL DEFAULT '',
    avatar_asset_key TEXT,
    banner_asset_key TEXT,
    profile_visibility TEXT NOT NULL DEFAULT 'public'
        CHECK (profile_visibility IN ('public', 'friends', 'private')),
    activity_visibility TEXT NOT NULL DEFAULT 'friends'
        CHECK (activity_visibility IN ('public', 'friends', 'private')),
    show_presence BOOLEAN NOT NULL DEFAULT TRUE,
    show_game_activity BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CHECK (length(handle) BETWEEN 3 AND 24),
    CHECK (handle ~ '^[A-Za-z0-9_]+$'),
    CHECK (length(bio) <= 280),
    CHECK (bio !~ '[[:cntrl:]]'),
    CHECK (avatar_asset_key IS NULL OR (
        length(avatar_asset_key) BETWEEN 1 AND 512
        AND avatar_asset_key !~ '(^/|\.\.|[[:cntrl:]])'
    )),
    CHECK (banner_asset_key IS NULL OR (
        length(banner_asset_key) BETWEEN 1 AND 512
        AND banner_asset_key !~ '(^/|\.\.|[[:cntrl:]])'
    ))
);

CREATE UNIQUE INDEX account_profiles_handle_ci_idx
    ON account_profiles (lower(handle));

-- Existing accounts receive stable generated handles. New accounts are covered
-- by the trigger, so profile creation remains part of account creation.
INSERT INTO account_profiles (account_id, handle)
SELECT id, 'player_' || substr(replace(id::text, '-', ''), 1, 12)
FROM accounts
ON CONFLICT (account_id) DO NOTHING;

CREATE FUNCTION create_account_profile() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO account_profiles (account_id, handle)
    VALUES (NEW.id, 'player_' || substr(replace(NEW.id::text, '-', ''), 1, 12))
    ON CONFLICT (account_id) DO NOTHING;
    RETURN NEW;
END;
$$;

CREATE TRIGGER accounts_create_profile
AFTER INSERT ON accounts
FOR EACH ROW EXECUTE FUNCTION create_account_profile();

CREATE TABLE account_friendships (
    account_low UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    account_high UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    requested_by UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'accepted', 'blocked')),
    blocked_by UUID REFERENCES accounts(id) ON DELETE CASCADE,
    requested_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    responded_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (account_low, account_high),
    CHECK (account_low < account_high),
    CHECK (requested_by IN (account_low, account_high)),
    CHECK (blocked_by IS NULL OR blocked_by IN (account_low, account_high)),
    CHECK (
        (status = 'blocked' AND blocked_by IS NOT NULL)
        OR (status <> 'blocked' AND blocked_by IS NULL)
    ),
    CHECK (
        (status = 'pending' AND responded_at IS NULL)
        OR (status IN ('accepted', 'blocked') AND responded_at IS NOT NULL)
    )
);

CREATE INDEX account_friendships_incoming_idx
    ON account_friendships (account_high, requested_at DESC)
    WHERE status = 'pending';

CREATE INDEX account_friendships_outgoing_idx
    ON account_friendships (account_low, requested_at DESC)
    WHERE status = 'pending';

CREATE INDEX account_friendships_accepted_low_idx
    ON account_friendships (account_low, updated_at DESC)
    WHERE status = 'accepted';

CREATE INDEX account_friendships_accepted_high_idx
    ON account_friendships (account_high, updated_at DESC)
    WHERE status = 'accepted';

CREATE TABLE account_platform_connections (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    provider TEXT NOT NULL CHECK (provider IN (
        'steam', 'epic', 'gog', 'ubisoft', 'ea', 'xbox', 'playstation', 'nintendo'
    )),
    provider_user_id TEXT NOT NULL,
    provider_display_name TEXT,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'reauth_required', 'revoked')),
    token_key_version TEXT,
    encrypted_access_token BYTEA,
    encrypted_refresh_token BYTEA,
    access_token_expires_at TIMESTAMPTZ,
    connected_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_synced_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    UNIQUE (provider, provider_user_id),
    UNIQUE (account_id, provider),
    CHECK (
        (encrypted_access_token IS NULL AND encrypted_refresh_token IS NULL AND token_key_version IS NULL)
        OR (encrypted_access_token IS NOT NULL AND token_key_version IS NOT NULL)
    ),
    CHECK (
        (status = 'revoked' AND revoked_at IS NOT NULL)
        OR (status <> 'revoked' AND revoked_at IS NULL)
    )
);

CREATE INDEX account_platform_connections_account_idx
    ON account_platform_connections (account_id, connected_at DESC);

CREATE TABLE account_game_activity (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    source TEXT NOT NULL CHECK (source IN (
        'amethys', 'steam', 'epic', 'gog', 'ubisoft', 'ea', 'xbox', 'playstation', 'nintendo'
    )),
    external_game_id TEXT NOT NULL,
    canonical_game_id TEXT,
    game_title_snapshot TEXT NOT NULL,
    total_play_seconds BIGINT NOT NULL DEFAULT 0 CHECK (total_play_seconds >= 0),
    first_played_at TIMESTAMPTZ,
    last_played_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (account_id, source, external_game_id),
    CHECK (length(external_game_id) BETWEEN 1 AND 256),
    CHECK (length(game_title_snapshot) BETWEEN 1 AND 200),
    CHECK (last_played_at IS NULL OR first_played_at IS NULL OR last_played_at >= first_played_at)
);

CREATE INDEX account_game_activity_recent_idx
    ON account_game_activity (account_id, last_played_at DESC NULLS LAST);

CREATE INDEX account_game_activity_playtime_idx
    ON account_game_activity (account_id, total_play_seconds DESC);

CREATE TABLE account_game_achievements (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    source TEXT NOT NULL CHECK (source IN (
        'amethys', 'steam', 'epic', 'gog', 'ubisoft', 'ea', 'xbox', 'playstation', 'nintendo'
    )),
    external_game_id TEXT NOT NULL,
    external_achievement_id TEXT NOT NULL,
    canonical_game_id TEXT,
    title_snapshot TEXT NOT NULL,
    description_snapshot TEXT,
    icon_asset_key TEXT,
    progress_current BIGINT,
    progress_target BIGINT,
    unlocked_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (account_id, source, external_game_id, external_achievement_id),
    CHECK (length(external_game_id) BETWEEN 1 AND 256),
    CHECK (length(external_achievement_id) BETWEEN 1 AND 256),
    CHECK (length(title_snapshot) BETWEEN 1 AND 200),
    CHECK (
        (progress_current IS NULL AND progress_target IS NULL)
        OR (progress_current IS NOT NULL AND progress_target IS NOT NULL
            AND progress_current >= 0 AND progress_target > 0
            AND progress_current <= progress_target)
    )
);

CREATE INDEX account_game_achievements_unlocked_idx
    ON account_game_achievements (account_id, unlocked_at DESC)
    WHERE unlocked_at IS NOT NULL;

CREATE INDEX account_game_achievements_game_idx
    ON account_game_achievements (account_id, source, external_game_id);

GRANT SELECT, INSERT, UPDATE, DELETE
    ON account_profiles, account_friendships, account_platform_connections,
       account_game_activity, account_game_achievements
    TO account_runtime;
GRANT USAGE ON ALL SEQUENCES IN SCHEMA public TO account_runtime;
