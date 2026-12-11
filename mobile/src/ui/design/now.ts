// The current time for relative labels ("5 min ago"), re-read on a timer so they don't go stale on a screen left open.
import { useEffect, useState } from 'react';

/** How often relative times move on: they read in minutes, so once a minute is enough. */
export const NOW_TICK_MS = 60_000;

/** `Date.now()`, refreshed every `tick` ms while the caller is mounted; the timer is cleared on unmount. */
export function useNow(tick = NOW_TICK_MS): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), tick);
    return () => clearInterval(timer);
  }, [tick]);
  return now;
}
