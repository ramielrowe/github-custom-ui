# Approve deployments

With approvals, a deployment starts only after a second person has agreed to it:

1. Someone asks for a deployment of a commit to an environment.
2. Someone from the right team approves the request. This starts your deploy workflow on GitHub, in the name of
   the person who approved.
3. A step at the start of the deploy job asks the server whether this run was approved. If not, the job stops there.

An approval is good for one run. Whoever runs the workflow again, or starts it directly on GitHub, is stopped by
the step.

Everything here works in private repos on GitHub's Team plan.

## Set it up

You need the server on a public address, because the deploy job has to reach it. The job calls
`/deploy-check` there. If you use the setup for the real GitHub from the README, the log shows the address of the
tunnel. It is another one after each start.

### 1. Say who approves

Add the file `.github/approvals.yml` to the repo's default branch:

```yaml
environments:
  production:
    workflow: deploy-production.yml
    approvers: [release-approvers]
```

- `workflow` is the name of a file in `.github/workflows`. Use one workflow for each environment. It has to start
  with `workflow_dispatch`. An approval has no values for inputs, so each required input needs a default.
- `approvers` lists teams of your organization, by the short name from the address of the team's page. A member of
  any of them can approve. They also need write access to the repo, because they start the workflow. List at most
  10 teams. If you rename or delete a team, change the file too. Otherwise, someone could create a new team with the
  old name.
- `allow-self-approval: true` lets people approve their own requests. Without it, they can't.

Environments that are not in the file need no approval. If the file has a mistake, nothing can be approved until it
is fixed.

### 2. Add the step

Copy the folder [`actions/check-approval`](../actions/check-approval) into your repo, as
`.github/actions/check-approval`. Keep the name of the folder, because the page looks for it.

Then use it in the deploy job. This is a whole workflow:

```yaml
name: Deploy to production
on: workflow_dispatch
# Two deployments at once could get in each other's way.
concurrency:
  group: production
  cancel-in-progress: false
permissions:
  contents: read
  id-token: write
jobs:
  deploy:
    runs-on: ubuntu-latest
    environment: production
    steps:
      # Gets the folder with the step.
      - uses: actions/checkout@v7
      - uses: ./.github/actions/check-approval
        id: approval
        with:
          url: https://ci.example.com
      # Gets the commit that was approved.
      - uses: actions/checkout@v7
        with:
          ref: ${{ steps.approval.outputs.sha }}
      - run: ./deploy.sh
```

- The step has to be in the deploy job itself. In a job of its own, people could run the deploy job again without it.
- Put nothing before it that deploys or uses a secret.
- Deploy the commit that the step gives you. The run itself is on the newest commit, and that can be a later one. So
  build after the step too, and not in an earlier job.
- Don't use `if: always()` or similar in the steps after it. They would run even when the check says no.
- `id-token: write` lets the job prove to the server which run it is.
- With `concurrency`, GitHub keeps only the newest waiting run by default. If you approve two more while one is
  running, the first of them ends as cancelled.
- The runner needs `bash`, `curl` and `jq`. GitHub's own runners have them.
- `url` is the server's `PUBLIC_URL`, or the start of its `WEBHOOK_URL` if that is where GitHub reaches it.

### 3. Close the other ways

The step only helps if nobody can go around it. On GitHub, please set up two things:

- **The environment** takes deployments only from the default branch. You find this in the environment's settings,
  under "Deployment branches and tags". Otherwise, someone can take the step out on a branch of their own, and
  deploy from there.
- **The default branch** changes only through pull requests with at least one review. Also turn on "Dismiss stale
  pull request approvals when new commits are pushed" and "Require approval of the most recent reviewable push".
  Otherwise, one person alone can take the step out, for example by adding to a pull
  request after its review.

Three more things are worth doing:

- Turn off "Allow GitHub Actions to create and approve pull requests" in the settings of the organization or the repo.
  Otherwise, a workflow could give the review.
- Let the approvers own the folder `.github` with a `CODEOWNERS` file, and require their review for it. Then nobody else
  can change who approves.
- Allow only squash merges. Otherwise, every commit of a pull request ends up on the branch, even one that a later commit
  corrected, and people can ask to deploy it.

Keep the keys for deploying as secrets of the environment, and not of the repo. Every workflow on every branch can
read the secrets of the repo. If your cloud trusts GitHub's tokens instead of keys, let it accept only tokens for
this repo and this environment. An example of a full subject is `repo:acme/web:environment:production`. Newer repos have
another form with IDs, so copy the subject that your repo uses. A rule that accepts the whole repo lets every branch
deploy, and one that leaves out the repo lets in everyone on GitHub.

The page with the repo's environments shows a warning when it finds something open. It looks at the environment, the
rulesets for the branch, and every workflow. It cannot find everything. For example, it cannot read the details of branch
protection that is not a ruleset, and it does not see what your scripts do.

People who can administer the repo can change these settings, so they can always go around approvals. GitHub writes
such changes to the organization's audit log.

## Use it

Open the environments of a repo, and choose "Ask for a deployment". You need write access. Leave the commit empty for
the newest one, or enter an earlier one to go back to it. The commit has to be on the default branch.

The page "Approvals" lists all requests that you can see. Each one links to what is new since the last approved
deployment, and says if it goes back to an earlier commit. Approvers can approve or reject it there. The person who asked can withdraw a request while it is waiting.

This is the page of one request, after the approver has clicked "Approve":

![A waiting request to deploy to production, with a link to what is new, a comment, and the question whether to deploy now](images/approval.png)

If GitHub does not say whether a deployment has started, the approval ends as failed, and a run that did start is
stopped by the step. Ask again in that case.

An approved run can wait on GitHub, for example for a free runner. After a day, the step stops it. To stop an approved
run earlier, cancel it.

If a deployment fails, ask for a new one. Running it again on GitHub does not work, because each approval is good for one
run.

## In an emergency

If the server is down, the step cannot get an answer, and nothing deploys. There is no hidden switch for this, because
someone could use it at any other time too. You can still deploy like this:

1. Open a pull request that takes the step out of the workflow. The second `checkout` needs its `ref` removed too.
2. Let someone review and merge it. This is your second pair of eyes now. If nobody is there, an administrator can
   lift the rule for the branch for a moment.
3. Start the workflow on GitHub, under "Actions".
4. Put the step back with another pull request.

GitHub keeps a record of all of this: the pull requests, the run, and any change to the rule. Try it once before you
need it.
