import createFetchClient, { type Client } from "openapi-fetch";
import type { paths } from "./api.generated.ts";

export type ApiClient = Client<paths>;

/** Calls the backend that served the page. Every path, parameter and answer is typed by its API. */
export function createClient(fetchImpl: typeof fetch = (...args) => fetch(...args)): ApiClient {
  return createFetchClient<paths>({
    baseUrl: `${window.location.origin}/api/v1`,
    // The backend refuses changes without this header, because other sites cannot send it.
    headers: { "x-custom-ui": "1" },
    fetch: fetchImpl,
  });
}
