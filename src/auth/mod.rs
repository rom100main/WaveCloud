//! Authentication webview and persistent OAuth token storage.
pub mod login;
pub mod token_store;

use std::fmt;

pub use login::{LoginView, LoginWebEvent, is_allowed_navigation_url, is_soundcloud_page_url};
pub use token_store::{FileTokenStore, InMemoryTokenStore, TokenStore};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginError {
    WebViewInit(String),
    TokenStore(String),
}

impl fmt::Display for LoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WebViewInit(detail) => write!(f, "Couldn’t open sign-in: {detail}"),
            Self::TokenStore(detail) => write!(f, "Couldn’t access saved session: {detail}"),
        }
    }
}
