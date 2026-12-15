//! Voiding a mistaken edge, and answering a question with a decision, as an
//! agent does it: through the tools, over HTTP.

mod common;

use serde_json::json;
use vybelog_mcp::GraphServer;

/// The brief wrongly superseded, then voided, through `link`: the brief is
/// believed again, history keeps the edge and says who voided it, and the
/// same edge asserted again is reported as still void.
#[tokio::test]
async fn a_wrong_supersedes_is_voided_through_link() {
    let store = common::store().await;
    let base = common::serve(store.clone(), GraphServer::new(store, "mcp-tests")).await;
    let client = common::client(&format!("{base}/mcp/voids")).await;

    let remember = |text: &'static str| json!({"kind": "decision", "text": text, "rationale": "the brief says so"});
    let (out, _) = common::call(
        &client,
        "remember",
        remember("mcp voids: the brief for track A"),
    )
    .await;
    let brief = common::id_in(&out, "dec");
    let (out, _) = common::call(
        &client,
        "remember",
        remember("mcp voids: the brief for track B"),
    )
    .await;
    let other = common::id_in(&out, "dec");
    let edge = json!({"edge": "supersedes", "from": other, "to": brief, "reason": "B replaces A"});
    let (out, failed) = common::call(&client, "link", edge.clone()).await;
    assert!(!failed, "{out}");

    let believe = json!({"query": "believe", "subject": "mcp voids brief track"});
    let (out, _) = common::call(&client, "recall", believe.clone()).await;
    assert!(
        !out.contains(&brief),
        "the superseded brief is still believed: {out}"
    );

    // No reason, no voiding; and nothing to void the other way round.
    let mut void = edge.clone();
    void["void"] = json!(true);
    void["reason"] = json!(" ");
    let (out, failed) = common::call(&client, "link", void.clone()).await;
    assert!(failed && out.contains("requires `reason`"), "{out}");
    let backwards = json!({"edge": "supersedes", "from": brief, "to": other,
                           "reason": "x", "void": true});
    let (out, failed) = common::call(&client, "link", backwards).await;
    assert!(failed && out.contains("no `supersedes` edge"), "{out}");
    let provenance = json!({"edge": "produced-by", "from": brief, "to": "run-0123456789ab",
                            "reason": "x", "void": true});
    let (out, failed) = common::call(&client, "link", provenance).await;
    assert!(failed && out.contains("cannot be voided"), "{out}");

    void["reason"] = json!("B is a different track; it replaced nothing");
    void["agent"] = json!("coordinator");
    let (out, failed) = common::call(&client, "link", void).await;
    assert!(!failed && out.starts_with("voided:"), "{out}");

    let (out, _) = common::call(&client, "recall", believe).await;
    assert!(
        out.contains(&brief),
        "the restored brief is not believed: {out}"
    );
    let (out, _) = common::call(
        &client,
        "recall",
        json!({"query": "history", "node_id": brief}),
    )
    .await;
    assert!(out.contains("B replaces A"), "{out}");
    assert!(
        out.contains("VOIDED") && out.contains("by coordinator"),
        "{out}"
    );
    assert!(out.contains("it replaced nothing"), "{out}");

    // Asserting the same edge again lands on the same, still void, row.
    let (out, failed) = common::call(&client, "link", edge).await;
    assert!(!failed && out.contains("still counts for nothing"), "{out}");
}

/// A decision answering a question takes it off the open list, as a claim's
/// answer does.
#[tokio::test]
async fn a_decision_answers_a_question_through_remember() {
    let store = common::store().await;
    let base = common::serve(store.clone(), GraphServer::new(store, "mcp-tests")).await;
    let client = common::client(&format!("{base}/mcp/voids")).await;

    let (out, _) = common::call(
        &client,
        "remember",
        json!({"kind": "question", "text": "mcp voids: one track or two?"}),
    )
    .await;
    let question = common::id_in(&out, "qst");
    let (out, failed) = common::call(
        &client,
        "remember",
        json!({"kind": "decision", "text": "mcp voids: two tracks", "rationale": "the user chose",
               "links": [{"edge": "answers", "to": question}]}),
    )
    .await;
    assert!(!failed && out.contains("linked:"), "{out}");
    let (out, _) = common::call(
        &client,
        "recall",
        json!({"query": "node", "node_id": question}),
    )
    .await;
    assert!(out.contains("answered"), "{out}");
}
