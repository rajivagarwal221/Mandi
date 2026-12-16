-- Phase 6: how far each person has read their inbox. The notices themselves
-- are in Cassandra and can be rebuilt; what someone has read can't be, so it
-- lives here. Everyone starts with nothing unread.
alter table users add column inbox_seen_at timestamptz not null default now();
