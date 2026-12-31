import {
  Card,
  CommitLink,
  DeploymentStatus,
  type Environment,
  Items,
  Link,
  type PageProps,
  PersonName,
  RepoPage,
  Slot,
  TimeAgo,
  useEnvironments,
} from "@github-custom-ui/sdk";
import { ApprovalSection } from "./approvals.tsx";
import { DeploymentLinks } from "./deployments.tsx";
import { Heading, LINKS } from "./parts.tsx";

export function Environments({ params: repo }: PageProps<"/repos/$owner/$name/environments">) {
  return (
    <RepoPage repo={repo}>
      <h1>Environments</h1>
      <Items from={useEnvironments(repo)} empty="This repo has no environments yet.">
        {(environments) => (
          <div className="mb-4 grid grid-cols-[repeat(auto-fill,minmax(min(20rem,100%),1fr))] gap-4">
            {environments.map((environment) => (
              <EnvironmentCard key={environment.name} environment={environment} />
            ))}
          </div>
        )}
      </Items>
    </RepoPage>
  );
}

function EnvironmentCard({ environment }: { environment: Environment }) {
  const { name, repo, latestDeployment: latest } = environment;
  return (
    <Card>
      <Heading>
        <h2>{name}</h2>
        {latest && <DeploymentStatus state={latest.state} />}
      </Heading>
      {latest ? (
        <>
          <p className="my-4">
            {latest.ref} <CommitLink repo={repo} sha={latest.sha} />
          </p>
          <p className={`my-4 ${LINKS}`}>
            <PersonName person={latest.createdBy} /> <TimeAgo at={latest.createdAt} />
          </p>
        </>
      ) : (
        <p className="my-4 text-muted">Nothing was deployed here yet.</p>
      )}
      <p className={`my-4 ${LINKS}`}>
        {latest && <DeploymentLinks deployment={latest} />}
        <Link to="/repos/$owner/$name/deployments" params={repo} search={{ environment: name }}>
          History
        </Link>
        <a href={environment.url}>View on GitHub</a>
      </p>
      <ApprovalSection environment={environment} />
      <Slot name="environment.main" props={{ environment }} />
    </Card>
  );
}
