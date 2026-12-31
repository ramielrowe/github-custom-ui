import type { ReactNode } from "react";
import type { RepoRef } from "../api.generated.ts";
import { RegistryContext, useRequired } from "../context.ts";
import { replaceable, Slot } from "../extend.tsx";
import { Link } from "../navigation.tsx";
import { Tab, Tabs } from "./tabs.tsx";

const TABS = [
  ["Runs", "/repos/$owner/$name/runs"],
  ["Workflows", "/repos/$owner/$name/workflows"],
  ["Environments", "/repos/$owner/$name/environments"],
  ["Deployments", "/repos/$owner/$name/deployments"],
] as const;

export interface RepoPageProps {
  repo: RepoRef;
  /** The page. */
  children: ReactNode;
}

/** The frame of every page about one repo, with its tabs. */
export const RepoPage = replaceable("repo-page", ({ repo: { owner, name }, children }) => {
  const { pages } = useRequired(RegistryContext);
  // Without the other parameters of the page, because plugins get it too.
  const repo = { owner, name };
  return (
    <>
      <p className="mb-2">
        <Link to="/">Repos</Link> / {owner}/{name}
      </p>
      <Tabs label="Repo">
        {TABS.filter(([, to]) => pages.some(({ path }) => path === to)).map(([title, to]) => (
          <Tab key={to} to={to} params={repo}>
            {title}
          </Tab>
        ))}
        <Slot name="repo.tabs" props={{ repo }} />
      </Tabs>
      {children}
    </>
  );
});
