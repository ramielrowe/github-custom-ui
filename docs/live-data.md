# Show live data from jobs

A workflow job can publish small JSON values while it runs, such as test counts, progress or the phase of a deployment.
Open pages show them within about two seconds. The standard pages don't show them, so you need
[a plugin](plugins.md#show-data-while-a-job-runs) that does.

Here, the sample plugin [`release-board`](../examples/release-board) adds the section "Test results" at the bottom of a
run. It counts up while the tests run:

![The page of a running workflow. At the bottom, the section "Test results" says "So far: 24 passed, 0 failed"](images/live-data.png)

## Set up the workflow

Copy the folder [`actions/live-data`](../actions/live-data) into your repo, as `.github/actions/live-data`. Then add the
step to the job:

```yaml
jobs:
  test:
    runs-on: ubuntu-latest
    permissions:
      contents: read
      id-token: write
    steps:
      - uses: actions/checkout@v7
      - uses: ./.github/actions/live-data
        with:
          url: https://ci.example.com
      - run: ./run-tests.sh
```

- `url` is the server's `PUBLIC_URL`, or the start of its `WEBHOOK_URL` if that is where runners reach it.
- `id-token: write` lets the job prove to the server which job it is. There is no secret to set up.
- The runner needs `bash`, `curl` and `jq`. GitHub's own Linux and macOS runners have them.

Every script in the later steps of the job can now use the command `live-data`:

```sh
live-data set tests '{"passed": 120, "failed": 2}'
./summary.sh | live-data set coverage -
live-data remove coverage
```

Each `set` replaces the earlier value of that name. With `-`, the command reads the JSON from its input. Use
that for generated JSON, because the system limits the length of arguments.

## What to expect

- **The job never depends on it.** When the server is down or refuses something, the command prints a message and
  succeeds. When the server fails or is slow, it skips updates for 30 seconds, so that the job is not held up. Only wrong
  use is an error, such as a missing argument.
- **Updates can get lost**, even the last one of a job. The page then shows an older value.
- **Each job has its own values.** Two jobs of a matrix can both publish `tests`, and the plugin gets both. Each attempt of
  a run starts with nothing.
- **Values go away** 24 hours after the last update of the run, or earlier when the server restarts or needs the space.
  Upload final results as an artifact.
- **Pull requests from forks can't publish**, because GitHub normally gives them no token.
  The step prints a warning, and the job goes on.
- **Updates that run at the same time** can arrive in any order. Use a name for each script that runs in parallel.

These are the limits:

| What                      | Limit                                   |
| ------------------------- | --------------------------------------- |
| One value                 | 16 KB                                   |
| All values of one attempt | 256 KB                                  |
| Updates of one job        | 10 per second, with bursts of up to 100 |
| Name                      | 64 letters, digits, `.`, `-` and `_`    |

A job that publishes faster is slowed down for a moment, and then skips updates.

## Security

- **Don't publish secrets.** GitHub hides them in logs, but not here. Everyone who can see the repo can read the values, and
  for a public repo that is everyone who can sign in to the app.
- **Don't base decisions on the values.** Every script in the job can publish, including code from dependencies. They are
  for showing, and not for approving or deploying.
- **Check who trusts GitHub's tokens.** With `id-token: write`, every script in the job can ask GitHub for a token for any
  service. If your cloud accepts tokens from the whole repo, a test job could then deploy. Let it accept only the environment
  or branch that deploys. [Approve deployments](approvals.md#3-close-the-other-ways) has more about this.

The step gets a pass that can only write values of this one job. It does not work for approvals. It is in a file outside the
workspace, and the server refuses it after six hours. Longer jobs get a new one by themselves.
