import {
  defineFilters,
  definePage,
  definePlugin,
  Link,
  params as param,
  type RepoRef,
  type Run,
  RunStatus,
  useDeployments,
  useFilters,
  useRepos,
  useRerun,
  useRunData,
  useRuns,
  useSession,
} from "@github-custom-ui/sdk";
import "./release-board.css";

/** Replaces the standard home page. */
function Welcome() {
  const { person, organization } = useSession();
  return (
    <>
      <h1>Hello {person.login}</h1>
      <p>
        See what <Link to="/releases">{organization} released</Link>.
      </p>
    </>
  );
}

/** A page with a table row for each repo. */
function Releases() {
  const repos = useRepos();
  return (
    <>
      <h1>Releases</h1>
      {repos.isLoading && <p>Loading…</p>}
      {repos.error && <p role="alert">{repos.error.message}</p>}
      <table className="release-board">
        <thead>
          <tr>
            <th>Repo</th>
            <th>In production</th>
            <th>Latest run</th>
          </tr>
        </thead>
        <tbody>
          {repos.data?.map((repo) => (
            <ReleaseRow key={repo.id} repo={repo} />
          ))}
        </tbody>
      </table>
    </>
  );
}

function ReleaseRow({ repo }: { repo: RepoRef }) {
  const production = useDeployments(repo, { environment: "production" }).data?.find(
    (deployment) => deployment.state === "success",
  );
  const run = useRuns(repo).data?.[0];
  return (
    <tr>
      <td>
        <Link to="/releases/$owner/$name" params={{ owner: repo.owner, name: repo.name }}>
          {repo.name}
        </Link>
      </td>
      <td>{production ? production.sha.slice(0, 7) : "Nothing"}</td>
      <td>{run ? <RunStatus state={run.state} conclusion={run.conclusion} /> : "None"}</td>
    </tr>
  );
}

const filters = defineFilters({ failed: param.flag() });

/** A page with parameters in its path, a filter in its address, and an action. */
function RepoReleases({ params }: { params: RepoRef }) {
  const [{ failed }, change] = useFilters(filters);
  const runs = useRuns(params, { status: failed ? "failure" : undefined });
  const rerun = useRerun();
  return (
    <>
      <h1>
        {params.owner}/{params.name}
      </h1>
      <label>
        <input type="checkbox" checked={failed} onChange={() => change({ failed: !failed })} /> Only failed
        runs
      </label>
      {runs.isLoading && <p>Loading…</p>}
      {runs.error && <p role="alert">{runs.error.message}</p>}
      {rerun.error && <p role="alert">{rerun.error.message}</p>}
      <ul>
        {runs.data?.map((run) => (
          <li key={run.id}>
            {run.title} <RunStatus state={run.state} conclusion={run.conclusion} />{" "}
            {run.state === "completed" && !rerun.isSwitchedOff && (
              <button
                type="button"
                disabled={rerun.isRunning}
                onClick={() => rerun.run({ repo: run.repo, runId: run.id, jobs: "all" })}
              >
                Run again
              </button>
            )}
          </li>
        ))}
      </ul>
    </>
  );
}

interface Results {
  passed: number;
  failed: number;
}

/** Anything that runs in the workflow can write the file, so its content is checked. */
function toResults(data: unknown): Results {
  const { passed, failed } = (data ?? {}) as Partial<Results>;
  if (typeof passed !== "number" || typeof failed !== "number") throw new Error("These are no test results");
  return { passed, failed };
}

/** Shows what the workflow uploaded as an artifact, on the standard page of a run. */
function TestResults({ run }: { run: Run }) {
  const results = useRunData(run.repo, run.id, {
    artifact: "test-results",
    file: "summary.json",
    parse: toResults,
  });
  // Most runs have no test results.
  if (results.data === null || results.isLoading) return null;
  return (
    <section>
      <h2>Test results</h2>
      {results.error && <p role="alert">{results.error.message}</p>}
      {results.data && (
        <p>
          {results.data.passed} passed, {results.data.failed} failed
        </p>
      )}
    </section>
  );
}

function Organization() {
  return <span>{useSession().organization}</span>;
}

export default definePlugin({
  id: "release-board",
  pages: [
    definePage({ path: "/releases", title: "Releases", navigation: true, component: Releases }),
    definePage({ path: "/releases/$owner/$name", title: "Releases of a repo", component: RepoReleases }),
  ],
  slots: { "header.end": [Organization], "run.main": [TestResults] },
  replace: { "page.home": Welcome },
});
