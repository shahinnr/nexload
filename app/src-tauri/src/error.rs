//! Errors as the user interface sees them.

use serde::Serialize;

/// `kind` selects a translated explanation; `message` is for the "Details" view.
#[derive(Debug, Clone, Serialize)]
pub struct UiError {
    pub kind: &'static str,
    pub message: String,
}

pub type UiResult<T> = Result<T, UiError>;

impl UiError {
    pub fn new(kind: &'static str, message: impl ToString) -> Self {
        Self {
            kind,
            message: message.to_string(),
        }
    }

    pub fn input(message: impl Into<String>) -> Self {
        Self {
            kind: "invalid_input",
            message: message.into(),
        }
    }

    pub fn hotkey(message: impl ToString) -> Self {
        Self {
            kind: "hotkey",
            message: message.to_string(),
        }
    }

    pub fn internal(message: impl ToString) -> Self {
        Self {
            kind: "internal",
            message: message.to_string(),
        }
    }
}

impl From<nexload_engine::Error> for UiError {
    fn from(error: nexload_engine::Error) -> Self {
        Self {
            kind: error.kind.as_str(),
            message: error.message,
        }
    }
}

impl std::error::Error for UiError {}

impl std::fmt::Display for UiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.kind, self.message)
    }
}
