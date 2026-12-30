# Live test for the approval design

A throwaway program that checks the GitHub behavior the design depends on: signing in as a person,
starting workflows, approving a deploy from outside GitHub, webhooks and logs. It is not the start of
the real backend.

It has only been run against a simulated GitHub so far (`npm test`).

## What you need

- Node.js 22.18 or newer. The program has no other runtime dependencies.
- A GitHub organization with a public test repo that holds only dummy content.
- A GitHub App registered in that organization, with its private key and client secret saved in
  `~/.config/gate-test` as `private-key.pem` and `client-secret`.
- `cloudflared`, or another way to give port 8787 a public HTTPS address.

Never commit the key or the secret, or paste them into a chat.

## Prepare the test repo

Copy everything in `repo-files/public` to the root of the public test repo, including the `.github`
folder, and push it to `main`. If you also have a private test repo, use `repo-files/private` for that
one. GitHub Free has no environments on private repos, so its copy leaves them out.

## Run it

```bash
cloudflared tunnel --url http://127.0.0.1:8787
```

In a second terminal, in this folder:

```bash
npm start -- \
  --org ramielrowe-test-org \
  --repo custom-ui-test \
  --app-id 123456 \
  --client-id Iv23example \
  --public-url https://example.trycloudflare.com
```

Repeat `--repo` to test more than one repo. Then:

1. Set the repository variable `BACKEND_URL` to the tunnel address, with no slash at the end.
2. Open <http://127.0.0.1:8788> and sign in.

| Check | How to run it |
| --- | --- |
| Approved run, identity, webhooks, logs | Request `test-production`, then approve it. Use an older commit to prove that it deploys that one. |
| Re-run is stopped | When that run finishes, choose **Re-run without approval**. |
| Run without approval is stopped | Choose **Start without approval**. |
| Self-approval is refused | Request `test-locked`, then try to approve it. |
| Another branch cannot use the environment | Create a branch called `try-secret` from `main` on GitHub. |
| Missed webhooks can be replayed | Stop this program but not the tunnel, start a run on GitHub, start this program again, and choose **Replay missed webhooks**. |

Results appear on the page. Restarting clears them, and also cancels unfinished approvals.

## How it is kept safe

- The tunnel reaches port 8787 only, which has two routes. Webhooks need a valid signature, and the
  approval check needs a token signed by GitHub.
- The page is on port 8788, on this machine only. Do not put that port behind the tunnel.
- User tokens stay in memory. The webhook secret is new on every start.
