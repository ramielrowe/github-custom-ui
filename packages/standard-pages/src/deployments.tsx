import {
  Cell,
  CommitLink,
  type Deployment,
  DeploymentStatus,
  defineFilters,
  Items,
  Link,
  type PageProps,
  PersonName,
  params as param,
  RepoPage,
  Row,
  Table,
  TextFilter,
  TimeAgo,
  useDeployments,
  useFilters,
} from "@github-custom-ui/sdk";
import { Filters, LINKS } from "./parts.tsx";

const filters = defineFilters({ environment: param.text() });

export function Deployments({ params: repo }: PageProps<"/repos/$owner/$name/deployments">) {
  const [{ environment }, change] = useFilters(filters);
  const deployments = useDeployments(repo, { environment });
  return (
    <RepoPage repo={repo}>
      <h1>Deployments</h1>
      <Filters>
        <TextFilter
          label="Environment"
          value={environment}
          onChange={(environment) => change({ environment })}
          suggestions={deployments.data?.map((deployment) => deployment.environment) ?? []}
        />
      </Filters>
      <Items
        from={deployments}
        empty={environment ? `Nothing was deployed to “${environment}” yet.` : "Nothing was deployed yet."}
      >
        {(items) => (
          <Table columns={["Status", "Environment", "Version", "Deployed by", "Deployed", "Links"]}>
            {items.map((deployment) => (
              <Row key={deployment.id}>
                <Cell>
                  <DeploymentStatus state={deployment.state} />
                </Cell>
                <Cell>{deployment.environment}</Cell>
                <Cell wide>
                  <div>
                    {deployment.ref} <CommitLink repo={deployment.repo} sha={deployment.sha} />
                  </div>
                  {deployment.description && <div className="text-muted">{deployment.description}</div>}
                </Cell>
                <Cell>
                  <PersonName person={deployment.createdBy} />
                </Cell>
                <Cell>
                  <TimeAgo at={deployment.createdAt} />
                </Cell>
                <Cell>
                  <span className={LINKS}>
                    <DeploymentLinks deployment={deployment} />
                  </span>
                </Cell>
              </Row>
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
