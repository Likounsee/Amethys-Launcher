use amethys_account_server::family::{
    ChildPolicy, FamilyError, accept_child_invitation, blocks_friend_requests,
    blocks_profile_discovery, create_family, decline_child_invitation, invite_child,
    remove_child, update_child_policy,
};
use sqlx::{PgPool, postgres::PgPoolOptions};
use uuid::Uuid;

async fn test_pool() -> PgPool {
    let database_url = std::env::var("TEST_DATABASE_URL")
        .expect("TEST_DATABASE_URL must point to a migrated PostgreSQL test database");
    PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("connect to PostgreSQL test database")
}

async fn create_active_account(pool: &PgPool) -> Uuid {
    let account_id = Uuid::new_v4();
    let email = format!("{account_id}@family-test.example");
    sqlx::query("INSERT INTO accounts (id, email_normalized, status) VALUES ($1, $2, 'active')")
        .bind(account_id)
        .bind(email)
        .execute(pool)
        .await
        .expect("create active family test account");
    account_id
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and the account-server migrations"]
async fn child_membership_requires_acceptance_and_guardian_policy_authorization() {
    let pool = test_pool().await;
    let guardian = create_active_account(&pool).await;
    let second_guardian = create_active_account(&pool).await;
    let child = create_active_account(&pool).await;
    let declined_child = create_active_account(&pool).await;

    let family = create_family(&pool, guardian)
        .await
        .expect("create family with its first guardian");
    invite_child(&pool, guardian, family, child)
        .await
        .expect("active guardian can invite an active child account");

    let policy_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM account_family_policies WHERE family_id = $1 AND child_account_id = $2",
    )
    .bind(family)
    .bind(child)
    .fetch_one(&pool)
    .await
    .expect("read policy count");
    assert_eq!(policy_count, 0, "an invitation is not parental consent");

    let premature_policy =
        update_child_policy(&pool, guardian, family, child, ChildPolicy::default()).await;
    assert!(matches!(premature_policy, Err(FamilyError::NotFound)));

    accept_child_invitation(&pool, child, family)
        .await
        .expect("only the invited child account can accept");

    let defaults = sqlx::query(
        "SELECT maximum_age_category, allow_profile_discovery, allow_friend_requests,
                allow_chat, allow_external_connections, allow_mature_content,
                require_purchase_approval
         FROM account_family_policies
         WHERE family_id = $1 AND child_account_id = $2",
    )
    .bind(family)
    .bind(child)
    .fetch_one(&pool)
    .await
    .expect("read restrictive default policy");
    use sqlx::Row;
    assert_eq!(
        defaults
            .try_get::<i16, _>("maximum_age_category")
            .expect("read policy field"),
        12
    );
    assert!(
        !defaults
            .try_get::<bool, _>("allow_profile_discovery")
            .unwrap()
    );
    assert!(
        !defaults
            .try_get::<bool, _>("allow_friend_requests")
            .unwrap()
    );
    assert!(!defaults.try_get::<bool, _>("allow_chat").unwrap());
    assert!(
        !defaults
            .try_get::<bool, _>("allow_external_connections")
            .unwrap()
    );
    assert!(!defaults.try_get::<bool, _>("allow_mature_content").unwrap());
    assert!(
        defaults
            .try_get::<bool, _>("require_purchase_approval")
            .unwrap()
    );
    assert!(blocks_profile_discovery(&pool, child).await.unwrap());
    assert!(blocks_friend_requests(&pool, child).await.unwrap());

    let updated_policy = ChildPolicy {
        maximum_age_category: 16,
        allow_profile_discovery: false,
        allow_friend_requests: true,
        allow_chat: false,
        allow_external_connections: false,
        allow_mature_content: false,
        require_purchase_approval: true,
    };
    update_child_policy(&pool, guardian, family, child, updated_policy)
        .await
        .expect("active guardian can update a child's policy");
    assert!(!blocks_profile_discovery(&pool, child).await.unwrap());
    assert!(!blocks_friend_requests(&pool, child).await.unwrap());

    assert!(matches!(
        update_child_policy(&pool, child, family, child, ChildPolicy::default()).await,
        Err(FamilyError::NotAuthorized)
    ));

    let other_family = create_family(&pool, second_guardian)
        .await
        .expect("create a second family");
    assert!(matches!(
        invite_child(&pool, second_guardian, other_family, child).await,
        Err(FamilyError::Conflict)
    ));

    invite_child(&pool, second_guardian, other_family, declined_child)
        .await
        .expect("second guardian can invite a different child");
    decline_child_invitation(&pool, declined_child, other_family)
        .await
        .expect("invited child can decline their own invitation");
    assert!(matches!(
        accept_child_invitation(&pool, declined_child, other_family).await,
        Err(FamilyError::NotFound)
    ));

    remove_child(&pool, guardian, family, child)
        .await
        .expect("active guardian can remove a child");
    let removed_status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM account_family_members WHERE family_id = $1 AND account_id = $2",
    )
    .bind(family)
    .bind(child)
    .fetch_one(&pool)
    .await
    .expect("read removed membership");
    assert_eq!(removed_status, "removed");
    let removed_policy_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM account_family_policies WHERE family_id = $1 AND child_account_id = $2",
    )
    .bind(family)
    .bind(child)
    .fetch_one(&pool)
    .await
    .expect("read removed child policy");
    assert_eq!(removed_policy_count, 0);
    assert!(!blocks_profile_discovery(&pool, child).await.unwrap());
    assert!(!blocks_friend_requests(&pool, child).await.unwrap());

    let event_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM account_family_events WHERE family_id = $1",
    )
    .bind(family)
    .fetch_one(&pool)
    .await
    .expect("read family audit events");
    assert_eq!(event_count, 5);

    sqlx::query("DELETE FROM account_families WHERE id IN ($1, $2)")
        .bind(family)
        .bind(other_family)
        .execute(&pool)
        .await
        .expect("remove test families");
    sqlx::query("DELETE FROM accounts WHERE id IN ($1, $2, $3, $4)")
        .bind(guardian)
        .bind(second_guardian)
        .bind(child)
        .bind(declined_child)
        .execute(&pool)
        .await
        .expect("remove family test accounts");
}
