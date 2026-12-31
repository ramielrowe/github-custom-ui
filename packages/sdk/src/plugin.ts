import type { ComponentType, ReactNode } from "react";
import type { Conclusion, DeploymentState, RepoRef, Run, RunState } from "./api.generated.ts";
import type { Environment } from "./data.ts";
import type { AlertProps } from "./extend.tsx";
import type { StatusProps } from "./status.tsx";
import type { CardProps, CellProps, RowProps, TableProps } from "./ui/boxes.tsx";
import type { ButtonProps } from "./ui/button.tsx";
import type { ConfirmProps } from "./ui/confirm.tsx";
import type { PersonNameProps } from "./ui/facts.tsx";
import type { CheckboxProps, FieldProps, InputProps, SelectProps, TextareaProps } from "./ui/fields.tsx";
import type { DialogProps, MenuProps } from "./ui/popups.tsx";
import type { RepoPageProps } from "./ui/repo-page.tsx";
import type { TabProps, TabsProps } from "./ui/tabs.tsx";

/**
 * The places in standard pages that plugins can add to, with the props that each one passes.
 * A plugin that offers its own slots adds them here with `declare module "@github-custom-ui/sdk"`.
 */
export interface Slots {
  /** Below the repos on the home page. */
  "home.main": object;
  /** In the header, before the signed-in person. */
  "header.end": object;
  /** After the tabs that every page of a repo has. Fill it with a `Tab` that leads to a page of the plugin. */
  "repo.tabs": { repo: RepoRef };
  /** Beside the buttons on the page of a run. `run` is the attempt that the page shows. */
  "run.actions": { run: Run };
  /** Below the jobs on the page of a run. */
  "run.main": { run: Run };
  /** In each environment on the page with a repo's environments. */
  "environment.main": { environment: Environment };
}

/** The parts that a plugin can replace, with the props that each one gets. Plugins can add their own. */
export interface Replaceables {
  /** The frame around every page. `children` is the page. */
  layout: { children: ReactNode };
  "page.home": PageProps<"/">;
  "page.runs": PageProps<"/repos/$owner/$name/runs">;
  "page.run": PageProps<"/repos/$owner/$name/runs/$runId">;
  "page.workflows": PageProps<"/repos/$owner/$name/workflows">;
  "page.workflow": PageProps<"/repos/$owner/$name/workflows/$workflowId">;
  "page.environments": PageProps<"/repos/$owner/$name/environments">;
  "page.deployments": PageProps<"/repos/$owner/$name/deployments">;
  "page.approvals": PageProps<"/approvals">;
  "page.approval": PageProps<"/approvals/$approvalId">;
  /** The state of a run, a job or a step. */
  "run-status": { state: RunState; conclusion: Conclusion | null };
  "deployment-status": { state: DeploymentState };
  /** The frame of every page about one repo, inside the layout. It holds the tabs and the slot `repo.tabs`. */
  "repo-page": RepoPageProps;
  /** What an address without a page shows. */
  "page.not-found": object;

  // The shared components. All pages are made of them, so replacing them changes the look everywhere. A
  // replacement has to pass on all props that it does not use itself, because labels, focus and menus need them.
  "ui.button": ButtonProps;
  "ui.input": InputProps;
  "ui.select": SelectProps;
  "ui.textarea": TextareaProps;
  "ui.checkbox": CheckboxProps;
  "ui.field": FieldProps;
  "ui.card": CardProps;
  "ui.table": TableProps;
  "ui.row": RowProps;
  "ui.cell": CellProps;
  "ui.tabs": TabsProps;
  "ui.tab": TabProps;
  "ui.status": StatusProps;
  "ui.person-name": PersonNameProps;
  "ui.confirm": ConfirmProps;
  "ui.dialog": DialogProps;
  "ui.menu": MenuProps;
  /** Also shows errors before anyone is signed in, so it cannot use `useSession`. */
  "ui.alert": AlertProps;
  /** Also shows before anyone is signed in, so it cannot use `useSession`. */
  "ui.loading": object;
}

type ParamName<Segment extends string> = Segment extends `$${infer Name}` ? Name : never;
type ParamNames<Path extends string> = Path extends `${infer Head}/${infer Rest}`
  ? ParamName<Head> | ParamNames<Rest>
  : ParamName<Path>;

/** The parameters in a path: `{ id: string }` for `/releases/$id`. */
export type PathParams<Path extends string> = { [Name in ParamNames<Path>]: string };

/** What the component of a page gets. */
export interface PageProps<Path extends string> {
  params: PathParams<Path>;
}

export interface Page<Path extends string = string> {
  /** Such as `/releases` or `/releases/$id`. */
  path: Path;
  title: string;
  component: ComponentType<PageProps<Path>>;
  /** Whether the page is in the navigation. A path with parameters cannot be. */
  navigation?: boolean;
}

export interface Plugin {
  /** Lowercase words joined by hyphens. */
  id: string;
  pages?: readonly Page[];
  /** Components for each slot, shown in this order. */
  slots?: { readonly [Name in keyof Slots]?: readonly ComponentType<Slots[Name]>[] };
  /** Only one plugin can replace each part. */
  replace?: { readonly [Name in keyof Replaceables]?: ComponentType<Replaceables[Name]> };
}

/** Describes a plugin. It has to be the default export of the plugin's package. */
export const definePlugin = (plugin: Plugin): Plugin => plugin;

/** Describes a page, and types its `params` from its path. */
export const definePage = <const Path extends string>(page: Page<Path>): Page => page as unknown as Page;
