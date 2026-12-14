//! Razorpay test mode over REST, against a local fake server (design §7.2).

use std::sync::{Arc, Mutex};

use adapters::razorpay::{Razorpay, callback_signature_ok, webhook_signature_ok};
use axum::{Json, Router, extract::Path, http::HeaderMap, routing::post};
use hmac::{KeyInit, Mac};
use serde_json::{Value, json};

fn sign(secret: &str, msg: &[u8]) -> String {
    let mut m = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    m.update(msg);
    hex::encode(m.finalize().into_bytes())
}

#[test]
fn callback_signature_checks_the_four_fields() {
    let sig = sign("sec", b"plink_1|ord_1|paid|pay_1");
    assert!(callback_signature_ok(
        "sec", "plink_1", "ord_1", "paid", "pay_1", &sig
    ));
    assert!(!callback_signature_ok(
        "sec", "plink_1", "ord_1", "paid", "pay_2", &sig
    ));
    assert!(!callback_signature_ok(
        "other", "plink_1", "ord_1", "paid", "pay_1", &sig
    ));
    assert!(!callback_signature_ok(
        "sec", "plink_1", "ord_1", "paid", "pay_1", "zz"
    ));
}

#[test]
fn webhook_signature_covers_the_raw_body() {
    let body = br#"{"event":"payment_link.paid"}"#;
    let sig = sign("whsec", body);
    assert!(webhook_signature_ok("whsec", body, &sig));
    assert!(!webhook_signature_ok(
        "whsec",
        br#"{"event":"payment_link.paid "}"#,
        &sig
    ));
}

type Seen = Arc<Mutex<Vec<(String, String, Value)>>>;

async fn fake() -> (String, Seen) {
    let seen: Seen = Arc::default();
    let (s1, s2) = (seen.clone(), seen.clone());
    let app = Router::new()
        .route(
            "/v1/payment_links",
            post(move |h: HeaderMap, Json(b): Json<Value>| async move {
                let auth = h["authorization"].to_str().unwrap().to_owned();
                s1.lock().unwrap().push(("link".into(), auth, b));
                Json(json!({"id": "plink_X", "short_url": "https://rzp.io/i/X"}))
            }),
        )
        .route(
            "/v1/payments/{id}/refund",
            post(
                move |Path(id): Path<String>, Json(b): Json<Value>| async move {
                    s2.lock().unwrap().push(("refund".into(), id, b));
                    Json(json!({"id": "rfnd_X"}))
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), seen)
}

#[tokio::test]
async fn creates_link_and_refunds() {
    let (base, seen) = fake().await;
    let rp = Razorpay::new(&base, "rzp_test_k", "s3cret");
    let link = rp
        .create_link(
            "ord_1",
            48_000,
            "Mandi order",
            "http://127.0.0.1:8080/cb",
            1_900_000_000,
        )
        .await
        .unwrap();
    assert_eq!(
        (link.id.as_str(), link.short_url.as_str()),
        ("plink_X", "https://rzp.io/i/X")
    );
    assert_eq!(rp.refund("pay_1", 48_000).await.unwrap(), "rfnd_X");

    let seen = seen.lock().unwrap();
    let (_, auth, body) = &seen[0];
    // Basic auth with key id and secret: base64("rzp_test_k:s3cret").
    assert_eq!(auth, "Basic cnpwX3Rlc3RfazpzM2NyZXQ=");
    assert_eq!(body["amount"], 48_000);
    assert_eq!(body["currency"], "INR");
    assert_eq!(body["reference_id"], "ord_1");
    assert_eq!(body["callback_url"], "http://127.0.0.1:8080/cb");
    assert_eq!(body["callback_method"], "get");
    assert_eq!(body["expire_by"], 1_900_000_000);
    assert_eq!(seen[1].1, "pay_1");
    assert_eq!(seen[1].2["amount"], 48_000);
}

#[tokio::test]
async fn razorpay_error_is_an_error() {
    let rp = Razorpay::new("http://127.0.0.1:9", "k", "s");
    assert!(rp.refund("pay_1", 1).await.is_err());
}
