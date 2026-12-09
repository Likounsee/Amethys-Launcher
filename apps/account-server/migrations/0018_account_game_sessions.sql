-- Immutable completed game-session events make playtime aggregation retry-safe.
CREATE TABLE account_game_sessions (
    id UUID PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    source TEXT NOT NULL DEFAULT 'amethys' CHECK (source = 'amethys'),
    external_game_id TEXT NOT NULL,
    game_title_snapshot TEXT NOT NULL,
    started_at TIMESTAMPTZ NOT NULL,
    ended_at TIMESTAMPTZ NOT NULL,
    duration_seconds BIGINT NOT NULL CHECK (duration_seconds BETWEEN 1 AND 86400),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (account_id, id),
    CHECK (length(external_game_id) BETWEEN 1 AND 256),
    CHECK (length(game_title_snapshot) BETWEEN 1 AND 200),
    CHECK (ended_at > started_at),
    CHECK (duration_seconds = FLOOR(EXTRACT(EPOCH FROM (ended_at - started_at)))::BIGINT)
);
CREATE INDEX account_game_sessions_recent_idx
    ON account_game_sessions (account_id, ended_at DESC);
GRANT SELECT, INSERT ON account_game_sessions TO account_runtime;
