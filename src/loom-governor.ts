// Host-driven: all callbacks for a display frame share one budget.
type Clock = () => number;
type Frontier = string | number | bigint;
interface Version { world: string; frontier: Frontier }

export interface LoomJob extends Version {
  id: string;
  kind: 'input' | 'approval' | 'visible-stream' | 'prefetch-thread' | 'prefetch-diff' | 'sky-gpu' | 'background';
  priority: number; // higher first within the same tier
  deadlineMs: number; // absolute time on the injected clock
  attentionProbability: number;
  estimatedMs: number;
  cancellable: boolean;
  /** One synchronous slice. Enqueue continuations for a later paint. */
  run(): void;
}

const tier: Record<LoomJob['kind'], number> = {
  input: 0, approval: 1, 'visible-stream': 2,
  'prefetch-thread': 3, 'prefetch-diff': 3, 'sky-gpu': 3, background: 3,
};
function order(a: LoomJob, b: LoomJob) {
  return tier[a.kind] - tier[b.kind] || b.priority - a.priority
    || a.deadlineMs - b.deadlineMs || b.attentionProbability - a.attentionProbability;
}
function shedOnInput(job: LoomJob) {
  return job.cancellable && (job.kind === 'sky-gpu' || job.kind === 'prefetch-thread' || job.kind === 'prefetch-diff');
}

export class LoomGovernor {
  private readonly now: Clock;
  private readonly jobs = new Map<string, LoomJob>();
  private readonly frontiers = new Map<string, Frontier>();
  private inputUntil = -Infinity;
  private slowSamples = 0;
  private sampled = false;
  private lastFrameTimestampMs = -Infinity;
  private spentMs = 0;

  constructor(now: Clock = () => performance.now()) { this.now = now; }

  // Start conservatively. A fast frame immediately shrinks the budget, while
  // an isolated missed vsync on a fast display must not double it.
  recordFrameDelta(ms: number) {
    if (!Number.isFinite(ms) || ms <= 0 || ms > 25) return;
    this.slowSamples = ms < 12.5 ? 0 : this.sampled ? Math.min(3, this.slowSamples + 1) : 3;
    this.sampled = true;
  }
  get budgetMs() { return this.slowSamples === 3 ? 5 : 2.5; }
  get size() { return this.jobs.size; }
  has(id: string) { return this.jobs.has(id); }

  markInputActivity(now = this.now()) {
    this.inputUntil = Math.max(this.inputUntil, now + 150);
    for (const [id, job] of this.jobs) if (shedOnInput(job)) this.jobs.delete(id);
  }

  /** Only the host advances a world. Late arrivals cannot roll it back. */
  setFrontier(world: string, frontier: Frontier) {
    if (this.frontiers.get(world) === frontier) return;
    this.frontiers.set(world, frontier);
    for (const [id, job] of this.jobs) {
      if (job.world === world && job.frontier !== frontier) this.jobs.delete(id);
    }
  }

  /** IDs coalesce queued work across frames. */
  enqueue(job: LoomJob): boolean {
    if (!Number.isFinite(job.estimatedMs) || job.estimatedMs < 0) throw new RangeError('Invalid job estimate');
    const frontier = this.frontiers.get(job.world);
    if (frontier !== undefined && frontier !== job.frontier) return false;
    if (shedOnInput(job) && this.now() < this.inputUntil) return false;
    this.jobs.set(job.id, job);
    return true;
  }

  runFrame(frameTimestampMs?: number): string[] {
    if (frameTimestampMs === undefined || frameTimestampMs > this.lastFrameTimestampMs) {
      this.lastFrameTimestampMs = frameTimestampMs ?? -Infinity;
      this.spentMs = 0;
    }
    const start = this.now(), budget = this.budgetMs;
    const ran: string[] = [];
    const previous = this.spentMs;
    for (const job of [...this.jobs.values()].sort(order)) {
      // An earlier callback may have replaced, invalidated or shed this job.
      if (this.jobs.get(job.id) !== job) continue;
      const before = this.now();
      if (tier[job.kind] >= 2) {
        const remaining = budget - Math.max(this.spentMs, previous + (before - start));
        if (job.cancellable && before + job.estimatedMs > job.deadlineMs) {
          this.jobs.delete(job.id);
          continue;
        }
        if (remaining <= 0 || job.estimatedMs > remaining) continue;
      }
      this.jobs.delete(job.id);
      this.spentMs += job.estimatedMs;
      job.run();
      this.spentMs += Math.max(0, this.now() - before - job.estimatedMs);
      ran.push(job.id);
    }
    return ran;
  }
}

/** One input budget for the window, including tile skies. A new visit gets a new
 * frontier even on A → B → A, so late imports can't warm the wrong thread. */
export const defaultLoomGovernor = new LoomGovernor();
/** Timer callbacks share the document's current display timestamp with rAF. */
export function displayTimestamp(): number | undefined {
  const time = document.timeline?.currentTime;
  return typeof time === 'number' ? time : undefined;
}
export let loomThread = { world: 'active-thread', frontier: 0 };
let activeThread: string | null = null;
export function setLoomThread(id: string | null): boolean {
  if (id === activeThread) return false;
  activeThread = id;
  loomThread = { world: loomThread.world, frontier: loomThread.frontier + 1 };
  defaultLoomGovernor.setFrontier(loomThread.world, loomThread.frontier);
  return true;
}

/** Budget the viewer import and worker startup separately, on the same thread visit. */
export function scheduleDiffPrefetch(isWarm: () => boolean, load: () => Promise<() => void>): void {
  const governor = defaultLoomGovernor, visit = loomThread;
  function drain(now?: number) {
    if (visit !== loomThread || !governor.has('diff-viewer')) return;
    governor.runFrame(now);
    if (governor.has('diff-viewer')) requestAnimationFrame(drain);
  }
  function queue(run: () => void): boolean {
    if (isWarm() || visit !== loomThread) return false;
    return governor.enqueue({
      ...visit, id: 'diff-viewer', kind: 'prefetch-diff', priority: 1, attentionProbability: .8,
      deadlineMs: performance.now() + 100, estimatedMs: 1, cancellable: true,
      run: () => { if (!isWarm()) run(); },
    });
  }
  async function warmViewer(): Promise<void> {
    const start = await load();
    const queued = queue(start);
    // Give worker startup a separate frame even on a cached import. The sky
    // may already have drained this slice, or input may have shed it.
    if (queued) requestAnimationFrame(drain);
  }
  if (queue(() => void warmViewer().catch(() => {}))) drain(displayTimestamp());
}

export interface WarmThread<T> extends Version {
  threadId: string;
  snapshot: T;
  costMs: number;
}

/** One speculative slot. Keep history bounded even as threads come and go. */
export class ThreadPredictor<T = unknown> {
  private readonly now: Clock;
  private hover?: { threadId: string; since: number };
  private navigation?: { direction: -1 | 1; until: number };
  private readonly history: { from: string; to: string }[] = [];
  private readonly transitions = new Map<string, Map<string, number>>();
  private warm?: WarmThread<T>;
  private readonly outcomes: { costMs: number; useful: boolean }[] = [];
  private pausedUntil = -Infinity;

  constructor(now: Clock = () => performance.now()) { this.now = now; }

  pointerOver(threadId?: string) {
    if (threadId !== this.hover?.threadId) this.hover = threadId ? { threadId, since: this.now() } : undefined;
  }

  keyboardNavigation(direction: -1 | 1) {
    this.navigation = { direction, until: this.now() + 500 };
  }

  recordTransition(from: string, to: string) {
    if (from === to) return;
    let row = this.transitions.get(from);
    if (!row) this.transitions.set(from, row = new Map());
    row.set(to, (row.get(to) ?? 0) + 1);
    this.history.push({ from, to });
    if (this.history.length > 32) {
      const old = this.history.shift()!;
      const counts = this.transitions.get(old.from)!;
      const count = counts.get(old.to)! - 1;
      if (count) counts.set(old.to, count);
      else counts.delete(old.to);
      if (!counts.size) this.transitions.delete(old.from);
    }
    if (this.warm && this.warm.threadId !== to) this.discard();
  }

  get speculationEnabled() { return this.now() >= this.pausedUntil; }

  /** Dwell beats a recent arrow key, which beats historical frequency. */
  predict(current: string, orderedThreads: readonly string[]): string | undefined {
    const now = this.now();
    if (now < this.pausedUntil) return;
    if (this.hover && now - this.hover.since >= 80 && this.hover.threadId !== current
      && orderedThreads.includes(this.hover.threadId)) return this.hover.threadId;
    if (this.navigation && now < this.navigation.until) {
      const index = orderedThreads.indexOf(current);
      const next = index >= 0 && orderedThreads[index + this.navigation.direction];
      if (next) return next;
    }
    const counts = this.transitions.get(current);
    if (!counts) return;
    let best: string | undefined, highest = 0;
    for (const threadId of orderedThreads) {
      const count = counts.get(threadId) ?? 0;
      if (count > highest) { highest = count; best = threadId; }
    }
    return best;
  }

  storeWarm(entry: WarmThread<T>): boolean {
    if (!Number.isFinite(entry.costMs) || entry.costMs < 0) throw new RangeError('Invalid hydration cost');
    this.discard();
    if (!this.speculationEnabled) return false;
    this.warm = { ...entry };
    return true;
  }

  /** Consume once. A miss, stale version or eviction counts as wasted work. */
  promote(threadId: string, world: string, frontier: Frontier): T | undefined {
    const entry = this.warm;
    if (!entry) return;
    const valid = entry.threadId === threadId && entry.world === world && entry.frontier === frontier;
    this.finish(entry, valid);
    if (valid) return entry.snapshot;
  }

  discard() {
    if (this.warm) this.finish(this.warm, false);
  }

  // After four samples, pause for 10 s if more than half the last eight
  // hydrations' total compute time was wasted. Resume with a clean window.
  private finish(entry: WarmThread<T>, useful: boolean) {
    this.warm = undefined;
    this.outcomes.push({ costMs: entry.costMs, useful });
    if (this.outcomes.length > 8) this.outcomes.shift();
    if (this.outcomes.length < 4) return;
    let total = 0, wasted = 0;
    for (const sample of this.outcomes) {
      total += sample.costMs;
      if (!sample.useful) wasted += sample.costMs;
    }
    if (wasted > total / 2) {
      this.pausedUntil = this.now() + 10_000;
      this.outcomes.length = 0;
    }
  }
}
