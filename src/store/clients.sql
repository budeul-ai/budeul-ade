CREATE TABLE IF NOT EXISTS client_access (
    name TEXT PRIMARY KEY,
    version INTEGER NOT NULL CHECK (version >= 1),
    role TEXT NOT NULL CHECK(role IN ('worker', 'reviewer', 'settings')),
    token_hash TEXT UNIQUE,
    expires_at INTEGER,
    CHECK (expires_at IS NULL OR expires_at > 0)
) STRICT;
