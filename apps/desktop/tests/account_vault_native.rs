use amethys_desktop::account_store;

#[test]
fn native_credential_vault_round_trips_and_deletes_the_persistent_session() {
    let email = "vault-integration@example.test";
    let refresh_token = format!("am_rt_{}{}", uuid::Uuid::new_v4().simple(), "A".repeat(11));

    account_store::delete().expect("clear any previous test credential");
    let request_id = uuid::Uuid::new_v4();
    account_store::save(email, &refresh_token, request_id)
        .expect("store refresh token in the native credential vault");

    let stored = account_store::load()
        .expect("read native credential vault")
        .expect("saved session is present");
    assert_eq!(stored.email, email);
    assert_eq!(stored.refresh_token.as_str(), refresh_token);
    assert_eq!(stored.refresh_request_id, request_id);

    let replacement_token =
        format!("am_rt_{}{}", uuid::Uuid::new_v4().simple(), "B".repeat(11));
    assert!(
        account_store::replace_session(
            "invalid\nemail@example.test",
            &replacement_token,
            uuid::Uuid::new_v4(),
        )
            .is_err(),
        "invalid replacement must be rejected"
    );
    let unchanged = account_store::load()
        .expect("read credential after rejected replacement")
        .expect("original credential must remain");
    assert_eq!(unchanged.email, email);
    assert_eq!(unchanged.refresh_token.as_str(), refresh_token);

    let replacement_request_id = uuid::Uuid::new_v4();
    account_store::replace_session(
        "replacement@example.test",
        &replacement_token,
        replacement_request_id,
    )
        .expect("replace native credential");
    let replaced = account_store::load()
        .expect("read replaced native credential")
        .expect("replacement credential is present");
    assert_eq!(replaced.email, "replacement@example.test");
    assert_eq!(replaced.refresh_token.as_str(), replacement_token);
    assert_eq!(replaced.refresh_request_id, replacement_request_id);

    account_store::delete().expect("delete native credential");
    assert!(
        account_store::load()
            .expect("verify native credential deletion")
            .is_none(),
        "deleted session must not remain in the native credential vault"
    );
}
