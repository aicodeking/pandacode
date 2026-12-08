"""add_stale_0154.py <db>: in a database v0.3.164 wrote and v0.3.154 then opened (v0.3.164's flag-6 tracker triggers
still in place, v0.3.154's legacy team status objects added), write stale tracker rows with raw SQL, as a write that
bypassed the triggers would leave them: a `running_tools` row for a completed tool message (`r17_stale_tool`), a
`running_subagents` row for a subagent that does not exist (`r17_gone_subagent`), and a `running` status on the
`architect_team_meta` row of a team whose snapshot is completed (its task gets resume id `r17-stale-team` so the
probe can find it). The tool message itself is a plain INSERT, which the triggers do not track."""
import sqlite3, sys
db = sqlite3.connect(sys.argv[1], isolation_level=None)
DONE = '{"type":"tool_activity","version":1,"id":"r17_stale_tool","name":"read_file","status":"completed","output":"done"}'
flag6 = db.execute("SELECT count(*) FROM sqlite_master WHERE type='trigger' AND sql LIKE '%json_valid(NEW.content,6)%'").fetchone()[0]
assert flag6 == 8, f"expected the 0.3.164 flag-6 triggers, found {flag6}"
legacy = db.execute("SELECT count(*) FROM sqlite_master WHERE name LIKE 'architect_team_status%'").fetchone()[0]
assert legacy >= 1, "expected v0.3.154's legacy team status objects"
sid = db.execute("SELECT id FROM sessions ORDER BY id LIMIT 1").fetchone()[0]
team = db.execute("SELECT m.session_id FROM architect_team_meta m JOIN architect_teams t ON t.session_id=m.session_id "
                  "WHERE m.status='completed' AND json_extract(t.content,'$.status')='completed' ORDER BY m.session_id LIMIT 1").fetchone()[0]
db.execute("BEGIN IMMEDIATE")
msg = db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?,'tool',?,1,'r17_stale_tool')", (sid, DONE)).lastrowid
assert db.execute("SELECT count(*) FROM running_tools WHERE message_id=?", (msg,)).fetchone()[0] == 0, "the triggers tracked a completed tool"
db.execute("INSERT INTO running_tools(message_id,session_id) VALUES(?,?)", (msg, sid))
db.execute("INSERT INTO running_subagents(session_id,id) VALUES(?,'r17_gone_subagent')", (sid,))
db.execute("UPDATE sessions SET resume_id='r17-stale-team' WHERE id=?", (team,))
db.execute("UPDATE architect_team_meta SET status='running' WHERE session_id=?", (team,))
db.execute("COMMIT")
for sql in ["SELECT count(*) FROM running_tools JOIN messages ON messages.id=message_id WHERE tool_id='r17_stale_tool'",
            "SELECT count(*) FROM running_subagents WHERE id='r17_gone_subagent'",
            "SELECT m.status, json_extract(t.content,'$.status') FROM architect_team_meta m JOIN architect_teams t ON t.session_id=m.session_id JOIN sessions s ON s.id=m.session_id WHERE s.resume_id='r17-stale-team'"]:
    print(sql, db.execute(sql).fetchall())
db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
db.close()
