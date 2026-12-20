use super::*;
use wormation_plugin_sdk::forms::{Field, option, schema};

pub const ISSUES: &str = "jira.issues";
pub const VERSIONS: &str = "jira.versions";
pub const COMPONENTS: &str = "jira.components";

type Options = &'static [(&'static str, &'static str)];
pub fn operations(kind: &str) -> Options {
    match kind {
        ISSUES => &[
            ("get", "Get issue"),
            ("search", "Search issues"),
            ("create", "Create issue"),
            ("update", "Update issue"),
            ("comments", "List comments"),
            ("comment", "Add comment"),
            ("transitions", "List transitions"),
            ("transition", "Transition issue"),
        ],
        VERSIONS => &[
            ("list", "List releases"),
            ("get", "Get release"),
            ("create", "Create release"),
            ("update", "Update release"),
            ("unresolved", "Count unresolved issues"),
            ("release", "Release"),
            ("unrelease", "Unrelease"),
            ("archive", "Archive"),
            ("unarchive", "Unarchive"),
        ],
        COMPONENTS => &[
            ("list", "List components"),
            ("get", "Get component"),
            ("create", "Create component"),
            ("update", "Update component"),
        ],
        _ => &[],
    }
}

fn input(f: Field, ops: &[&str]) -> Value {
    f.templates().when("operation", ops).render()
}

fn choice(name: &str, label: &str, options: Options, ops: &[&str]) -> Value {
    Field::select(
        name,
        label,
        options
            .iter()
            .map(|(key, label)| option(key, label))
            .collect(),
    )
    .runtime_expression(false)
    .default_value(options[0].0)
    .when("operation", ops)
    .render()
}

fn checkbox(name: &str, label: &str) -> Field {
    Field::switch(name, label)
        .runtime_expression(false)
        .default_value(false)
}

fn fields(kind: &str) -> Vec<Value> {
    let ops = operations(kind);
    let mut fields = vec![
        Field::operation(ops.iter().map(|(key, label)| option(key, label)).collect())
            .default_value(ops[0].0)
            .render(),
    ];
    let edits = &["create", "update"];
    if kind == ISSUES {
        fields.extend([
            input(
                Field::identifier("issue", "Issue key or ID")
                    .default_value("{{ $json.key }}")
                    .placeholder("OPS-42"),
                &[
                    "get",
                    "update",
                    "comments",
                    "comment",
                    "transitions",
                    "transition",
                ],
            ),
            input(
                Field::multiline("jql", "JQL")
                    .required(true)
                    .placeholder("project = OPS ORDER BY key"),
                &["search"],
            ),
            input(
                Field::text("fields", "Fields (comma separated)")
                    .default_value("summary,status,assignee"),
                &["search"],
            ),
            input(Field::text("nextPageToken", "Next page token"), &["search"]),
            input(
                Field::identifier("project", "Project key").placeholder("OPS"),
                &["create"],
            ),
            input(
                Field::identifier("issueTypeId", "Issue type ID"),
                &["create"],
            ),
            input(
                Field::text("summary", "Summary").description("Required to create an issue."),
                edits,
            ),
            input(Field::multiline("description", "Description"), edits),
            input(
                Field::multiline("comment", "Comment").required(true),
                &["comment"],
            ),
            input(
                Field::identifier("transitionId", "Transition ID")
                    .description("Run List transitions to find the ID."),
                &["transition"],
            ),
        ]);
        for (key, label) in [
            ("fixVersions", "Fix versions"),
            ("versions", "Affects versions"),
            ("components", "Components"),
        ] {
            let help = "Supply IDs separated by commas or a JSON array. Leave blank to omit. Use [] to clear on update.";
            fields.push(input(Field::text(key, label).description(help), edits));
        }
        let mut extra = input(
            Field::payload("additionalFields")
                .label("Additional fields (JSON object)")
                .placeholder(r#"{"customfield_10001": 5}"#),
            &["create", "update", "transition"],
        );
        extra["jsonTemplate"] = json!(true);
        fields.push(extra);
    } else {
        let releases = kind == VERSIONS;
        let targets: Vec<_> = ops
            .iter()
            .filter_map(|(op, _)| (!matches!(*op, "list" | "create")).then_some(*op))
            .collect();
        fields.extend([
            input(
                Field::identifier("project", "Project key or ID")
                    .placeholder("OPS")
                    .description(if releases {
                        "Use a project key or its numeric ID."
                    } else {
                        "Use the project key when creating a component."
                    }),
                if releases {
                    &["list"]
                } else {
                    &["list", "create"]
                },
            ),
            input(
                Field::identifier(
                    "id",
                    if releases {
                        "Release ID"
                    } else {
                        "Component ID"
                    },
                ),
                &targets,
            ),
            input(Field::text("query", "Name contains"), &["list"]),
        ]);
        if releases {
            fields.push(choice(
                "status",
                "Status",
                &[
                    ("all", "All"),
                    ("unreleased", "Unreleased"),
                    ("released", "Released"),
                    ("archived", "Archived"),
                ],
                &["list"],
            ));
            fields.push(input(
                Field::identifier("projectId", "Numeric project ID"),
                &["create"],
            ));
        }
        fields.push(input(
            Field::text("name", "Name").description("Required on creation. Up to 255 characters."),
            edits,
        ));
        fields.push(input(Field::multiline("description", "Description"), edits));
        if releases {
            fields.push(input(
                Field::text("startDate", "Start date (YYYY-MM-DD)"),
                edits,
            ));
            fields.push(input(
                Field::text("releaseDate", "Release date (YYYY-MM-DD)")
                    .description("Setting a date on Create or Update only schedules the release."),
                &["create", "update", "release"],
            ));
        } else {
            fields.push(input(
                Field::text("leadAccountId", "Lead account ID"),
                edits,
            ));
            fields.push(
                checkbox("clearLead", "Remove component lead")
                    .when("operation", &["update"])
                    .render(),
            );
            fields.push(choice(
                "assigneeType",
                "Default assignee",
                &[
                    ("omit", "Leave unset"),
                    ("PROJECT_DEFAULT", "Project default"),
                    ("COMPONENT_LEAD", "Component lead"),
                    ("PROJECT_LEAD", "Project lead"),
                    ("UNASSIGNED", "Unassigned"),
                ],
                edits,
            ));
        }
    }
    let pages = if kind == ISSUES { "comments" } else { "list" };
    fields.push(input(
        Field::number("startAt", "Start offset").default_value(0),
        &[pages],
    ));
    let mut limits = vec![pages];
    if kind == ISSUES {
        limits.push("search");
    }
    fields.push(input(
        Field::number("maxResults", "Page size (1–100)").default_value(50),
        &limits,
    ));
    let mut raw = checkbox("useRawData", "Raw data (full response)").render();
    raw["widget"] = json!("checkbox");
    fields.push(raw);
    fields
}

pub fn descriptors() -> Vec<Descriptor> {
    [
        (
            ISSUES,
            "Jira Issues",
            "Search, create and edit issues, add comments and transition work.",
        ),
        (
            VERSIONS,
            "Jira Releases",
            "Manage project versions and check unresolved work before release.",
        ),
        (
            COMPONENTS,
            "Jira Components",
            "Find and manage Jira project components and their leads.",
        ),
    ]
    .into_iter()
    .map(|(kind, name, description)| Descriptor {
        kind: kind.into(),
        display_name: name.into(),
        description: description.into(),
        category: "Integrations".into(),
        icon: match kind {
            VERSIONS => "tags",
            COMPONENTS => "list-tree",
            _ => "list-todo",
        }
        .into(),
        inputs: vec!["main".into()],
        outputs: vec!["main".into()],
        requires: vec![Capability::Expressions, Capability::Batch, Capability::Http],
        dynamic_outputs: false,
        automatic_retry: false,
        config_schema: schema(json!({"fields":fields(kind)}))
            .expect("valid Jira fields")
            .to_string(),
    })
    .collect()
}
