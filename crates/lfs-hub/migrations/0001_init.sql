CREATE TABLE parents (
    id           INTEGER PRIMARY KEY,
    username     TEXT    NOT NULL UNIQUE,
    display_name TEXT    NOT NULL,
    pass_hash    TEXT    NOT NULL,
    created_at   INTEGER NOT NULL
);

CREATE TABLE sessions (
    token_hash TEXT    PRIMARY KEY,
    parent_id  INTEGER NOT NULL REFERENCES parents(id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL
);

-- A child, identified by their Linux user name (the same on every computer).
CREATE TABLE children (
    id           INTEGER PRIMARY KEY,
    username     TEXT    NOT NULL UNIQUE,
    display_name TEXT    NOT NULL,
    created_at   INTEGER NOT NULL
);

-- A child's computer. Part 2 replaces the token with certificate pairing.
CREATE TABLE devices (
    id         INTEGER PRIMARY KEY,
    name       TEXT    NOT NULL UNIQUE,
    token_hash TEXT    NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    last_seen  INTEGER
);

CREATE TABLE requests (
    id         INTEGER PRIMARY KEY,
    child_id   INTEGER NOT NULL REFERENCES children(id) ON DELETE CASCADE,
    device_id  INTEGER NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    service    TEXT    NOT NULL,
    status     TEXT    NOT NULL CHECK (status IN ('pending', 'approved', 'denied', 'cancelled', 'expired')),
    created_at INTEGER NOT NULL,
    last_poll  INTEGER NOT NULL,
    decided_at INTEGER,
    decided_by INTEGER REFERENCES parents(id) ON DELETE SET NULL,
    minutes    INTEGER
);
CREATE INDEX requests_pending ON requests(status, child_id);

-- Time a child may use, across all their computers. One row per child.
CREATE TABLE grants (
    child_id   INTEGER PRIMARY KEY REFERENCES children(id) ON DELETE CASCADE,
    until      INTEGER NOT NULL,
    updated_by INTEGER REFERENCES parents(id) ON DELETE SET NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
