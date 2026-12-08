use std::sync::Mutex;

use serde::Serialize;
use serde_json::{Map, Value};
use time::OffsetDateTime;

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Record {
    Call(CallRecord),
    Query(QueryRecord),
}

#[derive(Clone, Serialize)]
pub struct CallRecord {
    pub method: String,
    pub path: String,
    pub body: Value,
    pub status: u16,
    pub answer: Value,
    #[serde(with = "time::serde::rfc3339")]
    pub started_at: OffsetDateTime,
    pub duration_ms: u64,
    pub scenario: Option<u32>,
    pub request_id: String,
}

#[derive(Clone, Serialize)]
pub struct QueryRecord {
    pub sql: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<Vec<Map<String, Value>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub started_at: OffsetDateTime,
    pub duration_ms: u64,
    pub scenario: Option<u32>,
}

pub fn milliseconds_since(started: std::time::Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[derive(Default)]
pub struct Records {
    records: Mutex<Vec<Record>>,
    scenario: Mutex<Option<u32>>,
}

impl Records {
    pub fn push(&self, record: Record) {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(record);
    }

    pub fn list(&self) -> Vec<Record> {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn start_scenario(&self, scenario: u32) {
        *self.scenario.lock().unwrap_or_else(|e| e.into_inner()) = Some(scenario);
    }

    pub fn scenario(&self) -> Option<u32> {
        *self.scenario.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub fn json_or_text(bytes: &[u8]) -> Value {
    if bytes.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned()))
}

#[cfg(test)]
mod tests;
