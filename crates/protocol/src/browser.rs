//! Browser types shared by the backend and its clients. They mirror the schemas of the TypeScript
//! browser tools, so a model sees the same tab and failure words on both sides.

use serde::{Deserialize, Serialize};

pub type TabId = String;

/// One tab of the backend's browser. Page text and headers never appear here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tab {
    pub id: TabId,
    pub url: String,
    pub title: String,
    pub loading: bool,
    /// Why the page did not load, in words for the user.
    pub load_error: Option<String>,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// Counts the navigations of the tab. A change means earlier refs and outlines are stale.
    pub generation: u64,
}

/// Codes of failures the client acts on. The wire words are fixed: an older client reads them too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCode {
    /// A wait's condition did not hold before its timeout.
    ConditionUnmet,
    /// The document or frame changed before or while the operation ran.
    DocumentChanged,
    /// An element ref names no element any more.
    StaleRef,
    /// The site asks for a user name and password, which only the user can give.
    SignInRequired,
    OperationFailed,
    NavigationFailed,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserFailure {
    pub code: FailureCode,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_codes_keep_their_wire_words() {
        let words = serde_json::to_string(&[
            FailureCode::ConditionUnmet,
            FailureCode::DocumentChanged,
            FailureCode::StaleRef,
            FailureCode::SignInRequired,
        ])
        .expect("codes serialize");
        assert_eq!(words, r#"["condition_unmet","document_changed","stale_ref","sign_in_required"]"#);
    }

    #[test]
    fn tab_uses_camel_case_fields() {
        let tab = Tab {
            id: "t1".into(),
            url: "https://example.com/".into(),
            title: "Example".into(),
            loading: false,
            load_error: None,
            can_go_back: true,
            can_go_forward: false,
            generation: 3,
        };
        let json = serde_json::to_value(&tab).expect("tab serializes");
        assert_eq!(json["canGoBack"], true);
        assert_eq!(json["loadError"], serde_json::Value::Null);
        let back: Tab = serde_json::from_value(json).expect("tab reads back");
        assert_eq!(back, tab);
    }
}
