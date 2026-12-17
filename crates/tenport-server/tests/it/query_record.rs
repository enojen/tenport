use std::fmt;
use std::sync::{Mutex, Once};

use sqlx::Row;
use tenport_server::db::Db;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber, span};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{Layer, Registry};

pub const CALL_HEADER: &str = "x-query-record";
pub const CALL_SPAN_TARGET: &str = "query_record";
const CALL_FIELD: &str = "query_record";
const STATEMENT_FIELD: &str = "db.statement";

static STATEMENTS_OF_CALL: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
static INSTALL: Once = Once::new();

pub fn install() {
    INSTALL.call_once(|| {
        let filter = Targets::new()
            .with_target("sqlx::query", Level::DEBUG)
            .with_target(CALL_SPAN_TARGET, Level::INFO);
        let _ = Registry::default()
            .with(StatementLayer.with_filter(filter))
            .try_init();
    });
}

struct CallId(String);

struct StatementLayer;

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for StatementLayer {
    fn on_new_span(
        &self,
        attributes: &span::Attributes<'_>,
        id: &span::Id,
        context: Context<'_, S>,
    ) {
        let mut visitor = FieldVisitor::new(CALL_FIELD);
        attributes.record(&mut visitor);
        let (Some(call), Some(span)) = (visitor.value, context.span(id)) else {
            return;
        };
        span.extensions_mut().insert(CallId(call));
    }

    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        let mut visitor = FieldVisitor::new(STATEMENT_FIELD);
        event.record(&mut visitor);
        let Some(statement) = visitor.value else {
            return;
        };
        let call = context.event_scope(event).and_then(|scope| {
            scope
                .into_iter()
                .find_map(|span| span.extensions().get::<CallId>().map(|id| id.0.clone()))
        });
        if let Some(call) = call {
            STATEMENTS_OF_CALL.lock().unwrap().push((call, statement));
        }
    }
}

struct FieldVisitor {
    name: &'static str,
    value: Option<String>,
}

impl FieldVisitor {
    fn new(name: &'static str) -> Self {
        Self { name, value: None }
    }
}

impl Visit for FieldVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == self.name {
            self.value = Some(value.to_owned());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == self.name && self.value.is_none() {
            self.value = Some(format!("{value:?}"));
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Repeat {
    pub statement: String,
    pub count: usize,
}

#[derive(Debug, PartialEq)]
pub struct WholeTableRead {
    pub statement: String,
    pub table: String,
}

#[derive(Debug)]
pub struct QueryRecord {
    statements: Vec<String>,
    whole_table_reads: Vec<WholeTableRead>,
}

impl QueryRecord {
    pub fn count_of(&self, statement_part: &str) -> usize {
        self.statements
            .iter()
            .filter(|statement| statement.contains(statement_part))
            .count()
    }

    pub fn repeats(&self) -> Vec<Repeat> {
        let mut counted: Vec<Repeat> = Vec::new();
        for statement in &self.statements {
            match counted
                .iter_mut()
                .find(|repeat| &repeat.statement == statement)
            {
                Some(repeat) => repeat.count += 1,
                None => counted.push(Repeat {
                    statement: statement.clone(),
                    count: 1,
                }),
            }
        }
        counted.retain(|repeat| repeat.count > 1);
        counted
    }

    pub fn whole_table_reads(&self) -> &[WholeTableRead] {
        &self.whole_table_reads
    }
}

impl fmt::Display for QueryRecord {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(out, "{} statements", self.statements.len())?;
        for (number, statement) in self.statements.iter().enumerate() {
            writeln!(out, "{:>3}. {}", number + 1, one_line(statement))?;
        }
        for repeat in self.repeats() {
            writeln!(
                out,
                "repeated {} times: {}",
                repeat.count,
                one_line(&repeat.statement)
            )?;
        }
        for read in &self.whole_table_reads {
            writeln!(
                out,
                "reads the whole table {}: {}",
                read.table,
                one_line(&read.statement)
            )?;
        }
        Ok(())
    }
}

fn one_line(statement: &str) -> String {
    statement.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub async fn take(call: &str, db: &Db) -> QueryRecord {
    let statements: Vec<String> = {
        let mut all = STATEMENTS_OF_CALL.lock().unwrap();
        let (mine, others) = all.drain(..).partition(|(owner, _)| owner == call);
        *all = others;
        mine.into_iter().map(|(_, statement)| statement).collect()
    };
    let whole_table_reads = whole_table_reads_of(db, &statements).await;
    QueryRecord {
        statements,
        whole_table_reads,
    }
}

pub async fn whole_table_reads_of(db: &Db, statements: &[String]) -> Vec<WholeTableRead> {
    let mut reads = Vec::new();
    let mut explained: Vec<&String> = Vec::new();
    for statement in statements {
        if explained.contains(&statement) {
            continue;
        }
        explained.push(statement);
        for table in scanned_tables(db, statement).await {
            reads.push(WholeTableRead {
                statement: statement.clone(),
                table,
            });
        }
    }
    reads
}

async fn scanned_tables(db: &Db, statement: &str) -> Vec<String> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "explain query plan {statement}"
    )))
    .fetch_all(db)
    .await
    .unwrap()
    .iter()
    .filter_map(|row| scanned_table(&row.get::<String, _>("detail")))
    .collect()
}

fn scanned_table(plan_detail: &str) -> Option<String> {
    let table = plan_detail
        .strip_prefix("SCAN ")?
        .split_whitespace()
        .next()?;
    let is_table = table.chars().next()?.is_alphabetic() && table != "CONSTANT";
    is_table.then(|| table.to_owned())
}

mod tests;
