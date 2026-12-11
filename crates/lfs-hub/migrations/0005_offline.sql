-- What a child's computer does when it can't reach the hub:
--   'code'  ask for a parent code from an authenticator app,
--   'daily' give offline_minutes once a day without a code (then ask for a code),
--   'block' let nobody in until the hub is back.
-- offline_minutes is what a code (or the daily allowance) gives.
ALTER TABLE children ADD COLUMN offline_mode TEXT NOT NULL DEFAULT 'code'
    CHECK (offline_mode IN ('code', 'daily', 'block'));
ALTER TABLE children ADD COLUMN offline_minutes INTEGER NOT NULL DEFAULT 60;

-- Each computer's secret for parent codes (TOTP, base32), made when first needed.
ALTER TABLE devices ADD COLUMN code_secret TEXT;
