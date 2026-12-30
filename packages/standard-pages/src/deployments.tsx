import {
  type Deployment,
  DeploymentStatus,
  defineFilters,
  Link,
  type PageProps,
  params as param,
  useDeployments,
  useFilters,
} from "@github-custom-ui/sdk";
import { Ago, By, Commit, Items, Table, TextFilter } from "./parts.tsx";
import { RepoPage } from "./repo.tsx";

const filters = defineFilters({ environment: param.text() });

export function Deployments({ params: repo }: PageProps<"/repos/$owner/$name/deployments">) {
  const [{ environment }, change] = useFilters(filters);
  const deployments = useDeployments(repo, { environment });
  return (
    <RepoPage repo={repo}>
      <h1>Deployments</h1>
      <div className="std-filters">
        <TextFilter
          label="Environment"
          value={environment}
          onChange={(environment) => change({ environment })}
          suggestions={deployments.data?.map((deployment) => deployment.environment) ?? []}
        />
      </div>
      <Items
        from={deployments}
        empty={environment ? `Nothing was deployed to “${environment}” yet.` : "Nothing was deployed yet."}
      >
        {(items) => (
          <Table columns={["Status", "Environment", "Version", "Deployed by", "Deployed", "Links"]}>
            {items.map((deployment) => (
              <tr key={deployment.id}>
                <td>
                  <DeploymentStatus state={deployment.state} />
                </td>
                <td>{deployment.environment}</td>
                <td className="std-wide">
                  <div>
                    {deployment.ref} <Commit repo={deployment.repo} sha={deployment.sha} />
                  </div>
                  {deployment.description && <div className="std-muted">{deployment.description}</div>}
                </td>
                <td>
                  <By person={deployment.createdBy} />
                </td>
                <td>
                  <Ago at={deployment.createdAt} />
                </td>
                <td>
                  <span className="std-links">
                    <DeploymentLinks deployment={deployment} />
                  </span>
                </td>
              </tr>
            ))}
          </Table>
        )}
      </Items>
    </RepoPage>
  );
}

/** Links to the run that made a deployment, and to what it deployed. */
export function DeploymentLinks({ deployment }: { deployment: Deployment }) {
  const { repo, runId, environmentUrl } = deployment;
  return (
    <>
      {runId !== null && (
        <Link to="/repos/$owner/$name/runs/$runId" params={{ ...repo, runId: String(runId) }}>
          Run
        </Link>
      )}
      {environmentUrl && <a href={environmentUrl}>Site</a>}
    </>
  );
}
