//! A step's profile: the brief's (or handoff's) `## profile` section.

use super::table::Vocab;
use crate::tracks::sections;

/// What a step is, in the table's vocabulary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    /// Whether a `## profile` section was found.
    pub found: bool,
    /// The step's kind.
    pub kind: Vec<String>,
    /// Its risk classes.
    pub risk: Vec<String>,
    /// Its novelty.
    pub novelty: Vec<String>,
    /// Its size.
    pub size: Vec<String>,
    /// Its external unknowns, as written.
    pub unknowns: Option<String>,
    /// The description of the one spawn whose stop records the step's outcome
    /// (the `spawn:` line), as written between its backticks, if any.
    pub spawn: Option<String>,
    /// Lines for the reasons: what was dropped, and why.
    pub notes: Vec<String>,
}

impl Profile {
    /// The values of a field by its name.
    pub fn field(&self, name: &str) -> &[String] {
        match name {
            "kind" => &self.kind,
            "risk" => &self.risk,
            "novelty" => &self.novelty,
            "size" => &self.size,
            _ => &[],
        }
    }

    /// A one-line statement of it.
    pub fn line(&self) -> String {
        let part = |name: &str, v: &[String]| {
            if v.is_empty() {
                None
            } else {
                Some(format!("{name} {}", v.join("+")))
            }
        };
        let parts: Vec<String> = [
            part("kind", &self.kind),
            part("risk", &self.risk),
            part("novelty", &self.novelty),
            part("size", &self.size),
        ]
        .into_iter()
        .flatten()
        .collect();
        if parts.is_empty() {
            "no profile".to_string()
        } else {
            parts.join(", ")
        }
    }
}

/// A word as the vocabulary spells it: lowercase, spaces and underscores
/// folded to `-`, then the alias map.
fn fold(word: &str, vocab: &Vocab) -> String {
    let mut w = String::new();
    for ch in word
        .trim()
        .trim_matches(|c: char| c == '`' || c == '.' || c == '"' || c == '*')
        .chars()
    {
        if ch.is_whitespace() || ch == '_' {
            if !w.ends_with('-') {
                w.push('-');
            }
        } else {
            w.extend(ch.to_lowercase());
        }
    }
    vocab.aliases.get(&w).cloned().unwrap_or(w)
}

/// Read the `## profile` section of `text`. A text without one gives an empty
/// profile with `found` false.
pub fn parse(text: &str, vocab: &Vocab) -> Profile {
    let mut p = Profile::default();
    let Some(section) = sections(text)
        .into_iter()
        .find(|s| s.name.as_deref() == Some("profile"))
    else {
        return p;
    };
    p.found = true;
    for line in section.body.lines() {
        let line = line.trim().trim_start_matches(['-', '*', ' ']);
        let Some((field, value)) = line.split_once(':') else {
            continue;
        };
        let field = field.trim().trim_matches('*').to_lowercase();
        let (known, target): (&[String], &mut Vec<String>) = match field.as_str() {
            "kind" => (&vocab.kind, &mut p.kind),
            "risk" | "risks" => (&vocab.risk, &mut p.risk),
            "novelty" => (&vocab.novelty, &mut p.novelty),
            "size" => (&vocab.size, &mut p.size),
            "spawn" => {
                let v = value.trim().trim_matches('`').trim();
                if !v.is_empty() {
                    p.spawn = Some(v.to_string());
                }
                continue;
            }
            "unknowns" => {
                let v = value.trim();
                if !v.is_empty() {
                    p.unknowns = Some(v.to_string());
                }
                continue;
            }
            _ => continue,
        };
        for raw in value.split(',') {
            let word = fold(raw, vocab);
            if word.is_empty() || word == "none" || word == "n/a" {
                continue;
            }
            if known.contains(&word) {
                if !target.contains(&word) {
                    target.push(word);
                }
            } else {
                p.notes.push(format!(
                    "profile {field}: {word:?} is not in the vocabulary ({}), so it is left out",
                    known.join(", ")
                ));
            }
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routing::table::defaults;

    #[test]
    fn a_profile_is_read_with_aliases_and_unknown_words_are_named() {
        let text = "intro\n\n## profile\nkind: Review\nrisk: Authorization, money, wibble\n\
                    novelty: settled\nsize: Medium\nunknowns: none\n\n## scope\ncrates/x\n";
        let p = parse(text, &defaults().profile);
        assert!(p.found);
        assert_eq!(p.kind, ["verify"]);
        assert_eq!(p.risk, ["security", "money"]);
        assert_eq!(p.novelty, ["settled"]);
        assert_eq!(p.size, ["medium"]);
        assert_eq!(p.unknowns.as_deref(), Some("none"));
        assert_eq!(p.notes.len(), 1);
        assert!(p.notes[0].contains("wibble"), "{:?}", p.notes);
    }

    #[test]
    fn the_spawn_line_is_kept_as_written() {
        let p = parse(
            "## profile\nkind: build\nspawn: `wave part-a: build the thing`\n",
            &defaults().profile,
        );
        assert_eq!(p.spawn.as_deref(), Some("wave part-a: build the thing"));
        let p = parse("## profile\nkind: build\nspawn:   \n", &defaults().profile);
        assert_eq!(p.spawn, None);
        assert_eq!(p.kind, ["build"]);
        // Outside the section it is not a spawn.
        let p = parse("spawn: x\n\n## profile\nkind: build\n", &defaults().profile);
        assert_eq!(p.spawn, None);
    }

    #[test]
    fn no_section_is_no_profile() {
        let p = parse("just text", &defaults().profile);
        assert!(!p.found);
        assert_eq!(p.line(), "no profile");
    }
}
