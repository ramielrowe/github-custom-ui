import { Link, replaceable, Slot, useNavigation, useSession } from "@github-custom-ui/sdk";
import { useState } from "react";

function Person() {
  const { person, signOut } = useSession();
  const [failed, setFailed] = useState(false);
  return (
    <>
      <img src={person.avatarUrl} alt="" width="24" height="24" />
      <span>{person.login}</span>
      <button type="button" onClick={() => signOut().catch(() => setFailed(true))}>
        Sign out
      </button>
      {failed && <span role="alert">Signing out failed.</span>}
    </>
  );
}

export const Layout = replaceable("layout", ({ children }) => (
  <>
    <header className="header">
      <strong>GitHub Custom UI</strong>
      <nav>
        {useNavigation().map(({ path, title }) => (
          <Link key={path} to={path}>
            {title}
          </Link>
        ))}
      </nav>
      <Slot name="header.end" props={{}} />
      <Person />
    </header>
    <main>{children}</main>
  </>
));

export const SignIn = replaceable("page.sign-in", ({ signInUrl }) => (
  <main className="sign-in">
    <title>Sign in · GitHub Custom UI</title>
    <h1>GitHub Custom UI</h1>
    <p>You are not signed in.</p>
    <a className="button" href={signInUrl}>
      Sign in with GitHub
    </a>
  </main>
));
