//! The family of jobs: who may start what, and who may control which job.
//!
//! The backend owns this tree. A child never gets rights from the tool's arguments: its policy,
//! folder and time and cost allowances are carved out of its parent's, and a refused start says
//! which limit was reached.

use std::collections::HashMap;
use std::path::PathBuf;

use yukioshi_agent_protocol::{Action, Effect, JobId, Policy};

/// Limits of one job family, from the backend's defaults.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Depth of the deepest child: two levels of children below the user's job.
    pub max_depth: u8,
    /// Children one job may start, in all.
    pub max_children: usize,
    /// Jobs of one family that may run at the same time, the user's job included.
    pub max_running: usize,
    /// Jobs of one family in all, the user's job included.
    pub max_total: usize,
    /// Minutes a child gets when it asks for none.
    pub default_minutes: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_depth: 2, max_children: 3, max_running: 4, max_total: 10, default_minutes: 20 }
    }
}

/// A job's own rights, as the backend decided them when it started.
#[derive(Debug, Clone, PartialEq)]
pub struct Grant {
    pub policy: Policy,
    pub cwd: PathBuf,
    pub minutes: u32,
    pub cost_usd: Option<f64>,
}

#[derive(Debug)]
struct Node {
    parent: Option<JobId>,
    depth: u8,
    secret: String,
    children: Vec<JobId>,
    running: bool,
    grant: Grant,
}

/// Why a job tool call is refused. The message is shown to the agent, so it says what to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

#[derive(Debug, Default)]
pub struct Tree {
    limits: Limits,
    nodes: HashMap<JobId, Node>,
}

impl Tree {
    pub fn new(limits: Limits) -> Self {
        Self { limits, nodes: HashMap::new() }
    }

    /// Adds a job the user started. Its secret is returned once, to hand to the agent.
    /// A finished root may start again (a second turn, a resume): its old tree is dropped and it
    /// gets fresh rights and a new secret. A root that still runs is refused by `insert`.
    pub fn add_root(&mut self, job: JobId, grant: Grant) -> Result<String, String> {
        if self.nodes.get(&job).is_some_and(|node| !node.running) {
            self.forget(&job);
        }
        self.insert(job, None, 0, grant)
    }

    /// Drops a finished job and every job below it.
    fn forget(&mut self, job: &JobId) {
        let mut pending = vec![job.clone()];
        while let Some(current) = pending.pop() {
            if let Some(node) = self.nodes.remove(&current) {
                pending.extend(node.children);
            }
        }
    }

    /// Starts a child of `parent` if the limits allow it. The child's grant is carved out of its
    /// parent's time and cost, so the parent can never give away more than it has. Nothing here
    /// comes from the caller's arguments: the grant is the parent's, narrowed.
    pub fn start_child(
        &mut self,
        parent: &JobId,
        job: JobId,
        requested_minutes: Option<u32>,
    ) -> Result<(Grant, String), Refusal> {
        let grant = self.check_start(parent, requested_minutes)?;
        let depth = self.nodes.get(parent).map_or(0, |node| node.depth + 1);
        let secret = self
            .insert(job.clone(), Some(parent.clone()), depth, grant.clone())
            .map_err(Refusal)?;
        self.reserve(parent, &grant)?;
        if let Some(node) = self.nodes.get_mut(parent) {
            node.children.push(job);
        }
        Ok((grant, secret))
    }

    /// The job that holds this secret, if the secret belongs to a job that still runs.
    pub fn authenticate(&self, secret: &str) -> Option<JobId> {
        self.nodes
            .iter()
            .find(|(_, node)| {
                node.running && constant_eq(node.secret.as_bytes(), secret.as_bytes())
            })
            .map(|(id, _)| id.clone())
    }

    /// The caller may control only its own direct children. Other jobs are reported as unknown.
    pub fn may_control(&self, caller: &JobId, target: &JobId) -> Result<(), Refusal> {
        match self.nodes.get(target) {
            Some(node) if node.parent.as_ref() == Some(caller) => Ok(()),
            _ => Err(refuse("this job is not a child of yours")),
        }
    }

    /// The direct children of a job.
    pub fn children(&self, caller: &JobId) -> Vec<JobId> {
        self.nodes.get(caller).map(|node| node.children.clone()).unwrap_or_default()
    }

    pub fn knows(&self, job: &JobId) -> bool {
        self.nodes.contains_key(job)
    }

    pub fn is_running(&self, job: &JobId) -> bool {
        self.nodes.get(job).is_some_and(|node| node.running)
    }

    /// Marks a job as ended: its secret stops working. Returns the jobs below it that still run and
    /// must be stopped too, so that ending a parent ends its children.
    pub fn end(&mut self, job: &JobId) -> Vec<JobId> {
        let mut stopped = Vec::new();
        let mut pending = vec![job.clone()];
        while let Some(current) = pending.pop() {
            let Some(node) = self.nodes.get_mut(&current) else { continue };
            if node.running {
                node.running = false;
                node.secret.clear();
                stopped.push(current.clone());
            }
            pending.extend(node.children.iter().cloned());
        }
        // A finished root leaves the tree with its jobs: none of them can act again, and a later
        // start of the same job adds it afresh (see `add_root`). Without this the tree grew for
        // every job ever run.
        if self.nodes.get(job).is_some_and(|node| node.parent.is_none()) {
            self.forget(job);
        }
        stopped
    }

    /// Removes a child whose start failed, and gives its time and cost back to the parent.
    pub fn abandon(&mut self, job: &JobId) {
        let Some(node) = self.nodes.remove(job) else { return };
        let Some(parent) = node.parent.as_ref().and_then(|id| self.nodes.get_mut(id)) else {
            return;
        };
        parent.children.retain(|child| child != job);
        parent.grant.minutes += node.grant.minutes;
        if let (Some(left), Some(share)) = (parent.grant.cost_usd, node.grant.cost_usd) {
            parent.grant.cost_usd = Some(left + share);
        }
    }

    fn insert(
        &mut self,
        job: JobId,
        parent: Option<JobId>,
        depth: u8,
        grant: Grant,
    ) -> Result<String, String> {
        if self.nodes.contains_key(&job) {
            return Err(format!("job {job} is already in the tree"));
        }
        let secret = new_secret()?;
        self.nodes.insert(
            job,
            Node {
                parent,
                depth,
                secret: secret.clone(),
                children: Vec::new(),
                running: true,
                grant,
            },
        );
        Ok(secret)
    }

    /// Every refusal of a start, and the grant the child would get. Changes nothing.
    fn check_start(
        &self,
        parent: &JobId,
        requested_minutes: Option<u32>,
    ) -> Result<Grant, Refusal> {
        let node = self.nodes.get(parent).ok_or_else(|| refuse("this job is not known"))?;
        if !node.running {
            return Err(refuse("this job has ended, so it cannot start jobs"));
        }
        if node.depth >= self.limits.max_depth {
            return Err(refuse("jobs may nest only two levels deep; do the step yourself"));
        }
        if node.children.len() >= self.limits.max_children {
            return Err(refuse("this job already started its maximum of children"));
        }
        if denies_jobs(&node.grant.policy) {
            return Err(refuse("the user's rules do not allow this job to start jobs"));
        }
        let root = self.root_of(parent);
        if self.family(&root).len() >= self.limits.max_total {
            return Err(refuse("the job family reached its total limit"));
        }
        if self.running_in(&root) >= self.limits.max_running {
            return Err(refuse("too many jobs run at once; wait for one to finish"));
        }
        let minutes =
            requested_minutes.unwrap_or(self.limits.default_minutes).min(node.grant.minutes);
        if minutes == 0 {
            return Err(refuse("the parent job has no time left"));
        }
        // A fair share of what is left, so that every child the parent may still start gets some.
        let slots = (self.limits.max_children - node.children.len()) as f64;
        let cost_usd = match node.grant.cost_usd {
            // NaN is refused too: every comparison with NaN is false, so it would otherwise hand
            // the child a budget that never runs out.
            Some(left) if left.is_nan() || left <= 0.0 => {
                return Err(refuse("the parent job has no cost budget left"));
            }
            Some(left) => Some(left / slots),
            None => None,
        };
        Ok(Grant {
            policy: node.grant.policy.clone(),
            cwd: node.grant.cwd.clone(),
            minutes,
            cost_usd,
        })
    }

    /// Moves the child's share out of the parent, so the parent can never give away more.
    fn reserve(&mut self, parent: &JobId, child: &Grant) -> Result<(), Refusal> {
        let Some(node) = self.nodes.get_mut(parent) else {
            return Err(refuse("this job is not known"));
        };
        node.grant.minutes -= child.minutes;
        if let (Some(left), Some(share)) = (node.grant.cost_usd, child.cost_usd) {
            node.grant.cost_usd = Some(left - share);
        }
        Ok(())
    }

    fn root_of(&self, job: &JobId) -> JobId {
        let mut current = job.clone();
        while let Some(parent) = self.nodes.get(&current).and_then(|node| node.parent.clone()) {
            current = parent;
        }
        current
    }

    /// Every job below `root`, the root included.
    fn family(&self, root: &JobId) -> Vec<&Node> {
        let mut found = Vec::new();
        let mut pending = vec![root.clone()];
        while let Some(current) = pending.pop() {
            if let Some(node) = self.nodes.get(&current) {
                found.push(node);
                pending.extend(node.children.iter().cloned());
            }
        }
        found
    }

    fn running_in(&self, root: &JobId) -> usize {
        self.family(root).iter().filter(|node| node.running).count()
    }
}

fn refuse(message: &str) -> Refusal {
    Refusal(message.to_string())
}

/// A rule of the user that denies job tools for this job, for example `tool` `*job_*` `deny`.
fn denies_jobs(policy: &Policy) -> bool {
    policy.rules.iter().any(|rule| {
        rule.action == Action::Tool
            && rule.effect == Effect::Deny
            && wildcard(&rule.pattern, "job_start")
    })
}

/// `*` stands for any text, everything else is literal, as in the policy rules.
fn wildcard(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let Some((first, rest)) = parts.split_first() else { return false };
    let Some(mut remaining) = text.strip_prefix(first) else { return false };
    let Some((last, middle)) = rest.split_last() else { return remaining.is_empty() };
    for part in middle {
        match remaining.find(part) {
            Some(at) => remaining = &remaining[at + part.len()..],
            None => return false,
        }
    }
    remaining.ends_with(last)
}

fn constant_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0
}

/// A secret of 32 random bytes, in hex. It is never written to a file or the command line.
pub fn new_secret() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| format!("no random numbers for a job secret: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_matches_like_the_policy_rules() {
        assert!(wildcard("*job_start*", "job_start"));
        assert!(wildcard("job_*", "job_list"));
        assert!(!wildcard("job_*", "tool_job"));
        assert!(wildcard("job_start", "job_start"));
        assert!(!wildcard("job_start", "job_starting"));
    }

    #[test]
    fn a_parent_with_a_nan_cost_budget_cannot_start_a_child() {
        let mut guard = Tree::new(Limits::default());
        let grant = Grant {
            policy: Policy::default(),
            cwd: PathBuf::from("."),
            minutes: 20,
            cost_usd: Some(f64::NAN),
        };
        guard.add_root("root".to_string(), grant).expect("root");
        assert!(guard.start_child(&"root".to_string(), "child".to_string(), None).is_err());
    }

    #[test]
    fn an_ended_root_leaves_the_tree_and_can_start_again() {
        let mut guard = Tree::new(Limits::default());
        let grant = || Grant {
            policy: Policy::default(),
            cwd: PathBuf::from("."),
            minutes: 20,
            cost_usd: None,
        };
        guard.add_root("root".to_string(), grant()).expect("root");
        guard.start_child(&"root".to_string(), "child".to_string(), None).expect("child");
        let mut stopped = guard.end(&"root".to_string());
        stopped.sort();
        assert_eq!(stopped, vec!["child".to_string(), "root".to_string()]);
        assert!(!guard.knows(&"root".to_string()));
        assert!(!guard.knows(&"child".to_string()));
        guard.add_root("root".to_string(), grant()).expect("an ended root starts again");
    }

    #[test]
    fn secrets_are_64_hex_characters_and_differ() {
        let first = new_secret().expect("random");
        let second = new_secret().expect("random");
        assert_eq!(first.len(), 64);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }
}
