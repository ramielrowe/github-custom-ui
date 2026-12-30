import { defineFilters, Link, params, Slot, useFilters, useRepos } from "@github-custom-ui/sdk";
import { Items, Table, TextFilter } from "./parts.tsx";

const filters = defineFilters({ search: params.text() });

export function Home() {
  const [{ search }, change] = useFilters(filters);
  const repos = useRepos({ search });
  return (
    <>
      <h1>Repos</h1>
      <div className="std-filters">
        <TextFilter label="Find a repo" value={search} onChange={(search) => change({ search })} />
      </div>
      <Items
        from={repos}
        empty={
          search
            ? `No repo has “${search}” in its name.`
            : "You cannot see any repo that the app is installed on."
        }
      >
        {(items) => (
          <Table columns={["Repo", "Visibility", "Your access"]}>
            {items.map((repo) => (
              <tr key={repo.id}>
                <td>
                  <Link to="/repos/$owner/$name/runs" params={{ owner: repo.owner, name: repo.name }}>
                    {repo.owner}/{repo.name}
                  </Link>
                  {repo.archived && <span className="std-muted"> Archived</span>}
                </td>
                <td>{repo.private ? "Private" : "Public"}</td>
                <td>{repo.access.charAt(0).toUpperCase() + repo.access.slice(1)}</td>
              </tr>
            ))}
          </Table>
        )}
      </Items>
      <Slot name="home.main" props={{}} />
    </>
  );
}
