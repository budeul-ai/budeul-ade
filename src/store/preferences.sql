-- v3 is additive. Session IDs, bindings, turns and receipts remain untouched.
CREATE TABLE IF NOT EXISTS workspace_settings (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    revision INTEGER NOT NULL,
    body TEXT NOT NULL
) STRICT;
-- Qualify the source by revision. Missing metadata (including older writes)
-- never relaxes validation of a model removed by the operator.
CREATE TABLE IF NOT EXISTS workspace_model_source (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    revision INTEGER NOT NULL,
    discovered INTEGER NOT NULL CHECK(discovered IN (0,1))
) STRICT;
CREATE TABLE IF NOT EXISTS workspace_updates (
    request_id TEXT PRIMARY KEY,
    hash TEXT NOT NULL,
    result TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS denied_sessions (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id),
    turn_id TEXT NOT NULL UNIQUE REFERENCES turns(id),
    consumed INTEGER NOT NULL DEFAULT 0 CHECK(consumed IN (0,1))
) STRICT;

CREATE TABLE IF NOT EXISTS preview_digests (
    approval_id TEXT PRIMARY KEY REFERENCES approvals(id),
    sha256 TEXT NOT NULL
) STRICT;
