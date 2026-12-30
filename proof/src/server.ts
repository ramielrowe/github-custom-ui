import { createHash, randomBytes } from "node:crypto";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import { GitHubError } from "./github.ts";
import { mainPage, signInPage } from "./page.ts";
import { UserError, type Proof, type User } from "./proof.ts";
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
export function publicServer(proof: Proof): Server {
  let lastRejection = 0;
  return createServer(
    handler(async (request, response) => {
      const route = `${request.method} ${request.url}`;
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
        // Answer first: GitHub counts anything over 10 seconds as a failure.
        response.writeHead(202).end();
        const event = String(request.headers["x-github-event"]);
        const delivery = String(request.headers["x-github-delivery"]);
        try {
          await proof.onWebhook(event, delivery, JSON.parse(body.toString()));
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

/** The page. It listens on this machine only and must never be put behind the tunnel. */
export function pageServer(proof: Proof, port: number): Server {
  const origin = `http://127.0.0.1:${port}`;
  const redirectUri = `${origin}/auth/callback`;
  const sessions = new Map<string, User>();
  const signIns = new Map<string, string>();

  return createServer(
    handler(async (request, response) => {
      const url = new URL(request.url ?? "/", origin);
      const cookies = Object.fromEntries(
        (request.headers.cookie ?? "").split("; ").map((part) => part.split("=", 2) as [string, string]),
      );
      const setCookie = (name: string, value: string, age: number) =>
        response.appendHeader("Set-Cookie", `${name}=${value}; HttpOnly; SameSite=Lax; Path=/; Max-Age=${age}`);
      const html = (status: number, text: string) =>
        response
          .writeHead(status, {
            "Content-Type": "text/html; charset=utf-8",
            "Content-Security-Policy":
              "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
            "Cache-Control": "no-store",
          })
          .end(text);
      const redirect = (location: string) => response.writeHead(303, { Location: location }).end();

      // Stops other websites from reaching this page through the browser.
      if (request.headers.host !== `127.0.0.1:${port}`) return void response.writeHead(421).end();
      if (request.method === "POST" && request.headers.origin !== origin) return void response.writeHead(403).end();

      const route = `${request.method} ${url.pathname}`;
      if (route === "GET /auth/start") {
        const state = randomBytes(24).toString("base64url");
        const verifier = randomBytes(48).toString("base64url");
        signIns.set(state, verifier);
        setCookie("gate_state", state, 600);
        const query = new URLSearchParams({
          client_id: proof.config.clientId,
          redirect_uri: redirectUri,
          state,
          code_challenge: createHash("sha256").update(verifier).digest("base64url"),
          code_challenge_method: "S256",
        });
        return void redirect(`https://github.com/login/oauth/authorize?${query}`);
      }
      if (route === "GET /auth/callback") {
        const state = url.searchParams.get("state") ?? "";
        const verifier = signIns.get(state);
        signIns.delete(state);
        const code = url.searchParams.get("code");
        if (!verifier || !code || cookies.gate_state !== state) {
          return void html(400, signInPage("Sign-in did not match this browser. Try again."));
        }
        try {
          const session = randomBytes(32).toString("base64url");
          sessions.set(session, await proof.signIn(code, verifier, redirectUri));
          setCookie("gate_session", session, 8 * 60 * 60);
          return void redirect("/");
        } catch (error) {
          return void html(502, signInPage((error as Error).message));
        }
      }

      const user = sessions.get(cookies.gate_session ?? "");
      if (!user) return void html(route === "GET /" ? 200 : 401, signInPage());
      if (route === "GET /") return void html(200, mainPage(proof, user));
      if (route === "GET /results.json") return sendJson(response, 200, proof.results);

      const form = new URLSearchParams((await readBody(request)).toString());
      const field = (name: string) => form.get(name) ?? "";
      const actions: Record<string, () => Promise<unknown>> = {
        "POST /request": () => proof.request(user, field("repo"), field("environment"), field("commit")),
        "POST /approve": () => proof.approve(user, field("id")),
        "POST /direct": () => proof.startWithoutApproval(user, field("repo")),
        "POST /rerun": () => proof.rerun(user, field("id")),
        "POST /replay": () => proof.replayMissed(),
      };
      const action = Object.hasOwn(actions, route) ? actions[route] : undefined;
      if (!action) return void response.writeHead(404).end();
      try {
        await action();
        redirect("/");
      } catch (error) {
        const message = (error as Error).message;
        proof.note(`Refused: ${message}`);
        html(error instanceof UserError ? 403 : error instanceof GitHubError ? 502 : 500, mainPage(proof, user, message));
      }
    }),
  );
}
