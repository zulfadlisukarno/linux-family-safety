-- What each computer last reported about itself (POST /api/v1/device/status).
-- Children logged in on it, comma-separated; '' when none or when it shut down cleanly.
ALTER TABLE devices ADD COLUMN logged_in TEXT NOT NULL DEFAULT '';
-- Its clock minus the hub's, in seconds.
ALTER TABLE devices ADD COLUMN clock_offset INTEGER;
-- Parents were told it stopped reporting while a child was logged in.
ALTER TABLE devices ADD COLUMN quiet_alerted INTEGER NOT NULL DEFAULT 0;
-- The password protecting its boot menu (GRUB), set by the installer.
ALTER TABLE devices ADD COLUMN recovery_password TEXT;
