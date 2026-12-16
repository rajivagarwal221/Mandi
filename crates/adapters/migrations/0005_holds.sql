-- Phase 5a: flagged accounts, and orders an admin must look at (design §7.6).

alter table orders
  -- When the customer could start paying: at checkout, or when an admin
  -- approved the order. They have 30 minutes from here.
  add column payable_since timestamptz,
  drop constraint orders_status_check,
  add constraint orders_status_check check (status in
    ('held','awaiting_payment','paid','out_for_delivery','delivered','cancelled','expired'));
update orders set payable_since = created_at;
alter table orders
  alter column payable_since set default now(),
  alter column payable_since set not null;
drop index orders_awaiting;
create index orders_awaiting on orders (payable_since) where status in ('held', 'awaiting_payment');

create table user_flags (
  user_id uuid primary key references users(id) on delete cascade,
  reason text not null check (char_length(reason) between 1 and 200),
  flagged_by uuid not null references users(id),
  flagged_at timestamptz not null default now()
);

-- Why an order was held, and who decided what. Kept as a record.
create table order_holds (
  order_id uuid primary key references orders(id) on delete cascade,
  reason text not null,
  created_at timestamptz not null default now(),
  decided_by uuid references users(id),
  decided_at timestamptz,
  approved boolean,
  constraint order_holds_decided check (num_nulls(decided_by, decided_at, approved) in (0, 3))
);
