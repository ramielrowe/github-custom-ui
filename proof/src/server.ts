import { createHash, randomBytes } from "node:crypto";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import type { Gate } from "./gate.ts";
import { checksPage, createAppPage, installPage, savedAppPage, setupPage, signInPage } from "./page.ts";
import { UserError, type User } from "./proof.ts";
import { validSignature } from "./webhooks.ts";

const MAX_BODY = 5 * 1024 * 1024;

async function readBody(request: IncomingMessage): Promise<Buffer> {
  const chunks: Buffer[] = [];
  let size = 0;
  for await (const chunk of request as AsyncIterable<Buffer>) {
    size += chunk.length;
    if (size > MAX_BODY) throw new Error("body too large");
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}

function sendJson(response: ServerResponse, status: number, value: unknown): void {
  response.writeHead(status, { "Content-Type": "application/json" }).end(JSON.stringify(value));
}

function handler(run: (request: IncomingMessage, response: ServerResponse) => Promise<void>) {
  return (request: IncomingMessage, response: ServerResponse) => {
    run(request, response).catch((error: Error) => {
      console.error(`Request failed: ${error.message}`);
      if (!response.headersSent) response.writeHead(500);
      response.end();
    });
  };
}

/** The only server that the tunnel exposes. It has two routes and no sign-in. */
export function publicServer(gate: Gate): Server {
  let lastRejection = 0;
  return createServer(
    handler(async (request, response) => {
      const route = `${request.method} ${request.url}`;
      const proof = gate.proof;
      if (!proof) return void response.writeHead(503).end();
      if (route === "POST /webhooks/github") {
        const body = await readBody(request);
        const signature = request.headers["x-hub-signature-256"];
        if (!validSignature(proof.config.webhookSecret, body, signature?.toString())) {
          response.writeHead(401).end();
          // Limited, because anyone who finds the address can send these.
          if (Date.now() - lastRejection > 10_000) {
            lastRejection = Date.now();
            proof.note("Refused a webhook with a wrong signature");
          }
          return;
        }
        const event = String(request.headers["x-github-event"]);
        const delivery = String(request.headers["x-github-delivery"]);
        if (proof.shouldMiss(event, delivery)) return void response.writeHead(503).end();
        response.writeHead(202).end();
        try {
          proof.onWebhook(event, delivery, JSON.parse(body.toString()));
        } catch (error) {
          proof.note(`Could not process ${event}: ${(error as Error).message}`);
        }
        return;
      }
      if (route === "POST /gate/verify") {
        request.resume();
        const token = /^Bearer (\S+)$/i.exec(request.headers.authorization ?? "")?.[1];
        if (!token) return sendJson(response, 401, { error: "missing token" });
        const decision = await proof.verifyRun(token);
        if (decision.outcome === "allow") return sendJson(response, 200, { sha: decision.approval.sha });
        return sendJson(response, decision.outcome === "retry" ? 409 : 403, { error: decision.reason });
      }
      response.writeHead(404).end();
    }),
  );
}

/** The page. It is published to this machine only and must never be put behind the tunnel. */
export function pageServer(gate: Gate, port: number): Server {
  const origin = `http://127.0.0.1:${port}`;
  const redirectUri = `${origin}/auth/callback`;
  const sessions = new Map<string, User>();
  /** Trips to GitHub that have not come back yet: the state, and the sign-in verifier if it is a sign-in. */
  const trips = new Map<string, string | undefined>();

  return createServer(
    handler(async (request, response) => {
      const url = new URL(request.url ?? "/", origin);
      const cookies = Object.fromEntries(
        (request.headers.cookie ?? "").split("; ").map((part) => part.split("=", 2) as [string, string]),
      );
      const setCookie = (name: string, value: string, age: number) =>
        response.appendHeader("Set-Cookie", `${name}=${value}; HttpOnly; SameSite=Lax; Path=/; Max-Age=${age}`);
      const html = (status: number, text: string) =>
        void response
          .writeHead(status, {
            "Content-Type": "text/html; charset=utf-8",
            "Content-Security-Policy":
              "default-src 'none'; style-src 'unsafe-inline'; form-action 'self' https://github.com; frame-ancestors 'none'; base-uri 'none'",
            "Cache-Control": "no-store",
          })
          .end(text);
      const redirect = (location: string) => void response.writeHead(303, { Location: location }).end();
      const startTrip = (verifier?: string) => {
        const state = randomBytes(24).toString("base64url");
        trips.set(state, verifier);
        setCookie("gate_state", state, 3600);
        return state;
      };
      /** Gives the code that GitHub sent back, if this browser is the one that left. */
      const endTrip = (): { code: string; verifier: string | undefined } | undefined => {
        const state = url.searchParams.get("state") ?? "";
        const code = url.searchParams.get("code");
        if (!code || !trips.has(state) || cookies.gate_state !== state) return undefined;
        const verifier = trips.get(state);
        trips.delete(state);
        return { code, verifier };
      };

      // Stops other websites from reaching this page through the browser.
      if (request.headers.host !== `127.0.0.1:${port}`) return void response.writeHead(421).end();
      if (request.method === "POST" && request.headers.origin !== origin) return void response.writeHead(403).end();

      const route = `${request.method} ${url.pathname}`;
      if (!gate.proof && gate.hasApp()) {
        try {
          await gate.resume();
        } catch (error) {
          return html(502, savedAppPage(error as Error));
        }
      }
      const proof = gate.proof;
      if (!proof) {
        const createApp = (status: number, error = "") => {
          // A second tab must not end the trip that the first one started.
          const current = cookies.gate_state;
          html(status, createAppPage(gate, origin, current && trips.has(current) ? current : startTrip(), error));
        };
        if (route === "GET /app/created") {
          const trip = endTrip();
          if (!trip) return createApp(400, "That did not match this browser. If GitHub created an app, delete it there, then try again.");
          try {
            await gate.createApp(trip.code);
            return redirect("/");
          } catch (error) {
            return gate.hasApp() ? html(502, savedAppPage(error as Error)) : createApp(502, (error as Error).message);
          }
        }
        return route === "GET /" ? createApp(200) : void response.writeHead(404).end();
      }

      if (route === "GET /auth/start") {
        const verifier = randomBytes(48).toString("base64url");
        const query = new URLSearchParams({
          client_id: proof.config.clientId,
          redirect_uri: redirectUri,
          state: startTrip(verifier),
          code_challenge: createHash("sha256").update(verifier).digest("base64url"),
          code_challenge_method: "S256",
        });
        return redirect(`https://github.com/login/oauth/authorize?${query}`);
      }
      if (route === "GET /auth/callback") {
        const trip = endTrip();
        if (!trip?.verifier) return html(400, signInPage("Sign-in did not match this browser. Try again."));
        try {
          const session = randomBytes(32).toString("base64url");
          sessions.set(session, await proof.signIn(trip.code, trip.verifier, redirectUri));
          setCookie("gate_session", session, 8 * 60 * 60);
          return redirect("/");
        } catch (error) {
          return html(502, signInPage((error as Error).message));
        }
      }

      const user = sessions.get(cookies.gate_session ?? "");
      if (!user) {
        if (route !== "GET /") return html(401, signInPage());
        try {
          return html(200, (await proof.isInstalled()) ? signInPage() : installPage(gate));
        } catch (error) {
          return html(502, installPage(gate, (error as Error).message));
        }
      }

      const main = (status: number, error = "") =>
        html(status, gate.isSetUp() ? checksPage(proof, user, error) : setupPage(gate, user, error));
      if (route === "GET /") return main(200);
      const form = new URLSearchParams((await readBody(request)).toString());
      try {
        if (route === "POST /setup") {
          await gate.setUp(user, (form.get("token") ?? "").trim());
          return redirect("/");
        }
        if (route === "POST /run") {
          if (!gate.isSetUp()) throw new UserError("Set up the repo first");
          if (proof.progress) throw new UserError("The checks are already running");
          proof.runChecks(user).catch((error: Error) => proof.note(`The checks stopped: ${error.message}`));
          return redirect("/");
        }
      } catch (error) {
        return main(error instanceof UserError ? 400 : 502, (error as Error).message);
      }
      response.writeHead(404).end();
    }),
  );
}
