import type { ReactNode } from "react";

interface Props {
  children: ReactNode;
}

/** A heading, with a state or buttons beside it. */
export const Heading = ({ children }: Props) => (
  <div className="flex flex-wrap items-center gap-x-4 gap-y-2 [&>h1]:m-0 [&>h1]:wrap-anywhere [&>h2]:m-0 [&>h2]:wrap-anywhere">
    {children}
  </div>
);

/** Short facts in one line, or more when there is no room. Each one is an element. */
export const Facts = ({ children }: Props) => (
  <p className="my-4 flex flex-wrap items-center gap-x-4 gap-y-2 text-muted">{children}</p>
);

export const Fact = ({ children }: Props) => (
  <span className="inline-flex items-center gap-1.5">{children}</span>
);

/** A row of buttons and links. */
export const Actions = ({ children }: Props) => (
  <div className="my-3 flex flex-wrap items-center gap-x-4 gap-y-2 [&>[role=alert]]:my-0">{children}</div>
);

/** A row of fields above a list. */
export const Filters = ({ children }: Props) => (
  <div className="mb-4 flex flex-wrap items-end gap-x-4 gap-y-2">{children}</div>
);

/** Something that a person wrote, with its lines as they are. */
export const Comment = ({ children }: Props) => (
  <p className="my-3 whitespace-pre-wrap wrap-anywhere border-s-3 ps-3">{children}</p>
);

/** The fields of a form, one below the other. */
export const FIELDS = "mt-4 grid max-w-120 gap-4";
/** A few links in one line. */
export const LINKS = "flex flex-wrap items-center gap-x-4 gap-y-2";
