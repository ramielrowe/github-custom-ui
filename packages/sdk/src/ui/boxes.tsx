import type { ComponentProps, ReactNode } from "react";
import { replaceable } from "../extend.tsx";
import { classNames } from "./class-names.ts";

export type CardProps = ComponentProps<"section">;

/** A box around things that belong together. A heading can be its first child. */
export const Card = replaceable(
  "ui.card",
  ({ className, ...section }) => (
    <section
      {...section}
      className={classNames("rounded-box border p-4 [&>:last-child]:mb-0 [&>h2]:mt-0", className)}
    />
  ),
  { nests: true },
);

export interface TableProps {
  /** The headings. */
  columns: readonly string[];
  /** The rows, as `Row` and `Cell`. */
  children: ReactNode;
}

/** A table that can be scrolled sideways on a small screen. */
export const Table = replaceable("ui.table", ({ columns, children }) => (
  <div className="mb-4 overflow-x-auto">
    <table className="w-full">
      <thead>
        <tr className="border-b">
          {columns.map((column) => (
            <th
              key={column}
              scope="col"
              className="whitespace-nowrap py-2.5 pr-4 text-start font-semibold text-muted text-sm"
            >
              {column}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>{children}</tbody>
    </table>
  </div>
));

export type RowProps = ComponentProps<"tr">;

export const Row = replaceable("ui.row", ({ className, ...row }) => (
  <tr {...row} className={classNames("border-b", className)} />
));

export interface CellProps extends ComponentProps<"td"> {
  /** For the column with the longest text, which may then take several lines. */
  wide?: boolean;
}

export const Cell = replaceable("ui.cell", ({ wide = false, className, ...cell }) => (
  <td
    {...cell}
    className={classNames("py-2.5 pr-4", wide ? "min-w-64 wrap-anywhere" : "whitespace-nowrap", className)}
  />
));
