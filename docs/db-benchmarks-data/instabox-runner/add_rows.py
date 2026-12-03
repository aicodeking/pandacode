import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
RUN = '{"type":"tool_activity","version":1,"status":"running"}'
sid = db.execute("SELECT id FROM sessions ORDER BY id LIMIT 1").fetchone()[0]
corrupt = bytearray(db.execute("SELECT jsonb(?)", (RUN,)).fetchone()[0])
at = corrupt.find(b"running"); corrupt[at - 1] = 0xFF
with db:
    db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?,'tool',?,1,'r9_damaged')", (sid, bytes(corrupt)))
    db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?,'tool',?,1,'r9_blob')", (sid, RUN.encode()))
    db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?,'tool',?,1,'r9_text_running')", (sid, RUN))
print("session", sid, "damaged json_valid(x,8)=", db.execute("SELECT json_valid(content,8), json_valid(content,4) FROM messages WHERE tool_id='r9_damaged'").fetchone())
db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
db.close()
