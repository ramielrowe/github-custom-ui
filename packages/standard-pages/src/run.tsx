import {
  type Artifact,
  defineFilters,
  type Job,
  type PageProps,
  params as param,
  type Run,
  RunStatus,
  Slot,
  useArtifacts,
  useCancelRun,
  useFilters,
  useJobs,
  useRerun,
  useRun,
} from "@github-custom-ui/sdk";
import { type ReactNode, useState } from "react";
import { useAll, useCanWrite, useRepeat } from "./hooks.ts";
import { JobDetails } from "./job.tsx";
import { Ago, By, Commit, Confirm, Items, Load, Problem } from "./parts.tsx";
import { RepoPage } from "./repo.tsx";
import { RunTime } from "./runs.tsx";

const filters = defineFilters({ attempt: param.number(), job: param.number() });

type RerunOf = { jobs: "all" | "failed" } | { jobs: "one"; jobId: number };

/** Whether GitHub counts a job as failed when it re-runs the failed ones. */
const hasFailed = ({ conclusion }: Job) =>
  conclusion !== null && ["failure", "cancelled", "timed_out"].includes(conclusion);

export function RunDetails({ params }: PageProps<"/repos/$owner/$name/runs/$runId">) {
  const repo = { owner: params.owner, name: params.name };
  const runId = Number(params.runId);
  const [{ attempt }] = useFilters(filters);
  const latest = useRun(repo, runId);
  const run = useRun(repo, runId, { attempt });
  return (
    <RepoPage repo={repo}>
      {attempt !== undefined && <Problem error={latest.error} retry={latest.refetch} />}
      <Load from={run}>
        {(run) => (
          // What was asked for one run says nothing about another.
          <RunView key={run.id} run={run} latest={latest.data} refetch={latest.refetch} />
        )}
      </Load>
    </RepoPage>
  );
}

interface RunViewProps {
  /** The attempt to show. */
  run: Run;
  /** The latest attempt, once it is known. */
  latest: Run | undefined;
  refetch: () => void;
}

function RunView({ run, latest, refetch }: RunViewProps) {
  const [{ job }, change] = useFilters(filters);
  // With the number, so that the jobs always belong to the attempt that the page shows.
  const jobs = useAll(useJobs(run.repo, run.id, { attempt: run.attempt }));
  const { canWrite, error } = useCanWrite(run.repo);
  // GitHub does not report when a step starts or ends.
  useRepeat(jobs.data?.some(({ state }) => state === "running") ?? false, 10_000, jobs.refetch);
  const rerun = useRerun();
  // GitHub accepts a re-run a moment before it shows the new attempt.
  const [askedAfter, setAskedAfter] = useState<number>();
  const isStarting = askedAfter !== undefined && askedAfter === latest?.attempt;
  useRepeat(isStarting, 3000, refetch);

  const again = async (which: RerunOf) => {
    if (!(await rerun.run({ repo: run.repo, runId: run.id, ...which })).ok) return;
    setAskedAfter(run.attempt);
    change({ attempt: undefined, job: undefined });
  };
  const isLatest = run.attempt === latest?.attempt;
  const canRerun = canWrite && isLatest && run.state === "completed" && !isStarting && !rerun.isSwitchedOff;
  const rerunButton = (action: string, question: string, which: RerunOf) =>
    canRerun && (
      <Confirm
        action={action}
        question={question}
        disabled={rerun.isRunning}
        onConfirm={() => again(which)}
      />
    );
  return (
    <>
      <div className="std-heading">
        <h1>{run.title}</h1>
        <RunStatus state={run.state} conclusion={run.conclusion} />
      </div>
      <Facts run={run} />
      <div className="std-actions">
        {latest && latest.attempt > 1 && (
          <label>
            Attempt{" "}
            <select
              value={run.attempt}
              onChange={({ target }) => {
                const attempt = Number(target.value);
                change({ attempt: attempt === latest.attempt ? undefined : attempt, job: undefined });
              }}
            >
              {Array.from({ length: latest.attempt }, (_, index) => (
                // biome-ignore lint/suspicious/noArrayIndexKey: the index is the attempt
                <option key={index}>{index + 1}</option>
              ))}
            </select>
          </label>
        )}
        {jobs.data?.some(hasFailed) &&
          rerunButton("Re-run failed jobs", "Run the failed jobs again?", { jobs: "failed" })}
        {rerunButton("Re-run all jobs", "Run all jobs again?", { jobs: "all" })}
        {canWrite && isLatest && run.state !== "completed" && <Cancel key={run.attempt} run={run} />}
        {isStarting && <span role="status">The next attempt is starting…</span>}
        <Slot name="run.actions" props={{ run }} />
        <a href={run.url}>View on GitHub</a>
      </div>
      <Problem error={error} />
      <Problem error={rerun.error} />
      <Items
        from={jobs}
        empty={run.state === "completed" ? "This run has no jobs." : "The jobs are not there yet."}
      >
        {(items) => (
          <Jobs
            key={run.attempt}
            jobs={items}
            isComplete={!jobs.hasMore || jobs.error !== null}
            selected={job}
            onSelect={(job) => change({ job })}
          >
            {({ id }) =>
              rerunButton("Re-run this job", "Run this job and the ones that need it again?", {
                jobs: "one",
                jobId: id,
              })
            }
          </Jobs>
        )}
      </Items>
      <Artifacts run={run} />
      <Slot name="run.main" props={{ run }} />
    </>
  );
}

function Facts({ run }: { run: Run }) {
  const again = run.attempt > 1;
  return (
    <p className="std-facts">
      <span>
        {run.workflowName} #{run.number}
      </span>
      <span>
        {run.branch} <Commit repo={run.repo} sha={run.sha} />
      </span>
      <span>Event: {run.event}</span>
      <span>
        {again ? `Attempt ${run.attempt} by ` : "Started by "}
        <By person={again ? run.attemptStartedBy : run.startedBy} />{" "}
        <Ago at={run.startedAt ?? run.createdAt} />
      </span>
      <RunTime run={run} />
    </p>
  );
}

function Cancel({ run: { repo, id } }: { run: Run }) {
  const cancel = useCancelRun();
  const [asked, setAsked] = useState(false);
  if (cancel.isSwitchedOff) return null;
  const stop = async () => {
    if ((await cancel.run({ repo, runId: id, force: asked })).ok) setAsked(true);
  };
  return (
    <>
      {asked && <span role="status">The run was asked to stop.</span>}
      <Confirm
        key={String(asked)}
        action={asked ? "Force cancel" : "Cancel run"}
        question={asked ? "Stop it at once, without cleaning up?" : "Stop this run?"}
        disabled={cancel.isRunning}
        onConfirm={stop}
      />
      <Problem error={cancel.error} />
    </>
  );
}

const mostInteresting = (jobs: Job[]): Job | undefined =>
  jobs.find(({ conclusion }) => conclusion === "failure") ??
  jobs.find(hasFailed) ??
  jobs.find(({ state }) => state === "running") ??
  jobs[0];

interface JobsProps {
  jobs: Job[];
  /** False while the rest of the list is still on its way. */
  isComplete: boolean;
  selected: number | undefined;
  onSelect: (jobId: number) => void;
  /** Buttons for the job that is shown. */
  children: (job: Job) => ReactNode;
}

/** The list of jobs, beside the details of one of them. */
function Jobs({ jobs, isComplete, selected, onSelect, children }: JobsProps) {
  // Until the person picks one, it is the one that they most likely want to see. Once the list is complete, it
  // stays the same one when the jobs move on, so that nothing changes under the eyes of the reader.
  const [settled, setSettled] = useState<number>();
  const byId = (wanted: number | undefined) => jobs.find(({ id }) => id === wanted);
  const first = byId(settled) ?? mostInteresting(jobs);
  if (isComplete && settled !== first?.id) setSettled(first?.id);
  const job = byId(selected) ?? (selected === undefined || isComplete ? first : undefined);
  return (
    <div className="std-jobs">
      <nav aria-label="Jobs">
        <h2>Jobs</h2>
        <ul>
          {jobs.map(({ id, name, state, conclusion }) => (
            <li key={id}>
              <button type="button" aria-current={id === job?.id} onClick={() => onSelect(id)}>
                <span>{name}</span>
                <RunStatus state={state} conclusion={conclusion} />
              </button>
            </li>
          ))}
        </ul>
      </nav>
      {job && (
        <JobDetails key={job.id} job={job}>
          {children(job)}
        </JobDetails>
      )}
    </div>
  );
}

function Artifacts({ run }: { run: Run }) {
  const artifacts = useAll(useArtifacts(run.repo, run.id));
  // Most runs have none, so that is not worth a line.
  if (artifacts.data?.length === 0 && !artifacts.error) return null;
  return (
    <section>
      <h2>Artifacts</h2>
      <Items from={artifacts} empty="This run has no artifacts.">
        {(items) => (
          <ul>
            {items.map((artifact) => (
              <li key={artifact.id}>
                <ArtifactLink artifact={artifact} />
              </li>
            ))}
          </ul>
        )}
      </Items>
    </section>
  );
}

function ArtifactLink({ artifact: { name, url, expired, sizeBytes } }: { artifact: Artifact }) {
  if (expired) return <span className="std-muted">{name} (expired)</span>;
  return (
    <>
      <a href={url}>{name}</a> <span className="std-muted">{fileSize(sizeBytes)}</span>
    </>
  );
}

function fileSize(bytes: number): string {
  const units = ["kB", "MB", "GB"];
  let size = bytes / 1000;
  while (size >= 1000 && units.length > 1) {
    size /= 1000;
    units.shift();
  }
  return `${size.toFixed(size < 10 ? 1 : 0)} ${units[0]}`;
}
