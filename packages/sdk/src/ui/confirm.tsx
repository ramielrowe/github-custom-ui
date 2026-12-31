import { useEffect, useRef, useState } from "react";
import { replaceable } from "../extend.tsx";
import { Button } from "./button.tsx";

export interface ConfirmProps {
  /** What the button says, before and after the question. */
  action: string;
  question: string;
  disabled?: boolean;
  onConfirm: () => void;
}

/** A button that asks before it does something. */
export const Confirm = replaceable("ui.confirm", ({ action, question, disabled = false, onConfirm }) => {
  const [asking, setAsking] = useState(false);
  const asked = useRef(false);
  const first = useRef<HTMLButtonElement>(null);
  // The button that had the focus is gone each time.
  useEffect(() => {
    if (asked.current !== asking) first.current?.focus();
    asked.current = asking;
  }, [asking]);

  if (!asking) {
    return (
      <Button ref={first} disabled={disabled} onClick={() => setAsking(true)}>
        {action}
      </Button>
    );
  }
  return (
    // biome-ignore lint/a11y/useSemanticElements: a `fieldset` is for the fields of a form
    <span className="inline-flex flex-wrap items-center gap-2" role="group" aria-label={question}>
      {question}
      <Button ref={first} onClick={() => setAsking(false)}>
        No
      </Button>
      <Button
        variant="primary"
        disabled={disabled}
        onClick={() => {
          setAsking(false);
          onConfirm();
        }}
      >
        Yes, {action.charAt(0).toLowerCase() + action.slice(1)}
      </Button>
    </span>
  );
});
