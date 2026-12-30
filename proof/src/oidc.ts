import { createPublicKey, verify, type JsonWebKey } from "node:crypto";
import type { Fetch } from "./github.ts";

const ISSUER = "https://token.actions.githubusercontent.com";
const CLOCK_SKEW_SECONDS = 30;

export interface RunClaims {
  iss: string;
  aud: string;
  exp: number;
  nbf?: number;
  repository: string;
  ref: string;
  workflow_ref: string;
  event_name: string;
  run_id: string;
  run_attempt: string;
  environment?: string;
}

/** The token may be fine, but it could not be checked just now. */
export class KeysUnavailable extends Error {}

type Jwk = JsonWebKey & { kid?: string };

/** Checks tokens that GitHub Actions gives to a job, so a run can prove which run it is. */
export class OidcVerifier {
  readonly #fetch: Fetch;
  readonly #audience: string;
  #keys: Jwk[] = [];
  #fetchedAt = 0;
  #loading: Promise<void> | undefined;

  constructor(fetchImpl: Fetch, audience: string) {
    this.#fetch = fetchImpl;
    this.#audience = audience;
  }

  async #load(): Promise<void> {
    try {
      const response = await this.#fetch(`${ISSUER}/.well-known/jwks`, { signal: AbortSignal.timeout(10_000) });
      if (!response.ok) throw new Error(`GitHub answered ${response.status}`);
      this.#keys = ((await response.json()) as { keys: Jwk[] }).keys;
      this.#fetchedAt = Date.now();
    } catch (error) {
      throw new KeysUnavailable(`could not load GitHub's signing keys: ${(error as Error).message}`);
    }
  }

  async #key(kid: string): Promise<Jwk> {
    const known = this.#keys.find((key) => key.kid === kid);
    if (known) return known;
    // Anyone can send a made-up key ID, so do not let that trigger a fetch every time.
    if (Date.now() - this.#fetchedAt > 10_000) {
      this.#loading ??= this.#load().finally(() => (this.#loading = undefined));
      await this.#loading;
    }
    const key = this.#keys.find((candidate) => candidate.kid === kid);
    if (!key) throw new Error("unknown signing key");
    return key;
  }

  async verify(token: string, now = Date.now()): Promise<RunClaims> {
    const [head, payload, signature, extra] = token.split(".");
    if (!head || !payload || !signature || extra !== undefined) throw new Error("malformed token");
    const header = JSON.parse(Buffer.from(head, "base64url").toString()) as { alg?: string; kid?: string };
    if (header.alg !== "RS256" || !header.kid) throw new Error("unexpected signing method");

    const key = createPublicKey({ key: await this.#key(header.kid), format: "jwk" });
    if (!verify("RSA-SHA256", Buffer.from(`${head}.${payload}`), key, Buffer.from(signature, "base64url"))) {
      throw new Error("bad signature");
    }

    const claims = JSON.parse(Buffer.from(payload, "base64url").toString()) as RunClaims;
    const seconds = now / 1000;
    if (claims.iss !== ISSUER) throw new Error("wrong issuer");
    if (claims.aud !== this.#audience) throw new Error("wrong audience");
    if (typeof claims.exp !== "number" || claims.exp + CLOCK_SKEW_SECONDS < seconds) throw new Error("expired token");
    if (claims.nbf !== undefined && claims.nbf - CLOCK_SKEW_SECONDS > seconds) throw new Error("token not valid yet");
    return claims;
  }
}
