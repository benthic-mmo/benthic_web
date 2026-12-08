CREATE TABLE IF NOT EXISTS users (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    first_name         TEXT    NOT NULL,
    last_name          TEXT    NOT NULL,
    email              TEXT    NOT NULL UNIQUE,
    pending_email      TEXT,
    password_hash      TEXT,
    verification_token TEXT,
    verified           INTEGER NOT NULL DEFAULT 0,
    created_at         INTEGER NOT NULL DEFAULT (unixepoch()),
    verified_at        INTEGER,
    role               INTEGER NOT NULL DEFAULT 99,
    last_login         INTEGER,
    reason             TEXT,
    enabled            INTEGER NOT NULL DEFAULT 1,
    approved           INTEGER NOT NULL DEFAULT 0,
    mark_for_deletion  INTEGER,
    grid_principal_id  TEXT,
    grid_first_name    TEXT,
    grid_last_name     TEXT,
    grid_linked        INTEGER NOT NULL DEFAULT 0 
);

CREATE INDEX IF NOT EXISTS idx_users_token ON users (verification_token);

CREATE UNIQUE INDEX IF NOT EXISTS idx_users_name
ON users (first_name COLLATE NOCASE, last_name COLLATE NOCASE);
