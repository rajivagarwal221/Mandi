//! Razorpay Payment Links in test mode, over REST (design §7.2).

use anyhow::Context;
use hmac::{KeyInit, Mac};
use serde::Deserialize;
use serde_json::json;

type HmacSha256 = hmac::Hmac<sha2::Sha256>;

/// HMAC-SHA256 of `msg`, compared in constant time with the hex `signature`.
fn signature_ok(secret: &str, msg: &[u8], signature: &str) -> bool {
    let Ok(expected) = hex::decode(signature) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(msg);
    mac.verify_slice(&expected).is_ok()
}

/// The browser redirect after paying a Payment Link is signed over
/// `link_id|reference_id|status|payment_id` with the API key secret.
pub fn callback_signature_ok(
    key_secret: &str,
    link_id: &str,
    reference_id: &str,
    status: &str,
    payment_id: &str,
    signature: &str,
) -> bool {
    let msg = format!("{link_id}|{reference_id}|{status}|{payment_id}");
    signature_ok(key_secret, msg.as_bytes(), signature)
}

/// Webhooks are signed over the raw request body with the webhook secret.
pub fn webhook_signature_ok(webhook_secret: &str, body: &[u8], signature: &str) -> bool {
    signature_ok(webhook_secret, body, signature)
}

#[derive(Debug, Clone, Deserialize)]
pub struct Link {
    pub id: String,
    pub short_url: String,
}

#[derive(Deserialize)]
struct Refund {
    id: String,
}

#[derive(Deserialize)]
struct LinkState {
    #[serde(default)]
    payments: Option<Vec<Captured>>,
}

/// A payment Razorpay says it has received for a link.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Captured {
    pub payment_id: String,
    pub amount: i64,
    status: String,
}

#[derive(Deserialize)]
struct PaymentState {
    #[serde(default)]
    amount_refunded: Option<i64>,
    #[serde(default)]
    vpa: Option<String>,
}

#[derive(Clone)]
pub struct Razorpay {
    http: reqwest::Client,
    base: String,
    key_id: String,
    key_secret: String,
}

impl Razorpay {
    /// `base` is `https://api.razorpay.com` (tests point it at a fake).
    pub fn new(base: &str, key_id: &str, key_secret: &str) -> Razorpay {
        Razorpay {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .expect("http client"),
            base: base.trim_end_matches('/').to_owned(),
            key_id: key_id.to_owned(),
            key_secret: key_secret.to_owned(),
        }
    }

    async fn post<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        body: serde_json::Value,
    ) -> anyhow::Result<T> {
        let req = self.http.post(format!("{}{path}", self.base)).json(&body);
        self.send(path, req).await
    }

    async fn get<T: for<'de> Deserialize<'de>>(&self, path: &str) -> anyhow::Result<T> {
        self.send(path, self.http.get(format!("{}{path}", self.base)))
            .await
    }

    async fn send<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        req: reqwest::RequestBuilder,
    ) -> anyhow::Result<T> {
        let res = req
            .basic_auth(&self.key_id, Some(&self.key_secret))
            .send()
            .await
            .with_context(|| format!("razorpay {path}"))?;
        let status = res.status();
        if !status.is_success() {
            let text = res.text().await.unwrap_or_default();
            anyhow::bail!("razorpay {path}: {status}: {text}");
        }
        Ok(res.json().await?)
    }

    /// A hosted payment page for `amount` paise, expiring at `expire_by`
    /// (unix seconds). After paying, the browser is sent to `callback_url`.
    pub async fn create_link(
        &self,
        reference_id: &str,
        amount: i64,
        description: &str,
        callback_url: &str,
        expire_by: i64,
    ) -> anyhow::Result<Link> {
        self.post(
            "/v1/payment_links",
            json!({
                "amount": amount,
                "currency": "INR",
                "accept_partial": false,
                "reference_id": reference_id,
                "description": description,
                "expire_by": expire_by,
                "callback_url": callback_url,
                "callback_method": "get",
                "notify": { "sms": false, "email": false },
                "reminder_enable": false,
            }),
        )
        .await
    }

    /// The payments Razorpay has actually captured for a link.
    pub async fn captured(&self, link_id: &str) -> anyhow::Result<Vec<Captured>> {
        let link: LinkState = self.get(&format!("/v1/payment_links/{link_id}")).await?;
        let mut paid = link.payments.unwrap_or_default();
        paid.retain(|p| p.status == "captured");
        Ok(paid)
    }

    /// The UPI id a payment came from, if it was paid by UPI.
    pub async fn upi_id(&self, payment_id: &str) -> anyhow::Result<Option<String>> {
        let p: PaymentState = self.get(&format!("/v1/payments/{payment_id}")).await?;
        Ok(p.vpa.filter(|v| !v.trim().is_empty()))
    }

    /// How much of a payment has already gone back, in paise.
    pub async fn refunded(&self, payment_id: &str) -> anyhow::Result<i64> {
        let p: PaymentState = self.get(&format!("/v1/payments/{payment_id}")).await?;
        Ok(p.amount_refunded.unwrap_or(0))
    }

    /// Refunds `amount` paise of a captured payment; returns the refund id.
    pub async fn refund(&self, payment_id: &str, amount: i64) -> anyhow::Result<String> {
        let path = format!("/v1/payments/{payment_id}/refund");
        let r: Refund = self.post(&path, json!({ "amount": amount })).await?;
        Ok(r.id)
    }
}
