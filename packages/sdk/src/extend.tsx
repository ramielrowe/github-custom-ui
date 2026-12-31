import { Component, type ComponentType, createContext, type ReactNode, Suspense, useContext } from "react";
import { RegistryContext, useRequired } from "./context.ts";
import type { Replaceables, Slots } from "./plugin.ts";
import type { Contribution } from "./registry.ts";

interface BoundaryProps {
  plugin: string;
  /** Whether the content includes parts that came from somewhere else. */
  hasOthers?: boolean;
  /** What the content depends on. After an error, it is tried again when any of these change. */
  retryOn: object;
  children: ReactNode;
}

function sameValues(before: object, now: object): boolean {
  const [old, current] = [Object.entries(before), new Map(Object.entries(now))];
  return old.length === current.size && old.every(([name, value]) => Object.is(value, current.get(name)));
}

/** Keeps an error in one plugin's component from taking down the rest of the page. */
export class PluginBoundary extends Component<BoundaryProps, { failed: boolean }> {
  override state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  override componentDidUpdate(before: BoundaryProps) {
    if (this.state.failed && !sameValues(before.retryOn, this.props.retryOn))
      this.setState({ failed: false });
  }

  override render() {
    if (this.state.failed) {
      const { plugin, hasOthers } = this.props;
      return (
        <Alert>
          This part of the plugin “{plugin}”{hasOthers && ", or something inside it,"} failed.
        </Alert>
      );
    }
    // Plugins can load their components with `lazy`.
    return <Suspense fallback={<Loading />}>{this.props.children}</Suspense>;
  }
}

function Contributed({ of, props }: { of: Contribution; props: object }) {
  const Part = of.component;
  return (
    <PluginBoundary plugin={of.plugin} hasOthers={"children" in props} retryOn={props}>
      <Part {...props} />
    </PluginBoundary>
  );
}

/** Shows what plugins added to a slot. */
export function Slot<Name extends keyof Slots>({ name, props }: { name: Name; props: Slots[Name] }) {
  const filled = useRequired(RegistryContext).slots.get(name) ?? [];
  return filled.map((contribution, index) => (
    // biome-ignore lint/suspicious/noArrayIndexKey: what fills a slot never changes while the app runs
    <Contributed key={index} of={contribution} props={props} />
  ));
}

/** The names of the replaced parts around a component. */
const Replaced = createContext<readonly string[]>([]);

/**
 * Makes a component that shows `standard`, unless a plugin replaces it. Inside its own replacement it shows
 * `standard`, so a plugin can add to a part or change only some cases.
 *
 * That includes what it gets as `children`. For a part that can contain others of its kind, set `nests`, and those
 * are replaced too. The replacement can then no longer look into its `children`, because they are wrapped.
 */
export function replaceable<Name extends keyof Replaceables>(
  name: Name,
  standard: ComponentType<Replaceables[Name]>,
  { nests = false } = {},
): ComponentType<Replaceables[Name]> {
  const Standard = standard as ComponentType<object>;
  // biome-ignore lint/correctness/noComponentHookFactories: called once for each part, outside components
  return function Replaceable(props) {
    const replacement = useContext(RegistryContext)?.replacements.get(name);
    const replaced = useContext(Replaced);
    if (!replacement || replaced.includes(name)) return <Standard {...props} />;
    const { children } = props as { children?: ReactNode };
    const given =
      nests && children ? { ...props, children: <Replaced value={replaced}>{children}</Replaced> } : props;
    return (
      <Replaced value={[...replaced, name]}>
        <Contributed of={replacement} props={given} />
      </Replaced>
    );
  };
}

export interface AlertProps {
  children: ReactNode;
}

/** Says that something went wrong. */
export const Alert = replaceable("ui.alert", ({ children }) => (
  <p role="alert" className="my-4 text-danger">
    {children}
  </p>
));

/** Stands in for what is still loading. */
export const Loading = replaceable("ui.loading", () => <p className="my-4">Loading…</p>);
