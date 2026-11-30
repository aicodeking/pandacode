import './jev-activity.css';
import { call, subscribe } from './bridge';
import { icon } from './dom';
import type { JevReport } from './jev';

type Recent = Pick<JevReport, 'id' | 'createdAt' | 'status' | 'verification'>;
const names: Record<JevReport['status'], string> = { starting: 'Starting browser', running: 'Testing', done: 'Agent finished', blocked: 'Blocked', failed: 'Run failed', cancelled: 'Test stopped', limit: 'Limit reached' };
const checks: Record<JevReport['verification'], string> = { passed: 'Checks passed', failed: 'Checks failed', not_checked: 'Not checked' };
const pick = (report: JevReport): Recent => ({ id: report.id, createdAt: report.createdAt, status: report.status, verification: report.verification });

/** A small live entry point shared by conversation and board detail views. */
export class JevActivity {
  private task = '';
  private revision = 0;
  private latest?: Recent;
  private recent: Recent[] = [];
  readonly host = document.createElement('div');
  constructor() {
    this.host.className = 'jev-activity'; this.host.hidden = true;
    this.host.innerHTML = `<button type="button" class="secondary-button" data-action="jev-tests" aria-label="Open Jev browser test reports">${icon('spark')}<span></span>${icon('chevron')}</button>`;
    void subscribe('jev-run', report => {
      if (report.sessionId !== this.task) return;
      this.revision++;
      this.accept(report);
    }).catch(() => { /* Optional browser status must never prevent app startup. */ });
  }
  setTask(task: string): void {
    if (task === this.task) return;
    this.task = task; this.latest = undefined; this.recent = []; this.host.hidden = true;
    const revision = ++this.revision;
    if (!task) return;
    void call<JevReport[]>('jev_list_runs', { sessionId: task }).then(reports => {
      if (revision !== this.revision || !reports.length) return;
      // Native answers newest first; keep a bounded history for the run count and tooltip.
      this.recent = reports.slice(0, 10).map(pick);
      this.accept(reports[0]);
    }).catch(() => { /* Test history must never block opening a conversation. */ });
  }
  private accept(report: JevReport): void {
    if (this.latest && report.createdAt < this.latest.createdAt) return;
    this.latest = pick(report);
    // Replace any earlier snapshot of this run so statuses never go stale.
    this.recent = [this.latest, ...this.recent.filter(run => run.id !== report.id)].slice(0, 10);
    const working = report.status === 'starting' || report.status === 'running';
    // An agent finishing its own work and an independent check passing are
    // different facts; the chip names both and never merges one into the other.
    const outcome = working ? 'Testing app…' : `${names[report.status]} · ${checks[report.verification]}`;
    const runs = this.recent.length > 1 ? ` · ${this.recent.length} runs` : '';
    this.host.querySelector('span')!.textContent = `Jev · ${outcome}${runs}`;
    this.host.querySelector('button')!.title = `Task ${this.task}\n${this.recent.slice(0, 3).map(run => `Run ${run.id} — ${names[run.status]} · ${checks[run.verification]}`).join('\n')}`;
    this.host.dataset.working = String(working); this.host.hidden = false;
  }
}
