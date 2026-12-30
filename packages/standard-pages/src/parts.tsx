import {
  type ApiError,
  type Loaded,
  type LoadedList,
  type Person,
  type RepoRef,
  useRepo,
} from "@github-custom-ui/sdk";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { useNow } from "./hooks.ts";
import { duration, timeAgo } from "./time.ts";

/** Says why something failed, and offers to try again. Shows nothing without an error. */
export function Problem({ error, retry }: { error: ApiError | null; retry?: () => void }) {
  if (!error) return null;
  return (
    <p role="alert">
      {error.message}
      {error.retryAt && ` Try again after ${error.retryAt.toLocaleTimeString()}.`}
      {retry && (
        <>
          {" "}
          <button type="button" onClick={retry}>
            Try again
          </button>
        </>
      )}
    </p>
  );
}

/** Shows how loading goes. `children` shows the data, once there is some. */
export function Load<T>({ from, children }: { from: Loaded<T>; children: (data: T) => ReactNode }) {
  return (
    <>
      <Problem error={from.error} retry={from.refetch} />
      {from.isLoading && <p>Loading…</p>}
      {from.data !== undefined && children(from.data)}
    </>
  );
}

interface ItemsProps<T> {
  from: LoadedList<T>;
  /** What to say when there are none. */
  empty: ReactNode;
  children: (items: T[]) => ReactNode;
}

/** Like `Load`, for a list that comes in parts. */
export function Items<T>({ from, empty, children }: ItemsProps<T>) {
  return (
    <Load from={from}>
      {(items) => (
        <>
          {items.length > 0 ? children(items) : !from.hasMore && <p className="std-muted">{empty}</p>}
          {from.hasMore && (
            <button type="button" onClick={from.loadMore} disabled={from.isLoadingMore}>
              Show more
            </button>
          )}
        </>
      )}
    </Load>
  );
}

/** A table that can be scrolled sideways on a small screen. */
export function Table({ columns, children }: { columns: readonly string[]; children: ReactNode }) {
  return (
    <div className="std-table">
      <table>
        <thead>
          <tr>
            {columns.map((column) => (
              <th key={column} scope="col">
                {column}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>{children}</tbody>
      </table>
    </div>
  );
}

interface TextFilterProps {
  label: string;
  value: string | undefined;
  onChange: (value: string) => void;
  suggestions?: readonly string[];
}

/** A text field that takes effect when the person leaves it or presses Enter, not with each letter. */
export function TextFilter({ label, value = "", onChange, suggestions }: TextFilterProps) {
  const [draft, setDraft] = useState({ text: value, for: value });
  // The value can also change from outside, such as with the back button.
  if (draft.for !== value) setDraft({ text: value, for: value });
  const apply = () => {
    if (draft.text.trim() !== value) onChange(draft.text.trim());
  };
  const list = `suggestions-${label.replaceAll(" ", "-").toLowerCase()}`;
  return (
    <label className="std-field">
      {label}
      <input
        type="search"
        value={draft.text}
        list={suggestions && list}
        onChange={(event) => setDraft({ ...draft, text: event.target.value })}
        onBlur={apply}
        onKeyDown={(event) => event.key === "Enter" && apply()}
      />
      {suggestions && (
        <datalist id={list}>
          {[...new Set(suggestions)].map((suggestion) => (
            <option key={suggestion} value={suggestion} />
          ))}
        </datalist>
      )}
    </label>
  );
}

interface ConfirmProps {
  /** What the button says, before and after the question. */
  action: string;
  question: string;
  disabled?: boolean;
  onConfirm: () => void;
}

/** A button that asks before it does something. */
export function Confirm({ action, question, disabled = false, onConfirm }: ConfirmProps) {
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
      <button ref={first} type="button" disabled={disabled} onClick={() => setAsking(true)}>
        {action}
      </button>
    );
  }
  return (
    // biome-ignore lint/a11y/useSemanticElements: a `fieldset` is for the fields of a form
    <span className="std-confirm" role="group" aria-label={question}>
      {question}
      <button ref={first} type="button" onClick={() => setAsking(false)}>
        No
      </button>
      <button
        type="button"
        className="primary"
        disabled={disabled}
        onClick={() => {
          setAsking(false);
          onConfirm();
        }}
      >
        Yes, {action.charAt(0).toLowerCase() + action.slice(1)}
      </button>
    </span>
  );
}

export function By({ person }: { person: Person | null }) {
  if (!person) return <span className="std-muted">Deleted account</span>;
  return (
    <span className="std-person">
      <img src={person.avatarUrl} alt="" width="20" height="20" />
      {person.login}
    </span>
  );
}

/** How long ago something was. The exact time shows on hover. */
export function Ago({ at }: { at: string }) {
  const now = useNow(true, 30_000);
  return (
    <time dateTime={at} title={new Date(at).toLocaleString()}>
      {timeAgo(Date.parse(at), now)}
    </time>
  );
}

/** How long something took, or has been going on when `to` is null. */
export function Took({ from, to }: { from: string; to: string | null }) {
  const now = useNow(to === null, 1000);
  return <span className="std-took">{duration(Date.parse(from), to === null ? now : Date.parse(to))}</span>;
}

export function Commit({ repo, sha }: { repo: RepoRef; sha: string }) {
  const { data } = useRepo(repo);
  const short = <code>{sha.slice(0, 7)}</code>;
  return data ? (
    <a className="std-commit" href={`${data.url}/commit/${sha}`}>
      {short}
    </a>
  ) : (
    short
  );
}
