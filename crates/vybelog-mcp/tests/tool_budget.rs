//! The tool surface is a standing cost, so it is asserted, not assumed.
//!
//! Every tool's name, description and JSON schema sits in the context of every
//! session that loads it, on every request, and a 75-tool server comes to
//! 10-20k tokens of permanent overhead per agent. A small surface is one of
//! vybelog's commitments, and it would be careless to let this server drift to
//! fifteen tools unnoticed.
//!
//! These tests fail when the surface grows. That is the point: growing it should
//! be a deliberate edit here with a justification.

use serde_json::Value;
use vybelog_mcp::GraphServer;

/// The bytes `tools/list` cost before the coordination parts of docs/06, and the ceiling then.
const BASE: usize = 11_800;

/// docs/06 §2.5's budget: each part's share of the surface added since, in
/// bytes. The ceiling is the sum, so a change to what a part may spend is a
/// deliberate edit to one named line. C is `hold` with `register`, and with the
/// rule, stated in `hold`'s text, that `heavy` and `cpu` are released between
/// steps. D includes `recall`'s `caller`, which the identity hook fills so that
/// binding and directives reach a Claude Code subagent's reads. O is the owed
/// register (docs/07 §4.1): `remember`'s kind `owed`, `recall`'s query `owed`,
/// the edges `takes` and `waits-on` in `remember`'s and `link`'s edge lists, and
/// `derived-from`'s longer description. The whole `tools/list` is 16,954 bytes.
const SHARES: [(&str, usize); 6] = [
    ("D tracks and resume", 1_240),
    ("C hold, with register", 2_240),
    ("E pushes", 315),
    ("F routing", 510),
    ("G directives", 185),
    ("O owed register", 750),
];

fn ceiling() -> usize {
    BASE + SHARES.iter().map(|(_, bytes)| bytes).sum::<usize>()
}

fn manifest() -> Vec<Value> {
    GraphServer::tool_manifest()
        .into_iter()
        .map(|t| serde_json::to_value(t).expect("a tool serialises"))
        .collect()
}

fn size(tools: &[Value]) -> usize {
    serde_json::to_string(tools).expect("tools serialise").len()
}

/// Remove from `tools` the enum values `variants` of the property `field` of
/// `tool`'s input schema, and the properties `fields` of it.
fn without(tools: &mut [Value], tool: &str, field: &str, variants: &[&str], fields: &[&str]) {
    let Some(t) = tools.iter_mut().find(|t| t["name"] == tool) else {
        return;
    };
    let schema = &mut t["inputSchema"];
    if let Some(props) = schema["properties"].as_object_mut() {
        for f in fields {
            props.remove(*f);
        }
    }
    // The enum lives in `$defs`, as `oneOf` entries with a `const`.
    if let Some(defs) = schema["$defs"].as_object_mut() {
        for def in defs.values_mut() {
            if let Some(one_of) = def["oneOf"].as_array_mut() {
                one_of.retain(|v| !variants.iter().any(|name| v["const"] == *name));
            }
        }
    }
    let _ = field;
}

/// Bytes a part's additions cost: the manifest, less what the part added.
fn part_cost(part: &str) -> usize {
    let whole = manifest();
    let mut less = whole.clone();
    match part {
        "D tracks and resume" => {
            without(
                &mut less,
                "remember",
                "kind",
                &["brief", "handoff", "close"],
                &["track"],
            );
            without(
                &mut less,
                "recall",
                "query",
                &["resume", "tracks"],
                &["track", "caller"],
            );
        }
        "C hold, with register" => {
            less.retain(|t| t["name"] != "hold");
        }
        "E pushes" => {
            without(&mut less, "remember", "kind", &["push"], &[]);
            without(&mut less, "recall", "query", &["pushes"], &[]);
        }
        "F routing" => {
            without(&mut less, "remember", "kind", &["outcome"], &["measures"]);
            without(&mut less, "recall", "query", &["route"], &[]);
        }
        "G directives" => {
            without(&mut less, "remember", "kind", &["directive"], &[]);
        }
        "O owed register" => {
            without(
                &mut less,
                "remember",
                "kind",
                &["owed", "takes", "waits-on"],
                &[],
            );
            without(&mut less, "recall", "query", &["owed"], &[]);
            without(&mut less, "link", "edge", &["takes", "waits-on"], &[]);
            // `derived-from` reaches what an item cites: the
            // description it had before is put back, so the longer one is
            // counted here and not left unattributed.
            let now = serde_json::to_string(&less).unwrap().replace(
                "Claim -> Artifact/Measurement/Claim/Decision/Question. Computed from it.",
                "Claim -> Artifact/Measurement. Computed from it.",
            );
            less = serde_json::from_str(&now).unwrap();
        }
        other => panic!("no such part: {other}"),
    }
    size(&whole) - size(&less)
}

/// Five tools by name, so swapping one for another is also visible.
///
/// Four, then five: `branch` was added at a measured 864 bytes (see
/// `docs/01-schema-and-tools.md` §4.1) because a round's findings sit on a
/// branch until something merges it. `hold` is docs/06's fifth, for machine
/// state that is not memory: the reason `branch` became a tool applies, one
/// schema should not describe two unrelated verbs.
#[test]
fn the_server_exposes_exactly_five_tools() {
    let mut names: Vec<_> = GraphServer::tool_manifest()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["branch", "hold", "link", "recall", "remember"],
        "the tool surface changed. An extra tool has to be justified in \
         context-token terms; adding one here means updating docs/01-schema-and-tools.md \
         with that justification."
    );
}

/// The wire cost of `tools/list`, which every session pays on every request.
///
/// The ceiling is the sum of [`BASE`] and the parts' named shares. It is close to
/// the current size on purpose: a generous ceiling would not catch the failure
/// this guards against, schemars quietly shipping implementer rationale from
/// doc comments into `$defs`, which cost 1.1 KB here before it was noticed.
#[test]
fn the_standing_schema_cost_stays_bounded() {
    let tools = manifest();
    let encoded = size(&tools);
    let mut per_tool: Vec<(String, usize)> = tools
        .iter()
        .map(|t| {
            (
                t["name"].as_str().unwrap_or("?").to_string(),
                serde_json::to_string(t).map(|s| s.len()).unwrap_or(0),
            )
        })
        .collect();
    per_tool.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
    println!("tools/list: {encoded} of {} bytes; {per_tool:?}", ceiling());
    assert!(
        encoded <= ceiling(),
        "tools/list is {encoded} bytes, over the {}-byte ceiling. Every session pays this \
         on every request. Largest first: {per_tool:?}. Check whether a doc comment leaked into \
         the JSON schema — `#[schemars(description = \"\")]` suppresses it while keeping \
         the rustdoc.",
        ceiling()
    );
}

/// Each part stays within its share, so one part's wordiness is not paid for by
/// another's, and the part that overspends is named.
#[test]
fn every_part_stays_within_its_share() {
    for (part, share) in SHARES {
        let cost = part_cost(part);
        println!("{part}: {cost} of {share} bytes");
        assert!(
            cost <= share,
            "part `{part}` adds {cost} bytes to tools/list, over its {share}-byte share. \
             Shorten a description, never a behaviour."
        );
    }
}

/// Descriptions must exist: a tool a model cannot understand is pure cost.
#[test]
fn every_tool_is_described() {
    for tool in GraphServer::tool_manifest() {
        let described = tool.description.as_ref().is_some_and(|d| d.len() > 40);
        assert!(described, "tool `{}` has no usable description", tool.name);
    }
}

/// `remember` must keep offering `artifact`.
///
/// It was added deliberately, at a measured +268 bytes, because `derived-from`
/// otherwise had no destination a model could create — see
/// `docs/01-schema-and-tools.md` §4.1. Dropping it to save schema bytes would
/// silently re-break `recall(query="evidence")`.
#[test]
fn remember_can_still_write_artifacts() {
    let tools = GraphServer::tool_manifest();
    let remember = tools
        .iter()
        .find(|t| t.name == "remember")
        .expect("remember is missing");
    let schema = serde_json::to_string(&remember.input_schema).expect("schema serialises");
    assert!(
        schema.contains("artifact"),
        "`remember` no longer offers the artifact kind; `derived-from` has no reachable destination"
    );
}

/// The arguments that carry who is writing, where to, how widely to read, and
/// (docs/06) which track and which machine resource.
///
/// Each exists because the first project to use the graph could not do
/// without it: every write was attributed to the server, every read crossed
/// projects, and nothing could be held back from `main`. Dropping one to save
/// schema bytes would silently restore the defect. `void` is the only way out
/// of an edge asserted by mistake, and `agent` is how a voiding says who.
/// `watch` and `await_answer` are the only channel between a coordinator and
/// an agent of a harness without `SendMessage`.
#[test]
fn the_identity_scope_and_branch_arguments_are_offered() {
    let tools = GraphServer::tool_manifest();
    let schema = |name: &str| {
        let tool = tools
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("{name} is missing"));
        serde_json::to_string(&tool.input_schema).expect("schema serialises")
    };
    for (tool, argument) in [
        ("remember", "\"agent\""),
        ("remember", "\"branch\""),
        ("remember", "\"track\""),
        ("remember", "\"measures\""),
        ("remember", "\"brief\""),
        ("remember", "\"handoff\""),
        ("remember", "\"close\""),
        ("remember", "\"push\""),
        ("remember", "\"outcome\""),
        ("remember", "\"directive\""),
        ("link", "\"branch\""),
        ("link", "\"void\""),
        ("link", "\"agent\""),
        ("recall", "\"watch\""),
        ("recall", "\"await_answer\""),
        ("recall", "\"timeout_s\""),
        ("recall", "\"branch\""),
        ("recall", "\"all_projects\""),
        ("recall", "\"track\""),
        ("recall", "\"caller\""),
        ("recall", "\"resume\""),
        ("recall", "\"tracks\""),
        ("recall", "\"pushes\""),
        ("recall", "\"route\""),
        ("hold", "\"acquire\""),
        ("hold", "\"release\""),
        ("hold", "\"list\""),
        ("hold", "\"register\""),
        ("hold", "\"weight\""),
        ("hold", "\"wait_s\""),
        ("hold", "\"purpose\""),
        ("hold", "\"track\""),
        ("hold", "\"agent\""),
        ("hold", "\"expect_min\""),
    ] {
        assert!(
            schema(tool).contains(argument),
            "`{tool}` no longer offers {argument}"
        );
    }
}
