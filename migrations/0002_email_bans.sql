CREATE TABLE email_bans (
    id INTEGER PRIMARY KEY,

    email TEXT NOT NULL COLLATE NOCASE UNIQUE,

    reason TEXT,
    created_by INTEGER,

    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    expires_at TEXT
);

CREATE TABLE email_domain_bans (
    id INTEGER PRIMARY KEY,

    domain TEXT NOT NULL COLLATE NOCASE UNIQUE,

    reason TEXT,
    created_by INTEGER,

    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    expires_at TEXT
);
