//! Errors from the graph store.

use vybelog_core::VocabError;

/// Anything that can go wrong talking to the graph.
#[derive(Debug, thiserror::Error)]
pub enum GraphError {
    /// The write violated the closed vocabulary or an endpoint constraint.
    ///
    /// Raised by the Rust validator before the statement is sent, so the caller
    /// gets a precise message. The database enforces the same rules
    /// independently; see `schema`.
    #[error(transparent)]
    Vocab(#[from] VocabError),

    /// The database rejected the write.
    #[error("database: {0}")]
    Db(#[from] sqlx::Error),

    /// A referenced node does not exist.
    #[error("no such node: {0}")]
    NoSuchNode(String),

    /// A project name was not one.
    #[error("{0}")]
    Project(String),

    /// A branch could not be named, found, opened or merged.
    #[error("{0}")]
    Branch(String),

    /// An edge could not be voided: there is none to void, its type may not
    /// be voided, or no reason was given.
    #[error("{0}")]
    Void(String),

    /// A watch was given a cursor or a filter it cannot use.
    #[error("{0}")]
    Watch(String),

    /// An owed-register write or id refused (docs/07), saying why.
    #[error("{0}")]
    Owed(String),

    /// `under-config` was offered as an edge rather than set on the node.
    ///
    /// The model makes it mandatory, which is only enforceable as a `NOT NULL`
    /// column; see [`vybelog_core::EdgeStorage::Column`].
    #[error(
        "`under-config` is not written as an edge: set `config_id` on the Claim or Experiment itself, \
         which is what makes it impossible to omit"
    )]
    UnderConfigIsAColumn,
}

/// Result alias for graph operations.
pub type Result<T> = std::result::Result<T, GraphError>;
