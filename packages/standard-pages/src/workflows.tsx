import {
  Button,
  Cell,
  Confirm,
  Items,
  Link,
  type PageProps,
  Problem,
  RepoPage,
  Row,
  Table,
  useDisableWorkflow,
  useEnableWorkflow,
  useWorkflows,
  type Workflow,
} from "@github-custom-ui/sdk";
import { useCanWrite } from "./hooks.ts";

export function Workflows({ params: repo }: PageProps<"/repos/$owner/$name/workflows">) {
  return (
    <RepoPage repo={repo}>
      <h1>Workflows</h1>
      <Items from={useWorkflows(repo)} empty="This repo has no workflows yet.">
        {(workflows) => (
          <Table columns={["Workflow", "File", "State"]}>
            {workflows.map((workflow) => (
              <Row key={workflow.id}>
                <Cell>
                  <Link
                    to="/repos/$owner/$name/workflows/$workflowId"
                    params={{ ...workflow.repo, workflowId: String(workflow.id) }}
                    className="font-semibold no-underline hover:underline"
                  >
                    {workflow.name}
                  </Link>
                </Cell>
                <Cell>
                  <a href={workflow.url}>{workflow.path}</a>
                </Cell>
                <Cell>{workflow.enabled ? "Enabled" : <span className="text-muted">Disabled</span>}</Cell>
              </Row>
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
        <Button key="enable" disabled={enable.isRunning} onClick={() => enable.run(target)}>
          Enable
        </Button>
      )}
      <Problem error={workflow.enabled ? disable.error : enable.error} />
    </>
  );
}
