import { Link, type RepoRef, Slot } from "@github-custom-ui/sdk";
import type { ReactNode } from "react";

const TABS = [
  ["Runs", "/repos/$owner/$name/runs"],
  ["Workflows", "/repos/$owner/$name/workflows"],
  ["Environments", "/repos/$owner/$name/environments"],
  ["Deployments", "/repos/$owner/$name/deployments"],
] as const;

/** The frame of every page about one repo. */
export function RepoPage({ repo: { owner, name }, children }: { repo: RepoRef; children: ReactNode }) {
  // Without the other parameters of the page, because plugins get it too.
  const repo = { owner, name };
  return (
    <>
      <p className="std-repo-name">
        <Link to="/">Repos</Link> / {owner}/{name}
      </p>
      <nav className="std-tabs" aria-label="Repo">
        {TABS.map(([title, to]) => (
          <Link key={to} to={to} params={repo}>
            {title}
          </Link>
        ))}
        <Slot name="repo.tabs" props={{ repo }} />
      </nav>
      {children}
    </>
  );
}
