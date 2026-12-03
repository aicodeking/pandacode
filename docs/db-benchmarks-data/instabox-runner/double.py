import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
RUN = '{"type":"tool_activity","version":1,"status":"running"}'
db.executescript("""
BEGIN IMMEDIATE;
CREATE TEMP TABLE saved_session_limits AS
 SELECT id, limited_at, limited_until, resume_at_reset FROM sessions
 WHERE limited_until IS NOT NULL OR limited_at IS NOT NULL OR resume_at_reset != 0;
INSERT INTO messages(session_id,role,content,created_at,tool_id,turn_duration_ms,remote_cut)
 SELECT session_id,role,content,created_at,CASE WHEN tool_id IS NOT NULL THEN tool_id || '_2' END,turn_duration_ms,remote_cut FROM messages;
UPDATE sessions SET (limited_at, limited_until, resume_at_reset) = (saved.limited_at, saved.limited_until, saved.resume_at_reset)
 FROM saved_session_limits AS saved WHERE sessions.id = saved.id;
COMMIT;
""")
sid = db.execute("SELECT id FROM sessions ORDER BY id LIMIT 1").fetchone()[0]
with db:
    db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?,'tool',?,1,'r9_blob')", (sid, RUN.encode()))
    db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?,'tool',?,1,'r9_text_running')", (sid, RUN))
db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
db.execute("VACUUM")
db.close()
