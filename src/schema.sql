CREATE TABLE IF NOT EXISTS assignment (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    binding TEXT NOT NULL,
    epoch INTEGER NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL UNIQUE,
    claude_id TEXT,
    closed INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE TABLE IF NOT EXISTS turns (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    request_id TEXT NOT NULL,
    prompt_hash TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN
        ('queued','running','cancelling','succeeded','failed','cancelled','unknown')),
    created_at INTEGER NOT NULL,
    finished_at INTEGER,
    answer TEXT,
    error TEXT,
    exit_code INTEGER,
    cost_usd REAL,
    UNIQUE(session_id, request_id)
) STRICT;
-- A quarantined workspace stays occupied until an operator discards it.
CREATE UNIQUE INDEX IF NOT EXISTS execution_slot ON turns((1))
    WHERE status IN ('queued','running','cancelling','unknown');
CREATE TABLE IF NOT EXISTS events (
    turn_id TEXT NOT NULL REFERENCES turns(id),
    seq INTEGER NOT NULL,
    kind TEXT NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY(turn_id, seq)
) STRICT;
PRAGMA user_version=2;
CREATE TABLE IF NOT EXISTS artifacts (
    turn_id TEXT NOT NULL REFERENCES turns(id),
    kind TEXT NOT NULL CHECK(kind IN ('turn_receipt','patch','tests')),
    sha256 TEXT NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY(turn_id,kind)
) STRICT;
CREATE INDEX IF NOT EXISTS turn_status ON turns(status);
CREATE INDEX IF NOT EXISTS session_turns ON turns(session_id);

CREATE TABLE IF NOT EXISTS followups (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    parent_id TEXT NOT NULL REFERENCES turns(id),
    request_id TEXT NOT NULL,
    prompt_hash TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('pending','withdrawn','discarded','scheduled')),
    next_id TEXT REFERENCES turns(id),
    PRIMARY KEY (session_id,request_id)
) STRICT;
CREATE INDEX IF NOT EXISTS parent_followups ON followups(parent_id);
CREATE UNIQUE INDEX IF NOT EXISTS pending_followup ON followups(parent_id) WHERE status='pending';
CREATE TABLE IF NOT EXISTS preparation (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    snapshot_sha256 TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS checks (
    turn_id TEXT PRIMARY KEY REFERENCES turns(id),
    target TEXT NOT NULL,
    snapshot_sha256 TEXT
) STRICT;

CREATE TABLE IF NOT EXISTS session_labels (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id),
    label TEXT NOT NULL
) STRICT;
