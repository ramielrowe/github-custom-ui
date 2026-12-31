import {
  defineFilters,
  type Environment,
  Link,
  type PageProps,
  params as param,
  type RepoRef,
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
import { Ago, By, Commit, Confirm, Items, Load, Problem, Table, TextFilter } from "./parts.tsx";

const STATES: Record<ApprovalState, string> = {
  requested: "Waiting",
  approved: "Starting",
  deploying: "Deploying",
  done: "Finished",
  rejected: "Rejected",
  cancelled: "Withdrawn",
};

const OUTCOMES = { success: "Deployed", failure: "Failed", cancelled: "Cancelled" };

/** The color that the shell gives to each state. */
const COLORS: Record<ApprovalState, string> = {
  requested: "waiting",
  approved: "running",
  deploying: "running",
  done: "unknown",
  rejected: "failure",
  cancelled: "cancelled",
};

function ApprovalStatus({ approval: { state, outcome } }: { approval: Approval }) {
  return (
    <span className="status" data-status={outcome ?? COLORS[state]}>
      {outcome ? OUTCOMES[outcome] : STATES[state]}
    </span>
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
      <div className="std-filters">
        <label className="std-field">
          Status
          <select
            value={state ?? ""}
            onChange={({ target }) => change({ state: states.find((each) => each === target.value) })}
          >
            <option value="">All</option>
            {states.map((each) => (
              <option key={each} value={each}>
                {STATES[each]}
              </option>
            ))}
          </select>
        </label>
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
        <label className="std-checkbox">
          <input type="checkbox" checked={mine} onChange={({ target }) => change({ mine: target.checked })} />
          Only what I can approve
        </label>
        {filtered && (
          <button
            type="button"
            onClick={() => change({ state: undefined, repo: undefined, environment: undefined, mine: false })}
          >
            Clear filters
          </button>
        )}
      </div>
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
              <tr key={approval.id}>
                <td>
                  <ApprovalStatus approval={approval} />
                </td>
                <td className="std-wide">
                  <Link
                    to="/approvals/$approvalId"
                    params={{ approvalId: approval.id }}
                    className="std-title"
                  >
                    {approval.repo.name} to {approval.environment}
                  </Link>
                  {approval.comment && <div className="std-muted">{approval.comment}</div>}
                </td>
                <td>
                  <Commit repo={approval.repo} sha={approval.sha} />
                </td>
                <td>
                  <By person={approval.requestedBy} />
                </td>
                <td>
                  <Ago at={approval.requestedAt} />
                </td>
              </tr>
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
      <p className="std-repo-name">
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
      <div className="std-heading">
        <h1>
          {repo.name} to {approval.environment}
        </h1>
        <ApprovalStatus approval={approval} />
      </div>
      <p className="std-facts">
        <span>
          <Link to="/repos/$owner/$name/environments" params={repo}>
            {repo.owner}/{repo.name}
          </Link>
        </span>
        <span>
          Commit <Commit repo={repo} sha={approval.sha} />
        </span>
        <span>
          Requested by <By person={approval.requestedBy} /> <Ago at={approval.requestedAt} />
        </span>
        {run && (
          <Link to="/repos/$owner/$name/runs/$runId" params={{ ...repo, runId: String(run.id) }}>
            Run
          </Link>
        )}
      </p>
      {approval.comment && <p className="std-comment">{approval.comment}</p>}
      {approval.warning && <p role="alert">{approval.warning}.</p>}
      {approval.state === "requested" && <Changes approval={approval} />}
      {approval.decisions.map(({ verdict, by, at, comment }) => (
        <section key={at}>
          <p className="std-facts">
            <span>
              {verdict === "approved" ? "Approved" : "Rejected"} by <By person={by} /> <Ago at={at} />
            </span>
          </p>
          {comment && <p className="std-comment">{comment}</p>}
        </section>
      ))}
      <Answer approval={approval} />
    </>
  );
}

/** Says how the commit relates to the last one that was approved and deployed. */
function Changes({ approval: { repo, deployedSha, sha } }: { approval: Approval }) {
  if (!deployedSha) return <p className="std-muted">Nothing was deployed there with an approval yet.</p>;
  if (deployedSha === sha) return <p>This commit was the last one deployed there with an approval.</p>;
  return <Comparison repo={repo} deployed={deployedSha} requested={sha} />;
}

function Comparison({ repo, deployed, requested }: { repo: RepoRef; deployed: string; requested: string }) {
  const { data, isLoading } = useRepo(repo);
  const range = `${deployed}...${requested}`;
  // The second page leaves out the changed files, which can be many.
  const comparison = useGitHub(
    `/repos/${encodeURIComponent(repo.owner)}/${encodeURIComponent(repo.name)}/compare/${range}?per_page=1&page=2`,
  );
  if (isLoading || comparison.isLoading) return <p className="std-muted">Comparing with what is deployed…</p>;
  const link = (range: string, text: string) => data && <a href={`${data.url}/compare/${range}`}>{text}</a>;
  const since = link(range, "What is new since the last approved deployment");
  const status = (comparison.data?.data as { status?: string } | undefined)?.status;
  if (status === "ahead") return <p>{since ?? "This builds on the last approved deployment."}</p>;
  // GitHub shows nothing for the new commit then, so the link goes the other way.
  const undone = link(`${requested}...${deployed}`, "What this takes back");
  if (status === "behind") {
    return (
      <p>
        <strong>This goes back to an earlier commit.</strong> {undone}
      </p>
    );
  }
  return (
    <>
      <p>
        {status === "diverged"
          ? "This commit and the last approved deployment are on different lines of history."
          : "GitHub did not compare this commit with the last approved deployment, so please check it yourself."}
      </p>
      <p className="std-links">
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
      {state === "requested" && !canApprove.allowed && <p className="std-muted">{canApprove.reason}.</p>}
      {(canApprove.allowed || canReject.allowed) && (
        <div className="std-start">
          <label className="std-field">
            Comment (optional)
            <textarea
              rows={3}
              maxLength={2000}
              value={comment}
              onChange={({ target }) => setComment(target.value)}
            />
          </label>
        </div>
      )}
      <div className="std-actions">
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
      </div>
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
    <div className="std-approval">
      <p>
        {approverTeams.length > 0
          ? `Deployments need an approval from ${approverTeams.join(" or ")}. `
          : "Deployments need an approval. "}
        <Link to="/approvals" search={{ repo: `${repo.owner}/${repo.name}`, environment: name }}>
          Approvals
        </Link>
      </p>
      {warnings.length > 0 && (
        <ul className="std-warnings" aria-label="Warnings">
          {warnings.map((warning) => (
            <li key={warning}>Warning: {warning}.</li>
          ))}
        </ul>
      )}
      {canRequest.allowed ? (
        <details>
          <summary>Ask for a deployment</summary>
          <RequestForm repo={repo} environment={name} policy={policy} />
        </details>
      ) : (
        <p className="std-muted">{canRequest.reason}.</p>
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
    <form className="std-start" onSubmit={submit}>
      {policy.canChooseCommit && (
        <label className="std-field">
          Commit (optional)
          <input
            type="text"
            name="sha"
            pattern="\s*[0-9a-f]{40}\s*"
            title="The full SHA of the commit, with 40 characters"
            placeholder={`The newest one on ${data?.defaultBranch ?? "the default branch"}`}
          />
        </label>
      )}
      <label className="std-field">
        Comment (optional)
        <textarea name="comment" rows={2} maxLength={2000} />
      </label>
      <div>
        <button type="submit" className="primary" disabled={request.isRunning}>
          Ask for approval
        </button>
      </div>
      <Problem error={request.error} />
    </form>
  );
}
