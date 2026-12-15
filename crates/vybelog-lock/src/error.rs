//! Errors, and the holder information a refusal has to carry.

use std::io;
use std::path::Path;
use std::time::Duration;

use thiserror::Error;

use crate::{LockInfo, LockName};

/// Everything that can go wrong taking or inspecting a lock.
#[derive(Debug, Error)]
pub enum LockError {
    /// The lock is held and the policy was [`crate::Acquire::Refuse`].
    #[error("lock `{name}` is busy: {}", describe(.holder.as_ref()))]
    Busy {
        /// The lock that was refused.
        name: LockName,
        /// Who holds it, as far as the owner file and `/proc` can say.
        ///
        /// A refusal that does not say who to go and look at is why the original
        /// incident took a day to find; this is `None` only when the holder wrote no
        /// owner file at all, and even then [`LockInfo`] is not what is missing — the
        /// file is.
        holder: Option<LockInfo>,
    },

    /// [`crate::Acquire::Wait`] ran out of time.
    #[error("timed out after {waited:?} waiting for lock `{name}`: {}", describe(.holder.as_ref()))]
    Timeout {
        /// The lock that was waited for.
        name: LockName,
        /// How long the caller actually waited.
        waited: Duration,
        /// Who held it when the wait was abandoned.
        holder: Option<LockInfo>,
    },

    /// A lock name failed validation; the message says which rule and where.
    #[error("{0}")]
    InvalidName(String),

    /// A filesystem operation failed. The context names the file, because
    /// "No such file or directory" on its own has never helped anyone at 02:00.
    #[error("{context}")]
    Io {
        /// What was being attempted, including the path.
        context: String,
        /// The underlying failure.
        #[source]
        source: io::Error,
    },
}

impl LockError {
    /// Build an [`LockError::Io`] with the path folded into the message.
    pub(crate) fn io(what: &str, path: &Path, source: io::Error) -> Self {
        Self::Io {
            context: format!("{what} {}", path.display()),
            source,
        }
    }

    /// Who held the lock, for the variants that know.
    ///
    /// Lets a caller log the holder without matching on the variant:
    /// `if let Err(e) = acquire(..) { warn!("{e}"); if let Some(h) = e.holder() { .. } }`
    #[must_use]
    pub fn holder(&self) -> Option<&LockInfo> {
        match self {
            Self::Busy { holder, .. } | Self::Timeout { holder, .. } => holder.as_ref(),
            Self::InvalidName(_) | Self::Io { .. } => None,
        }
    }

    /// Whether this error means "somebody else has it" rather than "something broke".
    ///
    /// The refuser in the original script exited 8 for exactly this case and let
    /// every other failure fall through to the generic error path.
    #[must_use]
    pub fn is_contention(&self) -> bool {
        matches!(self, Self::Busy { .. } | Self::Timeout { .. })
    }
}

/// Render the holder half of a contention error.
///
/// The literal `<unknown>` is kept from the bash original: operators grep for it,
/// and it is the string that used to be the *whole* message. Now it comes with the
/// reason it is unknown.
fn describe(holder: Option<&LockInfo>) -> String {
    match holder {
        Some(info) => info.to_string(),
        None => "holder is <unknown> — no owner file next to the lock".to_owned(),
    }
}
