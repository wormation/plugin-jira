use super::*;
use forms::*;

const SITE: &str = "https://api.atlassian.com/ex/jira/12345678-1234-1234-1234-123456789abc";
fn config(mut c: Value) -> Value {
    c["credential"] = json!({"url":SITE});
    c
}

fn prepare(kind: &str, c: Value) -> Result<HttpRequest, String> {
    let c = config(c);
    Job::new(kind, &c)?.prepare(|name| c.get(name).cloned())
}

#[test]
fn forms_and_policy() {
    let all = descriptors();
    assert_eq!(all.len(), 3);
    for d in all {
        assert!(!d.automatic_retry);
        let s: Value = serde_json::from_str(&d.config_schema).unwrap();
        let fields = s["fields"].as_array().unwrap();
        assert_eq!(fields[0]["default"], operations(&d.kind)[0].0);
        assert_eq!(fields.last().unwrap()["name"], "useRawData");
        assert!(!fields.iter().any(|f| f["name"] == "credential"));
    }
}

#[test]
fn reject_site_overrides() {
    for site in [
        format!("{SITE}/"),
        format!("{SITE}/../test"),
        format!("{SITE}?a"),
        SITE.replace("jira", "wiki"),
        SITE.replace("api.", "api.evil."),
        SITE.replace("https:", "http:"),
        SITE.replace("1234", "abcd%2f"),
    ] {
        assert!(Job::new(ISSUES, &json!({"credential":{"url":site}})).is_err());
    }
}

#[test]
fn invalid_input_never_reaches_transport() {
    for (kind, cases) in [
        (
            ISSUES,
            vec![
                json!({"operation":"edit"}),
                json!({"issue":"OPS-1","useRawData":"false"}),
                json!({"issue":".."}),
                json!({"issue":"https://elsewhere"}),
                json!({"issue":"OPS-4%2F"}),
                json!({"issue":"OPS-1/comment"}),
                json!({"operation":"search","jql":" "}),
                json!({"operation":"search","jql":"x","maxResults":101}),
                json!({"operation":"create","project":"OPS","issueTypeId":0,"summary":"test"}),
                json!({"operation":"update","issue":1}),
                json!({"operation":"comment","issue":1,"comment":"\n"}),
                json!({"operation":"update","issue":1,"additionalFields":{"components":[]}}),
                json!({"operation":"update","issue":1,"additionalFields":"[]"}),
                json!({"operation":"update","issue":1,"fixVersions":[1,""]}),
                json!({"operation":"update","issue":1,"versions":"1,,2"}),
                json!({"operation":"comments","issue":1,"startAt":-1}),
                json!({"operation":"transition","issue":1,"transitionId":"Done"}),
                json!({"operation":"comment","issue":1,"comment":"x".repeat(BODY)}),
            ],
        ),
        (
            VERSIONS,
            vec![
                json!({"project":"OPS/1"}),
                json!({"operation":"release","id":"-1"}),
                json!({"operation":"create","name":"release","projectId":"OPS"}),
                json!({"operation":"update","id":1,"releaseDate":"2025-02-29"}),
                json!({"operation":"update","id":1,"startDate":"2026-2-1"}),
                json!({"operation":"update","id":1,"name":"x".repeat(256)}),
                json!({"operation":"update","id":1,"released":true}),
                json!({"project":"OPS","status":"unknown"}),
            ],
        ),
        (
            COMPONENTS,
            vec![
                json!({"operation":"update","id":"x/y","name":"a"}),
                json!({"operation":"update","id":1,"assigneeType":"default"}),
                json!({"operation":"update","id":1,"clearLead":true,"leadAccountId":"a"}),
                json!({"operation":"update","id":1,"project":"OPS"}),
                json!({"operation":"create","project":"OPS","name":"  "}),
            ],
        ),
    ] {
        for value in cases {
            let c = config(value);
            if let Ok(job) = Job::new(kind, &c) {
                let out = job
                    .run(
                        0,
                        1,
                        false,
                        &Cell::new(OUTPUT),
                        |k, _| c.get(k).cloned(),
                        |_| panic!("sent invalid {kind}"),
                    )
                    .unwrap();
                assert!(matches!(out.as_slice(), [Outcome::Failure(_)]));
            }
        }
    }
}

#[test]
fn distinct_list_updates_and_dates() {
    for (v, want) in [
        (json!({"summary":"x"}), json!({"summary":"x"})),
        (json!({"components":"[]"}), json!({"components":[]})),
        (
            json!({"versions":[7,"8"]}),
            json!({"versions":[{"id":"7"},{"id":"8"}]}),
        ),
        (
            json!({"fixVersions":"12, 13"}),
            json!({"fixVersions":[{"id":"12"},{"id":"13"}]}),
        ),
    ] {
        let mut c = v;
        c["operation"] = json!("update");
        c["issue"] = json!("OPS-2");
        let body = prepare(ISSUES, c).unwrap().body.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"fields":want})
        );
    }
    for (op, want) in [
        ("update", json!({"releaseDate":"2028-02-29"})),
        (
            "release",
            json!({"released":true,"releaseDate":"2028-02-29"}),
        ),
        ("unrelease", json!({"released":false})),
        ("archive", json!({"archived":true})),
        ("unarchive", json!({"archived":false})),
    ] {
        let req = prepare(
            VERSIONS,
            json!({"operation":op,"id":2,"releaseDate":"2028-02-29"}),
        )
        .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&req.body.unwrap()).unwrap(),
            want
        );
    }
}

fn response(status: u16, data: &str) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![
            ("Authorization".into(), "hidden".into()),
            ("Set-Cookie".into(), "hidden".into()),
            ("Retry-After".into(), "8".into()),
        ],
        body: data.as_bytes().to_vec(),
    }
}

#[test]
fn strict_errors_and_raw() {
    for raw in [false, true] {
        let c = config(json!({"operation":"unresolved","useRawData":raw}));
        let job = Job::new(VERSIONS, &c).unwrap();
        for data in [
            "{}",
            "null",
            "[]",
            "invalid",
            r#"{"issuesUnresolvedCount":"0"}"#,
            r#"{"issuesUnresolvedCount":-1}"#,
        ] {
            assert!(job.decode(response(200, data)).is_err());
        }
        for status in [301, 400, 401, 403, 404, 409, 422, 429, 500, 503] {
            let err = job.decode(response(status, "JIRA_CANARY")).unwrap_err();
            assert!(err.contains(&status.to_string()) && !err.contains("JIRA_CANARY"));
            if status == 429 {
                assert!(err.contains("Retry-After: 8"));
            }
        }
        let mut r = response(429, "hidden");
        r.headers[2].1 = "hidden".into();
        assert!(!job.decode(r).unwrap_err().contains("hidden"));
        let value = json!({"issuesUnresolvedCount":0});
        let out = job.decode(response(200, &value.to_string())).unwrap();
        let expected = if raw {
            json!({"status":200,"headers":{"retry-after":"8"},"body":value})
        } else {
            value
        };
        assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), expected);
    }
}

#[test]
fn windows_keep_absolute_lineage_and_shared_budget() {
    let c = config(json!({"operation":"get"}));
    let job = Job::new(ISSUES, &c).unwrap();
    let data = r#"{"id":"123","key":"OPS-1"}"#;
    let fetch = |_: &HttpRequest| Ok(response(200, data));
    let budget = Cell::new(OUTPUT);
    let render = |_: &str, s: &Source| {
        Some(json!(if s.index == 0 || s.index == 15 {
            "bad"
        } else {
            "OPS-1"
        }))
    };
    let rows = job.run(0, 16, true, &budget, render, fetch).unwrap();
    for (i, row) in rows.iter().enumerate() {
        let source = match row {
            Outcome::Failure(f) if i == 0 || i == 15 => &f.origin,
            Outcome::Item(r) if i > 0 && i < 15 => r.origin.as_ref().unwrap(),
            _ => panic!("wrong outcome"),
        };
        assert_eq!((source.port.as_str(), source.index), ("main", i as u32));
    }
    assert_eq!(
        job.run(0, 16, false, &budget, render, fetch).unwrap().len(),
        1
    );
    assert!(
        job.run(0, 0, false, &budget, render, |_| panic!())
            .unwrap()
            .is_empty()
    );
    let value = json!({"id":"1","key":"OPS-1","padding":""}).to_string();
    let full = value.replace(
        r#""padding":"""#,
        &format!(r#""padding":"{}""#, "a".repeat(BODY - value.len())),
    );
    assert_eq!(full.len(), BODY);
    assert!(job.decode(response(200, &(full.clone() + " "))).is_err());
    budget.set(OUTPUT);
    for offset in [1, 5] {
        job.run(offset, 4, false, &budget, render, |_| {
            Ok(response(200, &full))
        })
        .unwrap();
    }
    assert_eq!(budget.get(), 0);
    assert!(job.run(9, 1, false, &budget, render, |_| panic!()).is_err());
}
