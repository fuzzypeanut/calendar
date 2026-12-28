-- PRD 0098: the platform is asked whether the owner may still use Calendar before a subscription is refreshed.
-- Since when it says no, and when it last did. A denied owner is asked about again once a minute, across all replicas.
ALTER TABLE calendar_subscriptions ADD COLUMN denied_at timestamptz, ADD COLUMN checked_at timestamptz;
