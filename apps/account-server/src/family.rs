//! Transactional family membership and parental-policy operations.
//!
//! Callers must pass the account ID resolved from a validated bearer session.
//! This module never accepts an actor identity from request payloads.

use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum FamilyError {
    #[error("family operation is not authorized")]
    NotAuthorized,
    #[error("family or invitation was not found")]
    NotFound,
    #[error("family membership conflicts with an existing membership")]
    Conflict,
    #[error("family database operation failed")]
    Database(#[from] sqlx::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChildPolicy {
    pub maximum_age_category: i16,
    pub allow_profile_discovery: bool,
    pub allow_friend_requests: bool,
    pub allow_chat: bool,
    pub allow_external_connections: bool,
    pub allow_mature_content: bool,
    pub require_purchase_approval: bool,
}

impl Default for ChildPolicy {
    fn default() -> Self {
        Self {
            maximum_age_category: 12,
            allow_profile_discovery: false,
            allow_friend_requests: false,
            allow_chat: false,
            allow_external_connections: false,
            allow_mature_content: false,
            require_purchase_approval: true,
        }
    }
}

fn is_unique_violation(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(database) if database.code().as_deref() == Some("23505"))
}

/// Create a family and its first active guardian membership atomically.
pub async fn create_family(pool: &PgPool, actor_account_id: Uuid) -> Result<Uuid, FamilyError> {
    let mut transaction = pool.begin().await?;
    let active_account = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id = $1 AND status = 'active' FOR UPDATE",
    )
    .bind(actor_account_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if active_account.is_none() {
        return Err(FamilyError::NotAuthorized);
    }

    let family_id = Uuid::new_v4();
    sqlx::query("INSERT INTO account_families (id, created_by) VALUES ($1, $2)")
        .bind(family_id)
        .bind(actor_account_id)
        .execute(&mut *transaction)
        .await?;
    sqlx::query(
        "INSERT INTO account_family_members
         (family_id, account_id, role, status, invited_by, accepted_at)
         VALUES ($1, $2, 'guardian', 'active', $2, NOW())",
    )
    .bind(family_id)
    .bind(actor_account_id)
    .execute(&mut *transaction)
    .await?;
    sqlx::query(
        "INSERT INTO account_family_events
         (id, family_id, actor_account_id, subject_account_id, event_type)
         VALUES ($1, $2, $3, $3, 'family.created')",
    )
    .bind(Uuid::new_v4())
    .bind(family_id)
    .bind(actor_account_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(family_id)
}

/// Invite an existing active account as a child. Only an active guardian may invite.
pub async fn invite_child(
    pool: &PgPool,
    actor_account_id: Uuid,
    family_id: Uuid,
    child_account_id: Uuid,
) -> Result<(), FamilyError> {
    if actor_account_id == child_account_id {
        return Err(FamilyError::Conflict);
    }

    let mut transaction = pool.begin().await?;
    let guardian = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM account_family_members
            WHERE family_id = $1 AND account_id = $2
              AND role = 'guardian' AND status = 'active'
         )",
    )
    .bind(family_id)
    .bind(actor_account_id)
    .fetch_one(&mut *transaction)
    .await?;
    if !guardian {
        return Err(FamilyError::NotAuthorized);
    }

    let child_active = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM accounts WHERE id = $1 AND status = 'active')",
    )
    .bind(child_account_id)
    .fetch_one(&mut *transaction)
    .await?;
    if !child_active {
        return Err(FamilyError::NotFound);
    }

    let inserted = sqlx::query(
        "INSERT INTO account_family_members
         (family_id, account_id, role, status, invited_by)
         VALUES ($1, $2, 'child', 'invited', $3)",
    )
    .bind(family_id)
    .bind(child_account_id)
    .bind(actor_account_id)
    .execute(&mut *transaction)
    .await;
    if let Err(error) = inserted {
        if is_unique_violation(&error) {
            return Err(FamilyError::Conflict);
        }
        return Err(FamilyError::Database(error));
    }

    sqlx::query(
        "INSERT INTO account_family_events
         (id, family_id, actor_account_id, subject_account_id, event_type)
         VALUES ($1, $2, $3, $4, 'family.child_invited')",
    )
    .bind(Uuid::new_v4())
    .bind(family_id)
    .bind(actor_account_id)
    .bind(child_account_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(())
}

/// Accept only the invitation addressed to the authenticated child account.
pub async fn accept_child_invitation(
    pool: &PgPool,
    actor_account_id: Uuid,
    family_id: Uuid,
) -> Result<(), FamilyError> {
    let mut transaction = pool.begin().await?;
    let accepted = sqlx::query(
        "UPDATE account_family_members
         SET status = 'active', accepted_at = NOW(), updated_at = NOW()
         WHERE family_id = $1 AND account_id = $2
           AND role = 'child' AND status = 'invited'",
    )
    .bind(family_id)
    .bind(actor_account_id)
    .execute(&mut *transaction)
    .await?;
    if accepted.rows_affected() != 1 {
        return Err(FamilyError::NotFound);
    }

    let defaults = ChildPolicy::default();
    sqlx::query(
        "INSERT INTO account_family_policies
         (family_id, child_account_id, maximum_age_category,
          allow_profile_discovery, allow_friend_requests, allow_chat,
          allow_external_connections, allow_mature_content,
          require_purchase_approval, updated_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $2)",
    )
    .bind(family_id)
    .bind(actor_account_id)
    .bind(defaults.maximum_age_category)
    .bind(defaults.allow_profile_discovery)
    .bind(defaults.allow_friend_requests)
    .bind(defaults.allow_chat)
    .bind(defaults.allow_external_connections)
    .bind(defaults.allow_mature_content)
    .bind(defaults.require_purchase_approval)
    .execute(&mut *transaction)
    .await?;
    sqlx::query(
        "INSERT INTO account_family_events
         (id, family_id, actor_account_id, subject_account_id, event_type)
         VALUES ($1, $2, $3, $3, 'family.child_joined')",
    )
    .bind(Uuid::new_v4())
    .bind(family_id)
    .bind(actor_account_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(())
}

/// Update a child's restrictions. The actor must be an active guardian in the same family.
pub async fn update_child_policy(
    pool: &PgPool,
    actor_account_id: Uuid,
    family_id: Uuid,
    child_account_id: Uuid,
    policy: ChildPolicy,
) -> Result<(), FamilyError> {
    if !(12..=18).contains(&policy.maximum_age_category) {
        return Err(FamilyError::Conflict);
    }

    let mut transaction = pool.begin().await?;
    let guardian = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM account_family_members
            WHERE family_id = $1 AND account_id = $2
              AND role = 'guardian' AND status = 'active'
         )",
    )
    .bind(family_id)
    .bind(actor_account_id)
    .fetch_one(&mut *transaction)
    .await?;
    if !guardian {
        return Err(FamilyError::NotAuthorized);
    }

    let updated = sqlx::query(
        "UPDATE account_family_policies p
         SET maximum_age_category = $3,
             allow_profile_discovery = $4,
             allow_friend_requests = $5,
             allow_chat = $6,
             allow_external_connections = $7,
             allow_mature_content = $8,
             require_purchase_approval = $9,
             updated_by = $10,
             updated_at = NOW()
         WHERE p.family_id = $1 AND p.child_account_id = $2
           AND EXISTS (
             SELECT 1 FROM account_family_members m
             WHERE m.family_id = p.family_id AND m.account_id = p.child_account_id
               AND m.role = 'child' AND m.status = 'active'
           )",
    )
    .bind(family_id)
    .bind(child_account_id)
    .bind(policy.maximum_age_category)
    .bind(policy.allow_profile_discovery)
    .bind(policy.allow_friend_requests)
    .bind(policy.allow_chat)
    .bind(policy.allow_external_connections)
    .bind(policy.allow_mature_content)
    .bind(policy.require_purchase_approval)
    .bind(actor_account_id)
    .execute(&mut *transaction)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(FamilyError::NotFound);
    }

    sqlx::query(
        "INSERT INTO account_family_events
         (id, family_id, actor_account_id, subject_account_id, event_type)
         VALUES ($1, $2, $3, $4, 'family.policy_updated')",
    )
    .bind(Uuid::new_v4())
    .bind(family_id)
    .bind(actor_account_id)
    .bind(child_account_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(())
}
/// Decline only an invitation addressed to the authenticated account.
pub async fn decline_child_invitation(
    pool: &PgPool,
    actor_account_id: Uuid,
    family_id: Uuid,
) -> Result<(), FamilyError> {
    let mut transaction = pool.begin().await?;
    let declined = sqlx::query(
        "UPDATE account_family_members
         SET status = 'removed', removed_at = NOW(), updated_at = NOW()
         WHERE family_id = $1 AND account_id = $2
           AND role = 'child' AND status = 'invited'",
    )
    .bind(family_id)
    .bind(actor_account_id)
    .execute(&mut *transaction)
    .await?;
    if declined.rows_affected() != 1 {
        return Err(FamilyError::NotFound);
    }

    sqlx::query(
        "INSERT INTO account_family_events
         (id, family_id, actor_account_id, subject_account_id, event_type)
         VALUES ($1, $2, $3, $3, 'family.invitation_declined')",
    )
    .bind(Uuid::new_v4())
    .bind(family_id)
    .bind(actor_account_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(())
}

/// Remove an invited or active child. Only an active guardian may do so.
pub async fn remove_child(
    pool: &PgPool,
    actor_account_id: Uuid,
    family_id: Uuid,
    child_account_id: Uuid,
) -> Result<(), FamilyError> {
    let mut transaction = pool.begin().await?;
    let guardian = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM account_family_members
            WHERE family_id = $1 AND account_id = $2
              AND role = 'guardian' AND status = 'active'
         )",
    )
    .bind(family_id)
    .bind(actor_account_id)
    .fetch_one(&mut *transaction)
    .await?;
    if !guardian {
        return Err(FamilyError::NotAuthorized);
    }

    let removed = sqlx::query(
        "UPDATE account_family_members
         SET status = 'removed', removed_at = NOW(), updated_at = NOW()
         WHERE family_id = $1 AND account_id = $2
           AND role = 'child' AND status IN ('invited', 'active')",
    )
    .bind(family_id)
    .bind(child_account_id)
    .execute(&mut *transaction)
    .await?;
    if removed.rows_affected() != 1 {
        return Err(FamilyError::NotFound);
    }

    sqlx::query(
        "DELETE FROM account_family_policies
         WHERE family_id = $1 AND child_account_id = $2",
    )
    .bind(family_id)
    .bind(child_account_id)
    .execute(&mut *transaction)
    .await?;

    sqlx::query(
        "INSERT INTO account_family_events
         (id, family_id, actor_account_id, subject_account_id, event_type)
         VALUES ($1, $2, $3, $4, 'family.member_removed')",
    )
    .bind(Uuid::new_v4())
    .bind(family_id)
    .bind(actor_account_id)
    .bind(child_account_id)
    .execute(&mut *transaction)
    .await?;

    transaction.commit().await?;
    Ok(())
}
/// Whether the active child policy blocks public profile discovery.
pub async fn blocks_profile_discovery(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<bool, FamilyError> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1
            FROM account_family_members member
            JOIN account_family_policies policy
              ON policy.family_id = member.family_id
             AND policy.child_account_id = member.account_id
            WHERE member.account_id = $1
              AND member.role = 'child'
              AND member.status = 'active'
              AND policy.allow_profile_discovery = FALSE
        )",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await
    .map_err(FamilyError::Database)
}

/// Whether the active child policy blocks sending or accepting friend requests.
pub async fn blocks_friend_requests(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<bool, FamilyError> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1
            FROM account_family_members member
            JOIN account_family_policies policy
              ON policy.family_id = member.family_id
             AND policy.child_account_id = member.account_id
            WHERE member.account_id = $1
              AND member.role = 'child'
              AND member.status = 'active'
              AND policy.allow_friend_requests = FALSE
        )",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await
    .map_err(FamilyError::Database)
}
