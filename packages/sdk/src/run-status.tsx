import type { Conclusion, RunState } from "./api.generated.ts";
import { replaceable } from "./extend.tsx";

const STATES: Record<RunState, string> = {
  queued: "Queued",
  waiting: "Waiting",
  running: "Running",
  completed: "Completed",
  unknown: "Unknown",
};

const CONCLUSIONS: Record<Conclusion, string> = {
  success: "Succeeded",
  failure: "Failed",
  cancelled: "Cancelled",
  skipped: "Skipped",
  timed_out: "Timed out",
  neutral: "Neutral",
  stale: "Stale",
  action_required: "Action required",
  startup_failure: "Failed to start",
  unknown: "Unknown",
};

/** The state of a run, a job or a step. */
export const RunStatus = replaceable("run-status", ({ state, conclusion }) => (
  <span className="run-status" data-status={conclusion ?? state}>
    {conclusion ? CONCLUSIONS[conclusion] : STATES[state]}
  </span>
));
