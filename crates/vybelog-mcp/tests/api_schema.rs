//! The JSON API's schema (docs/08 §4.5), written to
//! `harnesses/shared/src/api.schema.json`, from which the harnesses' TypeScript
//! types are generated (`bun run gen:api` in `harnesses/`).
//!
//! A committed schema that differs from the API's types fails this test, which
//! then writes the new one: a change to a row the API returns is seen at once,
//! and the shared package's own test then fails until its types are regenerated.

use std::path::Path;

use vybelog_mcp::api::model::ApiSchema;

#[test]
fn the_committed_api_schema_is_the_apis() {
    let schema = schemars::schema_for!(ApiSchema);
    let fresh = serde_json::to_string_pretty(&schema).expect("a schema serialises") + "\n";
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../harnesses/shared/src/api.schema.json");
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    if committed != fresh {
        std::fs::write(&path, &fresh).expect("write the schema");
        panic!(
            "{} was stale and has been rewritten: commit it, and run `bun run gen:api` in harnesses/",
            path.display()
        );
    }
}
