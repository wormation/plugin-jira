use super::*;
use forms::{ISSUES, VERSIONS};
use serde_json::Map;

type Fields = Map<String, Value>;
type Result<T> = std::result::Result<T, String>;

fn positive(s: &str) -> bool {
    s.bytes().all(|c| c.is_ascii_digit()) && s.parse::<i64>().is_ok_and(|id| id > 0)
}

fn project(key: &str) -> bool {
    key.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn scalar(key: &str, value: Value) -> Result<String> {
    match value {
        Value::String(s) if !s.trim().is_empty() => Ok(s),
        Value::Number(n) if n.is_u64() => Ok(n.to_string()),
        _ => Err(format!("Check {key}: supply a nonblank value")),
    }
}

fn adf(text: &str) -> Result<Value> {
    // Avoid allocating a JSON object per line for documents already over budget.
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.len() > BODY || normalized.lines().take(BODY / 20 + 1).count() > BODY / 20 {
        return Err("Jira document exceeds 2 MiB".into());
    }
    let mut content = Vec::new();
    for (index, line) in normalized.split('\n').enumerate() {
        if index > 0 {
            content.push(json!({"type":"hardBreak"}));
        }
        if !line.is_empty() {
            content.push(json!({"type":"text","text":line}));
        }
    }
    Ok(json!({"type":"doc","version":1,"content":[{"type":"paragraph","content":content}]}))
}

fn ids(key: &str, v: Value) -> Result<Value> {
    let values = match v {
        Value::String(s) if s.trim_start().starts_with('[') => {
            serde_json::from_str::<Vec<Value>>(&s).map_err(|_| format!("Invalid {key} array"))?
        }
        Value::String(s) => s.split(',').map(|s| Value::from(s.trim())).collect(),
        Value::Array(values) => values,
        v => vec![v],
    };
    let mut result = Vec::new();
    for id in values {
        let id = scalar(key, id)?;
        if !positive(&id) {
            return Err(format!("Use positive numeric IDs in {key}"));
        }
        result.push(json!({"id":id}));
    }
    Ok(Value::Array(result))
}

struct Inputs<'a, F> {
    config: &'a Value,
    render: F,
}

impl<F: Fn(&str) -> Option<Value>> Inputs<'_, F> {
    fn optional(&self, key: &str) -> Result<Option<Value>> {
        if self.config.get(key).is_none() || self.config[key] == "" {
            return Ok(None);
        }
        (self.render)(key)
            .map(Some)
            .ok_or_else(|| format!("Check the expression for {key}"))
    }
    fn text(&self, key: &str) -> Result<Option<String>> {
        self.optional(key)?
            .map(|v| match v {
                Value::String(s) if !s.trim().is_empty() => Ok(s),
                _ => Err(format!("Supply nonblank text for {key}")),
            })
            .transpose()
    }
    fn required(&self, key: &str) -> Result<String> {
        self.text(key)?.ok_or_else(|| format!("Supply {key}"))
    }
    fn segment(&self, key: &str) -> Result<String> {
        let s = scalar(
            key,
            (self.render)(key).ok_or_else(|| format!("Supply {key}"))?,
        )?;
        if positive(&s)
            || (key == "project" && project(&s))
            || (key == "issue"
                && s.split_once('-')
                    .is_some_and(|(p, n)| project(p) && positive(n)))
        {
            Ok(s)
        } else {
            Err(format!("Invalid {key} identifier"))
        }
    }
    fn number(&self, key: &str, default: u32) -> Result<u32> {
        let Some(v) = self.optional(key)? else {
            return Ok(default);
        };
        let n = scalar(key, v)?
            .parse::<u32>()
            .map_err(|_| format!("Use a nonnegative integer for {key}"))?;
        if (key == "maxResults" && !(1..=100).contains(&n)) || n > i32::MAX as u32 {
            return Err(format!("Invalid {key} range"));
        }
        Ok(n)
    }
    fn choice(&self, key: &str, default: &str, choices: &[&str]) -> Result<Option<String>> {
        match self.config.get(key) {
            None => Ok(None),
            Some(v) if v == default => Ok(None),
            Some(v) => v
                .as_str()
                .filter(|s| choices.contains(s))
                .map(|s| Some(s.into()))
                .ok_or_else(|| format!("Invalid {key}")),
        }
    }
    fn page(&self) -> Result<form_urlencoded::Serializer<'static, String>> {
        let mut query = form_urlencoded::Serializer::new(String::new());
        query
            .append_pair("startAt", &self.number("startAt", 0)?.to_string())
            .append_pair("maxResults", &self.number("maxResults", 50)?.to_string());
        Ok(query)
    }
    fn search(&self) -> Result<Value> {
        let fields = self
            .text("fields")?
            .unwrap_or_else(|| "summary,status,assignee".into());
        let fields: Vec<_> = fields.split(',').map(str::trim).collect();
        if fields.contains(&"") {
            return Err("Check the search fields".into());
        }
        let mut value = json!({"jql":self.required("jql")?,"fields":fields,"maxResults":self.number("maxResults",50)?});
        if let Some(token) = self.text("nextPageToken")? {
            value["nextPageToken"] = token.into();
        }
        Ok(value)
    }
    fn issue(&self, op: &str) -> Result<Value> {
        let mut fields = match self.optional("additionalFields")? {
            None => Fields::new(),
            Some(Value::Object(obj)) => obj,
            Some(Value::String(s)) => serde_json::from_str::<Fields>(&s)
                .map_err(|_| "Additional fields must be a JSON object")?,
            _ => return Err("Additional fields must be a JSON object".into()),
        };
        if op == "transition" {
            let mut payload = json!({"transition":{"id":self.segment("transitionId")?}});
            if !fields.is_empty() {
                payload["fields"] = Value::Object(fields);
            }
            return Ok(payload);
        }
        for key in [
            "project",
            "issuetype",
            "summary",
            "description",
            "fixVersions",
            "versions",
            "components",
        ] {
            if fields.contains_key(key) {
                return Err(format!(
                    "Remove {key} from additional fields; use its dedicated input"
                ));
            }
        }
        if op == "create" {
            let key = self.required("project")?;
            if !project(&key) {
                return Err("Supply a project key".into());
            }
            fields.insert("project".into(), json!({"key":key}));
            fields.insert(
                "issuetype".into(),
                json!({"id":self.segment("issueTypeId")?}),
            );
            fields.insert("summary".into(), self.required("summary")?.into());
        } else if let Some(summary) = self.text("summary")? {
            fields.insert("summary".into(), summary.into());
        }
        if let Some(text) = self.text("description")? {
            fields.insert("description".into(), adf(&text)?);
        }
        for key in ["fixVersions", "versions", "components"] {
            if let Some(v) = self.optional(key)? {
                fields.insert(key.into(), ids(key, v)?);
            }
        }
        if fields.is_empty() {
            return Err("Supply at least one issue change".into());
        }
        Ok(json!({"fields":fields}))
    }
    fn resource(&self, releases: bool, op: &str) -> Result<Value> {
        let mut changes = json!({});
        if op == "create" {
            if releases {
                changes["projectId"] = json!(
                    self.segment("projectId")?
                        .parse::<i64>()
                        .map_err(|_| "Invalid project ID")?
                );
                changes["released"] = json!(false);
            } else {
                let key = self.required("project")?;
                if !project(&key) {
                    return Err("Supply a project key".into());
                }
                changes["project"] = key.into();
            }
        }
        if matches!(op, "create" | "update") {
            if let Some(name) = self.text("name")? {
                if name.chars().count() > 255 {
                    return Err("Name exceeds 255 characters".into());
                }
                changes["name"] = name.into();
            } else if op == "create" {
                return Err("Supply a name".into());
            }
            if let Some(description) = self.text("description")? {
                changes["description"] = description.into();
            }
        }
        if releases {
            match op {
                "release" | "unrelease" => changes["released"] = json!(op == "release"),
                "archive" | "unarchive" => changes["archived"] = json!(op == "archive"),
                _ => {}
            }
            for key in ["startDate", "releaseDate"] {
                if (matches!(op, "create" | "update") || (op == "release" && key == "releaseDate"))
                    && let Some(s) = self.text(key)?
                {
                    if !s.parse::<chrono::NaiveDate>().is_ok_and(|d| {
                        d.to_string() == s && s.len() == 10 && !s.starts_with("0000")
                    }) {
                        return Err(format!("Invalid {key}; use YYYY-MM-DD"));
                    }
                    changes[key] = s.into();
                }
            }
        } else {
            let clear = op == "update"
                && self
                    .config
                    .get("clearLead")
                    .unwrap_or(&Value::Bool(false))
                    .as_bool()
                    .ok_or("Check Remove component lead")?;
            if let Some(lead) = self.text("leadAccountId")? {
                if clear {
                    return Err("Choose a lead or remove it, not both".into());
                }
                changes["leadAccountId"] = lead.into();
            } else if clear {
                changes["leadAccountId"] = json!("");
            }
            if let Some(choice) = self.choice(
                "assigneeType",
                "omit",
                &[
                    "PROJECT_DEFAULT",
                    "PROJECT_LEAD",
                    "COMPONENT_LEAD",
                    "UNASSIGNED",
                ],
            )? {
                changes["assigneeType"] = choice.into();
            }
        }
        if changes == json!({}) {
            return Err("Supply at least one change".into());
        }
        Ok(changes)
    }
}

impl Job<'_> {
    pub fn prepare(&self, render: impl Fn(&str) -> Option<Value>) -> Result<HttpRequest> {
        let f = Inputs {
            config: self.config,
            render,
        };
        let op = self.op;
        let releases = self.kind == VERSIONS;
        let resource = if releases { "version" } else { "component" };
        let (method, path, body) = match (self.kind, op) {
            (ISSUES, "search") => ("POST", "search/jql".into(), Some(f.search()?)),
            (ISSUES, "create") => ("POST", "issue".into(), Some(f.issue(op)?)),
            (ISSUES, _) => {
                let issue = format!("issue/{}", f.segment("issue")?);
                match op {
                    "get" => ("GET", issue, None),
                    "update" => ("PUT", issue, Some(f.issue(op)?)),
                    "comments" => (
                        "GET",
                        format!("{issue}/comment?{}", f.page()?.finish()),
                        None,
                    ),
                    "comment" => (
                        "POST",
                        format!("{issue}/comment"),
                        Some(json!({"body":adf(&f.required("comment")?)?})),
                    ),
                    "transitions" => ("GET", format!("{issue}/transitions"), None),
                    "transition" => ("POST", format!("{issue}/transitions"), Some(f.issue(op)?)),
                    _ => unreachable!(),
                }
            }
            (_, "list") => {
                let mut query = f.page()?;
                if !releases {
                    query.append_pair("componentSource", "jira");
                }
                if let Some(s) = f.text("query")? {
                    query.append_pair("query", &s);
                }
                if releases
                    && let Some(status) =
                        f.choice("status", "all", &["unreleased", "released", "archived"])?
                {
                    query.append_pair("status", &status);
                }
                (
                    "GET",
                    format!(
                        "project/{}/{}?{}",
                        f.segment("project")?,
                        resource,
                        query.finish()
                    ),
                    None,
                )
            }
            (_, "create") => ("POST", resource.into(), Some(f.resource(releases, op)?)),
            _ => {
                let path = format!("{resource}/{}", f.segment("id")?);
                match op {
                    "get" => ("GET", path, None),
                    "unresolved" => ("GET", format!("{path}/unresolvedIssueCount"), None),
                    _ => ("PUT", path, Some(f.resource(releases, op)?)),
                }
            }
        };
        let mut headers = vec![("Accept".into(), "application/json".into())];
        let body = body.map(|v| v.to_string().into_bytes());
        if let Some(bytes) = &body {
            if bytes.len() > BODY {
                return Err("Jira request exceeds 2 MiB".into());
            }
            headers.push(("Content-Type".into(), "application/json".into()));
        }
        Ok(HttpRequest {
            method: method.into(),
            url: format!("{}/rest/api/3/{path}", self.site),
            headers,
            body,
            timeout_ms: 30_000,
            max_response_bytes: BODY as u32,
        })
    }
}
