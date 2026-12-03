/// Errors raised while building, reading or writing a diagram.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid diagram: {0}")]
    Invalid(String),
    /// Malformed XML; `position` is the byte offset quick-xml reports.
    #[error("malformed XML at byte {position}: {message}")]
    Xml { position: u64, message: String },
    /// A well-formed file that holds no table.
    #[error("the file contains no tables")]
    NoTables,
    /// A file refused before reading because it is larger than `max` bytes.
    #[error("the file is {size} bytes, over the {max}-byte limit")]
    TooLarge { size: u64, max: u64 },
}

pub type Result<T> = std::result::Result<T, Error>;
