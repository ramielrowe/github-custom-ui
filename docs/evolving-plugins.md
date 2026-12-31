# Let a plugin evolve

[Write a plugin](plugins.md) explains the parts of a plugin. This guide is about putting them together so that you can
still change them later, when there are more services, more repos and more people who depend on them.

The [example shop](https://github.com/ramielrowe-test-org/custom-ui-test) follows this guide. Where it helps, you find
links to its code. We also changed a data format in a copy of it on purpose, and ran old and new versions against each
other. [What happened](#what-we-tried) is at the end.

The short version:

1. [Put each kind of data where it lives long enough](#choose-where-data-lives), and let the workflow make the
   decisions.
2. [Expect old and new versions to run side by side](#old-and-new-versions-run-side-by-side), even if the plugin and the
   workflows share a repo.
3. [Add to a format, and don't change what is there](#change-a-format). Update the reader before the writer.
4. [Show an error for data that is too new](#never-skip-what-you-cannot-read). Never skip it.
5. [Test with data that old versions wrote](#test-with-old-data).

## Choose where data lives

| Data                                  | Where                                                         | How long it lasts                                  |
| ------------------------------------- | ------------------------------------------------------------- | -------------------------------------------------- |
| What is live, and since when          | [Deployments](plugins.md#say-what-is-deployed) with a payload | Until someone deletes it                           |
| What one run did or found out         | [Artifact](plugins.md#show-data-from-a-workflow)              | 90 days by default, and never longer than its run  |
| How far a job is                      | [Live data](live-data.md)                                     | Until a day after the last update, or less         |
| What someone asked for                | Inputs of the workflow                                        | The API does not return them, so save them as well |
| Which services and environments exist | A file in the repo, which the workflows and the plugin import | As long as the repo                                |
| Trends, statistics and audits         | [Your own service](plugins.md#use-data-from-your-own-service) | Your choice                                        |

**Runs expire too.** Since October 2026, GitHub deletes workflow runs after
[the same period as artifacts and logs](https://docs.github.com/en/organizations/managing-organization-settings/configuring-the-retention-period-for-github-actions-artifacts-and-logs-in-your-organization).
That is 90 days by default, and at most 90 days in a public repo or 400 in a private one. A service that nobody deploys
for three months is still live, but the run that deployed it is gone. So put everything that your page needs into the
payload: the version, the commit and its message, the person and the reason. Treat the link to the run as an extra.

**Keep one source for each fact.** The shop has no file or variable that says what is on staging. The newest successful
deployment of a service is the answer, for the workflow and for the plugin. With a second copy, you would have to repair
one of them after each failed job.

**Move history out before you need it.** A chart of the last six months cannot come from artifacts. Even within 90 days,
it would load a file for each run, for each person who opens the page. If you want trends, let the workflow also send
its summary to a service of your own. That service has to check for itself who may read the data, because the app does
not hand out the person's GitHub token.

### Let the workflow decide

A plugin runs in a browser, and people can start the workflow without it. So the plugin explains and the workflow
decides.

To avoid two sets of rules, put them into one module without dependencies on Node or the browser. In the shop,
[`decide`](https://github.com/ramielrowe-test-org/custom-ui-test/blob/main/shared/deployments.ts) gets the state and a
request, and answers with a plan or a reason. The form calls it to show what would happen. The workflow calls it again
with fresh data, and only that answer counts. An older plugin can show a wrong preview, but it cannot get around the
rules.

The workflow then writes its decision down as an artifact, also when it refuses. So the page of a deployment does not
have to work out again what happened, with rules that may have changed since.

## Old and new versions run side by side

It is tempting to change a workflow and its plugin in one pull request, and to think of it as one step. It is not:

- **Workflows change with the merge.** Runs that start later use the new version. Those that already wait or run keep
  the old one.
- **The plugin changes when someone updates the app.** That can be days later. A tab that is already open keeps the old
  code until someone reloads it.
- **Old runs keep their old scripts.** Someone can
  [run a job again for 30 days](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs), and it uses the
  commit of the first attempt. It then writes the old format, and also reads what newer runs wrote.
- **Branches have their own version** of each workflow that runs on `push` or `pull_request`, or that someone starts
  there.
- **Data stays.** The newest deployment of a service can be from a version of the workflow that nobody remembers.

So each reader meets older data, and also newer data. The second case is easy to forget, and it causes the worse
problems.

These are the connections between a workflow and a plugin. GitHub checks only the first one:

| Connection                         | When it breaks                                                             |
| ---------------------------------- | -------------------------------------------------------------------------- |
| Inputs of the workflow             | GitHub refuses to start the run                                            |
| Payload of a deployment            | The page can show an older version as live                                 |
| Files in an artifact               | The page shows an error, if `parse` checks the data                        |
| Names of artifacts and live data   | The data seems to be missing                                               |
| Names of jobs and steps            | The page finds no progress or no reason for a failure                      |
| `run-name`, if the plugin reads it | Runs disappear from lists                                                  |
| File name of the workflow          | GitHub treats it as a new workflow, and the old runs stay with the old one |

Most of these fail silently. Put the names into one shared file, and compare it with the YAML in
[a test](https://github.com/ramielrowe-test-org/custom-ui-test/blob/main/shared/workflows.test.ts). The parts that people
read, such as titles of steps, are the ones that get reworded without a second thought.

## Change a format

Most changes need no plan. These are safe at any time:

- **Add a field**, if a reader that ignores it is still right. With a new `region`, it is not, because old code would
  take two regions for one. Readers have to skip fields that they don't know, and need a default for data from before.
- **Stop using a field**, as long as you still write it.

Everything else is a breaking change for someone: to remove or rename a field, or to give it another meaning. So is a
new value where readers expect one of a fixed list. If the meaning changes, such as from seconds to milliseconds,
choose a new name. Nobody can see from the number alone that it changed.

### Take a breaking change in steps

Suppose that `sha` and `message` should become `commit: { sha, message }`:

1. **Write both.** Read `commit` first, and fall back to the old fields. Also let the reader accept the next format
   number, although nothing writes it yet. Then update the app, and wait until the last run from before is 30 days old.
2. **Write only `commit`**, and raise the format number. Then wait until every service was deployed again successfully
   to every environment, and until the last artifact with the old format has expired.
3. **Remove the fallback.** A page that shows the history of deployments needs it for good, because deployments don't
   expire.

Two details of step 1 are easy to miss:

- **The next number.** Without it, the reader from step 1 understands the new data, but refuses it because of the
  number.
- **Copies.** A test report can contain the release that was tested. If your code reads a release and saves the result
  in the report, it saves only the newest shape, and older readers fail. So everything that writes a release has to go
  through one function that writes both.

Until step 2, you can revert everything, and it does no harm to wait there for a long time. After step 2, you can only
go back as far as step 1. Code from before that cannot read the new data.

**Inputs go the other way round**, because there the workflow is the reader. First add the input to the workflow, with a
default. Then send it from the plugin. To remove one, stop sending it, update the app, and give open tabs time to
reload. Only then remove it from the workflow.

GitHub refuses a run with an unknown input or without a required one, so a new `required: true` locks out every app that
is not updated yet. If you can't control the order, `useWorkflowForm` lists the inputs that the workflow has on a
branch. Never change what an input or its default means, because the form of an older app would then promise one thing
and start another. Add a new input instead.

### Add a number to each format

Give the payload and each artifact a `format`, starting with 1. Data without a number counts as 1, so you can still add
it to data that exists already.

```ts
const WRITES = 1;
const READS = 1; // goes up first, in step 1 from above

export function readRelease(data: unknown): Release {
  const release = object(data);
  const format = release.format ?? 1;
  if (typeof format !== "number" || format > READS) {
    throw new Error(`This has format ${format}, but this version knows only up to ${READS}`);
  }
  // Read the fields, and turn older formats into the newest one.
}
```

- **Raise it only for a breaking change.** A number that goes up with each new field would lock out readers that would
  have been fine.
- **Add the check early.** The number protects only code that looks at it. Readers from before the check will misread
  the first breaking change in any case.
- **Give the rest of your code only the newest shape.** Older formats then exist in one function, and not in every
  component.
- **Use one number for one artifact**, in its summary. Files with details come from the same upload.
- **Keep the number with nested data.** A test report that contains a deployment's payload has two formats, and they
  change at different times. Old formats can also hide there, after every service was deployed again.
- **Fix a few fields for good**, outside of the numbering. You need to know which service a payload is about even if you
  can't read the rest.

### Keep lists of names open

A new service or a new group of tests is a normal change, and not a new format. But a check such as "one of these five
names" turns it into an error for each older reader. It also makes old reports unreadable when you remove a name.

So decide by what the code does with a name. Code that only shows it can take any text, and use the name itself when it
has no title for it. Code that acts on it, such as a deploy script, should refuse a name that it does not know.

For states such as `passed` and `failed`, a page often needs a fixed list, because it counts them. A new state is then a
breaking change.

A new service has one more catch. Older code does not know that the service exists, so it ignores its deployments
without an error. If your rules look at all services together, as in the shop, update the app before the first
deployment of the new one.

Give things an ID that never gets a new meaning. A position in a list is only good within one report. It does not work
to compare the same test across runs, because someone will insert a test in the middle.

## Never skip what you cannot read

A list of deployments contains things that are not yours, such as those that GitHub makes for jobs with an
`environment`. So the first version of a reader often looks like this:

```ts
const live = deployments.find(({ state, payload }) => state === "success" && canRead(payload));
```

This works until the first breaking change. Then the newest deployment is skipped, and an older one is found. The page
shows the wrong version, with no sign that something is wrong. If the workflow uses the same function, it decides on the
wrong state.

Separate the two questions. First ask "is this ours?", with a field that never changes. Then read it, and let an error
be an error:

```ts
const latest = deployments.find(
  ({ state, payload }) => state === "success" && serviceOf(payload) === service,
);
const live = latest && readRelease(latest.payload); // throws when it is too new
```

`useDeployments` loads the list in parts. So call `loadMore` while `hasMore` is true, before you say that something was
never deployed. In the shop,
[`useEnvironment`](https://github.com/ramielrowe-test-org/custom-ui-test/blob/main/plugin/src/data.ts) does all of this.

In the plugin, say what helps: "Reload the page. If that does not help, update the app." In the workflow, stop. This
blocks deployments until someone fixes it, so describe the way out for your team. The good one is to bring back a
version that can read the data. If that is impossible, someone with write access can set that deployment to `inactive`,
and has to deploy the service again at once. Until that deployment succeeds, the service looks as if it was never
deployed. In the shop, another pull request could then take the environment without asking.

Live data is the exception. It is gone soon, and it only shows progress. If you can't read it, show the state of the job
instead.

## Test with old data

Save a few real payloads and artifacts in the repo, and let a test read all of them. The shop has them in
[`shared/samples`](https://github.com/ramielrowe-test-org/custom-ui-test/tree/main/shared/samples). Two rules make this
work:

- **Never edit a sample.** If a change breaks the test, it also breaks data that exists. Add a new sample for each new
  format. Delete one only when you remove the support for its format, in step 3.
- **Check the meaning too**, and not only that nothing throws. A default can hide a field that moved.

Add one test with a number that is too high. It is the only one that shows what an old app does with new data.

Before a larger change, try both directions for real. Check out the last released version beside the new one. Let the
old scripts and the old plugin read what the new version writes, and the other way round.

## Prepare for growth

**More services.** Create one deployment for each service, with a `task` such as `deploy:api`. Services can then move
and fail independently. In the workflow, ask GitHub for one `task` at a time once there are many. `useDeployments` has
no such filter yet. It goes through the deployments of an environment from the newest on, so a service that is rarely
deployed is far down the list.

**More environments.** Read the list from the shared file, and put the name into the path of the page, such as
`/environments/$name`. The shop has only two, with a page for each, and would have to change this first. Names of
environments often contain a hyphen, so check that everything that reads names can handle `eu-staging`.

**More repos.** Let one repo own the format. Put the code that writes it into an action or a reusable workflow, so that
the other repos can't drift apart. They will use different versions of it, so all versions that are in use have to stay
readable. That is the same rule as before, only for longer. Let the repos pin a commit, because a run that starts again
[can otherwise get a newer reusable
workflow](https://docs.github.com/en/actions/reference/workflows-and-actions/reusing-workflow-configurations) than the
first time. Put the repo's name into paths and keys from the start.

**More teams.** Give each team its own plugin, and combine them in `custom-ui.json`. Teams should share data formats,
and not components from each other's plugins. Only one plugin can replace a part such as `layout`, so agree on who owns
it.

**More people.** Everyone uses their own
[hourly limit of GitHub](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api), normally 5,000 requests. It is
15,000 if an organization on GitHub Enterprise Cloud owns the app. Answers that did not change are free, but the first
visit is not. A page of 20 deployments costs more than 20 requests, and each file from an artifact costs a few. So an
overview with a report for each of 50 runs is slow and expensive. Show the state of the runs, and load a report when
someone opens it. When an overview needs numbers from many runs, it is time for a service of your own.

**Links.** People save the addresses of your pages and paste them into tickets. When a page moves, keep the old path and
let it open the new one with `useNavigate` and `replace: true`. Filters in an address fall back to their default when
they make no sense, so a renamed filter is ignored without an error. Be careful with that in forms that start something.

**The app itself.** Build your image from a fixed `sha-` tag of the
[builder](plugins.md#build-an-image-from-your-own-repo), and update the tag in a commit of its own. Run `build-ui
--check-types` with it. Then you know whether a problem comes from your change or from ours.

## Before you merge

Ask these questions about each change to a workflow or its plugin:

- What does the app that runs today do with the new data?
- What does the new code do with the newest deployment of each service?
- What happens if someone runs last week's job again?
- Is there a name that something else looks for?
- If you have to revert this tomorrow, can the old code read what was written today?

## What we tried

The shop had no format numbers at first, and its reader skipped what it could not read. We changed the payload in the
way that is described [above](#take-a-breaking-change-in-steps), and let each version of the reader look for the live
version of a service. An older deployment was there too:

| Reader                       | Before the change | Step 1 data | Step 2 data          |
| ---------------------------- | ----------------- | ----------- | -------------------- |
| First version, without check | Right             | Right       | **An older version** |
| With a check of the number   | Right             | Right       | Error                |
| Step 1 and step 2            | Right             | Right       | Right                |
| Step 3                       | Error             | Right       | Right                |

The bold result does more harm than a wrong page. The scripts of the first version also check that nobody has deployed
since their plan. They skipped the newer deployment there too, and deployed over it. With real servers, last week's job
would have replaced the work of another pull request.

After the shop had its format numbers, we tried them on GitHub:

- **A new run beside old data.** It read the deployments without a number, and wrote one with `format: 1`.
- **An old run, started again.** GitHub used its first commit. The old scripts read the new deployment, replaced it, and
  wrote three without a number. So the newest data had the oldest format.
- **A job of the new run, started again.** It read the old format, saw that something else came first, and stopped.

The breaking change was only a test on a copy. The data of the shop still has format 1.
