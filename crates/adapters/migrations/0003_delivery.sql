-- Phase 3: zones, drop-offs, riders and deliveries (design §5, §7.3).

-- Platform admin: manages zones. Separate from per-shop roles.
alter table users add column is_admin boolean not null default false;

create table delivery_zones (
  id uuid primary key,
  name text not null check (char_length(name) between 1 and 80),
  area geometry(Polygon, 4326) not null check (st_isvalid(area)),
  created_at timestamptz not null default now(),
  constraint delivery_zones_name_key unique (name)
);
create index delivery_zones_area on delivery_zones using gist (area);

alter table shops add column location geometry(Point, 4326);

-- Where the order goes. Null only on orders placed before Phase 3.
alter table orders
  add column drop_address text,
  add column drop_point geometry(Point, 4326),
  add column zone_id uuid references delivery_zones(id),
  add constraint orders_drop_complete
    check (num_nulls(drop_address, drop_point, zone_id) in (0, 3)),
  drop constraint orders_status_check,
  add constraint orders_status_check check (status in
    ('awaiting_payment','paid','out_for_delivery','delivered','cancelled','expired'));

create table riders (
  user_id uuid primary key references users(id) on delete cascade,
  name text not null check (char_length(name) between 1 and 80),
  on_duty boolean not null default false,
  created_at timestamptz not null default now()
);

-- One row per paid order that needs delivering.
create table deliveries (
  order_id uuid primary key references orders(id) on delete cascade,
  status text not null default 'searching' check (status in
    ('searching','offered','assigned','picked_up','delivered','cancelled')),
  rider_id uuid references riders(user_id),
  created_at timestamptz not null default now(),
  offered_at timestamptz,
  accepted_at timestamptz,
  picked_up_at timestamptz,
  delivered_at timestamptz,
  constraint deliveries_has_rider check
    (rider_id is not null or status in ('searching','cancelled'))
);
-- A rider has at most one offer or delivery at a time, whoever races.
create unique index deliveries_one_per_rider on deliveries (rider_id)
  where status in ('offered','assigned','picked_up');
create index deliveries_waiting on deliveries (created_at) where status in ('searching','offered');

-- Who was asked and when, so a rider who said no isn't asked again at once.
create table delivery_offers (
  order_id uuid not null references deliveries(order_id) on delete cascade,
  rider_id uuid not null references riders(user_id) on delete cascade,
  offered_at timestamptz not null default now(),
  primary key (order_id, rider_id, offered_at)
);
