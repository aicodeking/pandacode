"""add_jsonb.py <db>: under the triggers 0.3.164 left (flag 6), write a running tool, a running subagent and a
running team snapshot stored as JSONB BLOBs with raw SQL, then show what the trackers recorded."""
import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
TOOL = '{"type":"tool_activity","version":1,"status":"running","name":"r10"}'
SUBAGENT = '{"id":"r10_jsonb_subagent","status":"running","tools":[]}'
TEAM = '{"status":"running","objective":"r10 JSONB team","workers":[]}'
sid = db.execute("SELECT id FROM sessions ORDER BY id LIMIT 1").fetchone()[0]
team_sid = db.execute("SELECT id FROM sessions WHERE id NOT IN (SELECT session_id FROM architect_teams) ORDER BY id LIMIT 1").fetchone()[0]
flag6 = db.execute("SELECT count(*) FROM sqlite_master WHERE type='trigger' AND sql LIKE '%json_valid(NEW.content,6)%'").fetchone()[0]
assert flag6 == 8, f"expected the 0.3.164 flag-6 triggers, found {flag6}"
with db:
    db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?,'tool',jsonb(?),1,'r10_jsonb_tool')", (sid, TOOL))
    db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?,'r10_jsonb_subagent',jsonb(?),1)", (sid, SUBAGENT))
    db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?,jsonb(?))", (team_sid, TEAM))
for sql in ["SELECT typeof(content), json_valid(content,2), json_valid(content,6) FROM messages WHERE tool_id='r10_jsonb_tool'",
            "SELECT count(*) FROM running_tools JOIN messages ON messages.id=message_id WHERE tool_id='r10_jsonb_tool'",
            "SELECT count(*) FROM running_subagents WHERE id='r10_jsonb_subagent'",
            "SELECT status, valid_json FROM architect_team_meta WHERE session_id=?"]:
    print(sql, db.execute(sql, (team_sid,) if "?" in sql else ()).fetchall())
db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
db.close()
