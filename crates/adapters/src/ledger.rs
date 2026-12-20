//! TigerBeetle: the owner of every balance (design §6 row 13, §7.2).
//!
//! Accounts: `1` Razorpay clearing, `2` platform commission, `3` rider pool
//! (delivery fees until a rider has earned them), `4` promotions (what Mandi
//! pays for coupons), and one payable per shop and per rider, whose id is the
//! shop's or user's UUID. Ledger `1` = INR in paise.
//!
//! With a coupon the customer pays less than the shop, commission and rider
//! legs add up to; a fourth leg moves the difference from promotions into
//! clearing, so clearing still matches what Razorpay took. Mandi's earnings
//! are commission minus promotions.
//!
//! Every transfer id is derived from the order id, so a retried hold, post or
//! void is a no-op instead of a second movement of money.

use std::sync::Arc;

use anyhow::{Context, bail};
use domain::{OrderId, ShopId, Split, UserId};
use tigerbeetle as tb;
use uuid::Uuid;

pub const CLEARING: u128 = 1;
pub const COMMISSION: u128 = 2;
pub const RIDER_POOL: u128 = 3;
pub const PROMOTIONS: u128 = 4;
const LEDGER_INR: u32 = 1;
const CODE_ORDER: u16 = 1;

/// The legs of an order's payment, by name. `promo` exists only on orders
/// with a coupon.
const LEGS: [&str; 4] = ["shop", "commission", "rider", "promo"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
pub struct Balance {
    /// Held for orders that are paid but not yet delivered.
    pub pending: i64,
    /// Settled: orders delivered.
    pub posted: i64,
}

#[derive(Clone)]
pub struct Ledger {
    client: Arc<tb::Client>,
}

fn transfer_id(order: OrderId, what: &str) -> u128 {
    Uuid::new_v5(&order.0, what.as_bytes()).as_u128()
}

fn account(id: u128) -> tb::Account {
    tb::Account {
        id,
        ledger: LEDGER_INR,
        code: CODE_ORDER,
        ..Default::default()
    }
}

fn ok_status(s: tb::CreateTransferStatus) -> bool {
    matches!(
        s,
        tb::CreateTransferStatus::Created | tb::CreateTransferStatus::Exists
    )
}

impl Ledger {
    /// `addr` is like `127.0.0.1:3001`; the cluster id is 0.
    pub fn connect(addr: &str) -> anyhow::Result<Ledger> {
        let client = tb::Client::new(0, addr).context("tigerbeetle client")?;
        Ok(Ledger {
            client: Arc::new(client),
        })
    }

    /// Creates the platform accounts and this shop's payable (if missing).
    pub async fn ensure_accounts(&self, shop: ShopId) -> anyhow::Result<()> {
        self.create_accounts(&[
            account(CLEARING),
            account(COMMISSION),
            account(RIDER_POOL),
            account(PROMOTIONS),
            account(shop.0.as_u128()),
        ])
        .await
    }

    async fn create_accounts(&self, accounts: &[tb::Account]) -> anyhow::Result<()> {
        for r in self.client.create_accounts(accounts).await? {
            if !matches!(
                r.status,
                tb::CreateAccountStatus::Created | tb::CreateAccountStatus::Exists
            ) {
                bail!("create account: {:?}", r.status);
            }
        }
        Ok(())
    }

    async fn create(&self, transfers: &[tb::Transfer]) -> anyhow::Result<()> {
        for r in self.client.create_transfers(transfers).await? {
            if !ok_status(r.status) {
                bail!("transfer: {:?}", r.status);
            }
        }
        Ok(())
    }

    /// Pending transfers from Razorpay clearing to the shop, the platform and
    /// the rider pool, for a paid order, and from promotions into clearing for
    /// a coupon. Call `ensure_accounts` first.
    pub async fn hold(&self, order: OrderId, shop: ShopId, split: Split) -> anyhow::Result<()> {
        let legs = [
            ("shop", CLEARING, shop.0.as_u128(), split.shop),
            ("commission", CLEARING, COMMISSION, split.commission),
            ("rider", CLEARING, RIDER_POOL, split.rider),
            ("promo", PROMOTIONS, CLEARING, split.promo),
        ];
        let transfers: Vec<tb::Transfer> = legs
            .into_iter()
            .filter(|&(leg, .., amount)| leg != "promo" || amount > 0)
            .map(|(leg, debit, credit, amount)| {
                Ok(tb::Transfer {
                    id: transfer_id(order, leg),
                    debit_account_id: debit,
                    credit_account_id: credit,
                    amount: u128::try_from(amount).context("negative amount")?,
                    ledger: LEDGER_INR,
                    code: CODE_ORDER,
                    flags: tb::TransferFlags::Pending,
                    ..Default::default()
                })
            })
            .collect::<anyhow::Result<_>>()?;
        self.create(&transfers).await
    }

    /// The legs this order was held with: three, or four with a coupon.
    async fn held_legs(&self, order: OrderId) -> anyhow::Result<Vec<&'static str>> {
        let ids: Vec<u128> = LEGS.iter().map(|leg| transfer_id(order, leg)).collect();
        let found = self.client.lookup_transfers(&ids).await?;
        Ok(LEGS
            .iter()
            .zip(ids)
            .filter(|(_, id)| found.iter().any(|t| t.id == *id))
            .map(|(leg, _)| *leg)
            .collect())
    }

    fn settlements(
        order: OrderId,
        legs: &[&str],
        flag: tb::TransferFlags,
        suffix: &str,
    ) -> Vec<tb::Transfer> {
        legs.iter()
            .map(|leg| tb::Transfer {
                id: transfer_id(order, &format!("{leg}.{suffix}")),
                pending_id: transfer_id(order, leg),
                // Post the whole pending amount; ignored when voiding.
                amount: if suffix == "post" { u128::MAX } else { 0 },
                flags: flag,
                ..Default::default()
            })
            .collect()
    }

    /// The order was delivered: the held money settles.
    pub async fn post(&self, order: OrderId) -> anyhow::Result<()> {
        let legs = self.held_legs(order).await?;
        if legs.is_empty() {
            bail!("order {} was never held", order.0);
        }
        let t = Self::settlements(order, &legs, tb::TransferFlags::PostPendingTransfer, "post");
        self.create(&t).await
    }

    /// The order was cancelled: the hold is released. Fails if already posted.
    pub async fn void(&self, order: OrderId) -> anyhow::Result<()> {
        let legs = self.held_legs(order).await?;
        if legs.is_empty() {
            bail!("order {} was never held", order.0);
        }
        let t = Self::settlements(order, &legs, tb::TransferFlags::VoidPendingTransfer, "void");
        self.create(&t).await
    }

    /// Like `void`, but an order that was never held is fine too: used when a
    /// payment races a cancellation and we can't know whether the hold landed.
    /// Looks first, because TigerBeetle remembers a failed transfer id: a void
    /// tried before the hold exists would block the real void later.
    pub async fn void_if_held(&self, order: OrderId) -> anyhow::Result<()> {
        let pending: Vec<u128> = LEGS.iter().map(|leg| transfer_id(order, leg)).collect();
        if self.client.lookup_transfers(&pending).await?.is_empty() {
            return Ok(());
        }
        self.void(order).await
    }

    /// Moves a delivered order's fee from the rider pool to the rider who
    /// brought it. Call after `post`; paying twice for one order is a no-op.
    pub async fn pay_rider(&self, order: OrderId, rider: UserId, fee: i64) -> anyhow::Result<()> {
        let to = rider.0.as_u128();
        self.create_accounts(&[account(to)]).await?;
        self.create(&[tb::Transfer {
            id: transfer_id(order, "rider.payout"),
            debit_account_id: RIDER_POOL,
            credit_account_id: to,
            amount: u128::try_from(fee)?,
            ledger: LEDGER_INR,
            code: CODE_ORDER,
            ..Default::default()
        }])
        .await
    }

    /// Everything this rider has earned, in paise.
    pub async fn rider_earnings(&self, rider: UserId) -> anyhow::Result<i64> {
        Ok(self.balance(rider.0.as_u128()).await?.posted)
    }

    /// What the shop is owed: held (paid, not delivered) and settled.
    pub async fn shop_balance(&self, shop: ShopId) -> anyhow::Result<Balance> {
        self.balance(shop.0.as_u128()).await
    }

    async fn balance(&self, id: u128) -> anyhow::Result<Balance> {
        let found = self.client.lookup_accounts(&[id]).await?;
        Ok(found
            .first()
            .map(|a| Balance {
                pending: i64::try_from(a.credits_pending).unwrap_or(i64::MAX),
                posted: i64::try_from(a.credits_posted).unwrap_or(i64::MAX),
            })
            .unwrap_or_default())
    }

    /// Cheap round trip for /health.
    pub async fn ping(&self) -> anyhow::Result<()> {
        self.client.lookup_accounts(&[CLEARING]).await?;
        Ok(())
    }
}
