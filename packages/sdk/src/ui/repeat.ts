import { useEffect, useEffectEvent, useState } from "react";

/**
 * Calls `action` again and again while `active` is true and the person can see the page. Only for what GitHub
 * does not report, such as the steps of a running job.
 */
export function useRepeat(active: boolean, milliseconds: number, action: () => void): void {
  const act = useEffectEvent(() => {
    if (document.visibilityState === "visible") action();
  });
  useEffect(() => {
    if (!active) return;
    const timer = setInterval(act, milliseconds);
    return () => clearInterval(timer);
  }, [active, milliseconds]);
}

/** The time, which moves on while `active` is true. */
export function useNow(active: boolean, milliseconds: number): number {
  const [now, setNow] = useState(Date.now);
  useRepeat(active, milliseconds, () => setNow(Date.now()));
  return now;
}
