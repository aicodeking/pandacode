import { escape, icon } from './dom';
import { resetToolStats, toolStats, type ToolStat } from './tool-failure-stats';

/* Settings → Tools → Tool health: which tools and commands fail most, so the user knows what to fix next.
 * The numbers come from the stats module; this page is read-only except for the reset. */

const MAX_ROWS = 50;
const COLUMN_TYPE = 'font-size:var(--type-caption);font-weight:var(--weight-medium);line-height:var(--type-caption-leading)';

/** Rough age, one precision step: minutes, then hours, then days. */
function ago(at: number): string {
  const minutes = Math.max(1, Math.round((Date.now() - at) / 60000));
  return minutes < 60 ? `${minutes}m ago` : minutes < 1440 ? `${Math.round(minutes / 60)}h ago` : `${Math.round(minutes / 1440)}d ago`;
}

/** The failure rate as colored text: red past 25%, amber past 10%, quiet ink otherwise. */
function failCell(stat: ToolStat): string {
  if (!stat.runs) return '<td>—</td>';
  const percent = stat.failures / stat.runs * 100;
  const tone = percent > 25 ? 'var(--ds-danger)' : percent > 10 ? 'var(--ds-warn)' : '';
  const value = `${Math.round(percent)}%`;
  return `<td>${tone ? `<span style="color:${tone}">${value}</span>` : value}</td>`;
}

/** One table row: label and kind, the counts, the last error and when it last ran. */
function row(stat: ToolStat): string {
  const error = stat.lastError ?? '';
  return `<tr>
      <td><strong>${escape(stat.label)}</strong> <small style="color:var(--muted)">${escape(stat.kind)}</small></td>
      <td>${stat.runs}</td>
      <td>${stat.failures}</td>
      ${failCell(stat)}
      <td>${stat.blocked}</td>
      <td>${error ? escape(error) : '<span style="color:var(--muted)">—</span>'}</td>
      <td title="${new Date(stat.lastRunAt).toLocaleString()}">${escape(ago(stat.lastRunAt))}</td>
    </tr>`;
}

/** Settings → Tools → Tool health: a top-of-the-failures table with an only-failures filter and a reset. */
export function mountToolHealthPanel(host: HTMLElement): () => void {
  let onlyFailures = true;

  const draw = (): void => {
    const all = toolStats();
    const stats = (onlyFailures ? all.filter(stat => stat.failures > 0) : all).slice(0, MAX_ROWS);
    const table = stats.length ? `<div class="settings-group" style="overflow-x:auto"><table style="width:100%;border-collapse:collapse;font-size:var(--type-meta);line-height:var(--type-meta-leading)">
        <thead><tr style="text-align:left;border-bottom:1px solid var(--ds-border)">
          <th scope="col" style="${COLUMN_TYPE};padding:6px 10px 6px 0">Tool</th>
          <th scope="col" style="${COLUMN_TYPE};padding:6px 10px">Runs</th>
          <th scope="col" style="${COLUMN_TYPE};padding:6px 10px">Failures</th>
          <th scope="col" style="${COLUMN_TYPE};padding:6px 10px">Fail %</th>
          <th scope="col" style="${COLUMN_TYPE};padding:6px 10px">Blocked</th>
          <th scope="col" style="${COLUMN_TYPE};padding:6px 10px">Last error</th>
          <th scope="col" style="${COLUMN_TYPE};padding:6px 0">Last run</th>
        </tr></thead>
        <tbody>${stats.map(row).join('')}</tbody>
      </table>${all.length > MAX_ROWS ? `<small style="color:var(--muted)">Showing the ${MAX_ROWS} busiest of ${all.length} tools.</small>` : ''}</div>`
      : `<div class="settings-group"><p style="color:var(--muted)">${all.length ? 'No tool failures recorded.' : 'No tool runs recorded yet — stats build up as you use agents.'}</p></div>`;
    host.innerHTML = `<div class="settings-group">
        <div class="setting-row"><div><strong>Tool health</strong><small>Totals cover all recorded runs since the last reset. Daily history is retained for 30 days.</small></div>
          <button type="button" class="secondary-button" data-tool-health-reset>${icon('refresh')}Reset stats</button></div>
        <label class="tool-health-filter" style="display:flex;align-items:center;gap:8px;margin:4px 0 10px"><input type="checkbox" data-tool-health-only-failures ${onlyFailures ? 'checked' : ''}><span>Only failures</span></label>
      </div>
      ${table}`;
  };

  const onChange = (event: Event): void => {
    const input = event.target as HTMLInputElement;
    if (input.matches('[data-tool-health-only-failures]')) { onlyFailures = input.checked; draw(); }
  };

  const onClick = (event: MouseEvent): void => {
    if (event.target instanceof Element && event.target.closest('[data-tool-health-reset]')) {
      if (!window.confirm('Reset all tool-failure statistics? This cannot be undone.')) return;
      resetToolStats();
      draw();
    }
  };

  host.addEventListener('change', onChange);
  host.addEventListener('click', onClick);
  draw();
  return () => {
    host.removeEventListener('change', onChange);
    host.removeEventListener('click', onClick);
    host.replaceChildren();
  };
}
