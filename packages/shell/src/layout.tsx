import {
  Button,
  Link,
  replaceable,
  Slot,
  useAppTitle,
  useNavigation,
  useSession,
} from "@github-custom-ui/sdk";
import { useState } from "react";

function Person() {
  const { person, signOut } = useSession();
  const [failed, setFailed] = useState(false);
  return (
    <>
      <img src={person.avatarUrl} alt="" width="24" height="24" className="rounded-full" />
      <span>{person.login}</span>
      <Button onClick={() => signOut().catch(() => setFailed(true))}>Sign out</Button>
      {failed && (
        <span role="alert" className="text-danger">
          Signing out failed.
        </span>
      )}
    </>
  );
}

export const Layout = replaceable("layout", ({ children }) => (
  <>
    <header className="flex flex-wrap items-center gap-3 border-b px-6 py-3">
      <strong>{useAppTitle()}</strong>
      <nav className="flex flex-1 flex-wrap gap-4">
        {useNavigation().map(({ path, title }) => (
          <Link
            key={path}
            to={path}
            className="text-inherit no-underline underline-offset-[0.4em] aria-[current=page]:font-semibold aria-[current=page]:underline"
          >
            {title}
          </Link>
        ))}
      </nav>
      <Slot name="header.end" props={{}} />
      <Person />
    </header>
    <main className="mx-auto max-w-page p-6">{children}</main>
  </>
));
