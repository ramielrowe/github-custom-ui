import { createSign } from "node:crypto";

export type Fetch = typeof fetch;

export class GitHubError extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

/** A short-lived token that proves we are the app. Only used for webhook settings and replays. */
export function appJwt(appId: string, privateKey: string, now = Date.now()): string {
  const encode = (value: object) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const seconds = Math.floor(now / 1000);
  const body = `${encode({ alg: "RS256", typ: "JWT" })}.${encode({ iat: seconds - 60, exp: seconds + 540, iss: appId })}`;
  return `${body}.${createSign("RSA-SHA256").update(body).sign(privateKey, "base64url")}`;
}

export class GitHub {
  readonly #fetch: Fetch;
  constructor(fetchImpl: Fetch) {
    this.#fetch = fetchImpl;
  }

  async raw(token: string | undefined, method: string, path: string, body?: unknown): Promise<Response> {
    return this.#fetch(`https://api.github.com${path}`, {
      method,
      redirect: "manual",
      signal: AbortSignal.timeout(20_000),
      headers: {
        Accept: "application/vnd.github+json",
        ...(token === undefined ? {} : { Authorization: `Bearer ${token}` }),
        "User-Agent": "actions-gate-proof",
        "X-GitHub-Api-Version": "2022-11-28",
        ...(body === undefined ? {} : { "Content-Type": "application/json" }),
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
  }

  async json<T>(token: string | undefined, method: string, path: string, body?: unknown): Promise<T> {
    const response = await this.raw(token, method, path, body);
    const text = await response.text();
    if (!response.ok) {
      let message = text.slice(0, 200);
      try {
        message = (JSON.parse(text) as { message?: string }).message ?? message;
      } catch {
        // Not JSON. Keep the raw text.
      }
      throw new GitHubError(response.status, `GitHub answered ${response.status} to ${method} ${path.replace(/(app-manifests\/)[^/]+/, "$1…")}: ${message}`);
    }
    return (text ? JSON.parse(text) : undefined) as T;
  }

  /** Like json, but gives undefined when GitHub says that the thing does not exist. */
  async find<T>(token: string, path: string): Promise<T | undefined> {
    try {
      return await this.json<T>(token, "GET", path);
    } catch (error) {
      if (error instanceof GitHubError && error.status === 404) return undefined;
      throw error;
    }
  }

  /** Swaps the sign-in code for a user token. */
  async exchangeCode(input: Record<string, string>): Promise<string> {
    const response = await this.#fetch("https://github.com/login/oauth/access_token", {
      method: "POST",
      signal: AbortSignal.timeout(20_000),
      headers: { Accept: "application/json", "Content-Type": "application/json" },
      body: JSON.stringify(input),
    });
    const result = (await response.json()) as { access_token?: string; error?: string };
    // Never include the whole response in an error: it can hold tokens.
    if (!result.access_token) throw new Error(`Sign-in failed: ${result.error ?? response.status}`);
    return result.access_token;
  }
}
