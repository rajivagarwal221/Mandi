//! Qdrant: finds products by what they mean, not the words used (design §6
//! row 9, §7.4). A projection, rebuilt from product events.

use std::collections::HashMap;

use domain::{Budget, Product, ProductId, ShopId};
use qdrant_client::{
    Payload, Qdrant,
    qdrant::{
        Condition, CreateCollectionBuilder, DeletePointsBuilder, Distance, Filter, PointStruct,
        PointsIdsList, QueryPointsBuilder, Range, UpsertPointsBuilder, Value, VectorParamsBuilder,
    },
};
use serde_json::json;
use uuid::Uuid;

use crate::search::SearchHit;

/// Weaker matches than this aren't shown. Measured on 43 searches: at 0.25, 41
/// found something right; at 0.28, 38. Half the searches for things nobody
/// sold still found something this close, so say when a match is only a guess.
const FLOOR: f32 = 0.25;
/// Matches much weaker than the best one are mostly padding.
const SHARE_OF_BEST: f32 = 0.75;

#[derive(Clone)]
pub struct Vectors {
    client: Qdrant,
    name: String,
}

impl Vectors {
    /// Creates the collection if it's missing. `size` is the length of the
    /// model's vectors.
    pub async fn connect(url: &str, name: &str, size: usize) -> anyhow::Result<Vectors> {
        let client = Qdrant::from_url(url)
            .timeout(std::time::Duration::from_secs(5))
            .build()?;
        let v = Vectors {
            client,
            name: name.to_owned(),
        };
        if !v.client.collection_exists(name).await? {
            v.create(size).await?;
        }
        Ok(v)
    }

    async fn create(&self, size: usize) -> anyhow::Result<()> {
        let vectors = VectorParamsBuilder::new(size as u64, Distance::Cosine);
        self.client
            .create_collection(CreateCollectionBuilder::new(&self.name).vectors_config(vectors))
            .await?;
        Ok(())
    }

    /// What the model reads about a product.
    pub fn text(p: &Product) -> String {
        let mut text = format!("{}. {}", p.title, p.description);
        for value in p.attributes.values() {
            text.push_str(". ");
            text.push_str(value);
        }
        text
    }

    pub async fn upsert(&self, p: &Product, vector: Vec<f32>) -> anyhow::Result<()> {
        let payload = Payload::try_from(json!({
            "shop_id": p.shop_id, "title": p.title, "price_paise": p.price_paise,
            "mrp_paise": p.mrp_paise,
            "image": p.images.first(),
        }))?;
        let point = PointStruct::new(p.id.0.to_string(), vector, payload);
        self.client
            .upsert_points(UpsertPointsBuilder::new(&self.name, vec![point]).wait(true))
            .await?;
        Ok(())
    }

    pub async fn remove(&self, id: ProductId) -> anyhow::Result<()> {
        let ids = PointsIdsList {
            ids: vec![id.0.to_string().into()],
        };
        self.client
            .delete_points(DeletePointsBuilder::new(&self.name).points(ids).wait(true))
            .await?;
        Ok(())
    }

    /// The products closest in meaning, best first, within the budget.
    pub async fn search(
        &self,
        vector: Vec<f32>,
        budget: Budget,
        limit: usize,
    ) -> anyhow::Result<Vec<SearchHit>> {
        let mut query = QueryPointsBuilder::new(&self.name)
            .query(vector)
            .limit(limit as u64)
            .score_threshold(FLOOR)
            .with_payload(true);
        if budget != Budget::default() {
            let price = Range {
                gte: budget.min.map(|p| p as f64),
                lte: budget.max.map(|p| p as f64),
                ..Default::default()
            };
            query = query.filter(Filter::must([Condition::range("price_paise", price)]));
        }
        let found = self.client.query(query).await?.result;
        let best = found.first().map_or(0.0, |p| p.score);
        Ok(found
            .into_iter()
            .filter(|p| p.score >= best * SHARE_OF_BEST)
            .filter_map(|p| hit(p.id?, p.payload))
            .collect())
    }

    /// Empties the collection, before a rebuild.
    pub async fn clear(&self, size: usize) -> anyhow::Result<()> {
        self.drop_collection().await?;
        self.create(size).await
    }

    pub async fn drop_collection(&self) -> anyhow::Result<()> {
        self.client.delete_collection(&self.name).await?;
        Ok(())
    }

    /// Cheap round trip for /health.
    pub async fn ping(&self) -> anyhow::Result<()> {
        self.client.health_check().await?;
        Ok(())
    }
}

fn hit(id: qdrant_client::qdrant::PointId, payload: HashMap<String, Value>) -> Option<SearchHit> {
    use qdrant_client::qdrant::point_id::PointIdOptions;
    let PointIdOptions::Uuid(id) = id.point_id_options? else {
        return None;
    };
    let text = |k: &str| {
        payload
            .get(k)
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
    };
    Some(SearchHit {
        id: ProductId(Uuid::parse_str(&id).ok()?),
        shop_id: ShopId(Uuid::parse_str(&text("shop_id")?).ok()?),
        title: text("title")?,
        price_paise: payload.get("price_paise")?.as_integer()?,
        mrp_paise: payload.get("mrp_paise").and_then(|v| v.as_integer()),
        image: text("image"),
    })
}
