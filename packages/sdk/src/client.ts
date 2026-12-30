import createFetchClient, { type Client } from "openapi-fetch";
import type { paths } from "./api.generated.ts";

export interface ApiClient extends Client<paths> {
  /** The same client for a page that shows this person. The backend refuses it once someone else signs in. */
  as: (personId: number) => ApiClient;
}

/** Calls the backend that served the page. Every path, parameter and answer is typed by its API. */
export function createClient(
  fetchImpl: typeof fetch = (...args) => fetch(...args),
  personId?: number,
): ApiClient {
  const client = createFetchClient<paths>({
    baseUrl: `${window.location.origin}/api/v1`,
    headers: {
      // The backend refuses changes without this header, because other sites cannot send it.
      "x-custom-ui": "1",
      "x-custom-ui-person": personId,
    },
    fetch: fetchImpl,
  });
  return { ...client, as: (id) => createClient(fetchImpl, id) };
}
