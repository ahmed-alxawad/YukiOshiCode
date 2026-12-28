//! The mandatory integrity label of the private folders of one account. The store and the
//! terminal holder both apply it, so the text lives here, in the crate they both depend on.

/// Medium integrity, no read up and no write up, inherited by the objects inside (`OICI`). A
/// process at low integrity, such as a sandboxed command, cannot read or write what the folder
/// holds, whatever its permission list says.
pub const MEDIUM_NO_READ_UP_SDDL: &str = "S:(ML;OICI;NRNW;;;ME)";

/// One entry of a permission list, with the account as its full SID. SDDL text writes some accounts
/// as aliases (`LA` for the built-in administrator), so the text of a list is never compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ace {
    pub allow: bool,
    pub flags: u8,
    pub mask: u32,
    pub sid: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_label_is_medium_integrity_with_no_read_up_and_no_write_up() {
        assert_eq!(MEDIUM_NO_READ_UP_SDDL, "S:(ML;OICI;NRNW;;;ME)");
    }
}
