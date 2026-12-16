//! Neo4j: friends, and the shops people who share have ordered from (design
//! §7.7). A projection, rebuilt from `social.*` events. It holds ids only, and
//! nothing at all about anyone who isn't sharing except who their friends are.

use chrono::{DateTime, Utc};
use domain::{ShopId, UserId};
use neo4rs::{Graph as Neo, Query, query};
use uuid::Uuid;

use crate::graph;

/// Shops considered for one person's home page.
const MOST: i64 = 50;

#[derive(Clone)]
pub struct Social {
    neo: Neo,
    /// Keeps this apart from the fraud graph, and tests apart from each other:
    /// the free edition of Neo4j has a single database.
    space: String,
}

/// A shop some people ordered from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Popular {
    pub shop: ShopId,
    /// Who, and when each of them last did.
    pub people: Vec<(UserId, DateTime<Utc>)>,
}

impl Social {
    /// The API and projector use the space `mandi-social`.
    pub async fn connect(
        url: &str,
        user: &str,
        password: &str,
        space: &str,
    ) -> anyhow::Result<Social> {
        let neo = graph::open(url, user, password, &["Person", "Shop"]).await?;
        Ok(Social {
            neo,
            space: space.to_owned(),
        })
    }

    fn id(&self, what: Uuid) -> String {
        format!("{}:{what}", self.space)
    }

    /// The uuid inside an id that `id` made.
    fn read(&self, id: &str) -> Option<Uuid> {
        let raw = id.strip_prefix(&self.space)?.strip_prefix(':')?;
        Uuid::parse_str(raw).ok()
    }

    async fn run(&self, q: Query) -> anyhow::Result<()> {
        let q = q.param("space", self.space.as_str());
        self.neo.run(q).await.map_err(Into::into)
    }

    pub async fn befriend(&self, a: UserId, b: UserId) -> anyhow::Result<()> {
        self.run(
            query(
                "merge (a:Person {id: $a}) on create set a.space = $space \
                 merge (b:Person {id: $b}) on create set b.space = $space \
                 merge (a)-[:FRIEND]-(b)",
            )
            .param("a", self.id(a.0))
            .param("b", self.id(b.0)),
        )
        .await
    }

    pub async fn unfriend(&self, a: UserId, b: UserId) -> anyhow::Result<()> {
        self.run(
            query("match (:Person {id: $a})-[f:FRIEND]-(:Person {id: $b}) delete f")
                .param("a", self.id(a.0))
                .param("b", self.id(b.0)),
        )
        .await
    }

    /// Someone who shares got an order from this shop.
    pub async fn ordered(
        &self,
        who: UserId,
        shop: ShopId,
        at: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        self.run(
            query(
                "merge (p:Person {id: $p}) on create set p.space = $space \
                 merge (s:Shop {id: $s}) on create set s.space = $space \
                 merge (p)-[o:ORDERED_FROM]->(s) \
                 on create set o.at = $at \
                 on match set o.at = case when o.at < $at then $at else o.at end",
            )
            .param("p", self.id(who.0))
            .param("s", self.id(shop.0))
            .param("at", at.timestamp_millis()),
        )
        .await
    }

    /// Forgets everywhere this person ordered from.
    pub async fn forget_orders(&self, who: UserId) -> anyhow::Result<()> {
        self.run(
            query("match (:Person {id: $p})-[o:ORDERED_FROM]->() delete o")
                .param("p", self.id(who.0)),
        )
        .await
    }

    /// Shops this person's friends ordered from since then.
    pub async fn from_friends(
        &self,
        me: UserId,
        since: DateTime<Utc>,
    ) -> anyhow::Result<Vec<Popular>> {
        self.popular(
            "match (:Person {id: $me})-[:FRIEND]-(p:Person) with distinct p",
            me,
            since,
        )
        .await
    }

    /// Shops friends of friends ordered from. Whoever shows these must not
    /// name anyone: they are strangers to `me`.
    pub async fn from_circle(
        &self,
        me: UserId,
        since: DateTime<Utc>,
    ) -> anyhow::Result<Vec<Popular>> {
        self.popular(
            "match (m:Person {id: $me})-[:FRIEND]-(:Person)-[:FRIEND]-(p:Person) \
             where p.id <> $me and not (m)-[:FRIEND]-(p) with distinct p",
            me,
            since,
        )
        .await
    }

    async fn popular(
        &self,
        people: &str,
        me: UserId,
        since: DateTime<Utc>,
    ) -> anyhow::Result<Vec<Popular>> {
        let cypher = format!(
            "{people} match (p)-[o:ORDERED_FROM]->(s:Shop) where o.at >= $since \
             return s.id as shop, collect(p.id) as people, collect(o.at) as times \
             order by size(people) desc, reduce(m = 0, t in times | \
               case when t > m then t else m end) desc limit $most"
        );
        let mut rows = self
            .neo
            .execute(
                query(&cypher)
                    .param("me", self.id(me.0))
                    .param("since", since.timestamp_millis())
                    .param("most", MOST),
            )
            .await?;
        let mut found = Vec::new();
        while let Some(row) = rows.next().await? {
            let Some(shop) = self.read(&row.get::<String>("shop")?) else {
                continue;
            };
            let people = row.get::<Vec<String>>("people")?;
            let times = row.get::<Vec<i64>>("times")?;
            let people = people.iter().zip(times).filter_map(|(id, ms)| {
                Some((UserId(self.read(id)?), DateTime::from_timestamp_millis(ms)?))
            });
            found.push(Popular {
                shop: ShopId(shop),
                people: people.collect(),
            });
        }
        Ok(found)
    }

    /// Deletes everything in this space, before a rebuild.
    pub async fn clear(&self) -> anyhow::Result<()> {
        self.run(query("match (n) where n.space = $space detach delete n"))
            .await
    }
}
