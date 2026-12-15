//! Sales reports in ClickHouse (design §6 row 7, §7.5).

use adapters::analytics::{Analytics, HourSales, Sale, SoldLine, Totals, ZoneSales};
use chrono::{DateTime, NaiveDate, Utc};
use domain::{OrderId, ProductId, ShopId, ZoneId};

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} must be set (load .env)"))
}

async fn fresh() -> (Analytics, String) {
    let db = format!("test_{}", uuid::Uuid::now_v7().simple());
    let a = Analytics::connect(
        &env("CLICKHOUSE_URL"),
        &env("CLICKHOUSE_USER"),
        &env("CLICKHOUSE_PASSWORD"),
        &db,
    )
    .await
    .unwrap();
    (a, db)
}

fn at(s: &str) -> DateTime<Utc> {
    s.parse().unwrap()
}

fn day(s: &str) -> NaiveDate {
    s.parse().unwrap()
}

#[tokio::test]
async fn reports_add_up_and_repeats_count_once() {
    let (a, db) = fresh().await;
    let (shop, other, zone) = (ShopId::new(), ShopId::new(), ZoneId::new());
    let (roses, lilies) = (ProductId::new(), ProductId::new());
    let line = |product, title: &str, qty, price_paise| SoldLine {
        product,
        title: title.into(),
        qty,
        price_paise,
    };
    let sale = |shop, zone, time, lines| Sale {
        order: OrderId::new(),
        shop,
        zone,
        delivered_at: at(time),
        lines,
    };
    let sales = [
        // 00:10 on the 11th in India, though still the 10th in UTC.
        sale(
            shop,
            Some(zone),
            "2026-12-10T18:40:00Z",
            vec![line(roses, "Roses", 2, 45_000)],
        ),
        // 14:30 in India, two products; roses have been renamed since.
        sale(
            shop,
            Some(zone),
            "2026-12-11T09:00:00Z",
            vec![
                line(roses, "Red roses", 1, 45_000),
                line(lilies, "Lilies", 1, 20_000),
            ],
        ),
        sale(
            shop,
            None,
            "2026-12-12T09:30:00Z",
            vec![line(lilies, "Lilies", 1, 20_000)],
        ),
        sale(
            other,
            Some(zone),
            "2026-12-11T09:00:00Z",
            vec![line(roses, "Secret", 9, 99_000)],
        ),
    ];
    for _ in 0..2 {
        a.record_all(&sales).await.unwrap();
    }

    let r = a
        .report(shop, day("2026-12-11"), day("2026-12-12"))
        .await
        .unwrap();
    assert_eq!(
        r.totals,
        Totals {
            orders: 3,
            paise: 175_000
        }
    );
    let hour = |hour, paise| HourSales { hour, paise };
    assert_eq!(
        r.by_hour,
        [hour(0, 90_000), hour(14, 65_000), hour(15, 20_000)]
    );
    let area = |zone_id, orders, paise| ZoneSales {
        zone_id,
        orders,
        paise,
    };
    assert_eq!(
        r.by_zone,
        [area(Some(zone.0), 2, 155_000), area(None, 1, 20_000)]
    );
    let products: Vec<_> = r
        .by_product
        .iter()
        .map(|p| (p.title.as_str(), p.qty, p.paise))
        .collect();
    assert_eq!(products, [("Red roses", 3, 135_000), ("Lilies", 2, 40_000)]);

    // The day before, in India, had no sales at all.
    let r = a
        .report(shop, day("2026-12-10"), day("2026-12-10"))
        .await
        .unwrap();
    assert_eq!(r.totals, Totals::default());
    assert!(r.by_hour.is_empty() && r.by_zone.is_empty() && r.by_product.is_empty());

    a.clear().await.unwrap();
    let r = a
        .report(shop, day("2026-12-11"), day("2026-12-12"))
        .await
        .unwrap();
    assert_eq!(r.totals.orders, 0);
    a.ping().await.unwrap();
    a.drop_database(&db).await.unwrap();
}
