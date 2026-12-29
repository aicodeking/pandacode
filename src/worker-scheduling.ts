import type { TeamWorker } from './architect-types';

/** Only the native scheduler reads memory, so this reason is taken from the saved worker (src-tauri/src/architect/memory_gate.rs `WAITING`). */
const WAITING_FOR_MEMORY = 'Waiting for memory';

/** The same eligibility rule drives preview launches and queued-worker explanations. */
export function workerQueueReason(worker: TeamWorker & { queueReason?: string | null }, workers: TeamWorker[], maxParallel: number): string | undefined {
  if (worker.status !== 'queued') return;
  if (worker.dependsOn.some(id => !workers.some(other => other.id === id && other.status === 'completed'))) return 'Waiting for a dependency';
  const active = workers.filter(other => other.status === 'running' || other.status === 'waiting');
  if (maxParallel > 0 && active.length >= maxParallel) return 'Waiting for an available worker slot';
  const memory = worker.queueReason === WAITING_FOR_MEMORY ? WAITING_FOR_MEMORY : undefined;
  if (worker.readOnly) return memory;
  // A parked parent keeps its files; a parent and its own sub-worker never block each other.
  const holders = workers.filter(other => other.id !== worker.id && (other.status === 'running' || other.status === 'waiting' || other.status === 'parked')
    && other.id !== worker.parentWorker && other.parentWorker !== worker.id);
  const blocker = holders.find(other => !other.readOnly && (
    !worker.files.length || !other.files.length || worker.files.some(file => other.files.some(scope => {
      const path = file.replace(/\/+$/, '').toLowerCase(), root = scope.replace(/\/+$/, '').toLowerCase();
      return path === root || path.startsWith(`${root}/`) || root.startsWith(`${path}/`);
    }))
  ));
  return blocker ? `Waiting for ${blocker.name} to finish editing shared files` : memory;
}
