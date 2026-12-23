PRAGMA journal_mode=WAL;
CREATE TABLE IF NOT EXISTS runs(
 id TEXT PRIMARY KEY,
 version INTEGER NOT NULL, updated INTEGER NOT NULL, snapshot TEXT NOT NULL,
 board_id TEXT, UNIQUE(board_id)
);
CREATE TABLE IF NOT EXISTS history(
 seq INTEGER PRIMARY KEY AUTOINCREMENT,
 run TEXT NOT NULL REFERENCES runs(id),
 revision INTEGER NOT NULL,
 request TEXT NOT NULL UNIQUE, intent TEXT NOT NULL,
 snapshot TEXT NOT NULL,
 payload TEXT NOT NULL,
 batch TEXT NOT NULL,
 UNIQUE(run,revision)
);
CREATE TABLE IF NOT EXISTS delivery(
 seq INTEGER PRIMARY KEY REFERENCES history(seq),
 completed INTEGER NOT NULL DEFAULT 0,
 attempts INTEGER NOT NULL DEFAULT 0, due INTEGER NOT NULL DEFAULT 0,
 error TEXT, event_id TEXT UNIQUE, board_comment TEXT
);
CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS pending ON delivery(completed,due);
CREATE TRIGGER IF NOT EXISTS history_immutable BEFORE UPDATE ON history
BEGIN SELECT RAISE(ABORT,'append only'); END;
CREATE TRIGGER IF NOT EXISTS history_no_delete BEFORE DELETE ON history
BEGIN SELECT RAISE(ABORT,'append only'); END;

-- Checklist annotations never mutate actual runs or the signed evidence.
CREATE TABLE IF NOT EXISTS checklist_log(
 item TEXT NOT NULL,
 version INTEGER NOT NULL,
 request TEXT NOT NULL UNIQUE,
 outcome TEXT NOT NULL,
 note TEXT NOT NULL,
 recorded_ms INTEGER NOT NULL,
 PRIMARY KEY(item,version)
);
CREATE TRIGGER IF NOT EXISTS checklist_immutable BEFORE UPDATE ON checklist_log
BEGIN SELECT RAISE(ABORT,'append only'); END;
CREATE TRIGGER IF NOT EXISTS checklist_no_delete BEFORE DELETE ON checklist_log
BEGIN SELECT RAISE(ABORT,'append only'); END;

-- One Matrix transaction per job attempt. No message bodies or credentials.
CREATE TABLE IF NOT EXISTS assignments(
 id TEXT PRIMARY KEY, run TEXT NOT NULL REFERENCES runs(id),
 version INTEGER NOT NULL, prompt_digest TEXT NOT NULL,
 request_event TEXT UNIQUE, reply_event TEXT UNIQUE, response_digest TEXT,
 UNIQUE(run,version)
);

-- Sanitized observations made with the independent Matrix reader. Never decisions.
CREATE TABLE IF NOT EXISTS assignment_observations(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  assignment TEXT NOT NULL REFERENCES assignments(id), event TEXT NOT NULL UNIQUE,
  signed TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS assignment_trace ON assignment_observations(assignment,seq);
CREATE TRIGGER IF NOT EXISTS assignment_observations_frozen BEFORE UPDATE ON assignment_observations
BEGIN SELECT RAISE(ABORT,'append only'); END;
CREATE TRIGGER IF NOT EXISTS assignment_observations_keep BEFORE DELETE ON assignment_observations
BEGIN SELECT RAISE(ABORT,'append only'); END;

-- Child cards mirror a single approved order. The signed mapping is retained
-- across retries so a missing or unlinked child can never trigger a replacement.
CREATE TABLE IF NOT EXISTS module_bindings(
 run TEXT PRIMARY KEY REFERENCES runs(id),
 binding TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS module_bindings_fixed BEFORE UPDATE ON module_bindings
BEGIN SELECT RAISE(ABORT,'append only'); END;
CREATE TRIGGER IF NOT EXISTS module_bindings_retained BEFORE DELETE ON module_bindings
BEGIN SELECT RAISE(ABORT,'append only'); END;

-- Optional authority policy and independently signed operations for a bound Space.
CREATE TABLE IF NOT EXISTS fleet_policy(
 id INTEGER PRIMARY KEY CHECK(id=1),
 policy TEXT NOT NULL, authority TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS fleet_journal(
 seq INTEGER PRIMARY KEY,
 entry TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS fleet_policy_fixed BEFORE UPDATE ON fleet_policy
BEGIN SELECT RAISE(ABORT,'policy is immutable'); END;
CREATE TRIGGER IF NOT EXISTS fleet_policy_keep BEFORE DELETE ON fleet_policy
BEGIN SELECT RAISE(ABORT,'policy is immutable'); END;
CREATE TRIGGER IF NOT EXISTS fleet_frozen BEFORE UPDATE ON fleet_journal
BEGIN SELECT RAISE(ABORT,'append only'); END;
CREATE TRIGGER IF NOT EXISTS fleet_required BEFORE DELETE ON fleet_journal
BEGIN SELECT RAISE(ABORT,'append only'); END;
