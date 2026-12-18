use std::collections::BTreeSet;

use serde_json::Value;

#[test]
fn every_operation_of_openapi_json_has_a_helper() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/openapi.json");
    let api: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let source = include_str!("../client.rs");
    let missing: BTreeSet<&str> = api["paths"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|methods| methods.as_object().unwrap().values())
        .map(|operation| operation["operationId"].as_str().unwrap())
        .filter(|id| !source.contains(&format!("pub async fn {id}(")))
        .collect();
    assert!(
        missing.is_empty(),
        "no helper in tests/it/client.rs for the operations: {missing:?}"
    );
}
