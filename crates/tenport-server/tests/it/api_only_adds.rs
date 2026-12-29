use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
struct ApiBreak {
    place: String,
    what: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Request,
    Answer,
}

#[derive(Default)]
struct Flat {
    types: Option<BTreeSet<String>>,
    properties: BTreeMap<String, Value>,
    required: BTreeSet<String>,
    values: Option<BTreeSet<String>>,
    items: Option<Value>,
    variants: Vec<Value>,
}

const METHODS: [&str; 7] = ["get", "put", "post", "delete", "patch", "head", "options"];

fn resolve<'a>(doc: &'a Value, schema: &'a Value) -> &'a Value {
    let mut current = schema;
    while let Some(reference) = current["$ref"].as_str() {
        match doc.pointer(reference.trim_start_matches('#')) {
            Some(target) => current = target,
            None => break,
        }
    }
    current
}

fn strings(value: &Value) -> BTreeSet<String> {
    match value {
        Value::String(one) => BTreeSet::from([one.clone()]),
        Value::Array(many) => many
            .iter()
            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
            .collect(),
        _ => BTreeSet::new(),
    }
}

fn flatten(doc: &Value, schema: &Value) -> Flat {
    let schema = resolve(doc, schema);
    let mut flat = Flat {
        types: schema.get("type").map(strings),
        values: schema.get("enum").map(strings),
        required: strings(&schema["required"]),
        items: schema.get("items").cloned(),
        ..Flat::default()
    };
    if let Some(properties) = schema["properties"].as_object() {
        flat.properties = properties
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
    }
    for list in ["oneOf", "anyOf"] {
        flat.variants
            .extend(schema[list].as_array().cloned().unwrap_or_default());
    }
    for member in schema["allOf"].as_array().into_iter().flatten() {
        let member = flatten(doc, member);
        flat.types = flat.types.or(member.types);
        flat.values = flat.values.or(member.values);
        flat.items = flat.items.or(member.items);
        flat.properties.extend(member.properties);
        flat.required.extend(member.required);
        flat.variants.extend(member.variants);
    }
    flat
}

fn variant_key(doc: &Value, variant: &Value, index: usize) -> String {
    let flat = flatten(doc, variant);
    let event_type = flat
        .properties
        .get("type")
        .and_then(|t| flatten(doc, t).values);
    if let Some(name) = event_type.and_then(|v| v.into_iter().next()) {
        return name;
    }
    if let Some(reference) = variant["$ref"].as_str() {
        return reference.rsplit('/').next().unwrap_or(reference).to_owned();
    }
    match flat.types.and_then(|t| t.into_iter().next()) {
        Some(kind) => kind,
        None => index.to_string(),
    }
}

struct Walk<'a> {
    old: &'a Value,
    new: &'a Value,
    side: Side,
    seen: BTreeSet<String>,
    found: Vec<ApiBreak>,
}

impl Walk<'_> {
    fn add(&mut self, place: &str, what: String) {
        self.found.push(ApiBreak {
            place: place.to_owned(),
            what,
        });
    }

    fn schema(&mut self, place: &str, old: &Value, new: &Value) {
        let visited = format!("{:?}|{old}|{new}", self.side);
        if old["$ref"].is_string() && !self.seen.insert(visited) {
            return;
        }
        let (old, new) = (flatten(self.old, old), flatten(self.new, new));
        self.types(place, &old, &new);
        self.values(place, &old, &new);
        self.properties(place, &old, &new);
        if let (Some(old), Some(new)) = (&old.items, &new.items) {
            self.schema(&format!("{place}[]"), old, new);
        }
        self.variants(place, &old, &new);
    }

    fn types(&mut self, place: &str, old: &Flat, new: &Flat) {
        let (Some(was), Some(is)) = (&old.types, &new.types) else {
            return;
        };
        let kept = match self.side {
            Side::Request => was.is_subset(is),
            Side::Answer => is.is_subset(was),
        };
        if !kept {
            self.add(place, format!("the type changes from {was:?} to {is:?}"));
        }
    }

    fn values(&mut self, place: &str, old: &Flat, new: &Flat) {
        let (Some(was), Some(is)) = (&old.values, &new.values) else {
            return;
        };
        if self.side == Side::Request && !was.is_subset(is) {
            let lost: Vec<_> = was.difference(is).collect();
            self.add(place, format!("the request no longer takes {lost:?}"));
        }
    }

    fn properties(&mut self, place: &str, old: &Flat, new: &Flat) {
        for (name, was) in &old.properties {
            let at = format!("{place}.{name}");
            let Some(is) = new.properties.get(name) else {
                self.add(&at, "the field is removed".to_owned());
                continue;
            };
            self.schema(&at, was, is);
            let made_required = new.required.contains(name) && !old.required.contains(name);
            if self.side == Side::Request && made_required {
                self.add(
                    &at,
                    "the field is optional before and required now".to_owned(),
                );
            }
        }
        if self.side != Side::Request {
            return;
        }
        for name in new
            .required
            .iter()
            .filter(|n| !old.properties.contains_key(*n))
        {
            self.add(
                &format!("{place}.{name}"),
                "a new required field".to_owned(),
            );
        }
    }

    fn variants(&mut self, place: &str, old: &Flat, new: &Flat) {
        let keyed = |doc: &Value, flat: &Flat| -> BTreeMap<String, Value> {
            let variants = flat.variants.iter().enumerate();
            variants
                .map(|(i, v)| (variant_key(doc, v, i), v.clone()))
                .collect()
        };
        let (was, is) = (keyed(self.old, old), keyed(self.new, new));
        for (key, was) in &was {
            let at = format!("{place}|{key}");
            match is.get(key) {
                Some(is) => self.schema(&at, was, is),
                None => self.add(&at, "the variant is removed".to_owned()),
            }
        }
    }

    fn content(&mut self, place: &str, old: &Value, new: &Value) {
        let (old, new) = (resolve(self.old, old), resolve(self.new, new));
        for (media, was) in old["content"].as_object().into_iter().flatten() {
            let Some(is) = new["content"].get(media) else {
                self.add(place, format!("the media type {media} is removed"));
                continue;
            };
            if let (Some(was), Some(is)) = (was.get("schema"), is.get("schema")) {
                self.schema(place, was, is);
            }
        }
    }

    fn operation(&mut self, name: &str, old: &Value, new: &Value) {
        self.parameters(name, old, new);
        let (was, is) = (
            resolve(self.old, &old["requestBody"]),
            resolve(self.new, &new["requestBody"]),
        );
        if is["required"] == true && was["required"] != true {
            self.add(name, "the request body is required now".to_owned());
        }
        self.side = Side::Request;
        self.content(&format!("{name} request"), was, is);
        self.side = Side::Answer;
        for (status, was) in old["responses"].as_object().into_iter().flatten() {
            let place = format!("{name} {status}");
            match new["responses"].get(status) {
                Some(is) => self.content(&place, was, is),
                None if status.starts_with('2') => {
                    self.add(&place, "the answer is removed".to_owned())
                }
                None => {}
            }
        }
    }

    fn parameters(&mut self, name: &str, old: &Value, new: &Value) {
        let list = |doc: &Value, op: &Value| -> BTreeMap<String, Value> {
            let all = op["parameters"].as_array().into_iter().flatten();
            let named = |p: &Value| {
                format!(
                    "{} {}",
                    p["in"].as_str().unwrap_or(""),
                    p["name"].as_str().unwrap_or("")
                )
            };
            all.map(|p| resolve(doc, p))
                .map(|p| (named(p), p.clone()))
                .collect()
        };
        let (was, is) = (list(self.old, old), list(self.new, new));
        self.side = Side::Request;
        for (key, was) in &was {
            let place = format!("{name} parameter {key}");
            match is.get(key) {
                Some(is) => self.schema(&place, &was["schema"], &is["schema"]),
                None => self.add(&place, "the parameter is removed".to_owned()),
            }
        }
        for (key, is) in is.iter().filter(|(k, _)| !was.contains_key(*k)) {
            if is["required"] == true {
                self.add(
                    &format!("{name} parameter {key}"),
                    "a new required parameter".to_owned(),
                );
            }
        }
    }
}

fn breaks(old: &Value, new: &Value) -> Vec<ApiBreak> {
    let mut walk = Walk {
        old,
        new,
        side: Side::Request,
        seen: BTreeSet::new(),
        found: Vec::new(),
    };
    for (path, operations) in old["paths"].as_object().into_iter().flatten() {
        for method in METHODS.iter().filter(|m| operations.get(**m).is_some()) {
            let name = format!("{} {path}", method.to_uppercase());
            match new["paths"][path].get(*method) {
                Some(is) => walk.operation(&name, &operations[*method], is),
                None => walk.add(&name, "the operation is removed".to_owned()),
            }
        }
    }
    walk.found
}

struct Versions {
    api: Value,
    allowed: Value,
}

fn entries(list: &Value) -> Vec<(String, String)> {
    let entry = |e: &Value| {
        (
            e["place"].as_str().unwrap_or("").to_owned(),
            e["reason"].as_str().unwrap_or("").trim().to_owned(),
        )
    };
    list.as_array().into_iter().flatten().map(entry).collect()
}

fn problems(main: &Versions, change: &Versions) -> Vec<String> {
    let on_main: BTreeSet<_> = entries(&main.allowed)
        .into_iter()
        .map(|(place, _)| place)
        .collect();
    let new_entries: Vec<_> = entries(&change.allowed)
        .into_iter()
        .filter(|(place, _)| !on_main.contains(place))
        .collect();
    let found = breaks(&main.api, &change.api);
    let mut problems = Vec::new();
    for api_break in &found {
        if !new_entries
            .iter()
            .any(|(place, _)| *place == api_break.place)
        {
            problems.push(format!("{}: {}", api_break.place, api_break.what));
        }
    }
    for (place, reason) in &new_entries {
        if !found.iter().any(|b| b.place == *place) {
            problems.push(format!(
                "allowed-api-breaks.json lists {place}, which is no break against main"
            ));
        }
        if reason.is_empty() {
            problems.push(format!(
                "allowed-api-breaks.json lists {place} with no reason"
            ));
        }
    }
    problems
}

fn read_dir_file(dir: &Path, name: &str) -> Result<Option<String>, String> {
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    match std::fs::read_to_string(dir.join(name)) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read {name} in {}: {error}", dir.display())),
    }
}

fn git(repo: &Path, arguments: &[&str]) -> Result<std::process::Output, String> {
    Command::new("git")
        .args(arguments)
        .current_dir(repo)
        .output()
        .map_err(|error| format!("cannot run git: {error}"))
}

fn read_git_file(repo: &Path, reference: &str, name: &str) -> Result<Option<String>, String> {
    let commit = format!("{reference}^{{commit}}");
    if !git(repo, &["rev-parse", "--verify", "--quiet", &commit])?
        .status
        .success()
    {
        return Err(format!("git cannot read {reference}"));
    }
    let object = format!("{reference}:crates/tenport-server/{name}");
    if !git(repo, &["cat-file", "-e", &object])?.status.success() {
        return Ok(None);
    }
    let shown = git(repo, &["show", &object])?;
    String::from_utf8(shown.stdout)
        .map(Some)
        .map_err(|error| format!("{object} is not text: {error}"))
}

fn commit_where_the_branch_left(repo: &Path, reference: &str) -> Result<String, String> {
    let base = git(repo, &["merge-base", "HEAD", reference])?;
    if !base.status.success() {
        return Err(format!(
            "git finds no commit that HEAD and {reference} share"
        ));
    }
    Ok(String::from_utf8_lossy(&base.stdout).trim().to_owned())
}

fn places(old: &Value, new: &Value) -> Vec<String> {
    breaks(old, new).into_iter().map(|b| b.place).collect()
}

fn api(paths: Value, schemas: Value) -> Value {
    json!({ "paths": paths, "components": { "schemas": schemas } })
}

fn post_with(body: Value, schemas: Value) -> Value {
    api(
        json!({ "/things": { "post": { "requestBody": { "required": true, "content": {
            "application/json": { "schema": body } } }, "responses": {} } } }),
        schemas,
    )
}

fn get_with(answer: Value, schemas: Value) -> Value {
    api(
        json!({ "/things": { "get": { "responses": { "200": { "description": "ok", "content": {
            "application/json": { "schema": answer } } } } } } }),
        schemas,
    )
}

fn object(properties: Value, required: Value) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

fn event(name: &str, properties: Value) -> Value {
    json!({ "allOf": [
        object(properties, json!([])),
        { "properties": { "type": { "enum": [name], "type": "string" } }, "required": ["type"] }
    ] })
}

#[test]
fn removing_an_operation_is_a_break() {
    let old = api(
        json!({ "/a": { "get": { "responses": {} }, "post": { "responses": {} } } }),
        json!({}),
    );
    let new = api(json!({ "/a": { "get": { "responses": {} } } }), json!({}));
    assert_eq!(places(&old, &new), vec!["POST /a"]);
    let new = api(json!({}), json!({}));
    assert_eq!(places(&old, &new), vec!["GET /a", "POST /a"]);
}

#[test]
fn adding_an_operation_is_not_a_break() {
    let old = api(json!({ "/a": { "get": { "responses": {} } } }), json!({}));
    let new = api(
        json!({ "/a": { "get": { "responses": {} }, "put": { "responses": {} } },
                "/b": { "get": { "responses": {} } } }),
        json!({}),
    );
    assert!(breaks(&old, &new).is_empty());
}

#[test]
fn removing_a_field_of_a_request_or_an_answer_is_a_break() {
    let two = object(
        json!({ "a": {"type": "string"}, "b": {"type": "string"} }),
        json!([]),
    );
    let one = object(json!({ "a": {"type": "string"} }), json!([]));
    let found = breaks(
        &post_with(two.clone(), json!({})),
        &post_with(one.clone(), json!({})),
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].place, "POST /things request.b");
    let found = breaks(&get_with(two, json!({})), &get_with(one, json!({})));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].place, "GET /things 200.b");
}

#[test]
fn a_removed_field_is_found_behind_a_ref_and_an_array() {
    let schemas = |fields: Value| json!({ "Thing": object(fields, json!([])) });
    let list = json!({ "type": "array", "items": { "$ref": "#/components/schemas/Thing" } });
    let old = get_with(
        list.clone(),
        schemas(json!({ "id": {"type": "string"}, "name": {"type": "string"} })),
    );
    let new = get_with(list, schemas(json!({ "id": {"type": "string"} })));
    assert_eq!(places(&old, &new), vec!["GET /things 200[].name"]);
}

#[test]
fn a_new_optional_field_is_not_a_break() {
    let old = object(json!({ "a": {"type": "string"} }), json!([]));
    let new = object(
        json!({ "a": {"type": "string"}, "b": {"type": "string"} }),
        json!([]),
    );
    assert!(
        breaks(
            &post_with(old.clone(), json!({})),
            &post_with(new.clone(), json!({}))
        )
        .is_empty()
    );
    assert!(breaks(&get_with(old, json!({})), &get_with(new, json!({}))).is_empty());
}

#[test]
fn a_required_request_field_is_a_break_whether_it_is_new_or_was_optional() {
    let old = object(json!({ "a": {"type": "string"} }), json!([]));
    let made_required = object(json!({ "a": {"type": "string"} }), json!(["a"]));
    let added_required = object(
        json!({ "a": {"type": "string"}, "b": {"type": "string"} }),
        json!(["b"]),
    );
    assert_eq!(
        places(
            &post_with(old.clone(), json!({})),
            &post_with(made_required, json!({}))
        ),
        vec!["POST /things request.a"]
    );
    assert_eq!(
        places(
            &post_with(old, json!({})),
            &post_with(added_required, json!({}))
        ),
        vec!["POST /things request.b"]
    );
}

#[test]
fn a_new_required_field_of_an_answer_is_not_a_break() {
    let old = object(json!({ "a": {"type": "string"} }), json!(["a"]));
    let new = object(
        json!({ "a": {"type": "string"}, "b": {"type": "string"} }),
        json!(["a", "b"]),
    );
    assert!(breaks(&get_with(old, json!({})), &get_with(new, json!({}))).is_empty());
}

#[test]
fn changing_the_type_of_a_field_is_a_break() {
    let string = object(json!({ "a": {"type": "string"} }), json!([]));
    let integer = object(json!({ "a": {"type": "integer"} }), json!([]));
    assert_eq!(
        places(
            &post_with(string.clone(), json!({})),
            &post_with(integer.clone(), json!({}))
        ),
        vec!["POST /things request.a"]
    );
    assert_eq!(
        places(&get_with(string, json!({})), &get_with(integer, json!({}))),
        vec!["GET /things 200.a"]
    );
}

#[test]
fn a_request_may_take_more_types_and_an_answer_may_not_give_more() {
    let one = object(json!({ "a": {"type": "string"} }), json!([]));
    let nullable = object(json!({ "a": {"type": ["string", "null"]} }), json!([]));
    assert!(
        breaks(
            &post_with(one.clone(), json!({})),
            &post_with(nullable.clone(), json!({}))
        )
        .is_empty()
    );
    assert_eq!(
        places(
            &post_with(nullable.clone(), json!({})),
            &post_with(one.clone(), json!({}))
        ),
        vec!["POST /things request.a"]
    );
    assert_eq!(
        places(&get_with(one, json!({})), &get_with(nullable, json!({}))),
        vec!["GET /things 200.a"]
    );
}

#[test]
fn removing_an_enum_value_a_request_takes_is_a_break() {
    let two = object(
        json!({ "k": {"type": "string", "enum": ["x", "y"]} }),
        json!([]),
    );
    let one = object(json!({ "k": {"type": "string", "enum": ["x"]} }), json!([]));
    assert_eq!(
        places(
            &post_with(two.clone(), json!({})),
            &post_with(one.clone(), json!({}))
        ),
        vec!["POST /things request.k"]
    );
    assert!(
        breaks(
            &post_with(one.clone(), json!({})),
            &post_with(two.clone(), json!({}))
        )
        .is_empty()
    );
}

#[test]
fn a_new_enum_value_in_an_answer_is_not_a_break() {
    let two = object(
        json!({ "k": {"type": "string", "enum": ["x", "y"]} }),
        json!([]),
    );
    let one = object(json!({ "k": {"type": "string", "enum": ["x"]} }), json!([]));
    assert!(breaks(&get_with(one, json!({})), &get_with(two, json!({}))).is_empty());
}

#[test]
fn removing_an_event_type_or_a_field_of_an_event_is_a_break() {
    let started = event(
        "task.started",
        json!({ "at": {"type": "string"}, "by": {"type": "string"} }),
    );
    let closed = event("task.closed", json!({ "reason": {"type": "string"} }));
    let events = |variants: Vec<Value>| json!({ "Events": { "oneOf": variants } });
    let reference = json!({ "$ref": "#/components/schemas/Events" });
    let old = post_with(
        reference.clone(),
        events(vec![started.clone(), closed.clone()]),
    );
    let without_closed = post_with(reference.clone(), events(vec![started.clone()]));
    assert_eq!(
        places(&old, &without_closed),
        vec!["POST /things request|task.closed"]
    );
    let thinner = event("task.started", json!({ "at": {"type": "string"} }));
    let without_field = post_with(reference, events(vec![thinner, closed]));
    assert_eq!(
        places(&old, &without_field),
        vec!["POST /things request|task.started.by"]
    );
}

#[test]
fn a_new_event_type_is_not_a_break() {
    let started = event("task.started", json!({ "at": {"type": "string"} }));
    let closed = event("task.closed", json!({ "reason": {"type": "string"} }));
    let reference = json!({ "$ref": "#/components/schemas/Events" });
    let old = get_with(
        reference.clone(),
        json!({ "Events": { "oneOf": [started.clone()] } }),
    );
    let new = get_with(
        reference,
        json!({ "Events": { "oneOf": [started, closed] } }),
    );
    assert!(breaks(&old, &new).is_empty());
}

#[test]
fn a_recursive_schema_ends() {
    let node = |fields: Value| json!({ "Node": object(fields, json!([])) });
    let child =
        json!({ "child": { "$ref": "#/components/schemas/Node" }, "id": {"type": "string"} });
    let reference = json!({ "$ref": "#/components/schemas/Node" });
    let old = get_with(reference.clone(), node(child));
    let new = get_with(
        reference,
        node(json!({ "child": { "$ref": "#/components/schemas/Node" } })),
    );
    assert_eq!(places(&old, &new), vec!["GET /things 200.id"]);
}

fn field_api(fields: &[&str]) -> Value {
    let properties: serde_json::Map<String, Value> = fields
        .iter()
        .map(|f| (f.to_string(), json!({"type": "string"})))
        .collect();
    get_with(object(Value::Object(properties), json!([])), json!({}))
}

fn versions(fields: &[&str], allowed: Value) -> Versions {
    Versions {
        api: field_api(fields),
        allowed,
    }
}

fn allow(place: &str) -> Value {
    json!([{ "place": place, "reason": "the field was never used" }])
}

#[test]
fn a_break_that_is_not_listed_is_a_problem_naming_its_place() {
    let main = versions(&["a", "b"], json!([]));
    let change = versions(&["a"], json!([]));
    let found = problems(&main, &change);
    assert_eq!(found.len(), 1);
    assert!(found[0].contains("GET /things 200.b"), "{found:?}");
}

#[test]
fn a_break_listed_as_new_passes() {
    let main = versions(&["a", "b"], json!([]));
    let change = versions(&["a"], allow("GET /things 200.b"));
    assert!(problems(&main, &change).is_empty());
}

#[test]
fn an_entry_that_main_has_does_not_excuse_a_break_and_needs_no_break() {
    let listed = allow("GET /things 200.b");
    let main = versions(&["a", "b"], listed.clone());
    let again = versions(&["a"], listed.clone());
    assert_eq!(problems(&main, &again).len(), 1);
    let merged = versions(&["a"], listed.clone());
    let later = versions(&["a"], listed);
    assert!(problems(&merged, &later).is_empty());
}

#[test]
fn a_new_entry_that_matches_no_break_is_a_problem() {
    let main = versions(&["a", "b"], json!([]));
    let change = versions(&["a", "b"], allow("GET /things 200.b"));
    let found = problems(&main, &change);
    assert_eq!(found.len(), 1);
    assert!(found[0].contains("GET /things 200.b"), "{found:?}");
}

#[test]
fn a_new_entry_needs_a_reason() {
    let main = versions(&["a", "b"], json!([]));
    let change = versions(
        &["a"],
        json!([{ "place": "GET /things 200.b", "reason": " " }]),
    );
    let found = problems(&main, &change);
    assert_eq!(found.len(), 1);
    assert!(found[0].contains("reason"), "{found:?}");
}

fn repo_with_a_file() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("crates/tenport-server");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("openapi.json"), "{}").unwrap();
    let identity = ["-c", "user.name=test", "-c", "user.email=test@example.com"];
    for arguments in [vec!["init", "--quiet"], vec!["add", "-A"]] {
        assert!(git(dir.path(), &arguments).unwrap().status.success());
    }
    let commit = [&identity[..], &["commit", "--quiet", "-m", "one"]].concat();
    assert!(git(dir.path(), &commit).unwrap().status.success());
    dir
}

#[test]
fn main_cannot_be_read_from_a_ref_that_does_not_exist() {
    let repo = repo_with_a_file();
    let error = read_git_file(repo.path(), "no-such-ref-of-main", "openapi.json").unwrap_err();
    assert!(error.contains("no-such-ref-of-main"), "{error}");
}

#[test]
fn what_main_got_after_the_branch_left_it_is_not_compared() {
    let repo = repo_with_a_file();
    let run = |arguments: &[&str]| git(repo.path(), arguments).unwrap();
    let left = run(&["rev-parse", "HEAD"]).stdout;
    assert!(run(&["branch", "later-main"]).status.success());
    assert!(run(&["checkout", "--quiet", "later-main"]).status.success());
    let commit = [
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "--quiet",
        "--allow-empty",
        "-m",
        "two",
    ];
    assert!(run(&commit).status.success());
    assert!(run(&["checkout", "--quiet", "-"]).status.success());
    let base = commit_where_the_branch_left(repo.path(), "later-main").unwrap();
    assert_eq!(base, String::from_utf8(left).unwrap().trim());
    assert!(commit_where_the_branch_left(repo.path(), "no-such-ref").is_err());
}

#[test]
fn main_cannot_be_read_from_a_folder_that_does_not_exist() {
    let dir = tempfile::tempdir().unwrap();
    assert!(read_dir_file(&dir.path().join("gone"), "openapi.json").is_err());
}

#[test]
fn a_file_that_main_does_not_have_is_none_and_one_it_has_is_read() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(read_dir_file(dir.path(), "openapi.json"), Ok(None));
    std::fs::write(dir.path().join("openapi.json"), "{}").unwrap();
    assert_eq!(
        read_dir_file(dir.path(), "openapi.json"),
        Ok(Some("{}".to_owned()))
    );
}

#[test]
fn a_file_of_a_commit_is_read_from_git() {
    let repo = repo_with_a_file();
    let read = read_git_file(repo.path(), "HEAD", "openapi.json");
    assert_eq!(read, Ok(Some("{}".to_owned())));
    assert_eq!(
        read_git_file(repo.path(), "HEAD", "no-such-file.json"),
        Ok(None)
    );
}

fn read_of_main(name: &str) -> Result<Option<String>, String> {
    if let Some(dir) = std::env::var_os("TENPORT_MAIN_API_DIR") {
        return read_dir_file(Path::new(&dir), name);
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let base = commit_where_the_branch_left(repo, "origin/main")?;
    read_git_file(repo, &base, name)
}

fn main_versions() -> Result<Versions, String> {
    let api = read_of_main("openapi.json")?.ok_or("main has no openapi.json")?;
    let allowed = read_of_main("allowed-api-breaks.json")?.unwrap_or_else(|| "[]".to_owned());
    let parse = |text: &str| serde_json::from_str(text).map_err(|error| format!("main: {error}"));
    Ok(Versions {
        api: parse(&api)?,
        allowed: parse(&allowed)?,
    })
}

fn committed_versions() -> Versions {
    let read = |name: &str| {
        std::fs::read_to_string(format!("{}/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    };
    Versions {
        api: serde_json::from_str(&read("openapi.json")).unwrap(),
        allowed: serde_json::from_str(&read("allowed-api-breaks.json")).unwrap(),
    }
}

#[test]
fn the_api_only_adds_to_what_main_has() {
    let main = main_versions().unwrap_or_else(|error| {
        panic!("the API cannot be compared with main, so it counts as broken: {error}")
    });
    let found = problems(&main, &committed_versions());
    assert!(
        found.is_empty(),
        "the API breaks clients of main (a change only adds). If the break is meant, list its place \
         with a reason in crates/tenport-server/allowed-api-breaks.json:\n{}",
        found.join("\n")
    );
}
