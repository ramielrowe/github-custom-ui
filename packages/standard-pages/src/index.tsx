import { definePage, definePlugin, replaceable, Slot, useRepos } from "@github-custom-ui/sdk";

function Home() {
  const repos = useRepos();
  return (
    <>
      <h1>Repos</h1>
      {repos.isLoading && <p>Loading…</p>}
      {repos.error && <p role="alert">{repos.error.message}</p>}
      {repos.data?.length === 0 && <p>You cannot see any repo that the app is installed on.</p>}
      <ul>
        {repos.data?.map((repo) => (
          <li key={repo.id}>
            <a href={repo.url}>
              {repo.owner}/{repo.name}
            </a>
          </li>
        ))}
      </ul>
      {repos.hasMore && (
        <button type="button" onClick={repos.loadMore} disabled={repos.isLoadingMore}>
          Show more
        </button>
      )}
      <Slot name="home.main" props={{}} />
    </>
  );
}

/** The standard pages. They use only the SDK, like any team's plugin. */
export default definePlugin({
  id: "standard",
  pages: [
    definePage({ path: "/", title: "Home", navigation: true, component: replaceable("page.home", Home) }),
  ],
});
