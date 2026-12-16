//! Neo4j: which accounts are connected, and how closely (design §6 row 5,
//! §7.6). A projection, rebuilt from the event log.
//!
//! Accounts are linked through "traits" they have used: a delivery address, a
//! browser, a UPI id. Only keyed hashes of those arrive here, never the thing
//! itself.

use domain::UserId;
use neo4rs::{ConfigBuilder, Graph as Neo, Query, query};

/// How many accounts away a flagged one may be and still matter.
pub const MAX_STEPS: i64 = 3;
/// A trait used by more accounts than this is a hostel, an office or a shared
/// computer. It connects everybody, so it says nothing about anybody.
const CROWD: i64 = 20;

/// Connects, and makes sure ids are unique for each kind of node.
pub(crate) async fn open(
    url: &str,
    user: &str,
    password: &str,
    labels: &[&str],
) -> anyhow::Result<Neo> {
    let config = ConfigBuilder::default()
        .uri(url)
        .user(user)
        .password(password)
        .max_connections(4)
        .build()?;
    let neo = Neo::connect(config).await?;
    for label in labels {
        let name = label.to_lowercase();
        let rule = format!(
            "create constraint {name}_id if not exists for (n:{label}) require n.id is unique"
        );
        neo.run(query(&rule)).await?;
    }
    Ok(neo)
}

#[derive(Clone)]
pub struct Graph {
    neo: Neo,
    /// Keeps tests apart: the free edition of Neo4j has a single database.
    space: String,
}

impl Graph {
    /// The API and projector use the space `mandi`; tests use a unique one.
    pub async fn connect(
        url: &str,
        user: &str,
        password: &str,
        space: &str,
    ) -> anyhow::Result<Graph> {
        let neo = open(url, user, password, &["Customer", "Trait"]).await?;
        Ok(Graph {
            neo,
            space: space.to_owned(),
        })
    }

    fn id(&self, what: impl std::fmt::Display) -> String {
        format!("{}:{what}", self.space)
    }

    fn ids(&self, traits: &[String]) -> Vec<String> {
        traits.iter().map(|t| self.id(t)).collect()
    }

    async fn run(&self, q: Query) -> anyhow::Result<()> {
        self.neo
            .run(q.param("space", self.space.as_str()))
            .await
            .map_err(Into::into)
    }

    /// Records that this account has used these traits. Saying so twice
    /// changes nothing.
    pub async fn link(&self, customer: UserId, traits: &[String]) -> anyhow::Result<()> {
        self.run(
            query(
                "merge (c:Customer {id: $id}) on create set c.space = $space, c.flagged = false \
                 with c unwind $traits as key \
                 merge (t:Trait {id: key}) on create set t.space = $space \
                 merge (c)-[:USED]->(t)",
            )
            .param("id", self.id(customer.0))
            .param("traits", self.ids(traits)),
        )
        .await
    }

    /// Marks an account as fraudulent, or clears it.
    pub async fn flag(&self, customer: UserId, flagged: bool) -> anyhow::Result<()> {
        self.run(
            query(
                "merge (c:Customer {id: $id}) on create set c.space = $space \
                 set c.flagged = $flagged",
            )
            .param("id", self.id(customer.0))
            .param("flagged", flagged),
        )
        .await
    }

    /// How many accounts away the nearest flagged one is, through traits this
    /// customer has used before or is using right now. 1 means they share
    /// something directly. `None` if none is within `MAX_STEPS`.
    pub async fn steps_to_flagged(
        &self,
        customer: UserId,
        traits: &[String],
    ) -> anyhow::Result<Option<i64>> {
        // From a trait, 1, 3 or 5 links lead to an account 1, 2 or 3 steps away.
        let cypher = format!(
            "optional match (:Customer {{id: $me}})-[:USED]->(known:Trait) \
             with collect(known.id) + $traits as ids unwind ids as id with distinct id \
             match (start:Trait {{id: id}}) where count {{ (start)<-[:USED]-() }} <= {CROWD} \
             match p = (start)-[:USED*1..{}]-(bad:Customer {{flagged: true}}) \
             where bad.id <> $me and all(n in nodes(p) \
               where n:Customer or count {{ (n)<-[:USED]-() }} <= {CROWD}) \
             return (length(p) + 1) / 2 as steps order by steps limit 1",
            MAX_STEPS * 2 - 1
        );
        let mut rows = self
            .neo
            .execute(
                query(&cypher)
                    .param("me", self.id(customer.0))
                    .param("traits", self.ids(traits)),
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(row.get::<i64>("steps")?)),
            None => Ok(None),
        }
    }

    /// Deletes everything in this space, before a rebuild.
    pub async fn clear(&self) -> anyhow::Result<()> {
        self.run(query("match (n) where n.space = $space detach delete n"))
            .await
    }

    /// Cheap round trip for /health.
    pub async fn ping(&self) -> anyhow::Result<()> {
        self.run(query("return $space")).await
    }
}
