//! The permission list of a store folder: the SDDL text that sets it, and the rule that checks what
//! Windows reports. Both are plain data, so that they can be tested on any system; only the Windows
//! build applies them.

use yukioshi_agent_transport::integrity::{Ace, MEDIUM_NO_READ_UP_SDDL};

/// The entries of a store folder: the user with full access, and SYSTEM with full access. Both
/// are inherited by the files and folders made inside, which is what keeps them private.
fn entries(sid: &str) -> [String; 2] {
    [format!("A;OICI;FA;;;{sid}"), "A;OICI;FA;;;SY".to_owned()]
}

/// The permission list to apply: protected from the parent folder (`P`), with the entries of
/// `entries` and nothing else.
pub fn private_sddl(sid: &str) -> String {
    let [user, system] = entries(sid);
    format!("D:P({user})({system}){}", MEDIUM_NO_READ_UP_SDDL)
}

/// Full access to a file or folder (`FA`).
const FULL_ACCESS: u32 = 0x001F_01FF;
/// Inherited by the files and by the folders made inside (`OICI`), and not itself inherited.
const INHERIT_BOTH: u8 = 0x3;
const SYSTEM_SID: &str = "S-1-5-18";

/// A folder's owner and permission list as the system reports them, accounts as full SIDs.
#[derive(Debug, Clone)]
pub struct Report {
    pub owner: String,
    /// Protected from the parent folder. Entries copied down earlier show in their own flags.
    pub protected: bool,
    pub entries: Vec<Ace>,
}

/// Whether a report is the private one for `sid`: owned by `sid`, protected from the parent, with
/// full access for `sid` and SYSTEM and no other entry. An inherited entry, a missing SYSTEM entry,
/// or a second account all make it false.
pub fn is_private(report: &Report, sid: &str) -> bool {
    let full = |account: &str| {
        let wanted =
            Ace { allow: true, flags: INHERIT_BOTH, mask: FULL_ACCESS, sid: account.into() };
        report.entries.contains(&wanted)
    };
    report.owner == sid
        && report.protected
        && report.entries.len() == 2
        && full(sid)
        && full(SYSTEM_SID)
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "S-1-5-21-1000-2000-3000-1001";

    fn full(sid: &str) -> Ace {
        Ace { allow: true, flags: INHERIT_BOTH, mask: FULL_ACCESS, sid: sid.into() }
    }

    fn private() -> Report {
        Report { owner: USER.into(), protected: true, entries: vec![full(SYSTEM_SID), full(USER)] }
    }

    #[test]
    fn the_private_list_names_the_user_and_system_only_is_protected_and_labelled() {
        assert_eq!(
            private_sddl(USER),
            "D:P(A;OICI;FA;;;S-1-5-21-1000-2000-3000-1001)(A;OICI;FA;;;SY)S:(ML;OICI;NRNW;;;ME)"
        );
    }

    #[test]
    fn the_report_of_a_private_folder_is_accepted_in_any_order() {
        assert!(is_private(&private(), USER));
        let mut turned = private();
        turned.entries.reverse();
        assert!(is_private(&turned, USER));
        // The built-in administrator, which SDDL text writes as `LA`, is a SID like any other here.
        let admin = "S-1-5-21-1000-2000-3000-500";
        let report = Report {
            owner: admin.into(),
            protected: true,
            entries: vec![full(admin), full(SYSTEM_SID)],
        };
        assert!(is_private(&report, admin));
    }

    #[test]
    fn a_folder_that_still_inherits_or_names_others_is_refused() {
        let other = "S-1-5-21-9-9-9-9";
        let change = |edit: &dyn Fn(&mut Report)| {
            let mut report = private();
            edit(&mut report);
            report
        };
        let cases = [
            change(&|r| r.protected = false),
            change(&|r| r.entries.push(full("S-1-1-0"))),
            change(&|r| r.entries.remove(0).sid.clear()),
            change(&|r| r.owner = other.into()),
            change(&|r| r.entries[1] = full(other)),
            change(&|r| r.entries[1] = full(SYSTEM_SID)),
            change(&|r| r.entries[1].allow = false),
            change(&|r| r.entries[1].flags |= 0x10),
            change(&|r| r.entries[1].mask = 0x1200A9),
            change(&|r| r.entries.clear()),
        ];
        for report in cases {
            assert!(!is_private(&report, USER), "{report:?}");
        }
    }
}
