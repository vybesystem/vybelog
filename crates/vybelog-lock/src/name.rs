//! Validated lock names and their mapping onto filenames.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::LockError;

/// A validated lock name, such as `sim`, `gpu0`, `device:px4`, `build` or `machine`.
///
/// # Why names and not one global lock
///
/// The lock this crate generalises was a single global batch lock file under `/tmp`. One
/// global lock serialises work that is safely parallel — two reviewers touching
/// nothing physical had to queue behind each other — while a lock scoped only to the
/// device leaves the shared build tree unguarded, and a rebuild once swapped a binary
/// out from under another agent's running experiment. So the unit of exclusion is the
/// *resource*: `sim`, `gpu0`, `device:px4`, `build`. Work that declares nothing takes
/// the `machine` lock, which is the conservative fallback: over-locking is merely slow,
/// under-locking corrupts other people's runs invisibly.
///
/// # Character set
///
/// `[A-Za-z0-9._:-]`, 1..=[`LockName::MAX_LEN`] bytes. Everything else is rejected —
/// a lock name reaches the filesystem, and a name that can contain `/` or `..` is a
/// path traversal waiting to happen in a process that agents point at `/tmp`.
///
/// # Filename encoding
///
/// `:` is encoded as `%3A`; every other allowed character is used verbatim. `%` is
/// not in the allowed set, so the encoding is unambiguous and reversible: a filename
/// stem containing `%3A` can only have come from a `:` in the name, never from a
/// literal `%3A` that a user typed. `device:px4` therefore becomes
/// `device%3Apx4.lock` / `device%3Apx4.owner`. `:` is legal in a Linux filename, but
/// it is not legal everywhere, it needs quoting in a `PATH`-style list, and it makes
/// `scp`/URL round-trips ambiguous; the encoding costs nothing and removes the class.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LockName(String);

impl LockName {
    /// The fallback lock taken by work that declares no resource of its own.
    pub const MACHINE: &'static str = "machine";

    /// Maximum length of a lock name, in bytes.
    ///
    /// Worst case on disk is every byte being a `:` that expands to three characters,
    /// plus the longest suffix this crate appends, which stays well inside the 255-byte
    /// limit that every filesystem an agent is likely to run on enforces.
    pub const MAX_LEN: usize = 64;

    /// The machine-wide fallback lock.
    #[must_use]
    pub fn machine() -> Self {
        Self(Self::MACHINE.to_owned())
    }

    /// Validate `name` and turn it into a [`LockName`].
    ///
    /// # Errors
    ///
    /// [`LockError::InvalidName`] when the name is empty, longer than
    /// [`LockName::MAX_LEN`], reserved (`.` or `..`), or contains a character outside
    /// `[A-Za-z0-9._:-]`.
    pub fn new(name: &str) -> Result<Self, LockError> {
        if name.is_empty() {
            return Err(LockError::InvalidName(
                "lock name is empty; use `machine` if the task declares no resource".to_owned(),
            ));
        }
        if name.len() > Self::MAX_LEN {
            return Err(LockError::InvalidName(format!(
                "lock name `{}` is {} bytes, the limit is {}",
                name.escape_debug(),
                name.len(),
                Self::MAX_LEN
            )));
        }
        // `.` and `..` survive the character-set check and would otherwise be
        // neutralised only by the `.lock` suffix. Rejecting them outright keeps the
        // guarantee ("a lock name never names a directory") in one place instead of
        // depending on how the filename happens to be assembled.
        if name == "." || name == ".." {
            return Err(LockError::InvalidName(format!(
                "lock name `{name}` is reserved; it names a directory, not a resource"
            )));
        }
        if let Some((index, bad)) = name
            .char_indices()
            .find(|(_, c)| !Self::is_allowed_char(*c))
        {
            return Err(LockError::InvalidName(format!(
                "lock name `{}` contains {} at byte {index}; allowed characters are [A-Za-z0-9._:-]",
                name.escape_debug(),
                describe_char(bad),
            )));
        }
        Ok(Self(name.to_owned()))
    }

    /// Resolve an optional resource declaration, falling back to [`LockName::machine`].
    ///
    /// An *absent* declaration falls back; an *invalid* one is an error. Silently
    /// coercing a typo into the machine lock would serialise the whole fleet and
    /// nobody would ever find out why, which is the same failure mode — a wrong
    /// outcome that nothing in the output mentions — that this crate exists to end.
    ///
    /// # Errors
    ///
    /// [`LockError::InvalidName`] if a declaration is present but invalid.
    pub fn declared_or_machine(declared: Option<&str>) -> Result<Self, LockError> {
        match declared {
            Some(name) => Self::new(name),
            None => Ok(Self::machine()),
        }
    }

    /// The name as written by the caller.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn is_allowed_char(c: char) -> bool {
        c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':')
    }

    /// The filename stem this lock uses on disk, with `:` percent-encoded.
    pub(crate) fn file_stem(&self) -> String {
        let mut out = String::with_capacity(self.0.len());
        for c in self.0.chars() {
            if c == ':' {
                out.push_str("%3A");
            } else {
                out.push(c);
            }
        }
        out
    }

    /// Inverse of [`LockName::file_stem`], for listing a lock directory.
    ///
    /// Returns `None` for stems this crate did not write; a directory an operator
    /// shares with other tools should not produce nonsense rows in `list`.
    pub(crate) fn from_file_stem(stem: &str) -> Option<Self> {
        Self::new(&stem.replace("%3A", ":")).ok()
    }
}

fn describe_char(c: char) -> String {
    match c {
        '/' => "`/` (lock names are not paths)".to_owned(),
        '\0' => "a NUL byte".to_owned(),
        c if c.is_whitespace() => format!("whitespace ({})", c.escape_debug()),
        c => format!("`{}`", c.escape_debug()),
    }
}

impl fmt::Display for LockName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<&str> for LockName {
    type Error = LockError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<String> for LockName {
    type Error = LockError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(&value)
    }
}

impl FromStr for LockName {
    type Err = LockError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl From<LockName> for String {
    fn from(value: LockName) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_names_round_trip_through_the_filesystem_encoding() {
        let name = LockName::new("device:px4").expect("valid");
        assert_eq!(name.file_stem(), "device%3Apx4");
        assert_eq!(
            LockName::from_file_stem(&name.file_stem()).as_ref(),
            Some(&name)
        );
    }

    #[test]
    fn undeclared_work_takes_the_machine_lock() {
        assert_eq!(
            LockName::declared_or_machine(None).expect("infallible"),
            LockName::machine()
        );
    }
}
