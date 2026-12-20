//! Product management for shop members (design §6: MongoDB owns product content).

use std::collections::BTreeMap;

use adapters::{
    images,
    mongo::{self, PushImage},
};
use axum::{
    Json,
    extract::{Multipart, State},
    http::StatusCode,
};
use domain::{
    Attributes, Description, DomainError, Event, Mrp, PRODUCT_DELETED, PRODUCT_UPSERTED,
    Permission, PricePaise, Product, ProductDeleted, ProductId, ProductTitle,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    error::ApiError,
    extract::{ApiJson, CurrentUser, ProductPath, ShopPath, require},
    state::{AppState, Catalog},
};

pub const MAX_IMAGES: usize = 5;
pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;

#[derive(Deserialize)]
pub struct NewProduct {
    title: String,
    #[serde(default)]
    description: String,
    price_paise: i64,
    #[serde(default)]
    mrp_paise: Option<i64>,
    #[serde(default)]
    attributes: BTreeMap<String, String>,
}

/// Every field optional: only the ones sent change.
#[derive(Deserialize)]
pub struct ProductPatch {
    title: Option<String>,
    description: Option<String>,
    price_paise: Option<i64>,
    /// 0 removes the MRP.
    mrp_paise: Option<i64>,
    attributes: Option<BTreeMap<String, String>>,
}

pub(crate) fn catalog(state: &AppState) -> Result<&Catalog, ApiError> {
    state
        .catalog
        .as_ref()
        .ok_or(ApiError::ServiceUnavailable("catalog_unavailable"))
}

fn invalid(e: DomainError) -> ApiError {
    ApiError::Unprocessable(match e {
        DomainError::InvalidTitle => "invalid_title",
        DomainError::DescriptionTooLong => "description_too_long",
        DomainError::InvalidPrice => "invalid_price",
        DomainError::InvalidMrp => "invalid_mrp",
        _ => "invalid_attributes",
    })
}

/// The product, if it exists **and** belongs to this shop; otherwise 404,
/// so one shop's members can never touch another shop's products.
async fn product_in_shop(
    cat: &Catalog,
    shop: domain::ShopId,
    pid: Uuid,
) -> Result<Product, ApiError> {
    match cat.products.get(ProductId(pid)).await? {
        Some(p) if p.shop_id == shop => Ok(p),
        _ => Err(ApiError::NotFound),
    }
}

/// Publishes the full product so the search projection catches up. The
/// MongoDB write has already happened; on failure the client is told to save
/// again, which republishes.
async fn publish_upserted(cat: &Catalog, p: &Product) -> Result<(), ApiError> {
    cat.bus
        .publish(&Event::new(PRODUCT_UPSERTED, p.id.0, p.clone()))
        .await
        .map_err(|e| {
            tracing::error!(error = %e, product = %p.id.0, "event publish failed");
            ApiError::ServiceUnavailable("event_publish_failed")
        })
}

pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    ApiJson(body): ApiJson<NewProduct>,
) -> Result<(StatusCode, Json<Product>), ApiError> {
    require(&state, shop, user.id, Permission::ManageCatalog).await?;
    let cat = catalog(&state)?;
    let price = PricePaise::new(body.price_paise).map_err(invalid)?;
    let product = Product {
        id: ProductId::new(),
        shop_id: shop,
        title: ProductTitle::parse(&body.title)
            .map_err(invalid)?
            .as_str()
            .to_owned(),
        description: Description::parse(&body.description)
            .map_err(invalid)?
            .as_str()
            .to_owned(),
        price_paise: price.get(),
        mrp_paise: body
            .mrp_paise
            .map(|m| Mrp::new(m, price).map(Mrp::get))
            .transpose()
            .map_err(invalid)?,
        attributes: Attributes::parse(body.attributes)
            .map_err(invalid)?
            .into_inner(),
        images: vec![],
        updated_at: mongo::now(),
    };
    cat.products.create(&product).await?;
    publish_upserted(cat, &product).await?;
    Ok((StatusCode::CREATED, Json(product)))
}

pub async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
) -> Result<Json<Vec<Product>>, ApiError> {
    require(&state, shop, user.id, Permission::ViewShop).await?;
    Ok(Json(catalog(&state)?.products.list_for_shop(shop).await?))
}

pub async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    ProductPath(pid): ProductPath,
    ApiJson(patch): ApiJson<ProductPatch>,
) -> Result<Json<Product>, ApiError> {
    require(&state, shop, user.id, Permission::ManageCatalog).await?;
    let cat = catalog(&state)?;
    let mut p = product_in_shop(cat, shop, pid).await?;
    if let Some(t) = patch.title {
        p.title = ProductTitle::parse(&t)
            .map_err(invalid)?
            .as_str()
            .to_owned();
    }
    if let Some(d) = patch.description {
        p.description = Description::parse(&d).map_err(invalid)?.as_str().to_owned();
    }
    if let Some(price) = patch.price_paise {
        p.price_paise = PricePaise::new(price).map_err(invalid)?.get();
    }
    match patch.mrp_paise {
        Some(0) => p.mrp_paise = None,
        Some(m) => p.mrp_paise = Some(m),
        None => {}
    }
    // Checked against the final price, so lowering the MRP or raising the
    // price can't leave a "discount" that isn't one.
    if let Some(m) = p.mrp_paise {
        let price = PricePaise::new(p.price_paise).map_err(invalid)?;
        Mrp::new(m, price).map_err(invalid)?;
    }
    if let Some(a) = patch.attributes {
        p.attributes = Attributes::parse(a).map_err(invalid)?.into_inner();
    }
    p.updated_at = mongo::now();
    if !cat.products.update(&p).await? {
        return Err(ApiError::NotFound);
    }
    publish_upserted(cat, &p).await?;
    Ok(Json(p))
}

pub async fn delete(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    ProductPath(pid): ProductPath,
) -> Result<StatusCode, ApiError> {
    require(&state, shop, user.id, Permission::ManageCatalog).await?;
    let cat = catalog(&state)?;
    let p = product_in_shop(cat, shop, pid).await?;
    // Publish first: if the event system is down, nothing has changed yet and
    // a retry works. Deleting from MongoDB first would leave a search hit
    // that no retry could remove (the retry would 404).
    let gone = ProductDeleted {
        id: p.id,
        shop_id: p.shop_id,
    };
    cat.bus
        .publish(&Event::new(PRODUCT_DELETED, p.id.0, gone))
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "event publish failed");
            ApiError::ServiceUnavailable("event_publish_failed")
        })?;
    if !cat.products.delete(p.id).await? {
        return Err(ApiError::NotFound);
    }
    for key in &p.images {
        if let Err(e) = cat.images.delete(key).await {
            tracing::warn!(error = %e, key, "could not delete image of deleted product");
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Reads the multipart field `file`. Too big → 413, anything else wrong → 422.
async fn read_file(mut form: Multipart) -> Result<Vec<u8>, ApiError> {
    let too_big = || ApiError::PayloadTooLarge("image_too_large");
    let invalid = || ApiError::Unprocessable("invalid_image");
    loop {
        let field = match form.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => return Err(invalid()),
            Err(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => return Err(too_big()),
            Err(_) => return Err(invalid()),
        };
        if field.name() != Some("file") {
            continue;
        }
        return match field.bytes().await {
            Ok(b) if b.len() > MAX_IMAGE_BYTES => Err(too_big()),
            Ok(b) => Ok(b.to_vec()),
            Err(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => Err(too_big()),
            Err(_) => Err(invalid()),
        };
    }
}

pub async fn add_image(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    ProductPath(pid): ProductPath,
    form: Multipart,
) -> Result<(StatusCode, Json<Product>), ApiError> {
    require(&state, shop, user.id, Permission::ManageCatalog).await?;
    let cat = catalog(&state)?;
    let p = product_in_shop(cat, shop, pid).await?;
    if p.images.len() >= MAX_IMAGES {
        return Err(ApiError::Conflict("too_many_images"));
    }
    let bytes = read_file(form).await?;
    let (ext, _) = images::sniff(&bytes).ok_or(ApiError::Unprocessable("invalid_image"))?;
    let key = format!("products/{}/{}.{ext}", p.id.0, Uuid::now_v7());
    cat.images.put(&key, bytes.into()).await?;

    let updated = match cat.products.push_image(p.id, &key, MAX_IMAGES).await? {
        PushImage::Pushed(updated) => updated,
        other => {
            // Lost a race with another upload or a delete: don't leave the file behind.
            let _ = cat.images.delete(&key).await;
            return Err(match other {
                PushImage::Full => ApiError::Conflict("too_many_images"),
                _ => ApiError::NotFound,
            });
        }
    };
    publish_upserted(cat, &updated).await?;
    Ok((StatusCode::CREATED, Json(updated)))
}
