# GitHub Custom UI

A self-hosted, customizable interface for GitHub Actions, deployments and environments. People sign in
with GitHub and act as themselves. Teams add their own React pages and components as a plugin.

**Status:** design accepted, nothing usable yet.

## Planned shape

- A backend that signs people in through a GitHub App, keeps their GitHub tokens, and offers a
  versioned API.
- A React frontend with standard pages, plus a team's plugin added when the frontend is built.
- Deployment approvals that work for private repositories on GitHub Team, either run by the app or
  through pull requests into a release branch.
