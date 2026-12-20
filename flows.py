"""Import the portable read-only draft and verify linked items and conditional writes."""

import itertools
import json
import os
import subprocess
import tempfile
from pathlib import Path

from parity import COMPONENT, FIELDS, ISSUE, JQL, NEW, SEARCH, VERSION, clean


def smoke(kinds, recipe):
    nodes = [
        ("start", "trigger.start", {}),
        (
            "search",
            kinds["issues"],
            {
                "operation": "search",
                "credential": "rustmation:credential:0",
                "jql": JQL,
            },
        ),
        ("split", "core.splitOut", {"field": "issues", "outputField": "issue"}),
        (
            "get",
            kinds["issues"],
            {
                "operation": "get",
                "credential": "rustmation:credential:0",
                "issue": "{{ $json.issue.key }}",
            },
        ),
    ]
    return {
        "format": 1,
        "variables": {},
        "flows": [
            {
                "key": "876fb915-c703-45d0-846b-fbe1f64a874c",
                "name": "Jira · Read project issues",
                "credentials": [{"type": recipe, "name": "Jira Cloud smoke account"}],
                "settings": {"tags": ["node-smoke-test"]},
                "definition": {
                    "nodes": [
                        {
                            "id": node,
                            "type": kind,
                            "position": {"x": i * 260, "y": 0},
                            "config": config,
                        }
                        for i, (node, kind, config) in enumerate(nodes)
                    ],
                    "edges": [
                        {"from": left[0], "to": right[0]}
                        for left, right in itertools.pairwise(nodes)
                    ],
                },
            }
        ],
    }


def save(call, flow):
    saved = call(
        "FlowService/SaveFlow", flow=flow, expectedDraftVersion=flow["draftVersion"]
    )["flow"]
    reopened = call("FlowService/GetFlow", id=flow["id"])["flow"]
    assert saved["nodes"] == reopened["nodes"]
    return reopened


def execute(call, flow, node):
    run = call("RunService/StartRun", flowId=flow["id"], draft=flow, inputJson="[{}]")[
        "runId"
    ]
    call("RunService/WatchRun", runId=run)
    state = call("RunService/GetRun", runId=run)["state"]["run"]
    clean(state)
    assert state["status"] == "succeeded", state.get("error")
    data = call(
        "RunService/GetNodeData", runId=run, nodeId=node, side="DATA_SIDE_OUTPUT"
    )
    clean(data)
    return json.loads(data.get("itemsJson") or "[]")


def check(call, kinds, account, recipe, rec, args):
    fixture = smoke(kinds, recipe)
    if not args.export_smoke:
        assert json.loads(Path("smoke.json").read_text()) == fixture
    (flow_id,) = call("VersionService/ImportBundle", bundleJson=json.dumps(fixture))[
        "flowIds"
    ]
    flow = call("FlowService/GetFlow", id=flow_id)["flow"]
    for node in flow["nodes"]:
        if node["type"] == kinds["issues"]:
            assert "unresolved credential" in node["configJson"]
            node["configJson"] = json.dumps(
                dict(json.loads(node["configJson"]), credential=account)
            )
    flow = save(call, flow)
    second = dict(ISSUE, key="OPS-43", id="102")
    rec.expect((200, {"issues": [ISSUE, second]}), (200, ISSUE), (200, second))
    assert execute(call, flow, "get") == [ISSUE, second]
    assert rec.calls == [
        ("POST", "/search/jql", {}, SEARCH),
        ("GET", "/issue/OPS-42", {}, None),
        ("GET", "/issue/OPS-43", {}, None),
    ]
    if args.export_smoke:
        args.export_smoke.write_text(
            json.dumps(fixture, indent=2, ensure_ascii=False) + "\n"
        )
    print("Imported Search → Split Out → Get issue passed")

    def draft(name, steps):
        draft = call("FlowService/CreateFlow", name=name)["flow"]
        previous = draft["nodes"][0]["id"]
        for i, (node, key, config) in enumerate(steps, 1):
            settings = dict(config, credential=account) if key in kinds else config
            draft["nodes"].append(
                {
                    "id": node,
                    "type": kinds.get(key, key),
                    "configJson": json.dumps(settings),
                    "x": i * 240,
                    "y": 0,
                }
            )
            edge = {"from": previous, "to": node}
            if previous == "gate":
                edge["fromPort"] = "true"
            draft.setdefault("edges", []).append(edge)
            previous = node
        return save(call, draft)

    comment = draft(
        "Jira · Record work",
        [
            ("create", "issues", dict(NEW, operation="create")),
            (
                "add",
                "issues",
                {
                    "operation": "comment",
                    "issue": "{{ $json.key }}",
                    "comment": "Created {{ $json.key }}",
                },
            ),
        ],
    )
    rec.expect((201, ISSUE), (201, {"id": "402"}))
    assert execute(call, comment, "add") == [{"id": "402"}]
    assert rec.calls[0] == ("POST", "/issue", {}, {"fields": FIELDS})
    assert rec.calls[1][:2] == ("POST", "/issue/OPS-42/comment")
    assert (
        rec.calls[1][-1]["body"]["content"][0]["content"][0]["text"] == "Created OPS-42"
    )

    version_id = "{{ $('version').linked().id }}"
    release = draft(
        "Jira · Release gate",
        [
            (
                "version",
                "versions",
                {"operation": "create", "projectId": 10, "name": "December"},
            ),
            (
                "component",
                "components",
                {"operation": "create", "project": "OPS", "name": "API"},
            ),
            (
                "assign",
                "issues",
                {
                    "operation": "update",
                    "issue": "OPS-42",
                    "fixVersions": version_id,
                    "components": "{{ $json.id }}",
                },
            ),
            ("count", "versions", {"operation": "unresolved", "id": version_id}),
            (
                "gate",
                "core.if",
                {
                    "conditions": {
                        "conditions": [
                            {
                                "left": "{{ $json.issuesUnresolvedCount }}",
                                "operator": "equals",
                                "right": "0",
                            }
                        ]
                    }
                },
            ),
            ("release", "versions", {"operation": "release", "id": version_id}),
        ],
    )
    for n in (2, 0):
        count = {"issuesUnresolvedCount": n}
        rec.expect(
            (201, VERSION),
            (201, COMPONENT),
            (204, b""),
            (200, count),
            *([(200, dict(VERSION, released=True))] if n == 0 else []),
        )
        assert execute(call, release, "count") == [count]
        assert rec.calls == [
            (
                "POST",
                "/version",
                {},
                {"projectId": 10, "name": "December", "released": False},
            ),
            ("POST", "/component", {}, {"project": "OPS", "name": "API"}),
            (
                "PUT",
                "/issue/OPS-42",
                {},
                {
                    "fields": {
                        "fixVersions": [{"id": "201"}],
                        "components": [{"id": "301"}],
                    }
                },
            ),
            ("GET", "/version/201/unresolvedIssueCount", {}, None),
        ] + ([("PUT", "/version/201", {}, {"released": True})] if n == 0 else [])
    print(
        "Saved and reopened all three kinds. Create → Comment and linked assignments passed; release PUTs: 0 then 1"
    )
    rec.expect()
    if args.suite == "editor":
        import cutover

        with tempfile.TemporaryDirectory() as cache:
            subprocess.run(
                ["node", "--input-type=module"],
                cwd=args.wormation / "admin-ui",
                input=Path("editor.mjs").read_text(),
                text=True,
                check=True,
                timeout=150,
                env=dict(
                    os.environ,
                    WORMATION_API=call.url,
                    JIRA_CACHE=cache,
                    JIRA_DRAFT=release["id"],
                    TEST_EMAIL=cutover.EMAIL,
                    TEST_PASSWORD=cutover.PASSWORD,
                ),
            )
        assert not rec.calls
