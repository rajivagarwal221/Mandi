use adapters::pg::{RepoError, shops, users};
use domain::{Email, Role, ShopId, ShopName, UserId};
use sqlx::PgPool;

fn email(s: &str) -> Email {
    Email::parse(s).unwrap()
}

fn name(s: &str) -> ShopName {
    ShopName::parse(s).unwrap()
}

async fn user(pool: &PgPool, s: &str) -> UserId {
    users::create(pool, &email(s), "hash").await.unwrap()
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn create_and_find_user(pool: PgPool) {
    let id = users::create(&pool, &email("priya@x.com"), "phc-hash")
        .await
        .unwrap();

    let by_email = users::find_by_email(&pool, &email("priya@x.com"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(by_email.id, id);
    assert_eq!(by_email.email, "priya@x.com");
    assert_eq!(by_email.password_hash, "phc-hash");

    let by_id = users::find_by_id(&pool, id).await.unwrap().unwrap();
    assert_eq!(by_id.email, "priya@x.com");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn duplicate_email_any_case_is_rejected(pool: PgPool) {
    users::create(&pool, &email("Priya@X.com"), "h")
        .await
        .unwrap();
    let second = users::create(&pool, &email("priya@x.com"), "h").await;
    assert!(matches!(second, Err(RepoError::EmailTaken)), "{second:?}");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn shop_creation_makes_owner(pool: PgPool) {
    let owner = user(&pool, "owner@x.com").await;
    let shop = shops::create_with_owner(&pool, owner, &name("Sidhi Florals"))
        .await
        .unwrap();

    assert_eq!(
        shops::role_of(&pool, shop, owner).await.unwrap(),
        Some(Role::Owner)
    );
    let mine = shops::list_for_user(&pool, owner).await.unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].id, shop);
    assert_eq!(mine[0].name, "Sidhi Florals");
    assert_eq!(mine[0].role, Role::Owner);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn non_member_has_no_role(pool: PgPool) {
    let owner = user(&pool, "owner@x.com").await;
    let stranger = user(&pool, "stranger@x.com").await;
    let shop = shops::create_with_owner(&pool, owner, &name("Aahar"))
        .await
        .unwrap();

    assert_eq!(shops::role_of(&pool, shop, stranger).await.unwrap(), None);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn add_member_twice_is_rejected(pool: PgPool) {
    let owner = user(&pool, "owner@x.com").await;
    let staff = user(&pool, "staff@x.com").await;
    let shop = shops::create_with_owner(&pool, owner, &name("Aahar"))
        .await
        .unwrap();

    shops::add_member(&pool, shop, staff, Role::Staff)
        .await
        .unwrap();
    let again = shops::add_member(&pool, shop, staff, Role::Manager).await;
    assert!(matches!(again, Err(RepoError::AlreadyMember)), "{again:?}");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn second_owner_is_rejected_by_db(pool: PgPool) {
    let owner = user(&pool, "owner@x.com").await;
    let other = user(&pool, "other@x.com").await;
    let shop = shops::create_with_owner(&pool, owner, &name("Aahar"))
        .await
        .unwrap();

    let second = shops::add_member(&pool, shop, other, Role::Owner).await;
    assert!(matches!(second, Err(RepoError::Db(_))), "{second:?}");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn rename_missing_shop_is_not_found(pool: PgPool) {
    let result = shops::rename(&pool, ShopId::new(), &name("Ghost")).await;
    assert!(matches!(result, Err(RepoError::NotFound)), "{result:?}");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn members_listed_owner_first(pool: PgPool) {
    let owner = user(&pool, "zed@x.com").await;
    let staff = user(&pool, "amy@x.com").await;
    let shop = shops::create_with_owner(&pool, owner, &name("Aahar"))
        .await
        .unwrap();
    shops::add_member(&pool, shop, staff, Role::Staff)
        .await
        .unwrap();

    let members = shops::list_members(&pool, shop).await.unwrap();
    assert_eq!(members.len(), 2);
    assert_eq!(members[0].user_id, owner);
    assert_eq!(members[0].role, Role::Owner);
    assert_eq!(members[1].email, "amy@x.com");
}
