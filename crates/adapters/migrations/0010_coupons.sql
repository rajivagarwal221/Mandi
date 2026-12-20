-- Coupons: discounts Mandi pays for out of its commission. The shop and the
-- rider are paid in full; the ledger records Mandi's share separately.

create table coupons (
  code text primary key check (code ~ '^[A-Z0-9]{3,20}$'),
  percent_off smallint not null check (percent_off between 0 and 90),
  max_off_paise bigint not null check (max_off_paise between 0 and 100000),
  min_subtotal_paise bigint not null check (min_subtotal_paise >= 0),
  free_delivery boolean not null,
  ends_at timestamptz not null,
  active boolean not null default true,
  created_by uuid not null references users(id),
  created_at timestamptz not null default now(),
  check (percent_off > 0 or free_delivery)
);

alter table orders
  add column coupon_code text references coupons(code),
  add column discount_paise bigint not null default 0 check (discount_paise >= 0),
  drop constraint orders_check,
  add constraint orders_total_paise_check
    check (total_paise = subtotal_paise + delivery_paise - discount_paise and total_paise > 0),
  add constraint orders_discount_has_coupon check (coupon_code is not null or discount_paise = 0);

-- Once per customer. A cancelled or expired order gives the coupon back.
create unique index orders_one_coupon_per_customer on orders (coupon_code, customer_id)
  where coupon_code is not null and status not in ('cancelled', 'expired');
