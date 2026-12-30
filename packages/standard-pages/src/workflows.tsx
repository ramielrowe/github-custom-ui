import {
  Link,
  type PageProps,
  useDisableWorkflow,
  useEnableWorkflow,
  useWorkflows,
  type Workflow,
} from "@github-custom-ui/sdk";
import { useCanWrite } from "./hooks.ts";
import { Confirm, Items, Problem, Table } from "./parts.tsx";
import { RepoPage } from "./repo.tsx";

export function Workflows({ params: repo }: PageProps<"/repos/$owner/$name/workflows">) {
  return (
    <RepoPage repo={repo}>
      <h1>Workflows</h1>
      <Items from={useWorkflows(repo)} empty="This repo has no workflows yet.">
        {(workflows) => (
          <Table columns={["Workflow", "File", "State"]}>
            {workflows.map((workflow) => (
              <tr key={workflow.id}>
                <td>
                  <Link
                    to="/repos/$owner/$name/workflows/$workflowId"
                    params={{ ...workflow.repo, workflowId: String(workflow.id) }}
                    className="std-title"
                  >
                    {workflow.name}
                  </Link>
                </td>
                <td>
                  <a href={workflow.url}>{workflow.path}</a>
                </td>
                <td>{workflow.enabled ? "Enabled" : <span className="std-muted">Disabled</span>}</td>
              </tr>
            ))}
          </Table>
        )}
      </Items>
    </RepoPage>
  );
}

/** The button that switches a workflow off or on again. */
export function EnableOrDisable({ workflow }: { workflow: Workflow }) {
  const enable = useEnableWorkflow();
  const disable = useDisableWorkflow();
  const { canWrite, error } = useCanWrite(workflow.repo);
  const target = { repo: workflow.repo, workflowId: workflow.id };
  if (!canWrite) return <Problem error={error} />;
  return (
    <>
      {workflow.enabled && !disable.isSwitchedOff && (
        <Confirm
          key="disable"
          action="Disable"
          question="Disable this workflow for everyone?"
          disabled={disable.isRunning}
          onConfirm={() => disable.run(target)}
        />
      )}
      {!workflow.enabled && !enable.isSwitchedOff && (
        <button key="enable" type="button" disabled={enable.isRunning} onClick={() => enable.run(target)}>
          Enable
        </button>
      )}
      <Problem error={workflow.enabled ? disable.error : enable.error} />
    </>
  );
}
