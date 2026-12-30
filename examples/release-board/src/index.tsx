import {
  definePage,
  definePlugin,
  Link,
  type RepoRef,
  RunStatus,
  useDeployments,
  useRepos,
  useRerun,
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

/** A page with parameters in its path, and an action. */
function RepoReleases({ params }: { params: RepoRef }) {
  const runs = useRuns(params);
  const rerun = useRerun();
  return (
    <>
      <h1>
        {params.owner}/{params.name}
      </h1>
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

function Organization() {
  return <span>{useSession().organization}</span>;
}

export default definePlugin({
  id: "release-board",
  pages: [
    definePage({ path: "/releases", title: "Releases", navigation: true, component: Releases }),
    definePage({ path: "/releases/$owner/$name", title: "Releases of a repo", component: RepoReleases }),
  ],
  slots: { "header.end": [Organization] },
  replace: { "page.home": Welcome },
});
