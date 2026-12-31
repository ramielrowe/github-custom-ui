import {
  Alert,
  Button,
  Cell,
  Checkbox,
  CommitLink,
  Confirm,
  defineFilters,
  type Environment,
  Field,
  Input,
  Items,
  Link,
  Load,
  type PageProps,
  PersonName,
  Problem,
  params as param,
  type RepoRef,
  Row,
  Select,
  Status,
  Table,
  Textarea,
  TextFilter,
  TimeAgo,
  useFilters,
  useGitHub,
  useNavigate,
  useRepo,
  useSession,
} from "@github-custom-ui/sdk";
import {
  type Approval,
  type ApprovalPolicy,
  type ApprovalState,
  approvalPolicy,
  useApproval,
  useApprovals,
  useApprove,
  useCancelApproval,
  useReject,
  useRequestApproval,
} from "@github-custom-ui/sdk/preview";
import { type FormEvent, useState } from "react";
import { Actions, Comment, Fact, Facts, FIELDS, Filters, Heading, LINKS } from "./parts.tsx";

const STATES: Record<ApprovalState, string> = {
  requested: "Waiting",
  approved: "Starting",
  deploying: "Deploying",
  done: "Finished",
  rejected: "Rejected",
  cancelled: "Withdrawn",
};

const OUTCOMES = { success: "Deployed", failure: "Failed", cancelled: "Cancelled" };

const TONES = {
  requested: "attention",
  approved: "attention",
  deploying: "attention",
  done: "neutral",
  rejected: "danger",
  cancelled: "neutral",
  success: "success",
  failure: "danger",
} as const;

function ApprovalStatus({ approval: { state, outcome } }: { approval: Approval }) {
  return (
    <Status
      tone={TONES[outcome ?? state]}
      active={!outcome && (state === "approved" || state === "deploying")}
    >
      {outcome ? OUTCOMES[outcome] : STATES[state]}
    </Status>
  );
}

const states = Object.keys(STATES) as ApprovalState[];

const filters = defineFilters({
  state: param.choice(states),
  repo: param.text(),
  environment: param.text(),
  mine: param.flag(),
});

export function Approvals() {
  const { organization } = useSession();
  const [{ state, repo, environment, mine }, change] = useFilters(filters);
  const [owner, name] = repo?.includes("/") ? repo.split("/", 2) : [organization, repo];
  const approvals = useApprovals({
    state: state && [state],
    // Half a name fits no repo.
    repos: repo ? (owner && name ? [{ owner, name }] : []) : undefined,
    environment,
    canApprove: mine || undefined,
  });
  const known = approvals.data ?? [];
  const filtered = mine || [state, repo, environment].some((value) => value !== undefined);
  return (
    <>
      <h1>Approvals</h1>
      <Filters>
        <Field label="Status">
          <Select
            value={state ?? ""}
            onChange={({ target }) => change({ state: states.find((each) => each === target.value) })}
          >
            <option value="">All</option>
            {states.map((each) => (
              <option key={each} value={each}>
                {STATES[each]}
              </option>
            ))}
          </Select>
        </Field>
        <TextFilter
          label="Repo"
          value={repo}
          onChange={(repo) => change({ repo })}
          suggestions={known.map(({ repo }) => repo.name)}
        />
        <TextFilter
          label="Environment"
          value={environment}
          onChange={(environment) => change({ environment })}
          suggestions={known.map(({ environment }) => environment)}
        />
        <Checkbox checked={mine} onChange={({ target }) => change({ mine: target.checked })}>
          Only what I can approve
        </Checkbox>
        {filtered && (
          <Button
            onClick={() => change({ state: undefined, repo: undefined, environment: undefined, mine: false })}
          >
            Clear filters
          </Button>
        )}
      </Filters>
      <Items
        from={approvals}
        empty={
          filtered
            ? "No approvals fit these filters."
            : "Nobody has asked for a deployment yet. You can do that on the page of a repo's environments."
        }
      >
        {(items) => (
          <Table columns={["Status", "Deployment", "Commit", "Requested by", "Requested"]}>
            {items.map((approval) => (
              <Row key={approval.id}>
                <Cell>
                  <ApprovalStatus approval={approval} />
                </Cell>
                <Cell wide>
                  <Link
                    to="/approvals/$approvalId"
                    params={{ approvalId: approval.id }}
                    className="font-semibold no-underline hover:underline"
                  >
                    {approval.repo.name} to {approval.environment}
                  </Link>
                  {approval.comment && <div className="text-muted">{approval.comment}</div>}
                </Cell>
                <Cell>
                  <CommitLink repo={approval.repo} sha={approval.sha} />
                </Cell>
                <Cell>
                  <PersonName person={approval.requestedBy} />
                </Cell>
                <Cell>
                  <TimeAgo at={approval.requestedAt} />
                </Cell>
              </Row>
            ))}
          </Table>
        )}
      </Items>
    </>
  );
}

export function ApprovalDetails({ params: { approvalId } }: PageProps<"/approvals/$approvalId">) {
  return (
    <>
      <p className="mb-2">
        <Link to="/approvals">Approvals</Link>
      </p>
      <Load from={useApproval(approvalId)}>{(approval) => <Details approval={approval} />}</Load>
    </>
  );
}

function Details({ approval }: { approval: Approval }) {
  const { repo, run } = approval;
  return (
    <>
      <Heading>
        <h1>
          {repo.name} to {approval.environment}
        </h1>
        <ApprovalStatus approval={approval} />
      </Heading>
      <Facts>
        <Fact>
          <Link to="/repos/$owner/$name/environments" params={repo}>
            {repo.owner}/{repo.name}
          </Link>
        </Fact>
        <Fact>
          Commit <CommitLink repo={repo} sha={approval.sha} />
        </Fact>
        <Fact>
          Requested by <PersonName person={approval.requestedBy} /> <TimeAgo at={approval.requestedAt} />
        </Fact>
        {run && (
          <Link to="/repos/$owner/$name/runs/$runId" params={{ ...repo, runId: String(run.id) }}>
            Run
          </Link>
        )}
      </Facts>
      {approval.comment && <Comment>{approval.comment}</Comment>}
      {approval.warning && <Alert>{approval.warning}.</Alert>}
      {approval.state === "requested" && <Changes approval={approval} />}
      {approval.decisions.map(({ verdict, by, at, comment }) => (
        <section key={at}>
          <Facts>
            <Fact>
              {verdict === "approved" ? "Approved" : "Rejected"} by <PersonName person={by} />{" "}
              <TimeAgo at={at} />
            </Fact>
          </Facts>
          {comment && <Comment>{comment}</Comment>}
        </section>
      ))}
      <Answer approval={approval} />
    </>
  );
}

/** Says how the commit relates to the last one that was approved and deployed. */
function Changes({ approval: { repo, deployedSha, sha } }: { approval: Approval }) {
  if (!deployedSha)
    return <p className="my-4 text-muted">Nothing was deployed there with an approval yet.</p>;
  if (deployedSha === sha)
    return <p className="my-4">This commit was the last one deployed there with an approval.</p>;
  return <Comparison repo={repo} deployed={deployedSha} requested={sha} />;
}

function Comparison({ repo, deployed, requested }: { repo: RepoRef; deployed: string; requested: string }) {
  const { data, isLoading } = useRepo(repo);
  const range = `${deployed}...${requested}`;
  // The second page leaves out the changed files, which can be many.
  const comparison = useGitHub(
    `/repos/${encodeURIComponent(repo.owner)}/${encodeURIComponent(repo.name)}/compare/${range}?per_page=1&page=2`,
  );
  if (isLoading || comparison.isLoading)
    return <p className="my-4 text-muted">Comparing with what is deployed…</p>;
  const link = (range: string, text: string) => data && <a href={`${data.url}/compare/${range}`}>{text}</a>;
  const since = link(range, "What is new since the last approved deployment");
  const status = (comparison.data?.data as { status?: string } | undefined)?.status;
  if (status === "ahead")
    return <p className="my-4">{since ?? "This builds on the last approved deployment."}</p>;
  // GitHub shows nothing for the new commit then, so the link goes the other way.
  const undone = link(`${requested}...${deployed}`, "What this takes back");
  if (status === "behind") {
    return (
      <p className="my-4">
        <strong>This goes back to an earlier commit.</strong> {undone}
      </p>
    );
  }
  return (
    <>
      <p className="my-4">
        {status === "diverged"
          ? "This commit and the last approved deployment are on different lines of history."
          : "GitHub did not compare this commit with the last approved deployment, so please check it yourself."}
      </p>
      <p className={`my-4 ${LINKS}`}>
        {since} {undone}
      </p>
    </>
  );
}

/** What the person can do with a request. */
function Answer({ approval }: { approval: Approval }) {
  const [comment, setComment] = useState("");
  const approve = useApprove();
  const reject = useReject();
  const cancel = useCancelApproval();
  const isBusy = approve.isRunning || reject.isRunning || cancel.isRunning;
  const { state, environment, canApprove, canReject, canCancel } = approval;
  const decision = { approval, comment: comment.trim() || undefined };
  return (
    <>
      {state === "requested" && !canApprove.allowed && (
        <p className="my-4 text-muted">{canApprove.reason}.</p>
      )}
      {(canApprove.allowed || canReject.allowed) && (
        <div className={FIELDS}>
          <Field label="Comment (optional)">
            <Textarea
              rows={3}
              maxLength={2000}
              value={comment}
              onChange={({ target }) => setComment(target.value)}
            />
          </Field>
        </div>
      )}
      <Actions>
        {canApprove.allowed && (
          <Confirm
            action="Approve"
            question={`Deploy ${approval.sha.slice(0, 7)} to ${environment} now?`}
            disabled={isBusy}
            onConfirm={() => approve.run(decision)}
          />
        )}
        {canReject.allowed && (
          <Confirm
            action="Reject"
            question="Reject this request?"
            disabled={isBusy}
            onConfirm={() => reject.run(decision)}
          />
        )}
        {canCancel.allowed && (
          <Confirm
            action="Withdraw"
            question="Withdraw this request?"
            disabled={isBusy}
            onConfirm={() => cancel.run({ approval })}
          />
        )}
        {isBusy && <span role="status">One moment…</span>}
      </Actions>
      <Problem error={approve.error} />
      <Problem error={reject.error} />
      <Problem error={cancel.error} />
    </>
  );
}

/** How deployments to an environment get approved, and a form to ask for one. */
export function ApprovalSection({ environment }: { environment: Environment }) {
  const policy = approvalPolicy(environment);
  if (!policy) return null;
  const { repo, name } = environment;
  const { approverTeams, canRequest, warnings } = policy;
  return (
    <div className="mt-4 border-t pt-4">
      <p className="mb-3">
        {approverTeams.length > 0
          ? `Deployments need an approval from ${approverTeams.join(" or ")}. `
          : "Deployments need an approval. "}
        <Link to="/approvals" search={{ repo: `${repo.owner}/${repo.name}`, environment: name }}>
          Approvals
        </Link>
      </p>
      {warnings.length > 0 && (
        <ul className="mb-3 wrap-anywhere text-attention" aria-label="Warnings">
          {warnings.map((warning) => (
            <li key={warning}>Warning: {warning}.</li>
          ))}
        </ul>
      )}
      {canRequest.allowed ? (
        <details>
          <summary className="cursor-pointer">Ask for a deployment</summary>
          <RequestForm repo={repo} environment={name} policy={policy} />
        </details>
      ) : (
        <p className="text-muted">{canRequest.reason}.</p>
      )}
    </div>
  );
}

interface RequestFormProps {
  repo: RepoRef;
  environment: string;
  policy: ApprovalPolicy;
}

function RequestForm({ repo, environment, policy }: RequestFormProps) {
  const request = useRequestApproval();
  const navigate = useNavigate();
  const { data } = useRepo(repo);
  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const values = new FormData(event.currentTarget);
    const text = (name: string) => String(values.get(name) ?? "").trim() || null;
    const asked = await request.run({ repo, environment, sha: text("sha"), comment: text("comment") });
    if (asked.ok) navigate({ to: "/approvals/$approvalId", params: { approvalId: asked.data.id } });
  };
  return (
    <form className={FIELDS} onSubmit={submit}>
      {policy.canChooseCommit && (
        <Field label="Commit (optional)">
          <Input
            type="text"
            name="sha"
            pattern="\s*[0-9a-f]{40}\s*"
            title="The full SHA of the commit, with 40 characters"
            placeholder={`The newest one on ${data?.defaultBranch ?? "the default branch"}`}
          />
        </Field>
      )}
      <Field label="Comment (optional)">
        <Textarea name="comment" rows={2} maxLength={2000} />
      </Field>
      <div>
        <Button type="submit" variant="primary" disabled={request.isRunning}>
          Ask for approval
        </Button>
      </div>
      <Problem error={request.error} />
    </form>
  );
}
