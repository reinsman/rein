-- Keep receipts even after deleting a conversation. Never re-create a deleted Run on replay.
CREATE TABLE IF NOT EXISTS direct_requests (
    request_id TEXT PRIMARY KEY,
    digest TEXT,
    state TEXT NOT NULL CHECK(state IN ('bound','accepted','discarded'))
);
CREATE TRIGGER IF NOT EXISTS direct_request_accepted AFTER INSERT ON local_runs
BEGIN
    SELECT RAISE(ABORT,'request discarded') WHERE EXISTS(
        SELECT 1 FROM direct_requests WHERE request_id=NEW.request_id AND state='discarded'
    );
    UPDATE direct_requests SET state='accepted' WHERE request_id=NEW.request_id;
END;
CREATE TABLE IF NOT EXISTS group_user_discards (
    request_id TEXT PRIMARY KEY,
    requirement_id TEXT NOT NULL
);
