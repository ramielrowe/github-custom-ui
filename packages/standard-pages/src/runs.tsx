import {
  Button,
  Cell,
  CommitLink,
  Duration,
  defineFilters,
  Field,
  Items,
  Link,
  type PageProps,
  PersonName,
  Problem,
  params as param,
  RepoPage,
  Row,
  type Run,
  type RunFilters,
  RunStatus,
  Select,
  Table,
  TextFilter,
  TimeAgo,
  useFilters,
  useRuns,
  useSession,
  useWorkflows,
} from "@github-custom-ui/sdk";
import { useAll } from "./hooks.ts";
import { Filters } from "./parts.tsx";

const STATUSES = {
  queued: "Queued",
  waiting: "Waiting",
  running: "Running",
  success: "Succeeded",
  failure: "Failed",
  cancelled: "Cancelled",
  timed_out: "Timed out",
  skipped: "Skipped",
  action_required: "Action required",
  startup_failure: "Failed to start",
} satisfies { [Status in NonNullable<RunFilters["status"]>]?: string };

const statuses = Object.keys(STATUSES) as (keyof typeof STATUSES)[];

const filters = defineFilters({
  workflow: param.number(),
  status: param.choice(statuses),
  branch: param.text(),
  by: param.text(),
});

export function Runs({ params: repo }: PageProps<"/repos/$owner/$name/runs">) {
  const { person } = useSession();
  const [{ workflow, status, branch, by }, change] = useFilters(filters);
  const runs = useRuns(repo, { workflowId: workflow, status, branch, startedBy: by });
  const workflows = useAll(useWorkflows(repo));
  const filtered = [workflow, status, branch, by].some((value) => value !== undefined);
  const known = runs.data ?? [];
  return (
    <RepoPage repo={repo}>
      <h1>Runs</h1>
      <Filters>
        <Field label="Workflow">
          <Select
            value={workflow ?? ""}
            onChange={({ target }) => change({ workflow: target.value ? Number(target.value) : undefined })}
          >
            <option value="">All</option>
            {workflows.data?.map(({ id, name }) => (
              <option key={id} value={id}>
                {name}
              </option>
            ))}
            {workflow !== undefined && !workflows.data?.some(({ id }) => id === workflow) && (
              <option value={workflow}>{workflow}</option>
            )}
          </Select>
        </Field>
        <Field label="Status">
          <Select
            value={status ?? ""}
            onChange={({ target }) => change({ status: statuses.find((each) => each === target.value) })}
          >
            <option value="">All</option>
            {statuses.map((each) => (
              <option key={each} value={each}>
                {STATUSES[each]}
              </option>
            ))}
          </Select>
        </Field>
        <TextFilter
          label="Branch"
          value={branch}
          onChange={(branch) => change({ branch })}
          suggestions={known.flatMap((run) => run.branch ?? [])}
        />
        <TextFilter
          label="Started by"
          value={by}
          onChange={(by) => change({ by })}
          suggestions={[person.login, ...known.flatMap((run) => run.startedBy?.login ?? [])]}
        />
        {filtered && (
          <Button
            onClick={() =>
              change({ workflow: undefined, status: undefined, branch: undefined, by: undefined })
            }
          >
            Clear filters
          </Button>
        )}
      </Filters>
      <Problem error={workflows.error} />
      <Items from={runs} empty={filtered ? "No runs fit these filters." : "This repo has no runs yet."}>
        {(items) => <RunTable runs={items} />}
      </Items>
    </RepoPage>
  );
}

export function RunTable({ runs }: { runs: Run[] }) {
  return (
    <Table columns={["Status", "Run", "Branch", "Started by", "Started", "Time"]}>
      {runs.map((run) => (
        <Row key={run.id}>
          <Cell>
            <RunStatus state={run.state} conclusion={run.conclusion} />
          </Cell>
          <Cell wide>
            <Link
              to="/repos/$owner/$name/runs/$runId"
              params={{ ...run.repo, runId: String(run.id) }}
              className="font-semibold no-underline hover:underline"
            >
              {run.title}
            </Link>
            <div className="text-muted">
              {run.workflowName} #{run.number}
              {run.attempt > 1 && `, attempt ${run.attempt}`}
            </div>
          </Cell>
          <Cell>
            <div>{run.branch}</div>
            <CommitLink repo={run.repo} sha={run.sha} />
          </Cell>
          <Cell>
            <PersonName person={run.startedBy} />
          </Cell>
          <Cell>
            <TimeAgo at={run.createdAt} />
          </Cell>
          <Cell>
            <RunTime run={run} />
          </Cell>
        </Row>
      ))}
    </Table>
  );
}

/** How long the attempt took so far. Nothing for a run that has not begun. */
export function RunTime({ run }: { run: Run }) {
  if (!run.startedAt || !["running", "completed"].includes(run.state)) return null;
  return <Duration from={run.startedAt} to={run.completedAt} />;
}
