import { type Job, type JobLog, RunStatus, type Step, useJobLog } from "@github-custom-ui/sdk";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { useRepeat } from "./hooks.ts";
import { type LogPart, parseLog } from "./log.ts";
import { Load, Took } from "./parts.tsx";

/** One job: its steps, and its log once it has ended. `children` are its buttons. */
export function JobDetails({ job, children }: { job: Job; children: ReactNode }) {
  return (
    <section>
      <div className="std-heading">
        <h2>{job.name}</h2>
        <RunStatus state={job.state} conclusion={job.conclusion} />
        <Time of={job} />
      </div>
      <div className="std-actions">
        {children}
        <a href={job.url}>View on GitHub</a>
        {job.runnerName && <span className="std-muted">Runner: {job.runnerName}</span>}
      </div>
      {job.steps.length > 0 && (
        <ol className="std-steps">
          {job.steps.map((step) => (
            <li key={step.number}>
              <span>{step.name}</span>
              <Time of={step} />
              <RunStatus state={step.state} conclusion={step.conclusion} />
            </li>
          ))}
        </ol>
      )}
      <h3>Log</h3>
      {job.state === "completed" ? (
        <Log job={job} />
      ) : (
        <p className="std-muted">
          The log appears here when the job ends. Until then, you can{" "}
          <a href={job.url}>follow it on GitHub</a>.
        </p>
      )}
    </section>
  );
}

/** How long a job or a step took. Nothing for one that did not run. */
function Time({ of }: { of: Job | Step }) {
  const { state, conclusion, startedAt, completedAt } = of;
  if (!startedAt || conclusion === "skipped" || (state !== "running" && !completedAt)) return null;
  return <Took from={startedAt} to={completedAt} />;
}

function Log({ job }: { job: Job }) {
  const log = useJobLog(job.repo, job.id);
  useRepeat(log.data?.status === "not_finished", 10_000, log.refetch);
  return <Load from={log}>{(log) => <LogContent log={log} />}</Load>;
}

function LogContent({ log }: { log: JobLog }) {
  switch (log.status) {
    case "available":
      return <LogText text={log.text} truncated={log.truncated} />;
    case "not_finished":
      return <p className="std-muted">GitHub is still saving the log…</p>;
    case "never_ran":
      return <p className="std-muted">This job did not run, so it has no log.</p>;
    case "expired":
      return <p className="std-muted">GitHub no longer has this log.</p>;
  }
}

function LogText({ text, truncated }: { text: string; truncated: boolean }) {
  const [withTimes, setWithTimes] = useState(false);
  const parts = useMemo(() => parseLog(text, withTimes), [text, withTimes]);
  const box = useRef<HTMLDivElement>(null);
  // The first error is what people look for. Only the box scrolls, not the page.
  useEffect(() => {
    const error = box.current?.querySelector<HTMLElement>('[data-kind="error"]');
    if (box.current && error) box.current.scrollTop = error.offsetTop - box.current.clientHeight / 2;
  }, []);
  return (
    <>
      <div className="std-actions">
        <label className="std-checkbox">
          <input type="checkbox" checked={withTimes} onChange={() => setWithTimes(!withTimes)} />
          Show times
        </label>
        {truncated && <span className="std-muted">This log is long, so you see only its end.</span>}
      </div>
      {/* biome-ignore lint/a11y/noNoninteractiveTabindex: without it, the keyboard cannot scroll the log */}
      <section ref={box} className="std-log" tabIndex={0} aria-label="Log">
        {text === "" && "The log is empty."}
        <LogParts parts={parts} />
      </section>
    </>
  );
}

function LogParts({ parts }: { parts: readonly LogPart[] }) {
  return parts.map((part, index) =>
    "parts" in part ? (
      // biome-ignore lint/suspicious/noArrayIndexKey: a finished log never changes
      <LogGroup key={index} title={part.title} parts={part.parts} />
    ) : (
      // biome-ignore lint/suspicious/noArrayIndexKey: a finished log never changes
      <div key={index} data-kind={part.kind}>
        {part.text}
      </div>
    ),
  );
}

/** Creates its lines only when it is open, because a log can have very many. */
function LogGroup({ title, parts }: { title: string; parts: readonly LogPart[] }) {
  const [open, setOpen] = useState(() => parts.some((part) => "kind" in part && part.kind === "error"));
  return (
    <details open={open} onToggle={({ currentTarget }) => setOpen(currentTarget.open)}>
      <summary>{title}</summary>
      {open && <LogParts parts={parts} />}
    </details>
  );
}
