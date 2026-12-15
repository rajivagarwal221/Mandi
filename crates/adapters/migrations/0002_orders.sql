-- Phase 2: stock, orders and the outbox (design §6, §7.1, §7.2).

-- Stock per product. The product itself lives in MongoDB, so no foreign key.
create table inventory (
  product_id uuid primary key,
  shop_id uuid not null references shops(id) on delete cascade,
  qty integer not null check (qty >= 0)
);

create table orders (
  id uuid primary key,
  shop_id uuid not null references shops(id),
  customer_id uuid not null references users(id),
  status text not null check (status in ('awaiting_payment','paid','delivered','cancelled','expired')),
  subtotal_paise bigint not null check (subtotal_paise > 0),
  delivery_paise bigint not null check (delivery_paise >= 0),
  total_paise bigint not null check (total_paise = subtotal_paise + delivery_paise),
  payment_link_id text unique,
  payment_url text,
  payment_id text unique,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
create index orders_customer on orders (customer_id, id desc);
create index orders_shop on orders (shop_id, id desc);
create index orders_awaiting on orders (created_at) where status = 'awaiting_payment';

-- Prices are copied here at checkout; this copy is what gets charged.
create table order_lines (
  order_id uuid not null references orders(id) on delete cascade,
  product_id uuid not null,
  title text not null,
  price_paise bigint not null check (price_paise > 0),
  qty integer not null check (qty between 1 and 99),
  constraint order_lines_pkey primary key (order_id, product_id)
);

-- Written in the same transaction as the change it describes; the relay
-- publishes unsent rows to NATS in order (design §7.1).
create table outbox (
  id uuid primary key,
  subject text not null,
  payload jsonb not null,
  created_at timestamptz not null default now(),
  sent_at timestamptz
);
create index outbox_unsent on outbox (created_at, id) where sent_at is null;
