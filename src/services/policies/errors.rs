use thiserror::Error;

#[derive(Error, Debug)]
pub enum PolicyStoreError {
    #[error("Unable to find policy with id {0}")]
    PolicyNotFoundError(String),
    #[error("Policy validation failed: {0}")]
    PolicyInvalid(String),
}
