import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { problemOf, send } from "../../api";
import type { Report } from "../../report";
import type { Review, Timeline } from "./contract";
import type { Seen } from "./model";

/** What the page holds about one environment on a server, from the looks a person asked for. */
export interface Observation {
  /** The report of the services; null inside when the server holds no deployment. */
  status: (Seen & { value: Report | null }) | null;
  statusProblem: string | null;
  timeline: (Seen & { value: Timeline }) | null;
  timelineProblem: string | null;
  looking: boolean;
  /** The review that was read last, and when. */
  review: { value: Review; at: number } | null;
}

const NOTHING: Observation = {
  status: null,
  statusProblem: null,
  timeline: null,
  timelineProblem: null,
  looking: false,
  review: null,
};

export interface Observations {
  of: (environment: string) => Observation;
  /** Asks the server how its services are and what happened there. Nothing else asks it. */
  look: (environment: string, deployment: string) => Promise<void>;
  keepReview: (environment: string, review: Review | null) => void;
}

const seconds = () => Date.now() / 1000;

/**
 * What was seen on the servers of the workspace, kept while the panel is open: in memory only, so nothing
 * about a server stays in the browser. The server is asked only when a person presses a button.
 */
export function useObservations(): Observations {
  const [all, setAll] = useState<Record<string, Observation>>({});
  const change = useCallback((environment: string, part: Partial<Observation>) => {
    setAll((was) => ({ ...was, [environment]: { ...(was[environment] ?? NOTHING), ...part } }));
  }, []);
  const look = useCallback(
    async (environment: string, deployment: string) => {
      change(environment, { looking: true });
      const [status, timeline] = await Promise.allSettled([
        send<Report | null>("workspace/status", "POST", { environment }),
        send<Timeline>("workspace/timeline", "POST", { environment }),
      ]);
      const at = seconds();
      const part: Partial<Observation> = { looking: false };
      if (status.status === "fulfilled") {
        part.status = { value: status.value, at, deployment, absent: status.value === null };
        part.statusProblem = null;
      } else part.statusProblem = problemOf(status.reason);
      if (timeline.status === "fulfilled") {
        part.timeline = { value: timeline.value, at, deployment, absent: false };
        part.timelineProblem = null;
      } else part.timelineProblem = problemOf(timeline.reason);
      change(environment, part);
    },
    [change],
  );
  const keepReview = useCallback(
    (environment: string, review: Review | null) =>
      change(environment, { review: review && { value: review, at: seconds() } }),
    [change],
  );
  return useMemo(
    () => ({ of: (environment) => all[environment] ?? NOTHING, look, keepReview }),
    [all, look, keepReview],
  );
}

/** Whether the screen is at most this wide now. */
export function useNarrow(width: number): boolean {
  const query = `(max-width: ${width}px)`;
  return useSyncExternalStore(
    (changed) => {
      const media = window.matchMedia?.(query);
      media?.addEventListener("change", changed);
      return () => media?.removeEventListener("change", changed);
    },
    () => window.matchMedia?.(query).matches ?? false,
  );
}

/** The time now in seconds, read again every `every` milliseconds, for an age that counts. */
export function useNow(every = 20_000): number {
  const [now, setNow] = useState(seconds);
  useEffect(() => {
    const timer = setInterval(() => setNow(seconds()), every);
    return () => clearInterval(timer);
  }, [every]);
  return now;
}
