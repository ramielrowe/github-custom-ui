import {
  Cell,
  defineFilters,
  Items,
  Link,
  params,
  Row,
  Slot,
  Table,
  TextFilter,
  useFilters,
  useRepos,
} from "@github-custom-ui/sdk";
import { Filters } from "./parts.tsx";

const filters = defineFilters({ search: params.text() });

export function Home() {
  const [{ search }, change] = useFilters(filters);
  const repos = useRepos({ search });
  return (
    <>
      <h1>Repos</h1>
      <Filters>
        <TextFilter label="Find a repo" value={search} onChange={(search) => change({ search })} />
      </Filters>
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
              <Row key={repo.id}>
                <Cell>
                  <Link to="/repos/$owner/$name/runs" params={{ owner: repo.owner, name: repo.name }}>
                    {repo.owner}/{repo.name}
                  </Link>
                  {repo.archived && <span className="text-muted"> Archived</span>}
                </Cell>
                <Cell>{repo.private ? "Private" : "Public"}</Cell>
                <Cell>{repo.access.charAt(0).toUpperCase() + repo.access.slice(1)}</Cell>
              </Row>
            ))}
          </Table>
        )}
      </Items>
      <Slot name="home.main" props={{}} />
    </>
  );
}
