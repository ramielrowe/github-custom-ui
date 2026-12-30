export const CHECKS = {
  identity: "The run shows the approver as the person who started it",
  approved: "An approved run deploys the approved commit",
  direct: "A run started without approval is stopped",
  rerun: "A re-run of an approved run is stopped",
  selfApproval: "Approving your own request is refused by default",
  branchSecret: "Another branch cannot use the environment (public repo only)",
  webhooks: "Webhooks arrive for each stage of a run",
  replay: "Missed webhooks can be replayed",
  logsRunning: "Log endpoint while the job is running",
  logsFinished: "Log endpoint after the job has finished",
} as const;

export type CheckId = keyof typeof CHECKS;
export type Outcome = "pass" | "fail" | "info";
export interface Result {
  outcome: Outcome;
  detail: string;
}

export class Results {
  readonly #items = new Map<string, Result>();

  set(scope: string, check: CheckId, outcome: Outcome, detail: string): void {
    // One failure must stay visible, and an unclear run must not hide a clear one.
    const previous = this.#items.get(`${scope} ${check}`)?.outcome;
    if (previous === "fail" || (previous === "pass" && outcome === "info")) return;
    this.#items.set(`${scope} ${check}`, { outcome, detail });
  }

  get(scope: string, check: CheckId): Result | undefined {
    return this.#items.get(`${scope} ${check}`);
  }

  toJSON(): Record<string, Result> {
    return Object.fromEntries(this.#items);
  }
}
