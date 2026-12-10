-- A code a parent created to pair a new computer. Only one is active at a
-- time: pairing must know which code to use before the computer says who it is.
CREATE TABLE pair_codes (
    id         INTEGER PRIMARY KEY,
    name       TEXT    NOT NULL,
    code       TEXT    NOT NULL,
    created_by INTEGER REFERENCES parents(id) ON DELETE SET NULL,
    expires_at INTEGER NOT NULL,
    attempts   INTEGER NOT NULL DEFAULT 0
);

ALTER TABLE devices ADD COLUMN hostname TEXT;
