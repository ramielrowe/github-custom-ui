import type { Proof, User } from "./proof.ts";
import { CHECKS, type CheckId } from "./results.ts";

export function escape(value: unknown): string {
  return String(value).replace(/[&<>"']/g, (char) => `&#${char.charCodeAt(0)};`);
}

const STYLE = `body{font:15px/1.5 system-ui;max-width:900px;margin:32px auto;padding:0 16px;color:#1f2328}
table{border-collapse:collapse;width:100%}td,th{border:1px solid #d1d9e0;padding:6px 10px;text-align:left}
form{display:inline-block;margin:4px 8px 4px 0}.pass{color:#1a7f37}.fail{color:#d1242f;font-weight:600}
.error{border:1px solid #d1242f;padding:8px 12px}pre{background:#f6f8fa;padding:12px;overflow:auto;max-height:320px}`;

function layout(body: string): string {
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Actions gate test</title><style>${STYLE}</style></head><body><h1>Actions gate test</h1>${body}</body></html>`;
}

export function signInPage(error = ""): string {
  return layout(`${error && `<p class="error">${escape(error)}</p>`}<p><a href="/auth/start">Sign in with GitHub</a></p>`);
}

export function mainPage(proof: Proof, user: User, error = ""): string {
  const repoOptions = proof.repos.map((repo) => `<option>${escape(repo)}</option>`).join("");
  const results = (Object.keys(CHECKS) as CheckId[])
    .map((check) => {
      const cells = [...proof.repos, "app"].flatMap((scope) => {
        const result = proof.results.get(scope, check);
        return result
          ? [`<div class="${result.outcome}">${result.outcome}: ${escape(result.detail)} <small>(${escape(scope)})</small></div>`]
          : [];
      });
      return `<tr><td>${escape(CHECKS[check])}</td><td>${cells.join("") || "not run"}</td></tr>`;
    })
    .join("");
  const approvals = proof.approvals
    .all()
    .map((item) => {
      const id = `<input type="hidden" name="id" value="${escape(item.id)}">`;
      const action =
        item.status === "requested"
          ? `<form method="post" action="/approve">${id}<button>Approve</button></form>`
          : item.status === "used"
            ? `<form method="post" action="/rerun">${id}<button>Re-run without approval</button></form>`
            : "";
      return `<tr><td>${escape(item.repo)}</td><td>${escape(item.environment)}</td><td>${escape(item.sha.slice(0, 7))}</td><td>${escape(item.requestedBy)}</td><td>${escape(item.status)}</td><td>${action}</td></tr>`;
    })
    .join("");

  return layout(`<p>Signed in as <strong>${escape(user.login)}</strong>. <a href="/">Refresh</a></p>
${error && `<p class="error">${escape(error)}</p>`}
<h2>Request a deployment</h2>
<form method="post" action="/request"><select name="repo">${repoOptions}</select>
<select name="environment"><option>test-production</option><option>test-locked</option></select>
<input name="commit" size="42" placeholder="Commit ID, or blank for the latest"><button>Request</button></form>
<table><tr><th>Repo</th><th>Environment</th><th>Commit</th><th>Requested by</th><th>Status</th><th></th></tr>${approvals}</table>
<h2>Try to get around it</h2>
<form method="post" action="/direct"><select name="repo">${repoOptions}</select><button>Start without approval</button></form>
<form method="post" action="/replay"><button>Replay missed webhooks</button></form>
<h2>Results</h2><table>${results}</table>
<p><a href="/results.json">Results as JSON</a></p>
<h2>Log</h2><pre>${escape(proof.log.join("\n"))}</pre>`);
}
