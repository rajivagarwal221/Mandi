-- Phase 7: sales at the counter, and shared stock counts (design §7.8).

-- When the shelf was last looked at. A counter sale from before then must not
-- lower the stock: whoever counted already saw the gap.
alter table inventory add column counted_at timestamptz;

create table counter_sales (
  -- Made at the counter, so sending a sale again can't record it twice.
  id uuid primary key,
  shop_id uuid not null references shops(id) on delete cascade,
  sold_at timestamptz not null,
  paid_by text not null check (paid_by in ('cash', 'upi')),
  total_paise bigint not null check (total_paise > 0),
  sent_by uuid not null references users(id),
  received_at timestamptz not null default now()
);
create index counter_sales_shop on counter_sales (shop_id, sold_at desc);

create table counter_sale_lines (
  sale_id uuid not null references counter_sales(id) on delete cascade,
  product_id uuid not null,
  title text not null,
  price_paise bigint not null check (price_paise > 0),
  qty integer not null check (qty between 1 and 999),
  -- How many of them Mandi thought the shop didn't have.
  short integer not null check (short between 0 and qty),
  primary key (sale_id, product_id)
);
create index counter_sale_lines_product on counter_sale_lines (product_id);

-- The numbers themselves are an Automerge document in Garage.
create table stock_counts (
  id uuid primary key,
  shop_id uuid not null references shops(id) on delete cascade,
  started_at timestamptz not null default now(),
  finished_at timestamptz,
  finished_by uuid references users(id),
  -- What finishing did, so asking again gives the same answer.
  result jsonb,
  constraint stock_counts_finished check (num_nulls(finished_at, finished_by, result) in (0, 3))
);
create unique index stock_counts_one_open on stock_counts (shop_id) where finished_at is null;
