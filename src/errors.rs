use std::path::PathBuf;
use thiserror::Error;

/// Errors raised while loading or validating `.funscript` files.
#[derive(Error, Debug)]
pub enum FunscriptError {
    #[error("I/O error reading funscript: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON parsing error in funscript: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Funscript actions list is empty")]
    EmptyScript,

    #[error("Script file does not exist: {0}")]
    NotFound(PathBuf),
}
