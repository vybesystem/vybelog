//! The rule table: the compiled-in defaults and a project's own file
//! (docs/06 §8.2, and the header of `routing/defaults.toml`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer};

/// The shipped defaults, versioned with the code.
pub const DEFAULTS_TOML: &str = include_str!("../../routing/defaults.toml");

/// A list in a table, written as `"x"` or `["x", "y"]`.
fn list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(s) => vec![s],
        OneOrMany::Many(v) => v,
    })
}

/// Where a step goes: a harness, a model, an effort and the flags to start it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// `claude-code`, `agy`, ...
    pub harness: String,
    /// The model.
    pub model: String,
    /// The effort, where the harness has one.
    #[serde(default)]
    pub effort: Option<String>,
    /// Flags to start the harness with.
    #[serde(default)]
    pub flags: Option<String>,
}

/// What a rule matches. Every key present must match; a field the profile
/// lacks does not match.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct When {
    /// The step's kind is in this list.
    #[serde(default, deserialize_with = "list")]
    pub kind: Vec<String>,
    /// Any of the step's risks is in this list.
    #[serde(default, deserialize_with = "list")]
    pub risk: Vec<String>,
    /// The step's novelty is in this list.
    #[serde(default, deserialize_with = "list")]
    pub novelty: Vec<String>,
    /// The step's size is in this list.
    #[serde(default, deserialize_with = "list")]
    pub size: Vec<String>,
    /// The step's track is one of these or under one (project rules).
    #[serde(default, deserialize_with = "list")]
    pub track: Vec<String>,
}

/// A review a step ends in.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    /// Who reviews.
    pub route: Target,
    /// Apply to every step the rule routes, not only risky ones.
    #[serde(default)]
    pub always: bool,
    /// Any of the step's risks in this list calls for it.
    #[serde(default, deserialize_with = "list")]
    pub when_risk: Vec<String>,
    /// The step's novelty in this list calls for it.
    #[serde(default, deserialize_with = "list")]
    pub when_novelty: Vec<String>,
    /// What the reviewer reads and records.
    pub what: String,
    /// Why.
    #[serde(default)]
    pub because: Option<String>,
}

/// One rule. The first whose `when` matches wins.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Its name; claims about it begin `rule <id>:`.
    pub id: String,
    /// What it matches; none matches every step.
    #[serde(default)]
    pub when: Option<When>,
    /// Where it routes.
    pub route: Target,
    /// Why, with the evidence it rested on.
    pub because: String,
    /// A review of its own, in place of the table's.
    #[serde(default)]
    pub review: Option<Review>,
    /// The route that completes the step when its harness stops early.
    #[serde(default)]
    pub finish: Option<Target>,
}

/// The vocabulary of a profile.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vocab {
    /// Step kinds.
    pub kind: Vec<String>,
    /// Risk classes.
    pub risk: Vec<String>,
    /// Novelties.
    pub novelty: Vec<String>,
    /// Sizes.
    pub size: Vec<String>,
    /// Words read as the vocabulary's.
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
}

/// The tiers of one harness, cheapest first.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tiers {
    /// The harness the tiers are on.
    pub harness: String,
    /// Models, cheapest first; the last is the top.
    pub models: Vec<String>,
    /// The effort of an escalated route.
    pub effort: String,
}

/// The coordinator's gate before a merge.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gate {
    /// Kinds of step that commit.
    #[serde(deserialize_with = "list")]
    pub kinds: Vec<String>,
    /// What the coordinator checks.
    pub checks: Vec<String>,
    /// Why.
    pub because: String,
}

/// When a track's next step goes up a tier.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Escalate {
    /// Exit failures of the last step that trigger it.
    pub exit_failures: u32,
    /// `unanswered`, `any` or `off`.
    pub question: String,
    /// A commit outside the brief's scope triggers it.
    pub outside_scope: bool,
    /// Most commits read.
    pub max_commits: u32,
    /// Why.
    pub because: String,
}

/// A project's pin: one model for everything, except some kinds.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    /// The pinned harness.
    pub harness: String,
    /// The pinned model.
    pub model: String,
    /// The pinned effort.
    #[serde(default)]
    pub effort: Option<String>,
    /// Kinds that keep the defaults' route.
    #[serde(default, deserialize_with = "list")]
    pub except: Vec<String>,
    /// The decision that set it.
    pub because: String,
}

/// The shape of either file; which parts a file may have is checked after.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: Option<u32>,
    because: Option<String>,
    profile: Option<Vocab>,
    tiers: Option<Tiers>,
    #[serde(default)]
    rule: Vec<Rule>,
    review: Option<Review>,
    gate: Option<Gate>,
    escalate: Option<Escalate>,
    pin: Option<Pin>,
}

/// The defaults.
#[derive(Debug, Clone)]
pub struct Defaults {
    /// Their version.
    pub version: u32,
    /// The vocabulary.
    pub profile: Vocab,
    /// The tiers.
    pub tiers: Tiers,
    /// The rules, in order.
    pub rules: Vec<Rule>,
    /// The default review.
    pub review: Review,
    /// The gate.
    pub gate: Gate,
    /// Escalation.
    pub escalate: Escalate,
}

/// A project's own file.
#[derive(Debug, Clone, Default)]
pub struct ProjectTable {
    /// Its version.
    pub version: u32,
    /// The decision that set it.
    pub because: Option<String>,
    /// Its rules, tried before the defaults'.
    pub rules: Vec<Rule>,
    /// Its pin.
    pub pin: Option<Pin>,
}

/// Parse the defaults.
pub fn parse_defaults(text: &str) -> Result<Defaults, String> {
    let f: File = toml::from_str(text).map_err(|e| format!("the routing defaults: {e}"))?;
    let missing = |what: &str| format!("the routing defaults have no [{what}]");
    let d = Defaults {
        version: f.version.ok_or("the routing defaults have no version")?,
        profile: f.profile.ok_or_else(|| missing("profile"))?,
        tiers: f.tiers.ok_or_else(|| missing("tiers"))?,
        rules: f.rule,
        review: f.review.ok_or_else(|| missing("review"))?,
        gate: f.gate.ok_or_else(|| missing("gate"))?,
        escalate: f.escalate.ok_or_else(|| missing("escalate"))?,
    };
    if f.pin.is_some() {
        return Err("the routing defaults may not carry a [pin]".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for r in &d.rules {
        if !seen.insert(r.id.as_str()) {
            return Err(format!("the routing defaults repeat rule {}", r.id));
        }
    }
    if d.tiers.models.is_empty() {
        return Err("[tiers] lists no model".into());
    }
    Ok(d)
}

/// The defaults compiled into this build. Panics only if the shipped file is
/// broken, which the tests of this crate rule out.
pub fn defaults() -> &'static Defaults {
    static D: std::sync::OnceLock<Defaults> = std::sync::OnceLock::new();
    D.get_or_init(|| parse_defaults(DEFAULTS_TOML).expect("the shipped routing defaults parse"))
}

/// Parse a project's file. `profile`, `tiers`, `review`, `gate` and
/// `escalate` are the defaults' and are refused here.
pub fn parse_project(text: &str) -> Result<ProjectTable, String> {
    let f: File = toml::from_str(text).map_err(|e| format!("the project's routing file: {e}"))?;
    for (key, present) in [
        ("profile", f.profile.is_some()),
        ("tiers", f.tiers.is_some()),
        ("review", f.review.is_some()),
        ("gate", f.gate.is_some()),
        ("escalate", f.escalate.is_some()),
    ] {
        if present {
            return Err(format!(
                "the project's routing file may not set [{key}]: it is the defaults' in version 1 \
                 (a project may have `version`, `because`, a [pin] and [[rule]]s)"
            ));
        }
    }
    let version = f
        .version
        .ok_or("the project's routing file needs `version`")?;
    if f.pin.is_none() && f.rule.is_empty() {
        return Err("the project's routing file has neither a [pin] nor a [[rule]]".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for r in &f.rule {
        if !seen.insert(r.id.as_str()) {
            return Err(format!("the project's routing file repeats rule {}", r.id));
        }
        if defaults().rules.iter().any(|d| d.id == r.id) {
            return Err(format!(
                "the project's rule {} has the id of a default rule: claims about a rule are \
                 found by its id, so name it differently",
                r.id
            ));
        }
    }
    Ok(ProjectTable {
        version,
        because: f.because,
        rules: f.rule,
        pin: f.pin,
    })
}

/// Where project files are: `$VYBELOG_ROUTE_DIR`, else
/// `$XDG_CONFIG_HOME/vybelog/route`, else `~/.config/vybelog/route`.
pub fn default_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("VYBELOG_ROUTE_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")))?;
    Some(base.join("vybelog").join("route"))
}

/// A project's table from `dir/<project>.toml`; `None` when it has none.
pub fn load_project(dir: &Path, project: &str) -> Result<Option<ProjectTable>, String> {
    let path = dir.join(format!("{project}.toml"));
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    parse_project(&text)
        .map(Some)
        .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_defaults_parse_and_name_the_v1_rules() {
        let d = defaults();
        assert_eq!(d.version, 1);
        let ids: Vec<&str> = d.rules.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "search",
                "design",
                "open",
                "verify-risky",
                "mechanical-large",
                "mechanical",
                "build-settled",
                "fallback"
            ]
        );
        assert_eq!(d.tiers.models.last().map(String::as_str), Some("opus"));
    }

    #[test]
    fn a_project_file_may_not_set_the_defaults_parts() {
        for part in [
            "[profile]\nkind=[]\nrisk=[]\nnovelty=[]\nsize=[]",
            "[tiers]\nharness=\"h\"\nmodels=[\"m\"]\neffort=\"high\"",
            "[escalate]\nexit_failures=1\nquestion=\"off\"\noutside_scope=false\nmax_commits=1\nbecause=\"b\"",
        ] {
            let text =
                format!("version = 1\n[pin]\nharness=\"h\"\nmodel=\"m\"\nbecause=\"b\"\n{part}");
            let e = parse_project(&text).expect_err("refused");
            assert!(e.contains("may not set"), "{e}");
        }
    }

    #[test]
    fn a_project_file_with_a_pin_and_a_rule_parses() {
        let t = parse_project(
            "version = 1\nbecause = \"dec-x\"\n[pin]\nharness=\"claude-code\"\nmodel=\"opus\"\n\
             effort=\"high\"\nexcept=[\"search\"]\nbecause=\"dec-x\"\n\
             [[rule]]\nid=\"p1\"\nwhen={ track=\"wave\", kind=\"build\" }\n\
             route={ harness=\"agy\", model=\"m2\", flags=\"--x\" }\nbecause=\"b\"\n",
        )
        .expect("parses");
        assert_eq!(t.pin.expect("pin").except, ["search"]);
        assert_eq!(t.rules[0].when.as_ref().expect("when").kind, ["build"]);
    }
}
