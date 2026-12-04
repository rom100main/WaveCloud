pub mod login;

use std::fmt;

pub use login::LoginView;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginError {
    WebViewInit(String),
    SessionClearFailed,
}

impl fmt::Display for LoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WebViewInit(detail) => write!(f, "Couldn’t open sign-in: {detail}"),
            Self::SessionClearFailed => f.write_str("Couldn’t clear saved session."),
        }
    }
}
