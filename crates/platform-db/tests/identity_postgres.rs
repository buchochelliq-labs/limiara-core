//! Real-PostgreSQL checks for sign-in identity: a person who signs in again
//! is the same user. Run with `bash scripts/test-plugin-runtime.sh`.

use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn signing_in_again_links_the_same_user() {
    let url =
        std::env::var("PLATFORM_TEST_DATABASE_URL").expect("PLATFORM_TEST_DATABASE_URL is set");
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect");
    let issuer = "https://issuer.example/realms/test";
    let subject = Uuid::now_v7().to_string();
    let first = platform_db::find_or_create_external_user(
        &pool,
        issuer,
        &subject,
        "Pat",
        Some("pat@example.test"),
    )
    .await
    .expect("first sign-in");
    let again = platform_db::find_or_create_external_user(
        &pool,
        issuer,
        &subject,
        "Pat",
        Some("pat@example.test"),
    )
    .await
    .expect("second sign-in");
    assert_eq!(first.id, again.id);
    let other = platform_db::find_or_create_external_user(
        &pool,
        "https://issuer.example/realms",
        &format!("test{subject}"),
        "Someone else",
        None,
    )
    .await
    .expect("another identity");
    assert_ne!(first.id, other.id);
}

/// A member who never gave a name has their address or their sign-in
/// subject as one; neither is a name to put in a message to a client
/// (ADR 0041 §9).
#[tokio::test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
async fn an_address_or_a_subject_is_no_name_for_a_message() {
    let url =
        std::env::var("PLATFORM_TEST_DATABASE_URL").expect("PLATFORM_TEST_DATABASE_URL is set");
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect");
    // The application's role may not add a workspace or a member (migration
    // 0011), so the fixture's rows go in as the migrator, as in the worker's
    // PostgreSQL tests. The sign-ins and the read stay on the application's
    // connection, which is what production uses.
    let migrator_url = std::env::var("PLATFORM_TEST_MIGRATOR_DATABASE_URL")
        .expect("PLATFORM_TEST_MIGRATOR_DATABASE_URL is set");
    let migrator = PgPoolOptions::new()
        .max_connections(2)
        .connect(&migrator_url)
        .await
        .expect("connect as the migrator");
    let tenant = Uuid::now_v7();
    sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Message names')")
        .bind(tenant)
        .execute(&migrator)
        .await
        .expect("tenant");
    let issuer = "https://issuer.example/realms/names";
    let mut members = Vec::new();
    for (subject, name, email) in [
        (
            Uuid::now_v7().to_string(),
            "Ana Costa".to_owned(),
            Some("ana@example.test"),
        ),
        (
            Uuid::now_v7().to_string(),
            "rui@example.test".to_owned(),
            Some("rui@example.test"),
        ),
        (format!("idp|{}", Uuid::now_v7()), String::new(), None),
    ] {
        // No name given: the subject stands in, as at sign-in.
        let display = if name.is_empty() {
            subject.clone()
        } else {
            name
        };
        let user =
            platform_db::find_or_create_external_user(&pool, issuer, &subject, &display, email)
                .await
                .expect("user");
        sqlx::query("INSERT INTO memberships (tenant_id, user_id) VALUES ($1, $2)")
            .bind(tenant)
            .bind(user.id)
            .execute(&migrator)
            .await
            .expect("membership");
        members.push(user.id);
    }
    let name = |user| platform_db::member_message_name(&pool, tenant, user);
    assert_eq!(
        name(members[0]).await.expect("read").as_deref(),
        Some("Ana Costa")
    );
    assert_eq!(name(members[1]).await.expect("read"), None);
    assert_eq!(name(members[2]).await.expect("read"), None);
    // Someone who is no member of the workspace has no name there.
    assert_eq!(
        platform_db::member_message_name(&pool, Uuid::now_v7(), members[0])
            .await
            .expect("read"),
        None
    );
}
