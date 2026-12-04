// Pure helpers for warm-spare-bench.mjs: rounding and `ps` output parsers (RSS, CPU time,
// process trees, live-pid identity checks). No I/O; warm-spare-bench.mjs re-exports them.

/** argv[2] that turns warm-spare-bench.mjs into the stdio MCP server `--stdio-mcp` launches; also the marker that finds that child in `ps`. */
export const STDIO_SERVE_FLAG = '--serve-stdio-mcp';

/** Round to `digits` decimals (default 1); null for null or non-finite input. */
export const round = (x, digits = 1) => (x == null || !Number.isFinite(x) ? null : Math.round(x * 10 ** digits) / 10 ** digits);

/** Parse `ps -o rss=` (KiB) into MiB. */
export const rssKibToMib = text => { const kib = Number(String(text).trim()); return Number.isFinite(kib) && kib > 0 ? round(kib / 1024) : null; };

/**
 * Parse one `ps -o time=` value into CPU seconds: `MM:SS.cc` or `MM:SS` (macOS/BSD, minutes may
 * exceed 59), `HH:MM:SS[.cc]` and `D-HH:MM:SS[.cc]` (procps). Anything else (empty, negative,
 * seconds ≥ 60, minutes ≥ 60 beside hours, hours ≥ 24 beside days, a day prefix without hours,
 * non-strings) is null.
 */
export function parsePsCpuSeconds(text) {
  if (typeof text !== 'string') return null;
  const m = /^(?:(\d+)-)?(?:(\d+):)?(\d+):(\d{2})(?:\.(\d{1,6}))?$/.exec(text.trim());
  if (!m) return null;
  const [, days, hours, minutes, seconds, frac] = m;
  if (days !== undefined && hours === undefined) return null;
  if (Number(seconds) >= 60 || (hours !== undefined && Number(minutes) >= 60) || (days !== undefined && Number(hours) >= 24)) return null;
  const total = Number(days ?? 0) * 86_400 + Number(hours ?? 0) * 3_600 + Number(minutes) * 60 + Number(seconds) + (frac ? Number(`0.${frac}`) : 0);
  return Math.round(total * 1000) / 1000;
}

/** Parse `ps -o rss=,time= -p <pid>` (one line: KiB then CPU time) into { rss_mib, idle_cpu_s }; unreadable fields are null. */
export function parsePsRssTime(text) {
  const fields = String(text ?? '').trim().split(/\s+/);
  if (fields.length !== 2) return { rss_mib: null, idle_cpu_s: null };
  return { rss_mib: rssKibToMib(fields[0]), idle_cpu_s: parsePsCpuSeconds(fields[1]) };
}

/** Sum RSS (KiB→MiB) of `root` and its descendants from `ps -A -o pid=,ppid=,rss=` output. */
export function treeRssMib(psText, root) {
  const rows = psText.split('\n').map(l => l.trim().split(/\s+/).map(Number)).filter(r => r.length === 3 && r.every(Number.isFinite));
  const kids = new Map();
  for (const [pid, ppid] of rows) kids.set(ppid, [...(kids.get(ppid) ?? []), pid]);
  const rss = new Map(rows.map(([pid, , kib]) => [pid, kib]));
  let total = 0; const stack = [root]; const seen = new Set();
  while (stack.length) {
    const pid = stack.pop();
    if (seen.has(pid)) continue;
    seen.add(pid); total += rss.get(pid) ?? 0;
    stack.push(...(kids.get(pid) ?? []));
  }
  return total ? round(total / 1024) : null;
}

/** Rows of `ps -A -o pid=,ppid=,rss=,args=` as { pid, ppid, kib, args }; malformed lines dropped. */
export function parsePsArgs(psText) {
  return String(psText).split('\n').map(line => line.trim().match(/^(\d+)\s+(\d+)\s+(\d+)(?:\s+(.*))?$/)).filter(Boolean)
    .map(([, pid, ppid, kib, args]) => ({ pid: Number(pid), ppid: Number(ppid), kib: Number(kib), args: args ?? '' }));
}

/**
 * Split `root`'s process tree from `ps -A -o pid=,ppid=,rss=,args=` into Claude's own RSS, its
 * descendants, and the descendants whose command line contains `marker` (the stdio MCP server).
 * Null when `root` is not listed. `mcp_children` keeps each marked child's trimmed command line
 * only so `matchingLivePids` can verify its identity before a kill; it never reaches the results file.
 */
export function treeBreakdown(psText, root, marker = STDIO_SERVE_FLAG) {
  const rows = parsePsArgs(psText);
  const self = rows.find(r => r.pid === root);
  if (!self) return null;
  const kids = new Map();
  for (const r of rows) if (r.pid !== r.ppid) kids.set(r.ppid, [...(kids.get(r.ppid) ?? []), r]);
  const descendants = []; const stack = [...(kids.get(root) ?? [])]; const seen = new Set([root]);
  while (stack.length) {
    const r = stack.pop();
    if (seen.has(r.pid)) continue;
    seen.add(r.pid); descendants.push(r);
    stack.push(...(kids.get(r.pid) ?? []));
  }
  const marked = descendants.filter(r => r.args.split(/\s+/).includes(marker));
  const mib = kib => round(kib / 1024);
  const sum = list => list.reduce((total, r) => total + r.kib, 0);
  return {
    self_rss_mib: mib(self.kib),
    tree_rss_mib: mib(self.kib + sum(descendants)),
    child_count: descendants.length,
    mcp_child_count: marked.length,
    mcp_child_rss_mib: mib(sum(marked)),
    mcp_child_pids: marked.map(r => r.pid).sort((a, b) => a - b),
    mcp_children: marked.map(r => ({ pid: r.pid, args: r.args.trim() })).sort((a, b) => a.pid - b.pid),
  };
}

/**
 * Rows of `ps -A -o pid=,ppid=,rss=,args=` or `ps -A -o pid=,args=` as { pid, args } with trimmed args.
 * Each line is parsed on its own (4-column first, then 2-column), so one header, truncated or garbage
 * line is skipped without demoting every other row to the 2-column reading.
 */
function parsePidArgs(psText) {
  return String(psText).split('\n').map(line => line.trim()).filter(Boolean).map(line => {
    const m = line.match(/^(\d+)\s+\d+\s+\d+(?:\s+(.*))?$/) ?? line.match(/^(\d+)(?:\s+(.*))?$/);
    return m ? { pid: Number(m[1]), args: (m[2] ?? '').trim() } : null;
  }).filter(Boolean);
}

/**
 * The pids from `expected` ({ pid, args }) still listed in `psText` with the same trimmed command
 * line. The parent is deliberately not compared: an orphaned child is reparented (to 1 or a
 * subreaper) when Claude exits. A pid now running another command (reused) is excluded, so it is
 * never signalled; a null or unreadable `psText` yields [] (kill nothing rather than guess).
 */
export function matchingLivePids(psText, expected) {
  if (psText == null || !expected?.length) return [];
  const live = new Map(parsePidArgs(psText).map(r => [r.pid, r.args]));
  return expected.filter(c => live.has(c.pid) && live.get(c.pid) === String(c.args ?? '').trim()).map(c => c.pid);
}
