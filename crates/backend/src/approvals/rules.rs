//! The file in which a repo says who approves deployments.

use crate::api::common::Name;
use indexmap::IndexMap;
use serde::Deserialize;

/// It counts only on the default branch, which only reviewed changes should reach.
pub const FILE: &str = ".github/approvals.yml";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    environments: IndexMap<String, Rule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Rule {
    /// The name of a file in `.github/workflows`.
    pub workflow: Name,
    /// The slugs of teams in the organization.
    pub approvers: Vec<Name>,
    #[serde(default)]
    pub allow_self_approval: bool,
}

/// Each one is a question to GitHub, for everyone who looks at a request.
const MOST_TEAMS: usize = 10;

/// GitHub ignores upper and lower case in environment names. This is what the database compares.
pub fn environment_key(name: &str) -> String {
    name.to_lowercase()
}

pub fn same_environment(one: &str, other: &str) -> bool {
    environment_key(one) == environment_key(other)
}

impl Rules {
    /// Gives a sentence about the mistake if the file has one.
    pub fn parse(text: &str) -> Result<Self, String> {
        // Only `true` allows self-approval, and not `yes` or `on`.
        let options = serde_saphyr::options! { strict_booleans: true };
        let rules: Self = serde_saphyr::from_str_with_options(text, options).map_err(|error| {
            let error = error.to_string();
            let line = error.lines().next().unwrap_or_default();
            format!("The file {FILE} has a mistake: {line}")
        })?;
        for (index, (name, rule)) in rules.environments.iter().enumerate() {
            if rule.approvers.is_empty() {
                return Err(format!("The file {FILE} lists no approvers for {name}"));
            }
            if rule.approvers.len() > MOST_TEAMS {
                return Err(format!(
                    "The file {FILE} lists more than {MOST_TEAMS} teams for {name}"
                ));
            }
            if ![".yml", ".yaml"].iter().any(|end| rule.workflow.ends_with(end)) {
                return Err(format!(
                    "The file {FILE} has to give the name of a workflow file for {name}, such as \
                     deploy.yml"
                ));
            }
            if rules.environments.keys().skip(index + 1).any(|other| same_environment(name, other))
            {
                return Err(format!("The file {FILE} has {name} twice"));
            }
        }
        Ok(rules)
    }

    pub fn find(&self, environment: &str) -> Option<&Rule> {
        let mut rules = self.environments.iter();
        rules.find(|(name, _)| same_environment(name, environment)).map(|(_, rule)| rule)
    }

    /// Whether the rules use this workflow, given by its path.
    pub fn uses_workflow(&self, path: &str) -> bool {
        self.environments.values().any(|rule| rule.path() == path)
    }
}

impl Rule {
    pub fn path(&self) -> String {
        format!(".github/workflows/{}", &*self.workflow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "
environments:
  Production:
    workflow: deploy.yml
    approvers: [release-approvers, leads]
  staging:
    workflow: staging.yaml
    approvers: [developers]
    allow-self-approval: true
";

    #[test]
    fn rules_belong_to_environments() {
        let rules = Rules::parse(GOOD).unwrap();
        let production = rules.find("production").unwrap();
        assert_eq!(production.path(), ".github/workflows/deploy.yml");
        assert_eq!(production.approvers.len(), 2);
        assert!(!production.allow_self_approval);
        assert!(rules.find("staging").unwrap().allow_self_approval);
        assert_eq!(rules.find("test"), None);
        assert!(rules.uses_workflow(".github/workflows/staging.yaml"));
        assert!(!rules.uses_workflow("staging.yaml"));
    }

    /// A rule that is not understood must never be ignored, because it could be there to protect.
    #[test]
    fn every_mistake_is_refused() {
        let rule = |change: (&str, &str)| {
            let text = GOOD.replacen(change.0, change.1, 1);
            assert_ne!(text, GOOD, "{change:?}");
            Rules::parse(&text)
        };
        for change in [
            ("allow-self-approval: true", "allow-self-approval: yes"),
            ("allow-self-approval", "allow-self-aproval"),
            ("workflow: deploy.yml", "x: deploy.yml"),
            ("deploy.yml", "../deploy.yml"),
            ("deploy.yml", "deploy"),
            ("[release-approvers, leads]", "[]"),
            ("[release-approvers, leads]", "['@acme/leads']"),
            ("[release-approvers, leads]", ""),
            ("[release-approvers, leads]", "[a, b, c, d, e, f, g, h, i, j, k]"),
            ("staging:", "production:"),
            ("staging:", "Production:"),
            ("environments:", "environment:"),
        ] {
            let problem = rule(change).unwrap_err();
            assert!(problem.starts_with("The file .github/approvals.yml "), "{problem}");
            assert!(!problem.contains('\n'), "{problem}");
        }
        for text in ["", "x", "environments:", "environments: { a: }"] {
            assert!(Rules::parse(text).is_err(), "{text}");
        }
    }
}
