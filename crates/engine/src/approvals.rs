//! What the user approved for the rest of one agent session. A file approval names the real place
//! of the file, so that a link or a new name cannot move it. A command approval names its exact
//! text and the folder it was given in.

use yukioshi_agent_protocol::{
    Action, Policy, ProjectRoot, Request, approval_reaches, named_target,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    action: Action,
    /// The real place of a file, or the exact text of a command, host or tool.
    target: String,
    /// The folder a command was approved in. Empty for the other actions.
    folder: String,
}

impl Approval {
    /// What a request would be approved as, judged now. `None` when it names nothing that an
    /// approval could stand for, or when the place of a file is not known.
    pub fn of(project: &ProjectRoot, action: Action, written: &str) -> Option<Self> {
        if written.trim().is_empty() {
            return None;
        }
        let named = named_target(project, action, written);
        match action {
            Action::Edit | Action::Read => {
                Some(Self { action, target: named.real?, folder: String::new() })
            }
            Action::Command | Action::Network | Action::Tool => {
                Some(Self { action, target: named.text, folder: project.folder().to_owned() })
            }
        }
    }
}

/// The approval of a request, when the request has one.
pub fn of_request(project: Option<&ProjectRoot>, request: &Request) -> Option<Approval> {
    let project = project?;
    let target = request.target.as_deref()?;
    Approval::of(project, request.action?, target)
}

/// Whether an approval given earlier in the session covers this request now. It does not when
/// the policy no longer reaches the place, such as a file outside the project under project access.
pub fn covers(
    approved: &[Approval],
    policy: &Policy,
    project: &ProjectRoot,
    request: &Approval,
) -> bool {
    approved.contains(request) && approval_reaches(policy, project, request.action, &request.target)
}
