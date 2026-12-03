/// Errors raised while building, reading or writing a diagram.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid diagram: {0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;
