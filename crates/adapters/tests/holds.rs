//! Held orders and flagged accounts in Postgres (design §7.6).

use adapters::pg::{
    holds,
    orders::{self, NewLine, NewOrder},
    shops, users,
};
use domain::{Email, OrderId, OrderStatus, ProductId, ShopId, ShopName, UserId};
use sqlx::PgPool;

struct Town {
    shop: ShopId,
    customer: UserId,
    admin: UserId,
    product: ProductId,
}

async fn town(pool: &PgPool) -> Town {
    let user = async |name: &str| {
        let email = Email::parse(&format!("{name}@x.com")).unwrap();
        users::create(pool, &email, "h").await.unwrap()
    };
    let (owner, customer, admin) = (user("o").await, user("c").await, user("a").await);
    let name = ShopName::parse("Sidhi").unwrap();
    let shop = shops::create_with_owner(pool, owner, &name).await.unwrap();
    let product = ProductId::new();
    orders::set_stock(pool, shop, product, 10).await.unwrap();
    Town {
        shop,
        customer,
        admin,
        product,
    }
}

async fn place(pool: &PgPool, t: &Town, hold: Option<&str>) -> OrderId {
    let id = OrderId::new();
    let line = NewLine {
        product: t.product,
        title: "Roses".into(),
        price_paise: 45_000,
        qty: 2,
    };
    let order = NewOrder {
        id,
        shop: t.shop,
        customer: t.customer,
        lines: vec![line],
        destination: None,
        hold: hold.map(str::to_owned),
        traits: vec!["abc".into()],
        coupon: None,
    };
    orders::place(pool, order).await.unwrap();
    id
}

async fn status(pool: &PgPool, id: OrderId) -> OrderStatus {
    orders::get(pool, id).await.unwrap().unwrap().status
}

async fn stock(pool: &PgPool, t: &Town) -> i32 {
    orders::stock_for(pool, t.shop, &[t.product]).await.unwrap()[&t.product.0]
}

async fn kinds(pool: &PgPool) -> Vec<String> {
    let all = orders::unsent(pool, 100).await.unwrap();
    all.into_iter().map(|m| m.subject).collect()
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn one_decision_per_held_order(pool: PgPool) {
    let t = town(&pool).await;
    let id = place(&pool, &t, Some("linked")).await;
    assert_eq!(
        (status(&pool, id).await, stock(&pool, &t).await),
        (OrderStatus::Held, 8)
    );
    let waiting = holds::waiting(&pool).await.unwrap();
    assert_eq!(
        (
            waiting.len(),
            waiting[0].email.as_str(),
            waiting[0].reason.as_str()
        ),
        (1, "c@x.com", "linked")
    );
    assert_eq!(holds::spent_today(&pool, t.customer).await.unwrap(), 93_000);

    // The payment page couldn't be opened: still held.
    drop(
        holds::start_approval(&pool, id, t.admin)
            .await
            .unwrap()
            .unwrap(),
    );
    assert_eq!(status(&pool, id).await, OrderStatus::Held);

    // Two admins at once, one saying yes and one no: exactly one counts.
    let yes = async {
        match holds::start_approval(&pool, id, t.admin).await.unwrap() {
            Some(p) => {
                holds::finish_approval(p, "plink_1", "https://rzp.io/1")
                    .await
                    .unwrap();
                true
            }
            None => false,
        }
    };
    let (yes, no) = tokio::join!(yes, holds::reject(&pool, id, t.admin));
    let no = no.unwrap().is_some();
    assert!(yes != no, "yes={yes} no={no}");
    let want = if yes {
        (OrderStatus::AwaitingPayment, 8)
    } else {
        (OrderStatus::Cancelled, 10)
    };
    assert_eq!((status(&pool, id).await, stock(&pool, &t).await), want);
    assert!(
        holds::start_approval(&pool, id, t.admin)
            .await
            .unwrap()
            .is_none()
    );
    assert!(holds::waiting(&pool).await.unwrap().is_empty());
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn approval_starts_the_clock_again_and_silence_expires(pool: PgPool) {
    let t = town(&pool).await;
    let (slow, forgotten) = (
        place(&pool, &t, Some("x")).await,
        place(&pool, &t, Some("x")).await,
    );
    let age = async |id: OrderId, hours: i32| {
        sqlx::query(
            "update orders set created_at = now() - make_interval(hours => $2), \
             payable_since = now() - make_interval(hours => $2) where id = $1",
        )
        .bind(id.0)
        .bind(hours)
        .execute(&pool)
        .await
        .unwrap();
    };
    age(slow, 5).await;
    age(forgotten, 25).await;
    // Held for hours is fine; held for more than a day is over.
    let expired = orders::expire_older_than(&pool, 30).await.unwrap();
    assert_eq!(
        expired.iter().map(|o| o.id).collect::<Vec<_>>(),
        [forgotten]
    );
    assert_eq!(stock(&pool, &t).await, 8);

    let p = holds::start_approval(&pool, slow, t.admin)
        .await
        .unwrap()
        .unwrap();
    holds::finish_approval(p, "plink_1", "https://rzp.io/1")
        .await
        .unwrap();
    assert!(
        orders::expire_older_than(&pool, 30)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(status(&pool, slow).await, OrderStatus::AwaitingPayment);
    let want = [
        "account.linked",
        "order.placed",
        "account.linked",
        "order.placed",
        "order.expired",
        "order.approved",
    ];
    assert_eq!(kinds(&pool).await, want);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn flags_come_and_go(pool: PgPool) {
    let t = town(&pool).await;
    assert_eq!(holds::flag_reason(&pool, t.customer).await.unwrap(), None);
    holds::flag(&pool, t.customer, "stolen card", t.admin)
        .await
        .unwrap();
    holds::flag(&pool, t.customer, "stolen cards", t.admin)
        .await
        .unwrap();
    assert_eq!(
        holds::flag_reason(&pool, t.customer)
            .await
            .unwrap()
            .as_deref(),
        Some("stolen cards")
    );
    assert_eq!(holds::flags(&pool).await.unwrap()[0].email, "c@x.com");
    assert!(holds::unflag(&pool, t.customer).await.unwrap());
    assert!(!holds::unflag(&pool, t.customer).await.unwrap());
    assert_eq!(
        kinds(&pool).await,
        ["account.flagged", "account.flagged", "account.unflagged"]
    );
}
