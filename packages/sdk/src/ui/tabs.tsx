import type { ReactNode } from "react";
import { replaceable } from "../extend.tsx";
import { Link, type Target } from "../navigation.tsx";

export interface TabsProps {
  /** Says what the tabs are for, to people who use a screen reader. */
  label: string;
  /** Each one is a `Tab`. */
  children: ReactNode;
}

/** Links to pages that belong together. */
export const Tabs = replaceable("ui.tabs", ({ label, children }) => (
  <nav aria-label={label} className="mb-6 flex gap-6 overflow-x-auto border-b">
    {children}
  </nav>
));

export type TabProps = Target<string> & { children: ReactNode };

const AnyTab = replaceable("ui.tab", (props) => (
  <Link
    {...props}
    className="border-transparent border-b-2 py-2 text-inherit no-underline hover:border-border aria-[current=page]:border-accent aria-[current=page]:font-semibold"
  />
));

/** One of the `Tabs`. It takes the same page as a `Link`. */
export const Tab = AnyTab as <const Path extends string>(
  props: Target<Path> & { children: ReactNode },
) => ReactNode;
