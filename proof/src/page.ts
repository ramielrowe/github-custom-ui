import type { Gate } from "./gate.ts";
import type { Proof, User } from "./proof.ts";
import { CHECKS, type CheckId } from "./results.ts";
import { appManifest, tokenUrl } from "./setup.ts";

export function escape(value: unknown): string {
  return String(value).replace(/[&<>"']/g, (char) => `&#${char.charCodeAt(0)};`);
}

const STYLE = `body{font:16px/1.5 system-ui;max-width:820px;margin:32px auto;padding:0 16px;color:#1f2328}
table{border-collapse:collapse;width:100%}td,th{border:1px solid #d1d9e0;padding:6px 10px;text-align:left;vertical-align:top}
button,.button{font:inherit;display:inline-block;padding:8px 16px;border:0;border-radius:6px;background:#1f6feb;color:#fff;text-decoration:none;cursor:pointer}
input{font:inherit;padding:7px;width:100%;box-sizing:border-box;margin:4px 0 12px}
.pass{color:#1a7f37}.fail{color:#d1242f;font-weight:600}.error{border:1px solid #d1242f;padding:8px 12px}
pre{background:#f6f8fa;padding:12px;overflow:auto;max-height:320px}`;

function layout(body: string, error = "", refresh = false): string {
  const reload = refresh ? '<meta http-equiv="refresh" content="4;url=/">' : "";
  const problem = error && `<p class="error" role="alert">${escape(error)}</p>`;
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width">${reload}<title>Live test</title><style>${STYLE}</style></head><body><h1>Live test</h1>${problem}${body}</body></html>`;
}

export function createAppPage(gate: Gate, pageUrl: string, state: string, error = ""): string {
  const { org } = gate.options;
  const action = `https://github.com/organizations/${encodeURIComponent(org)}/settings/apps/new?state=${state}`;
  return layout(
    `<h2>Step 1 of 4: create the GitHub App</h2>
<p>This opens GitHub with the form filled in for <strong>${escape(org)}</strong>. Confirm it there, and you come back here.
The app's private key and client secret are saved in a Docker volume on this machine only.</p>
<form method="post" action="${escape(action)}">
<input type="hidden" name="manifest" value="${escape(JSON.stringify(appManifest(gate.options, pageUrl)))}">
<button>Create the app on GitHub</button></form>`,
    error,
  );
}

/** The app was registered, but it cannot be used right now. */
export function savedAppPage(error: Error): string {
  return layout(
    `<h2>The saved app is not working</h2><p><a class="button" href="/">Try again</a></p>
<p>If you deleted the app on GitHub, or changed the organization, start over with
<code>docker compose down --volumes</code>. That deletes the saved app credentials.</p>`,
    error.message,
  );
}

export function installPage(gate: Gate, error = ""): string {
  const { repo } = gate.options;
  return layout(
    `<h2>Step 2 of 4: install the app</h2>
<p>Choose <strong>Only select repositories</strong>, then <strong>${escape(repo)}</strong>.</p>
<p><a class="button" href="https://github.com/apps/${escape(encodeURIComponent(gate.slug ?? ""))}/installations/new">Install the app on GitHub</a></p>
<p><a href="/">I have installed it</a></p>`,
    error,
  );
}

export function signInPage(error = ""): string {
  return layout(
    `<h2>Step 3 of 4: sign in</h2><p>The checks run as you.</p>
<p><a class="button" href="/auth/start">Sign in with GitHub</a></p>`,
    error,
  );
}

export function setupPage(gate: Gate, user: User, error = ""): string {
  const { org, repo } = gate.options;
  const steps = gate.setupSteps
    .map(({ name, ok, detail }) => `<li>${escape(name)}: <span class="${ok ? "pass" : "fail"}">${escape(detail)}</span></li>`)
    .join("");
  return layout(
    `<p>Signed in as <strong>${escape(user.login)}</strong>.</p>
<h2>Step 4 of 4: set up the test repo</h2>
${steps && `<p>Some steps did not work. Fix them and try again. It is safe to repeat.</p><ul>${steps}</ul>`}
<p>The app cannot change settings, so this step needs a token of your own. It is used once and never saved. With it, this program will:</p>
<ul><li>Create the team <code>test-approvers</code> in ${escape(org)}, add you, and give it write access to ${escape(repo)}.</li>
<li>Create the environment <code>test-production</code>, limited to the main branch, with a random dummy secret.</li>
<li>Set the repository variable <code>BACKEND_URL</code> to this program's temporary public address.</li>
<li>Require a pull request for changes to main.</li></ul>
<ol><li><a href="${escape(tokenUrl(gate.options))}" target="_blank" rel="noreferrer">Open GitHub's token form</a>. The permissions are filled in, and it expires after a day.</li>
<li>Under <strong>Repository access</strong>, choose <strong>Only select repositories</strong>, then <strong>${escape(repo)}</strong>. Generate the token.</li>
<li>Paste it here.</li></ol>
<form method="post" action="/setup"><label>Token <input type="password" name="token" autocomplete="off" required></label>
<button>Set up the repo</button></form>`,
    error,
  );
}

export function checksPage(proof: Proof, user: User, error = ""): string {
  const running = proof.progress !== undefined;
  const rows = (Object.keys(CHECKS) as CheckId[])
    .map((check) => {
      const result = proof.results.get(check);
      const cell = result ? `<span class="${result.outcome}">${result.outcome}</span>: ${escape(result.detail)}` : "not run";
      return `<tr><td>${escape(CHECKS[check])}</td><td>${cell}</td></tr>`;
    })
    .join("");
  const action = running
    ? `<p role="status"><strong>Running:</strong> ${escape(proof.progress)}. This takes about five minutes.</p>`
    : `<form method="post" action="/run"><button>${proof.finished ? "Run the checks again" : "Run all checks"}</button></form>`;
  const share = proof.finished
    ? `<h2>Share the results</h2><p>Paste this into the chat. It holds results only, no secrets.</p><pre>${escape(JSON.stringify(proof.results, null, 2))}</pre>`
    : "";
  return layout(
    `<p>Signed in as <strong>${escape(user.login)}</strong>. Setup is done.</p>${action}
<table><tr><th>Check</th><th>Result</th></tr>${rows}</table>
<p><code>info</code> means that the check has no right answer, or did not settle the question.</p>${share}
<h2>Log</h2><pre>${escape(proof.log.join("\n"))}</pre>`,
    error,
    running,
  );
}
