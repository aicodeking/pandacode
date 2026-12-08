import type { OpenThreadPayload } from './thread-page-cache';

/* The startup thread snapshot (bootstrap_state's activeThread) waits for boot to open it, behind the queue, crash-recovery
 * and first-frame work. An agent event or a mirror refresh ('mirror-messages', a remote host's newer history) for that
 * thread landing in the gap is in no snapshot, so the event drops the snapshot and the thread opens with its own read
 * instead. */
export interface BootSnapshotDeps {
  /** Hands the page cache the snapshot (undefined drops it). */
  set(thread: OpenThreadPayload | undefined): void;
}

export function createBootSnapshot(deps: BootSnapshotDeps) {
  let heldId: string | undefined;
  let changedDuringRead: Set<string> | undefined;
  return {
    /** Starts tracking before the database read through the IPC response. */
    startRead(): void { changedDuringRead = new Set(); },
    /** The snapshot boot read (undefined: none). */
    hold(thread: OpenThreadPayload | undefined): void {
      if (thread && changedDuringRead?.has(thread.task.id)) thread = undefined;
      changedDuringRead = undefined;
      heldId = thread?.task.id;
      deps.set(thread);
    },
    /** The snapshot went to its thread's open: later events are that thread's own business. */
    taken(): void { heldId = undefined; },
    /** An agent event or mirror refresh arrived for `sessionId`; true when it dropped the held snapshot. */
    event(sessionId: string): boolean {
      changedDuringRead?.add(sessionId);
      if (heldId === undefined || heldId !== sessionId) return false;
      heldId = undefined; deps.set(undefined);
      return true;
    },
  };
}
