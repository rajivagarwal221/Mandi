//! Carts in Redis: one hash per customer per shop, kept 24 hours after the
//! last change (design §7.2 step 1). Only product ids and quantities: prices
//! are read from MongoDB at checkout, never from the cart.

use std::collections::BTreeMap;

use domain::{ProductId, ShopId, UserId};
use redis::{AsyncCommands, aio::ConnectionManager};
use uuid::Uuid;

const TTL_SECS: i64 = 24 * 60 * 60;

#[derive(Clone)]
pub struct Cart {
    conn: ConnectionManager,
}

fn key(user: UserId, shop: ShopId) -> String {
    format!("cart:{}:{}", user.0, shop.0)
}

impl Cart {
    pub fn new(conn: ConnectionManager) -> Cart {
        Cart { conn }
    }

    /// Sets a product's quantity; 0 removes it.
    pub async fn set(
        &self,
        user: UserId,
        shop: ShopId,
        product: ProductId,
        qty: u32,
    ) -> redis::RedisResult<()> {
        let mut c = self.conn.clone();
        let k = key(user, shop);
        if qty == 0 {
            let _: () = c.hdel(&k, product.0.to_string()).await?;
        } else {
            let _: () = c.hset(&k, product.0.to_string(), qty).await?;
            let _: () = c.expire(&k, TTL_SECS).await?;
        }
        Ok(())
    }

    pub async fn get(
        &self,
        user: UserId,
        shop: ShopId,
    ) -> redis::RedisResult<BTreeMap<ProductId, u32>> {
        let mut c = self.conn.clone();
        let raw: BTreeMap<String, u32> = c.hgetall(key(user, shop)).await?;
        Ok(raw
            .into_iter()
            .filter_map(|(k, v)| Uuid::parse_str(&k).ok().map(|id| (ProductId(id), v)))
            .collect())
    }

    pub async fn clear(&self, user: UserId, shop: ShopId) -> redis::RedisResult<()> {
        let mut c = self.conn.clone();
        let _: () = c.del(key(user, shop)).await?;
        Ok(())
    }
}
