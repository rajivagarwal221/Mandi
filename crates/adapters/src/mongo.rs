//! MongoDB: the owner of product content (design §6, row 4).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use domain::{Product, ProductId, ShopId};
use futures::TryStreamExt;
use mongodb::{
    Collection, Database, IndexModel,
    bson::{self, doc},
    options::ReturnDocument,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// "Now", cut to whole milliseconds: MongoDB stores dates at millisecond
/// precision, so a product read back equals the one written.
pub fn now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(Utc::now().timestamp_millis()).expect("current time fits")
}

/// How a product is stored. `_id` is the product UUID as a string; UUID v7
/// strings sort by creation time, which gives "newest first" for free.
#[derive(Debug, Serialize, Deserialize)]
struct ProductDoc {
    #[serde(rename = "_id")]
    id: String,
    shop_id: String,
    title: String,
    description: String,
    price_paise: i64,
    /// Missing on products saved before MRPs existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mrp_paise: Option<i64>,
    attributes: BTreeMap<String, String>,
    images: Vec<String>,
    updated_at: bson::DateTime,
}

impl From<&Product> for ProductDoc {
    fn from(p: &Product) -> Self {
        ProductDoc {
            id: p.id.0.to_string(),
            shop_id: p.shop_id.0.to_string(),
            title: p.title.clone(),
            description: p.description.clone(),
            price_paise: p.price_paise,
            mrp_paise: p.mrp_paise,
            attributes: p.attributes.clone(),
            images: p.images.clone(),
            updated_at: bson::DateTime::from_millis(p.updated_at.timestamp_millis()),
        }
    }
}

impl TryFrom<ProductDoc> for Product {
    type Error = anyhow::Error;

    fn try_from(d: ProductDoc) -> anyhow::Result<Product> {
        Ok(Product {
            id: ProductId(Uuid::parse_str(&d.id)?),
            shop_id: ShopId(Uuid::parse_str(&d.shop_id)?),
            title: d.title,
            description: d.description,
            price_paise: d.price_paise,
            mrp_paise: d.mrp_paise,
            attributes: d.attributes,
            images: d.images,
            updated_at: DateTime::from_timestamp_millis(d.updated_at.timestamp_millis())
                .ok_or_else(|| anyhow::anyhow!("stored date out of range"))?,
        })
    }
}

/// Result of [`ProductRepo::push_image`].
#[derive(Debug)]
pub enum PushImage {
    Pushed(Product),
    NotFound,
    /// The product already has the maximum number of images.
    Full,
}

#[derive(Clone)]
pub struct ProductRepo {
    products: Collection<ProductDoc>,
}

impl ProductRepo {
    pub fn new(db: Database) -> ProductRepo {
        ProductRepo {
            products: db.collection("products"),
        }
    }

    pub async fn ensure_indexes(&self) -> anyhow::Result<()> {
        let by_shop = IndexModel::builder()
            .keys(doc! { "shop_id": 1, "_id": -1 })
            .build();
        self.products.create_index(by_shop).await?;
        Ok(())
    }

    pub async fn ping(&self) -> anyhow::Result<()> {
        self.products
            .client()
            .database("admin")
            .run_command(doc! { "ping": 1 })
            .await?;
        Ok(())
    }

    pub async fn create(&self, p: &Product) -> anyhow::Result<()> {
        self.products.insert_one(ProductDoc::from(p)).await?;
        Ok(())
    }

    pub async fn get(&self, id: ProductId) -> anyhow::Result<Option<Product>> {
        let found = self
            .products
            .find_one(doc! { "_id": id.0.to_string() })
            .await?;
        found.map(Product::try_from).transpose()
    }

    /// The shop's products, newest first.
    pub async fn list_for_shop(&self, shop: ShopId) -> anyhow::Result<Vec<Product>> {
        let docs: Vec<ProductDoc> = self
            .products
            .find(doc! { "shop_id": shop.0.to_string() })
            .sort(doc! { "_id": -1 })
            .await?
            .try_collect()
            .await?;
        docs.into_iter().map(Product::try_from).collect()
    }

    /// Every product (used to rebuild projections and in tests).
    pub async fn all(&self) -> anyhow::Result<Vec<Product>> {
        let docs: Vec<ProductDoc> = self.products.find(doc! {}).await?.try_collect().await?;
        docs.into_iter().map(Product::try_from).collect()
    }

    /// Replaces the stored product. `false` when it doesn't exist.
    pub async fn update(&self, p: &Product) -> anyhow::Result<bool> {
        let res = self
            .products
            .replace_one(doc! { "_id": p.id.0.to_string() }, ProductDoc::from(p))
            .await?;
        Ok(res.matched_count == 1)
    }

    /// `false` when there was nothing to delete.
    pub async fn delete(&self, id: ProductId) -> anyhow::Result<bool> {
        let res = self
            .products
            .delete_one(doc! { "_id": id.0.to_string() })
            .await?;
        Ok(res.deleted_count == 1)
    }

    /// Appends an image key in one atomic update, unless the product already
    /// has `max` images (two uploads at once can't exceed the limit).
    pub async fn push_image(
        &self,
        id: ProductId,
        key: &str,
        max: usize,
    ) -> anyhow::Result<PushImage> {
        let id_str = id.0.to_string();
        let slot_taken = format!("images.{}", max.saturating_sub(1));
        let updated = self
            .products
            .find_one_and_update(
                doc! { "_id": &id_str, slot_taken: { "$exists": false } },
                doc! {
                    "$push": { "images": key },
                    "$set": { "updated_at": bson::DateTime::from_millis(now().timestamp_millis()) },
                },
            )
            .return_document(ReturnDocument::After)
            .await?;
        match updated {
            Some(d) => Ok(PushImage::Pushed(Product::try_from(d)?)),
            None if self.get(id).await?.is_some() => Ok(PushImage::Full),
            None => Ok(PushImage::NotFound),
        }
    }
}
