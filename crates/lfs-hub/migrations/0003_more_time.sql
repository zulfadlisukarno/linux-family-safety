-- A child asking for more time from their desktop, rather than at login:
-- how many minutes they asked for. NULL for login requests.
ALTER TABLE requests ADD COLUMN asked_minutes INTEGER;
