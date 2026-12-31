import { type ComponentProps, type ReactNode, useId, useState } from "react";
import { replaceable } from "../extend.tsx";
import { classNames } from "./class-names.ts";

export type InputProps = ComponentProps<"input">;
export type SelectProps = ComponentProps<"select">;
export type TextareaProps = ComponentProps<"textarea">;

const CONTROL = "min-h-8.5 max-w-full rounded-control border bg-background px-3 py-1";

/** A field for one line of text, a number or a date. For a checkbox, use `Checkbox`. */
export const Input = replaceable("ui.input", ({ className, ...input }) => (
  <input {...input} className={classNames(CONTROL, className)} />
));

export const Select = replaceable("ui.select", ({ className, ...select }) => (
  <select {...select} className={classNames(CONTROL, className)} />
));

export const Textarea = replaceable("ui.textarea", ({ className, ...textarea }) => (
  <textarea {...textarea} className={classNames(CONTROL, className)} />
));

export interface CheckboxProps extends Omit<InputProps, "type"> {
  /** The text beside the checkbox. */
  children: ReactNode;
}

export const Checkbox = replaceable("ui.checkbox", ({ children, className, ...input }) => (
  <label className={classNames("flex items-center gap-2", className)}>
    <input {...input} type="checkbox" />
    {children}
  </label>
));

export interface FieldProps {
  label: ReactNode;
  /** One `Input`, `Select` or `Textarea`. */
  children: ReactNode;
  className?: string;
}

/** A field with its label above it. */
export const Field = replaceable("ui.field", ({ label, children, className }) => (
  // biome-ignore lint/a11y/noLabelWithoutControl: the field is in `children`
  <label className={classNames("grid gap-1 text-sm", className)}>
    {label}
    {children}
  </label>
));

export interface TextFilterProps {
  label: string;
  value: string | undefined;
  onChange: (value: string) => void;
  suggestions?: readonly string[];
}

/** A text field that takes effect when the person leaves it or presses Enter, not with each letter. */
export function TextFilter({ label, value = "", onChange, suggestions }: TextFilterProps) {
  const [draft, setDraft] = useState({ text: value, for: value });
  const list = useId();
  // The value can also change from outside, such as with the back button.
  if (draft.for !== value) setDraft({ text: value, for: value });
  const apply = () => {
    if (draft.text.trim() !== value) onChange(draft.text.trim());
  };
  return (
    <>
      <Field label={label}>
        <Input
          type="search"
          value={draft.text}
          list={suggestions && list}
          onChange={(event) => setDraft({ ...draft, text: event.target.value })}
          onBlur={apply}
          onKeyDown={(event) => event.key === "Enter" && apply()}
        />
      </Field>
      {suggestions && (
        <datalist id={list}>
          {[...new Set(suggestions)].map((suggestion) => (
            <option key={suggestion} value={suggestion} />
          ))}
        </datalist>
      )}
    </>
  );
}
