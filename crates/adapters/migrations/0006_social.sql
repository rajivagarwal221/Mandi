-- Phase 5b: friends, verified phones and what people agreed to (design §7.7).

alter table users
  add column display_name text check (char_length(display_name) between 1 and 80),
  -- Set only once proven, so nobody can claim someone else's number.
  add column phone text check (phone ~ '^\+91[6-9][0-9]{9}$'),
  add column phone_verified_at timestamptz,
  -- May people who have my number find me? Only ever on after a yes.
  add column discoverable boolean not null default false,
  -- May friends see which shops I order from? Only ever on after a yes.
  add column share_orders boolean not null default false,
  add constraint users_phone_key unique (phone),
  add constraint users_phone_complete
    check (num_nulls(phone, phone_verified_at) in (0, 2)),
  add constraint users_discoverable_has_phone
    check (phone is not null or not discoverable);

-- Every yes and no, kept as a record (DPDP Act 2023).
create table consents (
  id bigint generated always as identity primary key,
  user_id uuid not null references users(id) on delete cascade,
  what text not null check (what in ('share_orders', 'discoverable')),
  given boolean not null,
  at timestamptz not null default now()
);
create index consents_user on consents (user_id, at);

create table friend_requests (
  from_user uuid not null references users(id) on delete cascade,
  to_user uuid not null references users(id) on delete cascade,
  created_at timestamptz not null default now(),
  -- A declined request stays, so it can't be sent again at once.
  declined_at timestamptz,
  primary key (from_user, to_user),
  check (from_user <> to_user)
);
create index friend_requests_to on friend_requests (to_user) where declined_at is null;

-- One row per pair, smaller id first.
create table friendships (
  user_a uuid not null references users(id) on delete cascade,
  user_b uuid not null references users(id) on delete cascade,
  since timestamptz not null default now(),
  primary key (user_a, user_b),
  check (user_a < user_b)
);
create index friendships_b on friendships (user_b);
