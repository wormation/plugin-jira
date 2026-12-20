use host::{HttpRequest, HttpResponse};
use serde_json::{Value, json};
use std::cell::Cell;
use wormation_plugin_sdk::guest_v3::{self as api, *};

mod forms;
mod request;
mod response;
#[cfg(test)]
mod tests;

const BODY: usize = 2 * 1024 * 1024;
const OUTPUT: usize = 16 * 1024 * 1024;

// Each execution owns one guest instance, reused across its batch windows.
thread_local! { static REMAINING: Cell<usize> = const { Cell::new(OUTPUT) }; }

struct Jira;
impl api::exports::wormation::node::node::Guest for Jira {
    fn descriptors() -> Vec<Descriptor> {
        forms::descriptors()
    }
    fn output_ports(_: String, _: String) -> Vec<String> {
        vec!["main".into()]
    }
    fn execute(kind: String, ctx: Context) -> Result<NodeResult, NodeError> {
        let invalid =
            || NodeError::Config("Expected a fresh Jira batch of at most 1024 items".into());
        let batch = ctx.batch.ok_or_else(invalid)?;
        if ctx.resumed || batch.total > 1024 {
            return Err(invalid());
        }
        let config: Value = serde_json::from_str(&ctx.config)
            .map_err(|_| NodeError::Config("Invalid Jira settings".into()))?;
        let job = Job::new(&kind, &config).map_err(NodeError::Config)?;
        let mut count = 0;
        for port in ctx.inputs {
            if port.port != "main" {
                return Err(invalid());
            }
            count += serde_json::from_str::<Vec<Value>>(&port.items)
                .map_err(|_| invalid())?
                .len();
        }
        if batch.offset as usize + count > batch.total as usize {
            return Err(invalid());
        }
        REMAINING.with(|budget| {
            if batch.offset == 0 {
                budget.set(OUTPUT);
            }
            job.run(
                batch.offset,
                count,
                ctx.collect_item_errors,
                budget,
                |name, source| {
                    host::render(name, source)
                        .ok()
                        .and_then(|v| serde_json::from_str(&v).ok())
                },
                host::http_fetch,
            )
            .map(NodeResult::Output)
        })
    }
}
api::export_v3!(Jira with_types_in api);

struct Job<'a> {
    kind: &'a str,
    op: &'a str,
    config: &'a Value,
    site: &'a str,
    raw: bool,
}

impl<'a> Job<'a> {
    fn new(kind: &'a str, config: &'a Value) -> Result<Self, String> {
        if config.get("$expressions").is_some() {
            return Err("Use fixed Jira settings and map only the supported inputs".into());
        }
        let ops = forms::operations(kind);
        let default = ops.first().ok_or("Unknown Jira node")?.0;
        let op = match config.get("operation") {
            None => default,
            Some(v) => {
                ops.iter()
                    .find(|(key, _)| v == key)
                    .ok_or("Select a Jira operation")?
                    .0
            }
        };
        let raw = config
            .get("useRawData")
            .unwrap_or(&Value::Bool(false))
            .as_bool()
            .ok_or("Use a fixed boolean for Raw data")?;
        let site = config["credential"]["url"]
            .as_str()
            .filter(|url| {
                url.strip_prefix("https://api.atlassian.com/ex/jira/")
                    .is_some_and(|id| id.len() == 36 && uuid::Uuid::try_parse(id).is_ok())
            })
            .ok_or("Select a Jira Cloud connection with the exact gateway URL and cloud ID")?;
        Ok(Self {
            kind,
            op,
            config,
            site,
            raw,
        })
    }

    fn write(&self) -> bool {
        !matches!(
            self.op,
            "get" | "list" | "comments" | "transitions" | "unresolved" | "search"
        )
    }

    fn run(
        &self,
        offset: u32,
        count: usize,
        collect: bool,
        budget: &Cell<usize>,
        render: impl Fn(&str, &Source) -> Option<Value>,
        mut send: impl FnMut(&HttpRequest) -> Result<HttpResponse, String>,
    ) -> Result<Vec<Outcome>, NodeError> {
        let mut out = Vec::with_capacity(count);
        let overflow = || {
            NodeError::Execution("Jira output exceeds 16 MiB. Check earlier writes before restarting with fewer items.".into())
        };
        for i in 0..count {
            let origin = Source {
                port: "main".into(),
                index: offset + i as u32,
            };
            if budget.get() == 0 {
                return Err(overflow());
            }
            let result = self.prepare(|name| render(name, &origin)).and_then(|req| {
                let reply = send(&req).map_err(|_| {
                    self.uncertain("Request failed or response exceeded the size limit.")
                })?;
                self.decode(reply)
            });
            let bytes = match &result {
                Ok(item) => item.len(),
                Err(message) => message.len(),
            };
            budget.set(budget.get().checked_sub(bytes).ok_or_else(overflow)?);
            match result {
                Ok(item) => out.push(Outcome::Item(OutputItem {
                    port: "main".into(),
                    origin: Some(origin),
                    item,
                })),
                Err(message) => {
                    out.push(Outcome::Failure(ItemError { origin, message }));
                    if !collect {
                        break;
                    }
                }
            }
        }
        Ok(out)
    }
}
