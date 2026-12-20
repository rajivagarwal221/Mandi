-- Shop ratings: one per delivered order, from the customer who placed it.

create table shop_ratings (
  order_id uuid primary key references orders(id) on delete cascade,
  shop_id uuid not null references shops(id) on delete cascade,
  customer_id uuid not null references users(id) on delete cascade,
  stars smallint not null check (stars between 1 and 5),
  rated_at timestamptz not null default now()
);
create index shop_ratings_shop on shop_ratings (shop_id);
