import type { Fetch } from "./github.ts";

/** Asks cloudflared for the public address that it was given, or undefined if it has none yet. */
export async function tunnelUrl(metricsUrl: string, fetchImpl: Fetch = fetch): Promise<string | undefined> {
  try {
    const signal = AbortSignal.timeout(5_000);
    if (!(await fetchImpl(`${metricsUrl}/ready`, { signal })).ok) return undefined;
    const { hostname } = (await (await fetchImpl(`${metricsUrl}/quicktunnel`, { signal })).json()) as { hostname?: string };
    if (!hostname) return undefined;
    return new URL(hostname.startsWith("https://") ? hostname : `https://${hostname}`).origin;
  } catch {
    return undefined;
  }
}
