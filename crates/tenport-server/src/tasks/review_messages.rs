use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::model::ReviewFinished;
use super::state::{Finding, NewWord, ReviewItem};

const JSON_FENCE: &str = "```json";
const FENCE: &str = "```";

#[derive(Serialize, Deserialize)]
struct ReviewBlock {
    items: Vec<ReviewItem>,
    new_words: Vec<NewWord>,
    findings: Vec<Finding>,
}

pub fn parsed(mut review: ReviewFinished) -> ReviewFinished {
    if review.fields.contains_key("items") {
        return review;
    }
    let Some(Value::String(message)) = review.fields.get("message") else {
        return review;
    };
    let fields = review_fields(message);
    review.fields.extend(fields);
    review
}

fn review_fields(message: &str) -> Map<String, Value> {
    let block = json_blocks(message)
        .last()
        .and_then(|block| serde_json::from_str::<ReviewBlock>(block).ok());
    let value = match block {
        Some(block) => json!(block),
        None => json!({ "items": [], "new_words": [], "findings": [], "text": message }),
    };
    match value {
        Value::Object(fields) => fields,
        _ => Map::new(),
    }
}

fn json_blocks(message: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut rest = message;
    while let Some((block, after)) = next_json_block(rest) {
        blocks.push(block);
        rest = after;
    }
    blocks
}

fn next_json_block(text: &str) -> Option<(&str, &str)> {
    let fenced = &text[text.find(JSON_FENCE)? + JSON_FENCE.len()..];
    let body = &fenced[fenced.find('\n')? + 1..];
    let end = body.find(FENCE)?;
    Some((&body[..end], &body[end + FENCE.len()..]))
}
