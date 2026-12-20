use super::*;
use std::collections::BTreeMap;

impl Job<'_> {
    pub fn uncertain(&self, reason: &str) -> String {
        if self.write() {
            format!("{reason} Write outcome unknown. Check Jira before resubmitting.")
        } else {
            reason.into()
        }
    }

    fn error(&self, r: &HttpResponse) -> String {
        let advice = match r.status {
            400 | 422 => {
                if self.op == "search" {
                    "Check JQL, requested fields and continuation token"
                } else {
                    // Report only known field names. Jira may echo the submitted data.
                    let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
                    let fields = [
                        "fixVersions",
                        "versions",
                        "components",
                        "project",
                        "issuetype",
                        "summary",
                        "description",
                        "transition",
                        "name",
                        "leadAccountId",
                        "releaseDate",
                        "startDate",
                    ];
                    if let Some(key) = fields
                        .iter()
                        .find(|key| body["errors"].get(**key).is_some())
                    {
                        return format!(
                            "Jira HTTP {}: check {key}, project membership and editable fields",
                            r.status
                        );
                    }
                    "Check the selected fields, IDs and project"
                }
            }
            401 => "Check your Jira account email and scoped API token",
            403 if self.write() && self.kind != forms::ISSUES => {
                "Check project administration permissions and Jira token scopes"
            }
            403 => "Check project permissions and Jira token scopes",
            404 => "Resource missing or hidden. Check the ID and Browse Projects permission",
            409 => "Conflict. Review the current resource before updating",
            429 => {
                if let Some(seconds) = r
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))
                    .and_then(|(_, v)| v.parse::<u32>().ok())
                {
                    return format!("Jira HTTP 429: throttled. Retry-After: {seconds} seconds");
                }
                "Throttled. Wait before trying again"
            }
            500..=599 => {
                return self.uncertain(&format!("Jira HTTP {}: service failed.", r.status));
            }
            _ => return self.uncertain(&format!("Unexpected Jira HTTP {}.", r.status)),
        };
        format!("Jira HTTP {}: {advice}", r.status)
    }

    pub fn decode(&self, r: HttpResponse) -> Result<String, String> {
        let expected = match (self.kind, self.op) {
            (_, "create" | "comment") => 201,
            (_, "transition") => 204,
            (forms::ISSUES, "update") if r.status == 204 => 204,
            _ => 200,
        };
        if r.status != expected {
            return Err(self.error(&r));
        }
        let invalid = || self.uncertain("Malformed Jira response.");
        if r.body.len() > BODY {
            return Err(self.uncertain("Jira response exceeds 2 MiB."));
        }
        let body = if expected == 204 {
            if !r.body.is_empty() {
                return Err(invalid());
            }
            if self.raw { Value::Null } else { json!({}) }
        } else {
            let v: Value = serde_json::from_slice(&r.body).map_err(|_| invalid())?;
            let ok = match self.op {
                "comments" | "transitions" => v[self.op].is_array(),
                "search" => {
                    v["issues"].is_array()
                        && (v["nextPageToken"].is_null()
                            || v["nextPageToken"]
                                .as_str()
                                .is_some_and(|s| !s.trim().is_empty()))
                }
                "list" => v["values"].is_array(),
                "unresolved" => v["issuesUnresolvedCount"].is_u64(),
                _ => v["id"].as_str().is_some_and(|s| !s.is_empty()) || v["id"].is_u64(),
            };
            if !ok
                || (self.kind == forms::ISSUES
                    && matches!(self.op, "get" | "create")
                    && !v["key"].as_str().is_some_and(|s| !s.is_empty()))
            {
                return Err(invalid());
            }
            v
        };
        if !self.raw {
            return Ok(body.to_string());
        }
        let mut headers = BTreeMap::<String, String>::new();
        for (name, value) in r.headers {
            let key = name.to_ascii_lowercase();
            if key.contains("token")
                || key.contains("auth")
                || key.contains("cookie")
                || key.contains("api-key")
                || key.contains("secret")
            {
                continue;
            }
            headers
                .entry(key)
                .and_modify(|previous| {
                    previous.push_str(", ");
                    previous.push_str(&value);
                })
                .or_insert(value);
        }
        Ok(json!({"status":r.status,"headers":headers,"body":body}).to_string())
    }
}
