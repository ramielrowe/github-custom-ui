import {
  Cell,
  Checkbox,
  Confirm,
  defineFilters,
  definePage,
  definePlugin,
  Items,
  Link,
  Loading,
  Problem,
  params as param,
  RepoPage,
  type RepoRef,
  Row,
  type Run,
  RunStatus,
  Tab,
  Table,
  useDeployments,
  useFilters,
  useLiveData,
  useRepos,
  useRerun,
  useRunData,
  useRuns,
  useSession,
} from "@github-custom-ui/sdk";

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
      <Items from={repos} empty="There are no repos yet.">
        {(repos) => (
          <Table columns={["Repo", "In production", "Latest run"]}>
            {repos.map((repo) => (
              <ReleaseRow key={repo.id} repo={repo} />
            ))}
          </Table>
        )}
      </Items>
    </>
  );
}

function ReleaseRow({ repo }: { repo: RepoRef }) {
  const production = useDeployments(repo, { environment: "production" }).data?.find(
    (deployment) => deployment.state === "success",
  );
  const run = useRuns(repo).data?.[0];
  return (
    <Row>
      <Cell>
        <Link to="/releases/$owner/$name" params={{ owner: repo.owner, name: repo.name }}>
          {repo.name}
        </Link>
      </Cell>
      <Cell>{production ? production.sha.slice(0, 7) : "Nothing"}</Cell>
      <Cell>{run ? <RunStatus state={run.state} conclusion={run.conclusion} /> : "None"}</Cell>
    </Row>
  );
}

const filters = defineFilters({ failed: param.flag() });

/** A page with parameters in its path, a filter in its address, and an action. */
function RepoReleases({ params }: { params: RepoRef }) {
  const [{ failed }, change] = useFilters(filters);
  const runs = useRuns(params, { status: failed ? "failure" : undefined });
  const rerun = useRerun();
  return (
    <RepoPage repo={params}>
      <h1>Releases</h1>
      <Checkbox checked={failed} onChange={() => change({ failed: !failed })}>
        Only failed runs
      </Checkbox>
      <Problem error={runs.error} retry={runs.refetch} />
      <Problem error={rerun.error} />
      {runs.isLoading && <Loading />}
      <ul className="my-4 grid gap-2">
        {runs.data?.map((run) => (
          <li key={run.id} className="flex flex-wrap items-center gap-3">
            {run.title}
            <RunStatus state={run.state} conclusion={run.conclusion} />
            {run.state === "completed" && !rerun.isSwitchedOff && (
              <Confirm
                action="Run again"
                question="Run all jobs again?"
                disabled={rerun.isRunning}
                onConfirm={() => rerun.run({ repo: run.repo, runId: run.id, jobs: "all" })}
              />
            )}
          </li>
        ))}
      </ul>
    </RepoPage>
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

/** Shows the tests while they run, before there is an artifact. Each job counts its own. */
function RunningTests({ run }: { run: Run }) {
  const live = useLiveData(run, { name: "tests", parse: toResults });
  if (!live.data?.length) return null;
  const sum = (count: (results: Results) => number) =>
    live.data?.reduce((total, { value }) => total + count(value), 0);
  return (
    <section>
      <h2>Test results</h2>
      <p>
        {run.state !== "completed" && "So far: "}
        {sum(({ passed }) => passed)} passed, {sum(({ failed }) => failed)} failed
      </p>
    </section>
  );
}

/** Shows what the workflow uploaded as an artifact, on the standard page of a run. */
function TestResults({ run }: { run: Run }) {
  const results = useRunData(run.repo, run.id, {
    artifact: "test-results",
    file: "summary.json",
    parse: toResults,
  });
  // Most runs have no test results.
  if (results.data === null) return <RunningTests run={run} />;
  if (results.isLoading) return null;
  return (
    <section>
      <h2>Test results</h2>
      <Problem error={results.error} />
      {results.data && (
        <p>
          {results.data.passed} passed, {results.data.failed} failed
        </p>
      )}
    </section>
  );
}

/** Adds a tab to every page of a repo. */
function ReleasesTab({ repo }: { repo: RepoRef }) {
  return (
    <Tab to="/releases/$owner/$name" params={repo}>
      Releases
    </Tab>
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
  slots: { "header.end": [Organization], "repo.tabs": [ReleasesTab], "run.main": [TestResults] },
  replace: { "page.home": Welcome },
});
