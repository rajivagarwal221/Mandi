//! Cassandra: each person's inbox, and what people who share have ordered
//! (design §6 row 3, §7.7). A projection, rebuilt from the event log.
//!
//! Both tables keep one person's rows together, newest first, and forget them
//! after 90 days. They hold ids only: names, wording and whether someone may
//! still see a row are worked out from Postgres when it is shown.

use std::time::Duration;

use anyhow::ensure;
use chrono::{DateTime, Utc};
use domain::{NoticeKind, ShopId, UserId};
use futures::{StreamExt, TryStreamExt};
use scylla::{
    client::{session::Session, session_builder::SessionBuilder},
    statement::prepared::PreparedStatement,
};
use uuid::Uuid;

const KEEP_SECS: i64 = 90 * 24 * 60 * 60;
/// People whose activity is read at the same time.
const AT_ONCE: usize = 16;

/// One thing a person was told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notice {
    pub at: DateTime<Utc>,
    /// The event it came from, so telling someone twice changes nothing.
    pub id: Uuid,
    pub kind: NoticeKind,
    /// The order or the person it is about.
    pub about: Uuid,
    pub shop: Option<ShopId>,
}

/// Someone who shares got an order from a shop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    pub at: DateTime<Utc>,
    pub id: Uuid,
    pub person: UserId,
    pub shop: ShopId,
}

/// Where a page ended. Two rows can share a time, so the id is part of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub at: DateTime<Utc>,
    pub id: Uuid,
}

impl Cursor {
    pub fn parse(raw: &str) -> Option<Cursor> {
        let (ms, id) = raw.split_once('_')?;
        Some(Cursor {
            at: DateTime::from_timestamp_millis(ms.parse().ok()?)?,
            id: Uuid::parse_str(id).ok()?,
        })
    }

    /// After every row there is or will be for a while.
    fn top() -> Cursor {
        Cursor {
            at: Utc::now() + chrono::Duration::days(1),
            id: Uuid::max(),
        }
    }
}

impl std::fmt::Display for Cursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}_{}", self.at.timestamp_millis(), self.id)
    }
}

pub struct Feeds {
    session: Session,
    keyspace: String,
    tell: PreparedStatement,
    told: PreparedStatement,
    unread: PreparedStatement,
    act: PreparedStatement,
    acted: PreparedStatement,
    forget: PreparedStatement,
}

/// Seconds a row from `at` has left, or `None` if its time is already up: a
/// rebuild must not bring old rows back, or keep them longer.
fn left(at: DateTime<Utc>) -> Option<i32> {
    let left = KEEP_SECS - (Utc::now() - at).num_seconds().max(0);
    i32::try_from(left).ok().filter(|s| *s > 0)
}

impl Feeds {
    /// Creates the keyspace and tables if they are missing. The API and
    /// projector use the keyspace `mandi`; tests use a unique one.
    pub async fn connect(addr: &str, keyspace: &str) -> anyhow::Result<Feeds> {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        ensure!(
            !keyspace.is_empty() && keyspace.chars().all(plain),
            "bad keyspace name {keyspace:?}"
        );
        let session = SessionBuilder::new()
            .known_node(addr)
            .connection_timeout(Duration::from_secs(5))
            .build()
            .await?;
        let run = async |cql: String| session.query_unpaged(cql, ()).await;
        run(format!(
            "create keyspace if not exists {keyspace} with replication = \
             {{'class': 'SimpleStrategy', 'replication_factor': 1}}"
        ))
        .await?;
        run(format!(
            "create table if not exists {keyspace}.notices (person uuid, at timestamp, id uuid, \
             kind text, about uuid, shop uuid, primary key (person, at, id)) \
             with clustering order by (at desc, id desc)"
        ))
        .await?;
        run(format!(
            "create table if not exists {keyspace}.activity (person uuid, at timestamp, id uuid, \
             shop uuid, primary key (person, at, id)) \
             with clustering order by (at desc, id desc)"
        ))
        .await?;
        let ready = async |cql: &str| session.prepare(cql.replace("{k}", keyspace)).await;
        Ok(Feeds {
            tell: ready(
                "insert into {k}.notices (person, at, id, kind, about, shop) \
                 values (?, ?, ?, ?, ?, ?) using ttl ?",
            )
            .await?,
            told: ready(
                "select at, id, kind, about, shop from {k}.notices \
                 where person = ? and (at, id) < (?, ?) limit ?",
            )
            .await?,
            unread: ready("select id from {k}.notices where person = ? and at > ? limit ?").await?,
            act: ready(
                "insert into {k}.activity (person, at, id, shop) values (?, ?, ?, ?) using ttl ?",
            )
            .await?,
            acted: ready(
                "select at, id, shop from {k}.activity \
                 where person = ? and (at, id) < (?, ?) limit ?",
            )
            .await?,
            forget: ready("delete from {k}.activity where person = ?").await?,
            keyspace: keyspace.to_owned(),
            session,
        })
    }

    /// Tells each of these people. Telling them again changes nothing.
    pub async fn notify(&self, people: &[UserId], n: &Notice) -> anyhow::Result<()> {
        let Some(ttl) = left(n.at) else {
            return Ok(());
        };
        for p in people {
            let shop = n.shop.map(|s| s.0);
            let row = (p.0, n.at, n.id, n.kind.as_str(), n.about, shop, ttl);
            self.session.execute_unpaged(&self.tell, row).await?;
        }
        Ok(())
    }

    /// This person's notices, newest first.
    pub async fn notices(
        &self,
        person: UserId,
        before: Option<Cursor>,
        limit: i32,
    ) -> anyhow::Result<Vec<Notice>> {
        type Row = (DateTime<Utc>, Uuid, String, Uuid, Option<Uuid>);
        let from = before.unwrap_or_else(Cursor::top);
        let rows = self
            .session
            .execute_unpaged(&self.told, (person.0, from.at, from.id, limit))
            .await?
            .into_rows_result()?;
        let mut notices = Vec::new();
        for row in rows.rows::<Row>()? {
            let (at, id, kind, about, shop) = row?;
            // A kind from a newer version of Mandi is skipped.
            if let Some(kind) = NoticeKind::parse(&kind) {
                notices.push(Notice {
                    at,
                    id,
                    kind,
                    about,
                    shop: shop.map(ShopId),
                });
            }
        }
        Ok(notices)
    }

    /// How many notices came after `since`, counting no further than `most`.
    pub async fn unread(
        &self,
        person: UserId,
        since: DateTime<Utc>,
        most: i32,
    ) -> anyhow::Result<usize> {
        let rows = self
            .session
            .execute_unpaged(&self.unread, (person.0, since, most))
            .await?
            .into_rows_result()?;
        Ok(rows.rows_num())
    }

    pub async fn acted(&self, a: &Activity) -> anyhow::Result<()> {
        if let Some(ttl) = left(a.at) {
            let row = (a.person.0, a.at, a.id, a.shop.0, ttl);
            self.session.execute_unpaged(&self.act, row).await?;
        }
        Ok(())
    }

    /// What these people did, newest first. Each person's rows are stored
    /// once, under their own id, and put together here.
    pub async fn activity(
        &self,
        people: &[UserId],
        before: Option<Cursor>,
        limit: i32,
    ) -> anyhow::Result<Vec<Activity>> {
        let from = before.unwrap_or_else(Cursor::top);
        let each = people.iter().copied().map(|p| self.one(p, from, limit));
        let found: Vec<Vec<Activity>> = futures::stream::iter(each)
            .buffer_unordered(AT_ONCE)
            .try_collect()
            .await?;
        let mut all: Vec<Activity> = found.into_iter().flatten().collect();
        all.sort_by_key(|a| std::cmp::Reverse((a.at, a.id)));
        all.truncate(usize::try_from(limit).unwrap_or(0));
        Ok(all)
    }

    async fn one(&self, person: UserId, from: Cursor, limit: i32) -> anyhow::Result<Vec<Activity>> {
        let rows = self
            .session
            .execute_unpaged(&self.acted, (person.0, from.at, from.id, limit))
            .await?
            .into_rows_result()?;
        rows.rows::<(DateTime<Utc>, Uuid, Uuid)>()?
            .map(|row| {
                let (at, id, shop) = row?;
                Ok(Activity {
                    at,
                    id,
                    person,
                    shop: ShopId(shop),
                })
            })
            .collect()
    }

    /// Deletes everything this person shared.
    pub async fn forget(&self, person: UserId) -> anyhow::Result<()> {
        self.session
            .execute_unpaged(&self.forget, (person.0,))
            .await?;
        Ok(())
    }

    /// Empties both tables, before a rebuild.
    pub async fn clear(&self) -> anyhow::Result<()> {
        for table in ["notices", "activity"] {
            let cql = format!("truncate {}.{table}", self.keyspace);
            self.session.query_unpaged(cql, ()).await?;
        }
        Ok(())
    }

    /// Cheap round trip for /health.
    pub async fn ping(&self) -> anyhow::Result<()> {
        let cql = "select release_version from system.local";
        self.session.query_unpaged(cql, ()).await?;
        Ok(())
    }

    /// Deletes the keyspace. Tests give each run its own.
    pub async fn drop_keyspace(&self) -> anyhow::Result<()> {
        let cql = format!("drop keyspace if exists {}", self.keyspace);
        self.session.query_unpaged(cql, ()).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_survive_a_round_trip_and_nonsense_is_refused() {
        let c = Cursor {
            at: DateTime::from_timestamp_millis(1_797_000_000_123).unwrap(),
            id: Uuid::now_v7(),
        };
        assert_eq!(Cursor::parse(&c.to_string()), Some(c));
        for bad in ["", "1", "x_y", "1_2", "99999999999999999999_0"] {
            assert_eq!(Cursor::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn old_rows_keep_only_the_time_they_had_left() {
        let ago = |days| Utc::now() - chrono::Duration::days(days);
        assert_eq!(left(ago(91)), None);
        let day = 24 * 60 * 60;
        assert!((day * 10 - 5..=day * 10).contains(&left(ago(80)).unwrap()));
    }
}
