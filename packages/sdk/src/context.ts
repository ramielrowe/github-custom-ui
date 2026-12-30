import type { QueryClient } from "@tanstack/react-query";
import { type Context, createContext, useContext } from "react";
import type { ActionName, Person } from "./api.generated.ts";
import type { ApiClient } from "./client.ts";
import type { Registry } from "./registry.ts";

export interface SignedIn {
  person: Person;
  /** The GitHub organization that this deployment serves. */
  organization: string;
  disabledActions: readonly ActionName[];
  signOut: () => Promise<void>;
}

/**
 * The SDK passes its query client along itself. A plugin can then use TanStack Query for its own data,
 * with its own provider, and the SDK's hooks still find theirs.
 */
export interface Data {
  api: ApiClient;
  queries: QueryClient;
}

export const RegistryContext = createContext<Registry | null>(null);
export const DataContext = createContext<Data | null>(null);
export const SessionContext = createContext<SignedIn | null>(null);

export function useRequired<T>(context: Context<T | null>): T {
  const value = useContext(context);
  if (value === null) throw new Error("This part of the SDK works only inside the app, for signed-in people");
  return value;
}

/** Who is signed in. */
export function useSession(): Omit<SignedIn, "disabledActions"> {
  const { person, organization, signOut } = useRequired(SessionContext);
  return { person, organization, signOut };
}
