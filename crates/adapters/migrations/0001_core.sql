create extension if not exists postgis;
create extension if not exists vector;

create table users (
  id uuid primary key,
  email text not null,
  password_hash text not null,
  created_at timestamptz not null default now(),
  constraint users_email_key unique (email),
  constraint users_email_lower check (email = lower(email))
);

create table shops (
  id uuid primary key,
  name text not null check (char_length(name) between 1 and 80),
  created_by uuid not null references users(id),
  created_at timestamptz not null default now()
);

create table shop_members (
  shop_id uuid not null references shops(id) on delete cascade,
  user_id uuid not null references users(id) on delete cascade,
  role text not null check (role in ('owner','manager','staff')),
  added_at timestamptz not null default now(),
  constraint shop_members_pkey primary key (shop_id, user_id)
);

-- at most one owner per shop
create unique index shop_members_one_owner on shop_members (shop_id) where role = 'owner';
