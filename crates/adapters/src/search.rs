//! Meilisearch: the product search projection (design §6, row 8; §7.4).

use std::collections::HashMap;

use domain::{Budget, GLOSSARY, Product, ProductId, ShopId};
use meilisearch_sdk::{client::Client, settings::Settings, task_info::TaskInfo};
use serde::{Deserialize, Serialize};

/// One search result, shaped for a result card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub id: ProductId,
    pub shop_id: ShopId,
    pub title: String,
    pub price_paise: i64,
    #[serde(default)]
    pub mrp_paise: Option<i64>,
    pub image: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SearchDoc {
    id: ProductId,
    shop_id: ShopId,
    title: String,
    description: String,
    price_paise: i64,
    #[serde(default)]
    mrp_paise: Option<i64>,
    image: Option<String>,
    attribute_values: Vec<String>,
}

impl From<&Product> for SearchDoc {
    fn from(p: &Product) -> Self {
        SearchDoc {
            id: p.id,
            shop_id: p.shop_id,
            title: p.title.clone(),
            description: p.description.clone(),
            price_paise: p.price_paise,
            mrp_paise: p.mrp_paise,
            image: p.images.first().cloned(),
            attribute_values: p.attributes.values().cloned().collect(),
        }
    }
}

#[derive(Clone)]
pub struct SearchIndex {
    client: Client,
    uid: String,
}

impl SearchIndex {
    pub fn new(url: &str, key: &str, uid: &str) -> anyhow::Result<SearchIndex> {
        Ok(SearchIndex {
            client: Client::new(url, Some(key))?,
            uid: uid.to_owned(),
        })
    }

    pub fn uid(&self) -> &str {
        &self.uid
    }

    /// Waits for a Meilisearch task and turns a failed task into an error.
    async fn finish(&self, task: TaskInfo) -> anyhow::Result<()> {
        let done = task.wait_for_completion(&self.client, None, None).await?;
        if done.is_failure() {
            anyhow::bail!("meilisearch task failed: {}", done.unwrap_failure());
        }
        Ok(())
    }

    /// Creates the index (if needed) and applies searchable fields, filters
    /// and synonyms. Safe to run again.
    pub async fn configure(&self) -> anyhow::Result<()> {
        let created = self.client.create_index(&self.uid, Some("id")).await?;
        // "index already exists" is fine; anything else is not.
        let done = created
            .wait_for_completion(&self.client, None, None)
            .await?;
        if done.is_failure() {
            let err = done.unwrap_failure();
            if err.error_code != meilisearch_sdk::errors::ErrorCode::IndexAlreadyExists {
                anyhow::bail!("creating index {}: {err}", self.uid);
            }
        }
        let mut synonyms: HashMap<String, Vec<String>> = HashMap::new();
        for (hinglish, english) in GLOSSARY {
            let group: Vec<&str> = hinglish.iter().chain(*english).copied().collect();
            for word in &group {
                let same = synonyms.entry(word.to_string()).or_default();
                for other in group.iter().filter(|w| *w != word) {
                    if !same.iter().any(|w| w == other) {
                        same.push(other.to_string());
                    }
                }
            }
        }
        let settings = Settings::new()
            .with_searchable_attributes(["title", "description", "attribute_values"])
            .with_filterable_attributes(["shop_id", "price_paise"])
            .with_synonyms(synonyms);
        let task = self.client.index(&self.uid).set_settings(&settings).await?;
        self.finish(task).await
    }

    pub async fn upsert(&self, p: &Product) -> anyhow::Result<()> {
        let task = self
            .client
            .index(&self.uid)
            .add_or_replace(&[SearchDoc::from(p)], Some("id"))
            .await?;
        self.finish(task).await
    }

    pub async fn remove(&self, id: ProductId) -> anyhow::Result<()> {
        let task = self
            .client
            .index(&self.uid)
            .delete_document(id.0.to_string())
            .await?;
        self.finish(task).await
    }

    /// Deletes every document (used before a rebuild).
    pub async fn clear(&self) -> anyhow::Result<()> {
        let task = self.client.index(&self.uid).delete_all_documents().await?;
        self.finish(task).await
    }

    pub async fn drop_index(&self) -> anyhow::Result<()> {
        let task = self.client.delete_index(&self.uid).await?;
        self.finish(task).await
    }

    pub async fn search(&self, q: &str, limit: usize) -> anyhow::Result<Vec<SearchHit>> {
        self.search_within(q, Budget::default(), limit).await
    }

    /// Products matching the words, best first, within the budget.
    pub async fn search_within(
        &self,
        q: &str,
        budget: Budget,
        limit: usize,
    ) -> anyhow::Result<Vec<SearchHit>> {
        let limits: Vec<String> = [
            budget.min.map(|p| format!("price_paise >= {p}")),
            budget.max.map(|p| format!("price_paise <= {p}")),
        ]
        .into_iter()
        .flatten()
        .collect();
        let filter = limits.join(" AND ");
        let index = self.client.index(&self.uid);
        let mut search = index.search();
        search.with_query(q).with_limit(limit);
        if !filter.is_empty() {
            search.with_filter(&filter);
        }
        let results = search.execute::<SearchDoc>().await?;
        Ok(results
            .hits
            .into_iter()
            .map(|h| SearchHit {
                id: h.result.id,
                shop_id: h.result.shop_id,
                title: h.result.title,
                price_paise: h.result.price_paise,
                mrp_paise: h.result.mrp_paise,
                image: h.result.image,
            })
            .collect())
    }

    pub async fn ping(&self) -> anyhow::Result<()> {
        self.client.health().await?;
        Ok(())
    }
}
