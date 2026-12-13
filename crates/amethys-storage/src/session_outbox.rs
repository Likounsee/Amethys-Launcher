use amethys_errors::{AmethysError, ErrorCode};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use uuid::Uuid;

/// A completed game session waiting to be acknowledged by the account API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameSessionEvent {
    pub session_id: Uuid,
    pub game_id: String,
    pub external_game_id: String,
    pub game_title: String,
    pub started_at_unix: i64,
    pub ended_at_unix: i64,
    pub created_at_unix: i64,
}

/// Durable, idempotent local outbox for completed game sessions.
pub struct SessionOutbox {
    connection: Connection,
}

impl SessionOutbox {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AmethysError> {
        let path = path.as_ref();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(|error| {
                storage_error(format!(
                    "Could not create session outbox directory: {error}"
                ))
            })?;
        }
        let connection = Connection::open(path)
            .map_err(|error| storage_error(format!("Could not open session outbox: {error}")))?;
        connection
            .busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|error| {
                storage_error(format!(
                    "Could not configure session outbox timeout: {error}"
                ))
            })?;
        connection
            .execute_batch(
                "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             CREATE TABLE IF NOT EXISTS game_session_outbox (
                 session_id TEXT PRIMARY KEY NOT NULL,
                 game_id TEXT NOT NULL,
                 external_game_id TEXT NOT NULL,
                 game_title TEXT NOT NULL,
                 started_at_unix INTEGER NOT NULL,
                 ended_at_unix INTEGER NOT NULL,
                 created_at_unix INTEGER NOT NULL,
                 delivered_at_unix INTEGER,
                 CHECK (started_at_unix > 0),
                 CHECK (ended_at_unix > started_at_unix),
                 CHECK (created_at_unix > 0)
             );
             CREATE INDEX IF NOT EXISTS idx_game_session_outbox_pending
                 ON game_session_outbox(delivered_at_unix, created_at_unix);",
            )
            .map_err(|error| {
                storage_error(format!("Could not initialize session outbox: {error}"))
            })?;
        Ok(Self { connection })
    }

    /// Inserts a completed session. Replaying the same UUID and payload is a no-op;
    /// reusing a UUID for different data is rejected rather than silently overwritten.
    pub fn enqueue(&mut self, event: &GameSessionEvent) -> Result<bool, AmethysError> {
        validate_event(event)?;
        let inserted = self.connection.execute(
            "INSERT OR IGNORE INTO game_session_outbox
             (session_id, game_id, external_game_id, game_title, started_at_unix, ended_at_unix, created_at_unix)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                event.session_id.to_string(),
                event.game_id,
                event.external_game_id,
                event.game_title,
                event.started_at_unix,
                event.ended_at_unix,
                event.created_at_unix,
            ],
        ).map_err(|error| storage_error(format!("Could not enqueue game session: {error}")))?;
        if inserted == 1 {
            return Ok(true);
        }

        let existing: Option<(String, String, String, i64, i64, i64)> = self.connection
            .query_row(
                "SELECT game_id, external_game_id, game_title, started_at_unix, ended_at_unix, created_at_unix
                 FROM game_session_outbox WHERE session_id = ?1",
                [event.session_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
            )
            .optional()
            .map_err(|error| storage_error(format!("Could not verify duplicate game session: {error}")))?;
        let expected = (
            event.game_id.clone(),
            event.external_game_id.clone(),
            event.game_title.clone(),
            event.started_at_unix,
            event.ended_at_unix,
            event.created_at_unix,
        );
        if existing.as_ref() == Some(&expected) {
            Ok(false)
        } else {
            Err(storage_error(
                "A game session UUID already exists with different data.".to_owned(),
            ))
        }
    }

    pub fn pending(&self, limit: usize) -> Result<Vec<GameSessionEvent>, AmethysError> {
        let limit = limit.clamp(1, 1000) as i64;
        let mut statement = self
            .connection
            .prepare(
                "SELECT session_id, game_id, external_game_id, game_title,
                    started_at_unix, ended_at_unix, created_at_unix
             FROM game_session_outbox
             WHERE delivered_at_unix IS NULL
             ORDER BY created_at_unix, session_id
             LIMIT ?1",
            )
            .map_err(|error| {
                storage_error(format!("Could not prepare pending session query: {error}"))
            })?;
        let rows = statement
            .query_map([limit], |row| {
                let id: String = row.get(0)?;
                Ok((
                    id,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })
            .map_err(|error| storage_error(format!("Could not query pending sessions: {error}")))?;

        let mut events = Vec::new();
        for row in rows {
            let (
                id,
                game_id,
                external_game_id,
                game_title,
                started_at_unix,
                ended_at_unix,
                created_at_unix,
            ) = row.map_err(|error| {
                storage_error(format!("Could not read pending session: {error}"))
            })?;
            let session_id = Uuid::parse_str(&id).map_err(|error| {
                storage_error(format!("Invalid session UUID in outbox: {error}"))
            })?;
            events.push(GameSessionEvent {
                session_id,
                game_id,
                external_game_id,
                game_title,
                started_at_unix,
                ended_at_unix,
                created_at_unix,
            });
        }
        Ok(events)
    }

    /// Marks a session delivered only after the remote API has acknowledged it.
    pub fn mark_delivered(
        &mut self,
        session_id: Uuid,
        delivered_at_unix: i64,
    ) -> Result<bool, AmethysError> {
        if session_id.is_nil() || delivered_at_unix <= 0 {
            return Err(storage_error(
                "Invalid session delivery acknowledgement.".to_owned(),
            ));
        }
        self.connection
            .execute(
                "UPDATE game_session_outbox SET delivered_at_unix = ?2
             WHERE session_id = ?1 AND delivered_at_unix IS NULL",
                params![session_id.to_string(), delivered_at_unix],
            )
            .map(|changed| changed == 1)
            .map_err(|error| storage_error(format!("Could not acknowledge game session: {error}")))
    }

    pub fn pending_count(&self) -> Result<u64, AmethysError> {
        self.connection
            .query_row(
                "SELECT COUNT(*) FROM game_session_outbox WHERE delivered_at_unix IS NULL",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map(|count| count.max(0) as u64)
            .map_err(|error| storage_error(format!("Could not count pending sessions: {error}")))
    }
}

fn validate_event(event: &GameSessionEvent) -> Result<(), AmethysError> {
    if event.session_id.is_nil()
        || event.game_id.trim().is_empty()
        || event.game_id.len() > 128
        || event.game_id.chars().any(char::is_control)
        || event.external_game_id.trim().is_empty()
        || event.external_game_id.len() > 256
        || event.external_game_id.chars().any(char::is_control)
        || event.game_title.trim().is_empty()
        || event.game_title.chars().count() > 200
        || event.game_title.chars().any(char::is_control)
        || event.started_at_unix <= 0
        || event.ended_at_unix <= event.started_at_unix
        || event.ended_at_unix.saturating_sub(event.started_at_unix) > 86_400
        || event.created_at_unix <= 0
    {
        return Err(storage_error(
            "Invalid completed game session event.".to_owned(),
        ));
    }
    Ok(())
}

fn storage_error(message: String) -> AmethysError {
    AmethysError::new(ErrorCode::StorageQuery, message)
}

#[cfg(test)]
mod tests {
    use super::{GameSessionEvent, SessionOutbox};
    use uuid::Uuid;

    fn event() -> GameSessionEvent {
        GameSessionEvent {
            session_id: Uuid::from_u128(42),
            game_id: "local-game-1".to_owned(),
            external_game_id: "steam:570".to_owned(),
            game_title: "Example game".to_owned(),
            started_at_unix: 1_000,
            ended_at_unix: 1_600,
            created_at_unix: 1_601,
        }
    }

    #[test]
    fn enqueue_is_idempotent_and_conflicting_reuse_is_rejected() {
        let mut outbox = SessionOutbox::open(":memory:").expect("open outbox");
        let event = event();
        assert!(outbox.enqueue(&event).expect("first insert"));
        assert!(!outbox.enqueue(&event).expect("identical retry"));
        let mut conflict = event.clone();
        conflict.game_title = "Different title".to_owned();
        assert!(outbox.enqueue(&conflict).is_err());
        assert_eq!(outbox.pending_count().expect("count"), 1);
    }

    #[test]
    fn acknowledged_sessions_are_not_returned_again() {
        let mut outbox = SessionOutbox::open(":memory:").expect("open outbox");
        let event = event();
        outbox.enqueue(&event).expect("enqueue");
        assert_eq!(outbox.pending(10).expect("pending").len(), 1);
        assert!(outbox.mark_delivered(event.session_id, 1_700).expect("ack"));
        assert!(
            !outbox
                .mark_delivered(event.session_id, 1_701)
                .expect("duplicate ack")
        );
        assert!(outbox.pending(10).expect("pending after ack").is_empty());
    }

    #[test]
    fn invalid_events_are_rejected_before_persistence() {
        let mut outbox = SessionOutbox::open(":memory:").expect("open outbox");
        let mut invalid = event();
        invalid.ended_at_unix = invalid.started_at_unix;
        assert!(outbox.enqueue(&invalid).is_err());
        assert_eq!(outbox.pending_count().expect("count"), 0);
    }
}
