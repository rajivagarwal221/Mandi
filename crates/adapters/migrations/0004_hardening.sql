-- Closing gaps seen in real delivery and payment incidents (design §7.2, §7.3).

alter table orders
  -- Only the customer sees this; whoever hands the order over must give it.
  -- Null on orders placed before it existed.
  add column delivery_code text check (delivery_code ~ '^[0-9]{4}$'),
  -- When we last asked Razorpay whether this order's link was paid.
  add column link_checked_at timestamptz;

-- Money owed back to a customer. The payment id is the key, so one payment is
-- refunded once, however many times or from however many places we ask.
create table refunds (
  payment_id text primary key,
  order_id uuid not null references orders(id),
  amount_paise bigint not null check (amount_paise > 0),
  created_at timestamptz not null default now(),
  attempts integer not null default 0,
  next_try timestamptz not null default now(),
  refunded_at timestamptz
);
create index refunds_due on refunds (next_try) where refunded_at is null;
