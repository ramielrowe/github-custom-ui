import { definePage, definePlugin, replaceable } from "@github-custom-ui/sdk";
import { ApprovalDetails, Approvals } from "./approvals.tsx";
import { Deployments } from "./deployments.tsx";
import { Environments } from "./environments.tsx";
import { Home } from "./home.tsx";
import { RunDetails } from "./run.tsx";
import { Runs } from "./runs.tsx";
import { WorkflowDetails } from "./workflow.tsx";
import { Workflows } from "./workflows.tsx";
import "./standard-pages.css";

/** The standard pages. They use only the SDK, like any team's plugin. */
export default definePlugin({
  id: "standard",
  pages: [
    definePage({ path: "/", title: "Repos", navigation: true, component: replaceable("page.home", Home) }),
    definePage({
      path: "/approvals",
      title: "Approvals",
      navigation: true,
      component: replaceable("page.approvals", Approvals),
    }),
    definePage({
      path: "/approvals/$approvalId",
      title: "Approval",
      component: replaceable("page.approval", ApprovalDetails),
    }),
    definePage({
      path: "/repos/$owner/$name/runs",
      title: "Runs",
      component: replaceable("page.runs", Runs),
    }),
    definePage({
      path: "/repos/$owner/$name/runs/$runId",
      title: "Run",
      component: replaceable("page.run", RunDetails),
    }),
    definePage({
      path: "/repos/$owner/$name/workflows",
      title: "Workflows",
      component: replaceable("page.workflows", Workflows),
    }),
    definePage({
      path: "/repos/$owner/$name/workflows/$workflowId",
      title: "Workflow",
      component: replaceable("page.workflow", WorkflowDetails),
    }),
    definePage({
      path: "/repos/$owner/$name/environments",
      title: "Environments",
      component: replaceable("page.environments", Environments),
    }),
    definePage({
      path: "/repos/$owner/$name/deployments",
      title: "Deployments",
      component: replaceable("page.deployments", Deployments),
    }),
  ],
});
