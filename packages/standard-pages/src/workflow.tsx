import {
  defineFilters,
  type InputValue,
  type PageProps,
  params as param,
  type RepoRef,
  useFilters,
  useGitHub,
  useNavigate,
  useRuns,
  useStartWorkflow,
  useWorkflowForm,
  useWorkflows,
  type WorkflowForm,
  type WorkflowInput,
} from "@github-custom-ui/sdk";
import { type FormEvent, useState } from "react";
import { useAll } from "./hooks.ts";
import { Items, Load, Problem, TextFilter } from "./parts.tsx";
import { RepoPage } from "./repo.tsx";
import { RunTable } from "./runs.tsx";
import { EnableOrDisable } from "./workflows.tsx";

const filters = defineFilters({ ref: param.text() });

/** A page to start a workflow, with its latest runs. */
export function WorkflowDetails({ params }: PageProps<"/repos/$owner/$name/workflows/$workflowId">) {
  const repo = { owner: params.owner, name: params.name };
  const workflowId = Number(params.workflowId);
  const [{ ref }, change] = useFilters(filters);
  const workflows = useAll(useWorkflows(repo));
  const workflow = workflows.data?.find(({ id }) => id === workflowId);
  const form = useWorkflowForm(repo, workflowId, { ref });
  const runs = useRuns(repo, { workflowId });
  return (
    <RepoPage repo={repo}>
      <div className="std-heading">
        <h1>{workflow?.name ?? "Workflow"}</h1>
        {workflow && <EnableOrDisable workflow={workflow} />}
      </div>
      <p className="std-muted">
        {workflow && <a href={workflow.url}>{workflow.path}</a>}
        {workflow?.enabled === false && " This workflow is disabled."}
      </p>
      <Problem error={workflows.error} retry={workflows.refetch} />

      <section className="std-card">
        <h2>Start a run</h2>
        <RefField repo={repo} value={ref ?? form.data?.ref} onChange={(ref) => change({ ref })} />
        <Load from={form}>
          {(form) =>
            form.canStart.allowed ? (
              // Another branch can have other fields, so it starts with a new form.
              <StartForm key={form.ref} repo={repo} workflowId={workflowId} form={form} />
            ) : (
              <p className="std-muted">{form.canStart.reason}.</p>
            )
          }
        </Load>
      </section>

      <h2>Runs</h2>
      <Items from={runs} empty="This workflow has no runs yet.">
        {(items) => <RunTable runs={items} />}
      </Items>
    </RepoPage>
  );
}

const onGitHub = ({ owner, name }: RepoRef) =>
  `/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}`;

interface RefFieldProps {
  repo: RepoRef;
  value: string | undefined;
  onChange: (ref: string) => void;
}

/** Takes one of the first 100 branches from a list, or the name of any branch or tag. */
function RefField({ repo, value = "", onChange }: RefFieldProps) {
  const [typing, setTyping] = useState(false);
  const { data } = useGitHub(`${onGitHub(repo)}/branches?per_page=100`);
  const branches = Array.isArray(data?.data) ? data.data.map(({ name }: { name: string }) => name) : [];
  if (typing) return <TextFilter label="Branch or tag" value={value} onChange={onChange} />;
  const other = "\n";
  return (
    <label className="std-field">
      Branch or tag
      <select
        value={value}
        onChange={({ target }) => (target.value === other ? setTyping(true) : onChange(target.value))}
      >
        {!branches.includes(value) && <option value={value}>{value}</option>}
        {branches.map((branch) => (
          <option key={branch} value={branch}>
            {branch}
          </option>
        ))}
        <option value={other}>Type another name…</option>
      </select>
    </label>
  );
}

interface StartFormProps {
  repo: RepoRef;
  workflowId: number;
  form: WorkflowForm;
}

function StartForm({ repo, workflowId, form }: StartFormProps) {
  const start = useStartWorkflow();
  const navigate = useNavigate();
  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const inputs = readInputs(form.inputs, new FormData(event.currentTarget));
    const started = await start.run({ repo, workflowId, ref: form.ref, inputs });
    if (!started.ok) return;
    navigate({
      to: "/repos/$owner/$name/runs/$runId",
      params: { ...repo, runId: String(started.data.runId) },
    });
  };
  return (
    <form className="std-start" onSubmit={submit}>
      {form.inputs.map((input) => (
        <InputControl key={input.name} repo={repo} input={input} />
      ))}
      <div>
        <button type="submit" className="primary" disabled={start.isRunning}>
          Start on {form.ref}
        </button>
      </div>
      <Problem error={start.error} />
    </form>
  );
}

/** What the person filled in. An input that is left out gets its default from GitHub. */
export function readInputs(inputs: readonly WorkflowInput[], values: FormData): Record<string, InputValue> {
  return Object.fromEntries(
    inputs.flatMap(({ name, field }): [string, InputValue][] => {
      const value = values.get(name);
      if (field.type === "boolean") return [[name, value !== null]];
      const text = typeof value === "string" ? value : "";
      // Clearing a field that has a default is a choice too.
      if (text === "" && field.default === null) return [];
      // JavaScript rounds long numbers, but GitHub still knows the exact default.
      const isRounded = Math.abs(Number(text)) > Number.MAX_SAFE_INTEGER && text === String(field.default);
      if (field.type === "number" && isRounded) return [];
      // Numbers stay text, because GitHub takes them that way and a long one would not fit.
      return [[name, text]];
    }),
  );
}

function InputControl({ repo, input }: { repo: RepoRef; input: WorkflowInput }) {
  const { name, description, field } = input;
  // GitHub refuses an empty value for these if they have a default.
  const required = input.required || (field.type !== "string" && field.default !== null);
  const label = (
    <span>
      {description || name}
      {input.required && field.type !== "boolean" && <span className="std-muted"> (required)</span>}
    </span>
  );
  if (field.type === "boolean") {
    return (
      <label className="std-checkbox">
        <input type="checkbox" name={name} defaultChecked={field.default} />
        {label}
      </label>
    );
  }
  const common = { name, required, defaultValue: String(field.default ?? "") };
  return (
    // biome-ignore lint/a11y/noLabelWithoutControl: each kind of field has one
    <label className="std-field">
      {label}
      {/* A text field would silently join the lines. */}
      {field.type === "string" &&
        (common.defaultValue.includes("\n") ? (
          <textarea rows={4} {...common} />
        ) : (
          <input type="text" {...common} />
        ))}
      {field.type === "number" && <input type="number" step="any" {...common} />}
      {field.type === "choice" && <Choice options={field.options} {...common} />}
      {field.type === "environment" && <EnvironmentChoice repo={repo} {...common} />}
    </label>
  );
}

interface ChoiceProps {
  name: string;
  required: boolean;
  defaultValue: string;
}

function Choice({ options, defaultValue, ...select }: ChoiceProps & { options: readonly string[] }) {
  return (
    <select {...select} defaultValue={defaultValue}>
      {!options.includes(defaultValue) && <option value={defaultValue}>{defaultValue}</option>}
      {options.map((option) => (
        <option key={option} value={option}>
          {option}
        </option>
      ))}
    </select>
  );
}

/**
 * A list of the environments, or a text field when there are too many or they cannot be loaded. It reads only
 * their names, because `useEnvironments` asks GitHub for the deployments of each one too.
 */
function EnvironmentChoice({ repo, ...choice }: ChoiceProps & { repo: RepoRef }) {
  const { data, isLoading } = useGitHub(`${onGitHub(repo)}/environments?per_page=100`);
  if (isLoading) {
    // Being required and empty, it keeps the person from starting before it is ready.
    return (
      <select required aria-busy="true">
        <option value="">Loading…</option>
      </select>
    );
  }
  const list = (data?.data as { environments?: { name: string }[] } | undefined)?.environments;
  if (!list || data?.nextPath) return <input type="text" {...choice} />;
  return <Choice options={list.map(({ name }) => name)} {...choice} />;
}
