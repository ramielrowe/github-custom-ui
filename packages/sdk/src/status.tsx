import type { Conclusion, DeploymentState, RunState } from "./api.generated.ts";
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
  <span className="status" data-status={conclusion ?? state}>
    {conclusion ? CONCLUSIONS[conclusion] : STATES[state]}
  </span>
));

const DEPLOYMENT_STATES: Record<DeploymentState, string> = {
  pending: "Pending",
  running: "Running",
  success: "Succeeded",
  failure: "Failed",
  inactive: "Replaced",
  unknown: "Unknown",
};

export const DeploymentStatus = replaceable("deployment-status", ({ state }) => (
  <span className="status" data-status={state}>
    {DEPLOYMENT_STATES[state]}
  </span>
));
