import { reducedMotion, releaseOnEnd } from './motion';
import { transcriptRoom, transcriptTailSpacer } from './toast-clearance';

export interface TailEaseHost {
  scroller: HTMLElement;
  sessionId: () => string;
  tailSession: () => string;
  setTailRoom: (px: number) => void;
  followTranscript: () => void;
}

interface TailEaseState {
  animation: Animation;
  token: number;
  sessionId: string;
  fromPx: number;
  toPx: number;
  to: number;
  timing: EffectTiming;
  done: () => void;
  follow: boolean;
}

export function createTailEase(host: TailEaseHost) {
  let tailEase: TailEaseState | undefined;
  let tailEaseToken = 0;
  let bridging = false, follows = false;

  /** Drops a room animation in flight (one the run's end or a later change overtook): the room stands at its set height. */
  function stopTailEase(): void {
    tailEaseToken++;
    const ease = tailEase;
    tailEase = undefined; bridging = false; follows = false;
    ease?.animation.cancel();
  }

  function startTailEase(fromPx: number, to: number, clearance: number, timing: EffectTiming, done: () => void, follow: boolean, sessionId: string): void {
    const spacer = transcriptTailSpacer(host.scroller);
    const duration = Number(timing.duration);
    const toPx = to + clearance;
    if (reducedMotion() || !(duration > 0) || typeof spacer.animate !== 'function' || Math.abs(toPx - fromPx) < 0.5) {
      stopTailEase();
      if (host.tailSession() === host.sessionId() && sessionId === host.sessionId()) host.setTailRoom(to);
      host.followTranscript(); done();
      return;
    }
    stopTailEase();
    const token = ++tailEaseToken;
    bridging = true; follows = follow;
    const animation = releaseOnEnd(spacer.animate([{ height: `${fromPx}px` }, { height: `${toPx}px` }], { duration, easing: timing.easing }));
    tailEase = { animation, token, sessionId, fromPx, toPx, to, timing: { duration, easing: timing.easing }, done, follow };
    animation.onfinish = animation.oncancel = () => {
      if (tailEase?.token !== token) return;
      tailEase = undefined; bridging = false; follows = false;
      if (host.tailSession() === host.sessionId() && sessionId === host.sessionId()) host.setTailRoom(to);
      host.followTranscript(); done();
    };
  }

  /** Eases the blank room from `from` to `to` (already set as the room) on `timing`, holding the follow meanwhile. */
  function growTailRoom(from: number, to: number, timing: EffectTiming, done = () => {}, follow = false): void {
    const clearance = transcriptRoom(host.scroller, 'toast') + transcriptRoom(host.scroller, 'notice');
    startTailEase(from + clearance, to, clearance, timing, done, follow, host.sessionId());
  }

  /** Retargets an active tail ease when toast or notice clearance changes mid-flight; reduced motion applies immediately. */
  function retargetTailEase(clearance: number): void {
    const active = tailEase;
    if (!active) return;
    const currentSession = host.sessionId();
    if (active.sessionId !== currentSession || host.tailSession() !== currentSession) { stopTailEase(); return; }
    const computed = active.animation.effect?.getComputedTiming();
    const duration = typeof computed?.activeDuration === 'number' ? computed.activeDuration : Number(active.timing.duration) || 0;
    const elapsed = typeof computed?.localTime === 'number' ? computed.localTime : typeof active.animation.currentTime === 'number' ? active.animation.currentTime : 0;
    const remaining = Math.max(0, duration - elapsed);
    // Effect progress already includes easing. Keep the in-flight height without laying out the spacer.
    const progress = computed?.progress ?? (remaining > 0 ? 0 : 1);
    const current = active.fromPx + (active.toPx - active.fromPx) * progress;
    startTailEase(current, active.to, clearance, { duration: remaining, easing: active.timing.easing }, active.done, active.follow, active.sessionId);
  }

  return {
    isActive: (): boolean => Boolean(tailEase),
    isBridging: (): boolean => bridging,
    follows: (): boolean => follows,
    stopTailEase,
    startTailEase,
    growTailRoom,
    retargetTailEase,
  };
}
