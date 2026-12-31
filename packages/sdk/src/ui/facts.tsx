import type { Person, RepoRef } from "../api.generated.ts";
import { useRepo } from "../data.ts";
import { replaceable } from "../extend.tsx";
import { useNow } from "./repeat.ts";
import { duration, timeAgo } from "./time.ts";

/** A person with their picture. GitHub gives null for an account that was deleted. */
export const PersonName = replaceable("ui.person-name", ({ person }) => {
  if (!person) return <span className="text-muted">Deleted account</span>;
  return (
    <span className="inline-flex items-center gap-2 align-top">
      <img src={person.avatarUrl} alt="" width="20" height="20" className="rounded-full" />
      {person.login}
    </span>
  );
});

export interface PersonNameProps {
  person: Person | null;
}

/** How long ago something was. The exact time shows on hover. */
export function TimeAgo({ at }: { at: string }) {
  const now = useNow(true, 30_000);
  return (
    <time dateTime={at} title={new Date(at).toLocaleString()}>
      {timeAgo(Date.parse(at), now)}
    </time>
  );
}

/** How long something took, or has been going on when `to` is null. */
export function Duration({ from, to }: { from: string; to: string | null }) {
  const now = useNow(to === null, 1000);
  return (
    <span className="text-muted tabular-nums">
      {duration(Date.parse(from), to === null ? now : Date.parse(to))}
    </span>
  );
}

/** The short SHA of a commit, with a link to GitHub. */
export function CommitLink({ repo, sha }: { repo: RepoRef; sha: string }) {
  const { data } = useRepo(repo);
  const short = <code>{sha.slice(0, 7)}</code>;
  if (!data) return short;
  return (
    <a className="no-underline hover:underline" href={`${data.url}/commit/${sha}`}>
      {short}
    </a>
  );
}
