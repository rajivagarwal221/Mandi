//! A Telegram bot that proves phone numbers for free (design R7). Someone taps
//! "Share my number", Telegram sends the number their account is registered
//! with, and the bot answers with a code to type into Mandi.
//!
//! Errors here never include the request's address: the bot's token is in it.

use std::time::Duration;

use anyhow::{Context, anyhow};
use domain::Phone;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::phones::PhoneCodes;

/// How long Telegram may hold a request open while there is no news.
const WAIT_SECS: u64 = 25;

#[derive(Clone)]
pub struct Telegram {
    http: reqwest::Client,
    /// Includes the token. Never log it.
    base: String,
    pub username: String,
}

#[derive(Deserialize)]
struct Reply<T> {
    result: Option<T>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct Bot {
    username: String,
}

#[derive(Deserialize)]
struct Update {
    update_id: i64,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    chat: Chat,
    from: Option<Sender>,
    contact: Option<Contact>,
    /// Present when the message was passed on from somewhere else.
    forward_origin: Option<Value>,
}

#[derive(Deserialize)]
struct Chat {
    id: i64,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Sender {
    id: i64,
}

#[derive(Deserialize)]
struct Contact {
    phone_number: String,
    user_id: Option<i64>,
}

/// The number in a message, if it really is the sender's own.
fn own_number(m: &Message) -> Result<Phone, &'static str> {
    const NOT_YOURS: &str = "That isn't your own number. Tap “Share my number” below.";
    let (Some(contact), Some(from)) = (&m.contact, &m.from) else {
        return Err("Tap “Share my number” below to get your Mandi code.");
    };
    // Anyone can send a friend's contact card; only Telegram fills in whose it is.
    if contact.user_id != Some(from.id) || m.forward_origin.is_some() {
        return Err(NOT_YOURS);
    }
    // Telegram always includes the country code but often not the "+". Without
    // it, a Singapore number such as 65 9123 4567 would pass for an Indian one.
    let number = format!("+{}", contact.phone_number.trim_start_matches('+'));
    Phone::parse(&number).map_err(|_| "Mandi only works with Indian mobile numbers (+91) for now.")
}

impl Telegram {
    /// `base` is `https://api.telegram.org`; tests use a local fake.
    pub async fn connect(base: &str, token: &str) -> anyhow::Result<Telegram> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(WAIT_SECS + 10))
            .build()?;
        let mut bot = Telegram {
            http,
            base: format!("{}/bot{token}", base.trim_end_matches('/')),
            username: String::new(),
        };
        let me: Bot = bot.call("getMe", json!({})).await?;
        bot.username = me.username;
        Ok(bot)
    }

    async fn call<T: DeserializeOwned>(&self, method: &str, body: Value) -> anyhow::Result<T> {
        let sent = self
            .http
            .post(format!("{}/{method}", self.base))
            .json(&body)
            .send()
            .await;
        let reply: Reply<T> = match sent {
            Ok(res) => res.json().await.map_err(reqwest::Error::without_url)?,
            Err(e) => return Err(e.without_url()).with_context(|| format!("telegram {method}")),
        };
        reply.result.ok_or_else(|| {
            let why = reply.description.unwrap_or_default();
            anyhow!("telegram {method}: {why}")
        })
    }

    /// Waits for messages and answers them. Returns the position to ask from
    /// next time, so each message is handled once.
    pub async fn poll(&self, codes: &PhoneCodes, offset: i64) -> anyhow::Result<i64> {
        let ask = json!({
            "offset": offset, "timeout": WAIT_SECS, "allowed_updates": ["message"],
        });
        let updates: Vec<Update> = self.call("getUpdates", ask).await?;
        let mut next = offset;
        for u in updates {
            next = next.max(u.update_id + 1);
            let Some(m) = u.message else { continue };
            // Never say a number or a code in a group.
            if m.chat.kind != "private" {
                continue;
            }
            if let Err(e) = self.answer(codes, &m).await {
                // They can tap the button again.
                tracing::warn!(error = %e, "could not answer on Telegram");
            }
        }
        Ok(next)
    }

    async fn answer(&self, codes: &PhoneCodes, m: &Message) -> anyhow::Result<()> {
        let text = match own_number(m) {
            Ok(phone) => {
                let code = codes.issue(&phone).await?;
                let (a, b) = code.split_at(4);
                format!(
                    "Your Mandi code is {a} {b}\n\nType it on Mandi's Friends page within 10 \
                     minutes. Don't give it to anyone: Mandi never asks for it in a message or \
                     call."
                )
            }
            Err(why) => why.to_owned(),
        };
        let _: Value = self
            .call(
                "sendMessage",
                json!({
                    "chat_id": m.chat.id,
                    "text": text,
                    "reply_markup": {
                        "keyboard": [[{ "text": "Share my number", "request_contact": true }]],
                        "resize_keyboard": true,
                    },
                }),
            )
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(contact: Value, extra: Value) -> Message {
        let mut m = json!({
            "chat": {"id": 7, "type": "private"}, "from": {"id": 7}, "contact": contact,
        });
        m.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(m).unwrap()
    }

    #[test]
    fn only_your_own_indian_number_counts() {
        let mine = |n: &str| json!({"phone_number": n, "user_id": 7});
        for n in ["919876543210", "+919876543210"] {
            let got = own_number(&message(mine(n), json!({})));
            assert_eq!(got.unwrap().as_str(), "+919876543210");
        }
        // Singapore, which looks like ten Indian digits without its "+".
        assert!(own_number(&message(mine("6591234567"), json!({}))).is_err());
        // A friend's card, a card Telegram knows no account for, one passed on.
        let theirs = json!({"phone_number": "919876543210", "user_id": 8});
        assert!(own_number(&message(theirs, json!({}))).is_err());
        let unknown = json!({"phone_number": "919876543210"});
        assert!(own_number(&message(unknown, json!({}))).is_err());
        let passed_on = json!({"forward_origin": {"type": "user"}});
        assert!(own_number(&message(mine("919876543210"), passed_on)).is_err());
        assert!(own_number(&message(Value::Null, json!({}))).is_err());
    }
}
