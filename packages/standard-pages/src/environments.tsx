import {
  DeploymentStatus,
  type Environment,
  Link,
  type PageProps,
  Slot,
  useEnvironments,
} from "@github-custom-ui/sdk";
import { ApprovalSection } from "./approvals.tsx";
import { DeploymentLinks } from "./deployments.tsx";
import { Ago, By, Commit, Items } from "./parts.tsx";
import { RepoPage } from "./repo.tsx";

export function Environments({ params: repo }: PageProps<"/repos/$owner/$name/environments">) {
  return (
    <RepoPage repo={repo}>
      <h1>Environments</h1>
      <Items from={useEnvironments(repo)} empty="This repo has no environments yet.">
        {(environments) => (
          <div className="std-cards">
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
    <section className="std-card">
      <div className="std-heading">
        <h2>{name}</h2>
        {latest && <DeploymentStatus state={latest.state} />}
      </div>
      {latest ? (
        <>
          <p>
            {latest.ref} <Commit repo={repo} sha={latest.sha} />
          </p>
          <p className="std-links">
            <By person={latest.createdBy} /> <Ago at={latest.createdAt} />
          </p>
        </>
      ) : (
        <p className="std-muted">Nothing was deployed here yet.</p>
      )}
      <p className="std-links">
        {latest && <DeploymentLinks deployment={latest} />}
        <Link to="/repos/$owner/$name/deployments" params={repo} search={{ environment: name }}>
          History
        </Link>
        <a href={environment.url}>View on GitHub</a>
      </p>
      <ApprovalSection environment={environment} />
      <Slot name="environment.main" props={{ environment }} />
    </section>
  );
}
