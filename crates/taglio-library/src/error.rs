use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("cannot {action} '{}': {source}", path.display())]
    Io { action: &'static str, path: PathBuf, source: std::io::Error },
    #[error("'{what}' is damaged: {detail}")]
    Corrupt { what: String, detail: String },
    #[error("this is a '{found}' file, but a '{expected}' file is needed")]
    WrongFormat { expected: String, found: String },
    #[error("'{format}' version {found} was written by a newer Taglio (this one reads up to {supported}); update Taglio to open it")]
    TooNew { format: String, found: u32, supported: u32 },
    #[error("{0} no longer exists")]
    NotFound(String),
    #[error("{0} already exists; choose another name")]
    Duplicate(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0} conflicts have no resolution yet")]
    Unresolved(usize),
}
pub type Result<T> = std::result::Result<T, LibraryError>;

impl LibraryError {
    pub(crate) fn io(action: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.to_owned();
        move |source| Self::Io { action, path, source }
    }
    pub(crate) fn corrupt(what: impl Into<String>, detail: impl ToString) -> Self {
        Self::Corrupt { what: what.into(), detail: detail.to_string() }
    }
}
