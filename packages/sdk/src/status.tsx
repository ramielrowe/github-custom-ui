import type { ReactNode } from "react";
import type { Conclusion, DeploymentState, RunState } from "./api.generated.ts";
import { replaceable } from "./extend.tsx";
import { classNames } from "./ui/class-names.ts";

export interface StatusProps {
  /** What the color says. `neutral` is gray. */
  tone?: "neutral" | "success" | "danger" | "attention";
  /** Whether something is going on right now. */
  active?: boolean;
  children: ReactNode;
}

type Tone = NonNullable<StatusProps["tone"]>;

const TONES: Record<Tone, string> = {
  neutral: "text-muted",
  success: "text-success",
  danger: "text-danger",
  attention: "text-attention",
};

/** A state in one or two words, with a dot in its color. */
export const Status = replaceable("ui.status", ({ tone = "neutral", active = false, children }) => (
  <span
    className={classNames(
      "inline-flex items-baseline gap-1.5 whitespace-nowrap font-normal",
      "before:size-2.5 before:rounded-full before:bg-current",
      active && "motion-safe:before:animate-pulse",
      TONES[tone],
    )}
  >
    {children}
  </span>
));

const RUN_TONES: { [State in RunState | Conclusion]?: Tone } = {
  running: "attention",
  waiting: "attention",
  action_required: "attention",
  success: "success",
  failure: "danger",
  timed_out: "danger",
  startup_failure: "danger",
};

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
  <Status tone={RUN_TONES[conclusion ?? state] ?? "neutral"} active={!conclusion && state === "running"}>
    {conclusion ? CONCLUSIONS[conclusion] : STATES[state]}
  </Status>
));

const DEPLOYMENT_STATES: Record<DeploymentState, string> = {
  pending: "Pending",
  running: "Running",
  success: "Succeeded",
  failure: "Failed",
  inactive: "Replaced",
  unknown: "Unknown",
};

const DEPLOYMENT_TONES: { [State in DeploymentState]?: Tone } = {
  running: "attention",
  success: "success",
  failure: "danger",
};

export const DeploymentStatus = replaceable("deployment-status", ({ state }) => (
  <Status tone={DEPLOYMENT_TONES[state] ?? "neutral"} active={state === "running"}>
    {DEPLOYMENT_STATES[state]}
  </Status>
));
