import type { ComponentProps } from "react";
import { replaceable } from "../extend.tsx";
import { classNames } from "./class-names.ts";

export interface ButtonProps extends ComponentProps<"button"> {
  /** `primary` is for the most important button of a page or a form. */
  variant?: "standard" | "primary";
}

const VARIANTS = {
  standard: "bg-background enabled:hover:bg-raised",
  primary: "border-transparent bg-primary text-on-primary enabled:hover:bg-primary-hover",
};

/** A button. It does not send a form, unless its `type` is `submit`. */
export const Button = replaceable("ui.button", ({ variant = "standard", className, ...button }) => (
  <button
    type="button"
    {...button}
    className={classNames(
      "min-h-8.5 max-w-full cursor-pointer rounded-control border px-3 py-1 disabled:cursor-default disabled:opacity-60",
      VARIANTS[variant],
      className,
    )}
  />
));
