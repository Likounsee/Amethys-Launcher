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

/// A game process that was launched and durably registered by the Core.
/// The PID is paired with the OS-reported process start time to avoid PID reuse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveGameSession {
    pub session_id: Uuid,
    pub process_id: u32,
    pub process_started_at_unix: i64,
    pub game_id: String,
    pub external_game_id: String,
    pub game_title: String,
    pub started_at_unix: i64,
    pub last_seen_at_unix: i64,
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
                 ON game_session_outbox(delivered_at_unix, created_at_unix);
             CREATE TABLE IF NOT EXISTS active_game_sessions (
                 session_id TEXT PRIMARY KEY NOT NULL,
                 process_id INTEGER NOT NULL CHECK (process_id > 0),
                 process_started_at_unix INTEGER NOT NULL CHECK (process_started_at_unix > 0),
                 game_id TEXT NOT NULL,
                 external_game_id TEXT NOT NULL,
                 game_title TEXT NOT NULL,
                 started_at_unix INTEGER NOT NULL CHECK (started_at_unix > 0),
                 last_seen_at_unix INTEGER NOT NULL CHECK (last_seen_at_unix >= started_at_unix)
             );",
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

    /// Persists process identity before the launch acknowledgement is sent to Desktop.
    pub fn start_active_session(
        &mut self,
        session: &ActiveGameSession,
    ) -> Result<(), AmethysError> {
        validate_active_session(session)?;
        self.connection
            .execute(
                "INSERT INTO active_game_sessions
                 (session_id, process_id, process_started_at_unix, game_id, external_game_id,
                  game_title, started_at_unix, last_seen_at_unix)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    session.session_id.to_string(),
                    session.process_id,
                    session.process_started_at_unix,
                    session.game_id,
                    session.external_game_id,
                    session.game_title,
                    session.started_at_unix,
                    session.last_seen_at_unix,
                ],
            )
            .map_err(|error| {
                storage_error(format!("Could not persist active game session: {error}"))
            })?;
        Ok(())
    }

    /// Returns active sessions left by a previous Core process.
    pub fn active_sessions(&self) -> Result<Vec<ActiveGameSession>, AmethysError> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT session_id, process_id, process_started_at_unix, game_id,
                        external_game_id, game_title, started_at_unix, last_seen_at_unix
                 FROM active_game_sessions ORDER BY started_at_unix, session_id",
            )
            .map_err(|error| {
                storage_error(format!("Could not prepare active session query: {error}"))
            })?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u32>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                ))
            })
            .map_err(|error| {
                storage_error(format!("Could not query active game sessions: {error}"))
            })?;
        let mut sessions = Vec::new();
        for row in rows {
            let (
                id,
                process_id,
                process_started_at_unix,
                game_id,
                external_game_id,
                game_title,
                started_at_unix,
                last_seen_at_unix,
            ) = row.map_err(|error| {
                storage_error(format!("Could not read active game session: {error}"))
            })?;
            sessions.push(ActiveGameSession {
                session_id: Uuid::parse_str(&id).map_err(|error| {
                    storage_error(format!("Invalid active session UUID: {error}"))
                })?,
                process_id,
                process_started_at_unix,
                game_id,
                external_game_id,
                game_title,
                started_at_unix,
                last_seen_at_unix,
            });
        }
        Ok(sessions)
    }

    /// Refreshes the durable liveness checkpoint while the game process is alive.
    pub fn touch_active_session(
        &mut self,
        session_id: Uuid,
        observed_at_unix: i64,
    ) -> Result<bool, AmethysError> {
        if session_id.is_nil() || observed_at_unix <= 0 {
            return Err(storage_error("Invalid active session heartbeat.".to_owned()));
        }
        self.connection
            .execute(
                "UPDATE active_game_sessions SET last_seen_at_unix = MAX(last_seen_at_unix, ?2)
                 WHERE session_id = ?1",
                params![session_id.to_string(), observed_at_unix],
            )
            .map(|changed| changed == 1)
            .map_err(|error| {
                storage_error(format!("Could not update active session heartbeat: {error}"))
            })
    }

    /// Atomically moves an active process into the completed-session outbox.
    /// A recovered process that exited while Core was unavailable is closed at
    /// its last durable heartbeat, avoiding fabricated playtime during downtime.
    pub fn complete_active_session(
        &mut self,
        session_id: Uuid,
        ended_at_unix: i64,
    ) -> Result<bool, AmethysError> {
        if session_id.is_nil() || ended_at_unix <= 0 {
            return Err(storage_error("Invalid active session completion.".to_owned()));
        }
        let transaction = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| {
                storage_error(format!("Could not begin active session completion: {error}"))
            })?;
        let active: Option<(String, String, String, i64)> = transaction
            .query_row(
                "SELECT game_id, external_game_id, game_title, started_at_unix
                 FROM active_game_sessions WHERE session_id = ?1",
                [session_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .map_err(|error| {
                storage_error(format!("Could not load active session for completion: {error}"))
            })?;
        let Some((game_id, external_game_id, game_title, started_at_unix)) = active else {
            transaction.commit().map_err(|error| {
                storage_error(format!("Could not finish empty session transaction: {error}"))
            })?;
            return Ok(false);
        };
        let ended_at_unix = ended_at_unix.max(started_at_unix.saturating_add(1));
        let mut cursor = started_at_unix;
        let mut first_segment = true;
        while cursor < ended_at_unix {
            let segment_end = ended_at_unix.min(cursor.saturating_add(86_400));
            let segment_id = if first_segment {
                session_id
            } else {
                Uuid::new_v4()
            };
            transaction
                .execute(
                    "INSERT INTO game_session_outbox
                     (session_id, game_id, external_game_id, game_title, started_at_unix,
                      ended_at_unix, created_at_unix) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        segment_id.to_string(),
                        game_id,
                        external_game_id,
                        game_title,
                        cursor,
                        segment_end,
                        ended_at_unix,
                    ],
                )
                .map_err(|error| {
                    storage_error(format!("Could not enqueue completed game session: {error}"))
                })?;
            cursor = segment_end;
            first_segment = false;
        }
        transaction
            .execute(
                "DELETE FROM active_game_sessions WHERE session_id = ?1",
                [session_id.to_string()],
            )
            .map_err(|error| {
                storage_error(format!("Could not remove completed active session: {error}"))
            })?;
        transaction.commit().map_err(|error| {
            storage_error(format!("Could not commit completed game session: {error}"))
        })?;
        Ok(true)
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

fn validate_active_session(session: &ActiveGameSession) -> Result<(), AmethysError> {
    if session.session_id.is_nil()
        || session.process_id == 0
        || session.process_started_at_unix <= 0
        || session.game_id.trim().is_empty()
        || session.game_id.len() > 128
        || session.game_id.chars().any(char::is_control)
        || session.external_game_id.trim().is_empty()
        || session.external_game_id.len() > 256
        || session.external_game_id.chars().any(char::is_control)
        || session.game_title.trim().is_empty()
        || session.game_title.chars().count() > 200
        || session.game_title.chars().any(char::is_control)
        || session.started_at_unix <= 0
        || session.last_seen_at_unix < session.started_at_unix
    {
        return Err(storage_error("Invalid active game session.".to_owned()));
    }
    Ok(())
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
    use super::{ActiveGameSession, GameSessionEvent, SessionOutbox};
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
    fn active_session_is_durable_across_outbox_reopen() {
        let path = std::env::temp_dir().join(format!(
            "amethys-session-outbox-{}-{}.sqlite",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                .expect("clock").as_nanos(),
        ));
        let active = ActiveGameSession {
            session_id: Uuid::from_u128(76),
            process_id: 4241,
            process_started_at_unix: 1_000,
            game_id: "local-game-durable".to_owned(),
            external_game_id: "amethys-local:durable".to_owned(),
            game_title: "Durable game".to_owned(),
            started_at_unix: 1_000,
            last_seen_at_unix: 1_005,
        };
        {
            let mut outbox = SessionOutbox::open(&path).expect("open durable outbox");
            outbox.start_active_session(&active).expect("persist active process");
        }
        {
            let outbox = SessionOutbox::open(&path).expect("reopen durable outbox");
            assert_eq!(outbox.active_sessions().expect("recover active process"), vec![active]);
        }
        std::fs::remove_file(&path).expect("remove test database");
    }

    #[test]
    fn active_session_survives_recovery_and_completes_into_outbox() {
        let mut outbox = SessionOutbox::open(":memory:").expect("open outbox");
        let active = ActiveGameSession {
            session_id: Uuid::from_u128(77),
            process_id: 4242,
            process_started_at_unix: 1_000,
            game_id: "local-game-1".to_owned(),
            external_game_id: "steam:570".to_owned(),
            game_title: "Example game".to_owned(),
            started_at_unix: 1_000,
            last_seen_at_unix: 1_000,
        };
        outbox.start_active_session(&active).expect("persist active session");
        assert_eq!(outbox.active_sessions().expect("load active sessions"), vec![active.clone()]);
        assert!(outbox.touch_active_session(active.session_id, 1_005).expect("heartbeat"));
        assert!(outbox.complete_active_session(active.session_id, 1_010).expect("complete"));
        assert!(outbox.active_sessions().expect("no active sessions").is_empty());
        let pending = outbox.pending(10).expect("completed event in outbox");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].session_id, active.session_id);
        assert_eq!(pending[0].started_at_unix, 1_000);
        assert_eq!(pending[0].ended_at_unix, 1_010);
        assert!(!outbox.complete_active_session(active.session_id, 1_020).expect("idempotent completion"));
    }

    #[test]
    fn active_session_completion_splits_long_sessions_into_api_safe_segments() {
        let mut outbox = SessionOutbox::open(":memory:").expect("open outbox");
        let active = ActiveGameSession {
            session_id: Uuid::from_u128(78),
            process_id: 4243,
            process_started_at_unix: 1_000,
            game_id: "local-game-2".to_owned(),
            external_game_id: "amethys-local:game-2".to_owned(),
            game_title: "Long game".to_owned(),
            started_at_unix: 1_000,
            last_seen_at_unix: 1_000,
        };
        outbox.start_active_session(&active).expect("persist active session");
        outbox.complete_active_session(active.session_id, 1_000 + 172_801)
            .expect("complete long session");
        let pending = outbox.pending(10).expect("read segments");
        assert_eq!(pending.len(), 3);
        assert!(pending.iter().all(|event| event.ended_at_unix - event.started_at_unix <= 86_400));
        assert_eq!(pending.first().expect("first").started_at_unix, 1_000);
        assert_eq!(pending.last().expect("last").ended_at_unix, 173_801);
    }

    #[test]
    fn invalid_active_process_identity_is_rejected() {
        let mut outbox = SessionOutbox::open(":memory:").expect("open outbox");
        let mut active = ActiveGameSession {
            session_id: Uuid::from_u128(79),
            process_id: 0,
            process_started_at_unix: 1_000,
            game_id: "local-game-3".to_owned(),
            external_game_id: "amethys-local:game-3".to_owned(),
            game_title: "Invalid process".to_owned(),
            started_at_unix: 1_000,
            last_seen_at_unix: 1_000,
        };
        assert!(outbox.start_active_session(&active).is_err());
        active.process_id = 4244;
        active.last_seen_at_unix = 999;
        assert!(outbox.start_active_session(&active).is_err());
        assert!(outbox.active_sessions().expect("no invalid sessions").is_empty());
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
