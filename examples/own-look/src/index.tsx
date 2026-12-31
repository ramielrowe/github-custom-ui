import {
  Button,
  Dialog,
  definePlugin,
  Link,
  Load,
  Menu,
  type Replaceables,
  Slot,
  useAppTitle,
  useNavigation,
  useRepos,
  useSession,
} from "@github-custom-ui/sdk";
import { useState } from "react";

// A plugin like this gives the whole app its own look. `theme.css` sets colors, fonts and corners, and the
// components below take the place of standard ones on every page.

/** Replaces the header at the top with a bar on the side. */
function Layout({ children }: Replaceables["layout"]) {
  const { person, organization, signOut } = useSession();
  const [failed, setFailed] = useState(false);
  return (
    <div className="grid min-h-dvh grid-cols-[minmax(0,1fr)] content-start md:grid-cols-[14rem_minmax(0,1fr)] md:content-stretch">
      <header className="flex flex-wrap items-center gap-4 border-accent border-t-4 bg-sidebar p-4 md:flex-col md:items-stretch md:border-t-0 md:border-l-4">
        <div>
          <strong className="text-accent">{useAppTitle()}</strong>
          <div className="text-muted text-sm">{organization}</div>
        </div>
        <nav className="flex flex-1 gap-1 md:flex-col">
          {useNavigation().map(({ path, title }) => (
            <Link
              key={path}
              to={path}
              className="px-3 py-1.5 text-inherit no-underline hover:bg-raised aria-[current=page]:bg-accent aria-[current=page]:text-background"
            >
              {title}
            </Link>
          ))}
        </nav>
        <Slot name="header.end" props={{}} />
        <Menu
          label={person.login}
          items={[{ label: "Sign out", onSelect: () => signOut().catch(() => setFailed(true)) }]}
        />
        {failed && <span role="alert">Signing out failed.</span>}
      </header>
      <main className="w-full max-w-page p-6">{children}</main>
    </div>
  );
}

const STATUS_COLORS = {
  neutral: "bg-border text-foreground",
  success: "bg-success text-background",
  danger: "bg-danger text-background",
  attention: "bg-attention text-background",
};

/** Replaces the dot of every status with a filled label. */
function Status({ tone = "neutral", active = false, children }: Replaceables["ui.status"]) {
  return (
    <span
      className={`inline-block whitespace-nowrap px-2 font-bold text-xs uppercase leading-5 ${STATUS_COLORS[tone]} ${active ? "motion-safe:animate-pulse" : ""}`}
    >
      {children}
    </span>
  );
}

/** Asks in a window, where the standard one asks in the line. */
function Confirm({ action, question, disabled = false, onConfirm }: Replaceables["ui.confirm"]) {
  const [asking, setAsking] = useState(false);
  const confirm = () => {
    setAsking(false);
    onConfirm();
  };
  return (
    <>
      <Button disabled={disabled} onClick={() => setAsking(true)}>
        {action}
      </Button>
      <Dialog open={asking} onClose={() => setAsking(false)} title={question}>
        <Button variant="primary" disabled={disabled} onClick={confirm}>
          {action}
        </Button>
      </Dialog>
    </>
  );
}

/** Replaces the table on the home page with tiles. */
function Home() {
  const repos = useRepos();
  return (
    <>
      <h1>Repos</h1>
      <Load from={repos}>
        {(items) => (
          <ul className="grid grid-cols-[repeat(auto-fill,minmax(min(16rem,100%),1fr))] gap-4">
            {items.map(({ id, owner, name, access }) => (
              <li key={id}>
                <Link
                  to="/repos/$owner/$name/runs"
                  params={{ owner, name }}
                  className="block border bg-raised p-4 text-inherit no-underline hover:border-accent"
                >
                  <strong className="wrap-anywhere">{name}</strong>
                  <div className="text-muted text-sm">Your access: {access}</div>
                </Link>
              </li>
            ))}
          </ul>
        )}
      </Load>
      {repos.hasMore && (
        <Button className="mt-4" onClick={repos.loadMore} disabled={repos.isLoadingMore}>
          Show more
        </Button>
      )}
      <Slot name="home.main" props={{}} />
    </>
  );
}

export default definePlugin({
  id: "own-look",
  replace: { layout: Layout, "ui.status": Status, "ui.confirm": Confirm, "page.home": Home },
});
