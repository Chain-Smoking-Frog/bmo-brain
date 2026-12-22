//! The OpenAPI document: the committed one is what the code generates.

use bmo_brain::openapi::openapi_json;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

#[test]
fn the_committed_document_is_the_generated_one() {
  let committed = std::fs::read_to_string(format!("{ROOT}/docs/openapi.json")).unwrap_or_default();
  assert!(
    committed == openapi_json(),
    "docs/openapi.json differs from what the code generates; write it again with `bmo-brain openapi`"
  );
}
