# Live test for the approval design

A throwaway stack that checks the GitHub behavior the design depends on: signing in as a person,
starting workflows, approving a deploy from outside GitHub, webhooks and logs. It is not the start of
the real backend.

It has only been run against a simulated GitHub so far (`npm test`).

## Run it

You need Docker with Compose, and to be an owner of the test organization. In this folder:

```bash
docker compose up --build
```

Open <http://127.0.0.1:8788> when the log says that it is ready. The page takes you through four steps,
then one button runs every check:

1. **Create the app.** GitHub shows a form that is already filled in. Confirm it.
2. **Install the app** on the test repo only.
3. **Sign in.** The checks run as you.
4. **Set up the test repo.** Paste a one-day token from a GitHub form that is already filled in. You only
   choose the repo.

The checks take about five minutes. The page then shows results to copy, which hold no secrets.

To use another repo, set `GATE_ORG` and `GATE_REPO`. It must be a public repo that holds the files in
`repo-files` on `main`, and a branch called `not-main` that holds them too. GitHub Free has no environment or
branch rules on private repos. For another organization, first remove everything as described below, because
the app belongs to one organization.

## What it changes on GitHub

| What | Changed by | Access |
| --- | --- | --- |
| A private GitHub App called `gate-test-…` | You, in step 1 | Actions: write. Checks, Contents, Deployments and Members: read |
| Team `test-approvers`, with you in it and write access to the repo | Your token | Members: write |
| Environment `test-production`, limited to `main`, with a random `DUMMY_SECRET` | Your token | Administration and Environments: write |
| Repository variable `BACKEND_URL` | Your token | Variables: write |
| Ruleset that requires a pull request for changes to `main` | Your token | Administration: write |

The token is not part of what is being tested. It is separate so that the app keeps only the access that
the design gives it.

## What the button does

| Check | How |
| --- | --- |
| Self-approval is refused | Requests `test-locked`, then tries to approve it as the same person. It never deploys. |
| Approved run, identity, webhooks, logs | Requests and approves `test-production` for the commit before the newest one, to show that the approved commit is the one used. |
| Re-run is stopped | Re-runs that deploy without a new approval. |
| Run without approval is stopped | Starts the workflow directly. |
| Missed webhook can be replayed | Refuses one webhook on purpose during that run, then asks GitHub to send it again. |
| Another branch cannot use the environment | Starts a workflow that uses `test-production` from the `not-main` branch. |

## How it is kept safe

- The tunnel reaches port 8787 only, which has two routes. Webhooks need a valid signature, and the
  approval check needs a token signed by GitHub. Traffic passes through Cloudflare.
- The page on port 8788 is published to this machine only.
- The app's private key and client secret are in a Docker volume. Your setup token and sign-in are kept in
  memory only, and the setup token is forgotten after step 4.

## Stop and clean up

`Ctrl+C` stops it. Starting it again keeps the app, but the tunnel normally gets a new address. You then
sign in and do step 4 again, because the repo variable has to change.

To remove everything:

1. Run `docker compose down --volumes`.
2. Delete the token, if it has not expired, and the app on GitHub.
3. Delete the test repo and the team, or the whole test organization.

## Work on it

Needs Node.js 22.18 or newer. Run `npm ci`, then `npm run typecheck` and `npm test`.
