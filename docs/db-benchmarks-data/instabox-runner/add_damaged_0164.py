"""add_damaged_0164.py <db>: in a database v0.3.164 has opened (its flag-6 tracker triggers in place), write two
damaged JSONB running tool rows: r11_damaged (untracked) and r11_damaged_tracked (with a running_tools row, as if a
tracked JSONB row had been damaged on disk afterwards).

A damaged JSONB value cannot pass v0.3.164's triggers: flag 6 accepts it as superficially valid JSONB and the
json_extract that follows raises `malformed JSON`, so the INSERT fails. On-disk damage bypasses triggers, so this
script drops the three running_tools triggers, writes the rows, and recreates the triggers from their exact stored
SQL, in one transaction. It asserts that the trigger text is byte-identical afterwards and that the plain INSERT
really fails first."""
import sqlite3, sys
db = sqlite3.connect(sys.argv[1], isolation_level=None)
RUN = '{"type":"tool_activity","version":1,"status":"running"}'
sid = db.execute("SELECT id FROM sessions ORDER BY id LIMIT 1").fetchone()[0]
corrupt = bytearray(db.execute("SELECT jsonb(?)", (RUN,)).fetchone()[0])
at = corrupt.find(b"running"); corrupt[at - 1] = 0xFF
corrupt = bytes(corrupt)
flag6 = db.execute("SELECT count(*) FROM sqlite_master WHERE type='trigger' AND sql LIKE '%json_valid(NEW.content,6)%'").fetchone()[0]
assert flag6 == 8, f"expected the 0.3.164 flag-6 triggers, found {flag6}"
try:
    db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?,'tool',?,1,'r11_probe')", (sid, corrupt))
    raise SystemExit("the damaged INSERT unexpectedly passed v0.3.164's triggers")
except sqlite3.OperationalError as error:
    print("plain INSERT under v0.3.164's triggers:", error)
names = ("running_tools_insert", "running_tools_update_stop", "running_tools_update_start")
before = db.execute(f"SELECT name, sql FROM sqlite_master WHERE type='trigger' ORDER BY rowid").fetchall()
saved = [(n, s) for n, s in before if n in names]
assert [n for n, _ in saved] == list(names), saved
db.execute("BEGIN IMMEDIATE")
for name, _ in saved:
    db.execute(f"DROP TRIGGER {name}")
db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?,'tool',?,1,'r11_damaged')", (sid, corrupt))
cur = db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?,'tool',?,1,'r11_damaged_tracked')", (sid, corrupt))
db.execute("INSERT INTO running_tools(message_id,session_id) VALUES(?,?)", (cur.lastrowid, sid))
for _, sql in saved:
    db.execute(sql)
db.execute("COMMIT")
after = db.execute("SELECT name, sql FROM sqlite_master WHERE type='trigger' ORDER BY name").fetchall()
assert sorted(before) == after, "trigger text changed"
for sql in ["SELECT tool_id, typeof(content), json_valid(content,4), json_valid(content,8), hex(content) FROM messages WHERE tool_id LIKE 'r11_%' ORDER BY id",
            "SELECT count(*) FROM running_tools JOIN messages ON messages.id=message_id WHERE tool_id LIKE 'r11_%'"]:
    print(sql, db.execute(sql).fetchall())
db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
db.close()
