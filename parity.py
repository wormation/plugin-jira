"""Installed Jira Cloud tests. Only the isolated loopback worker may run this suite."""

import argparse
import base64
import hashlib
import json
import sys
import tempfile
from pathlib import Path
from urllib.parse import parse_qsl, urlsplit

HOST = "api.atlassian.com"
ORIGIN = "https://" + HOST
SITE = ORIGIN + "/ex/jira/12345678-1234-1234-1234-123456789abc"
API = urlsplit(SITE).path + "/rest/api/3"
EMAIL = "fixture@example.com"
TOKEN = "jira-scoped-fixture-canary"
AUTH = "Basic " + base64.b64encode(f"{EMAIL}:{TOKEN}".encode()).decode()
ISSUE = {"id": "101", "key": "OPS-42", "fields": {"summary": "Open", "components": []}}
VERSION = {"id": "201", "released": False, "archived": False, "name": "December"}
COMPONENT = {"id": "301", "name": "API", "assigneeType": "PROJECT_DEFAULT"}
JQL = "project = OPS ORDER BY key"
SEARCH = {"jql": JQL, "fields": ["summary", "status", "assignee"], "maxResults": 50}
NEW = {"project": "OPS", "issueTypeId": "5", "summary": "Repair"}
FIELDS = {"project": {"key": "OPS"}, "issuetype": {"id": "5"}, "summary": "Repair"}
DOC = {
    "type": "doc",
    "version": 1,
    "content": [
        {
            "type": "paragraph",
            "content": [
                {"type": "text", "text": "One"},
                {"type": "hardBreak"},
                {"type": "text", "text": "Two"},
            ],
        }
    ],
}


def clean(data):
    assert TOKEN not in str(data) and AUTH not in str(data)


class Recorder:
    def __init__(self):
        self.calls = []
        self.responses = []

    def expect(self, *responses):
        assert not self.responses
        self.calls.clear()
        self.responses = list(responses)

    def respond(self, method, path, headers, raw):
        assert headers.get_all("Authorization") == [AUTH]
        assert headers["x-fixture-origin"] == ORIGIN
        url = urlsplit(path)
        assert url.path.startswith(API + "/")
        query = parse_qsl(url.query, keep_blank_values=True)
        assert len(dict(query)) == len(query)
        if raw:
            assert headers.get_content_type() == "application/json"
        self.calls.append(
            (
                method,
                url.path[len(API) :],
                dict(query),
                json.loads(raw) if raw else None,
            )
        )
        return self.responses.pop(0)


def install(api, call, bundle, marketplace):
    data = json.loads(bundle.read_bytes())
    component = base64.b64decode(data["component"], validate=True)
    if not marketplace and Path("plugin.wasm").exists():
        assert Path("plugin.wasm").read_bytes() == component
    digest = hashlib.sha256(component).hexdigest()
    kinds = {
        key: f"tenantpkg.jira.jira.{key}@0.1.0:{digest}"
        for key in ("issues", "versions", "components")
    }
    plugin = api.install(call, bundle, "wormation/plugin-jira" if marketplace else None)
    assert set(kinds.values()) == set(plugin["kinds"]) and plugin["requestedHosts"] == [
        HOST
    ]
    (request,) = plugin["credentialRequests"]
    assert (
        request["testPath"] == "/rest/api/3/myself" and request["strategy"] == "Basic"
    )
    recipe = request["id"]
    activation = {
        "package": "jira",
        "version": "0.1.0",
        "installation": plugin["installation"],
        "enabled": True,
        "hosts": [HOST],
        "approvedTypes": [recipe],
        "acknowledgeUnsigned": True,
    }
    call("PluginService/SetPluginActivation", **activation)
    print(
        "Installed",
        hashlib.sha256(bundle.read_bytes()).hexdigest(),
        "component",
        digest,
    )
    return kinds, recipe, activation


def credential(call, recipe, site=SITE):
    account = call(
        "CredentialService/CreateCredential",
        name="Jira fixture " + site[-10:],
        type=recipe,
        fields={"origin": site, "email": EMAIL, "token": TOKEN},
    )["credential"]
    clean(account)
    return account["id"]


def discovery(call, kinds, recipe):
    import forms

    token = call(
        "AuthService/IssueApiToken",
        name="Jira discovery",
        scopes=["flows:read", "credentials:read"],
    )["token"]
    listed = {t["type"]: t for t in call("FlowService/ListNodeTypes")["types"]}
    operations = set()
    for key, kind in kinds.items():
        desc = forms.describe(call, token, kind)
        clean(desc)
        schema = json.loads(listed[kind]["configSchemaJson"])
        assert desc["configSchema"] == schema
        assert (
            schema["pluginCredential"]["types"] == [recipe]
            and schema["pluginCredential"]["required"]
        )
        operation = next(f for f in schema["fields"] if f["name"] == "operation")
        operations.update((key, o["value"]) for o in operation["options"])
    assert len(operations) == 21
    return operations


def routes(api, call, kinds, account, rec, operations):
    page = {"startAt": "0", "maxResults": "50"}
    checked = set()

    def check(kind, op, settings, method, path, body, response, status=200, query=None):
        checked.add((kind, op))
        for raw in (False, True):
            rec.expect(
                (
                    status,
                    response if status != 204 else b"",
                    {
                        "Set-Cookie": "cookie-canary",
                        "X-Fixture": "safe",
                        "X-Echo": TOKEN,
                    },
                )
            )
            result = api.run(
                call,
                kinds[kind],
                dict(settings, operation=op, credential=account, useRawData=raw),
                [{"key": "OPS-42", "points": 7}],
            )
            clean(result)
            assert result["status"] == "succeeded", (kind, op, result.get("error"))
            assert rec.calls == [(method, path, query or {}, body)], (
                kind,
                op,
                rec.calls,
            )
            (row,) = json.loads(result["itemsJson"])
            if raw:
                assert (
                    set(row) == {"body", "headers", "status"}
                    and row["status"] == status
                )
                assert (
                    "cookie-canary" not in str(row)
                    and row["headers"]["x-fixture"] == "safe"
                )
                assert row["body"] == response
            else:
                assert row == ({} if status == 204 else response)

    issue = "/issue/OPS-42"
    check("issues", "get", {"comment": "{{ $json.unused }}"}, "GET", issue, None, ISSUE)
    check("issues", "get", {"issue": 101}, "GET", "/issue/101", None, ISSUE)
    check(
        "issues",
        "search",
        {"jql": JQL},
        "POST",
        "/search/jql",
        SEARCH,
        {"issues": [ISSUE], "nextPageToken": "a/b"},
    )
    check(
        "issues",
        "search",
        {"jql": JQL, "nextPageToken": "a/b"},
        "POST",
        "/search/jql",
        dict(SEARCH, nextPageToken="a/b"),
        {"issues": [], "nextPageToken": None},
    )
    extra = '{"customfield_10001":"{{ $json.points }}","customfield_10002":{"selected":true}}'
    check(
        "issues",
        "create",
        dict(
            NEW,
            description="One\r\nTwo",
            additionalFields=extra,
            versions=[201],
            components="301",
            fixVersions="[202]",
        ),
        "POST",
        "/issue",
        {
            "fields": dict(
                FIELDS,
                description=DOC,
                customfield_10001=7,
                customfield_10002={"selected": True},
                versions=[{"id": "201"}],
                components=[{"id": "301"}],
                fixVersions=[{"id": "202"}],
            )
        },
        {"id": "101", "key": "OPS-42"},
        201,
    )
    check(
        "issues",
        "update",
        {"fixVersions": "[]", "components": "301,302"},
        "PUT",
        issue,
        {"fields": {"fixVersions": [], "components": [{"id": "301"}, {"id": "302"}]}},
        None,
        204,
    )
    check(
        "issues",
        "comments",
        {},
        "GET",
        issue + "/comment",
        None,
        {"comments": [], "total": 0},
        query=page,
    )
    check(
        "issues",
        "comment",
        {"comment": "One\nTwo"},
        "POST",
        issue + "/comment",
        {"body": DOC},
        {"id": "401", "body": DOC},
        201,
    )
    check(
        "issues",
        "transitions",
        {},
        "GET",
        issue + "/transitions",
        None,
        {"transitions": []},
    )
    check(
        "issues",
        "transition",
        {"transitionId": 31, "additionalFields": {"resolution": {"id": "1"}}},
        "POST",
        issue + "/transitions",
        {"transition": {"id": "31"}, "fields": {"resolution": {"id": "1"}}},
        None,
        204,
    )
    for kind, resource, obj in [
        ("versions", "version", VERSION),
        ("components", "component", COMPONENT),
    ]:
        path = "/project/OPS/" + resource
        settings = {"project": "OPS", "query": "x & y"}
        query = dict(page, query="x & y")
        if kind == "versions":
            settings["status"] = query["status"] = "unreleased"
        else:
            query["componentSource"] = "jira"
        check(
            kind,
            "list",
            settings,
            "GET",
            path,
            None,
            {"values": [obj], "startAt": 0, "maxResults": 50, "isLast": False},
            query=query,
        )
        check(
            kind,
            "list",
            dict(settings, startAt=50),
            "GET",
            path,
            None,
            {"values": [], "startAt": 50, "maxResults": 50, "isLast": True},
            query=dict(query, startAt="50"),
        )
        check(
            kind, "get", {"id": obj["id"]}, "GET", f"/{resource}/{obj['id']}", None, obj
        )
    planned = {
        "projectId": 10,
        "name": "December",
        "startDate": "2026-12-01",
        "releaseDate": "2026-12-24",
    }
    check(
        "versions",
        "create",
        planned,
        "POST",
        "/version",
        dict(planned, released=False),
        VERSION,
        201,
    )
    for op, body in [
        ("update", {"releaseDate": "2026-12-24"}),
        ("release", {"released": True, "releaseDate": "2026-12-24"}),
        ("unrelease", {"released": False}),
        ("archive", {"archived": True}),
        ("unarchive", {"archived": False}),
    ]:
        check(
            "versions",
            op,
            {"id": 201, "releaseDate": "2026-12-24"},
            "PUT",
            "/version/201",
            body,
            dict(VERSION, **body),
        )
    check(
        "versions",
        "unresolved",
        {"id": 201},
        "GET",
        "/version/201/unresolvedIssueCount",
        None,
        {"issuesUnresolvedCount": 2},
    )
    create = {
        "project": "OPS",
        "name": "API",
        "leadAccountId": "acct",
        "assigneeType": "COMPONENT_LEAD",
    }
    check("components", "create", create, "POST", "/component", create, COMPONENT, 201)
    check(
        "components",
        "update",
        {"id": "301", "project": "OTHER", "clearLead": True},
        "PUT",
        "/component/301",
        {"leadAccountId": ""},
        COMPONENT,
    )
    assert operations == checked
    print("All 21 operations passed in both output modes, including successive pages")


def denied(action):
    try:
        result = action()
    except RuntimeError as err:
        clean(err)
    else:
        clean(result)
        assert result.get("status") == "failed", "Denied operation succeeded"


def failures(api, call, kinds, account, recipe, activation, rec):
    kind = kinds["issues"]

    def run(settings, items=None, collect=False):
        return api.run(
            call,
            kind,
            dict(settings, credential=account),
            [{"key": "OPS-42"}] if items is None else items,
            collect=collect,
        )

    rec.expect()
    for settings in [
        {"issue": "../42"},
        {"issue": "OPS-42", "useRawData": "true"},
        {"operation": "update", "components": [0]},
        {"operation": "search", "jql": " "},
        {"operation": "comment", "comment": ""},
    ]:
        denied(lambda settings=settings: run(settings))
    denied(lambda: run({}, [{"key": "OPS-42"}] * 1025))
    empty = run({}, [])
    assert empty["status"] in ("skipped", "succeeded") and not json.loads(
        empty.get("itemsJson") or "[]"
    ), empty.get("error")
    for site in [ORIGIN + "/ex/jira/bad", SITE.replace(HOST, "other.example")]:

        def incorrect(site=site):
            invalid = credential(call, recipe, site)
            if not site.startswith(ORIGIN):
                job = call("CredentialService/TestCredential", id=invalid)
                assert (
                    call("CredentialService/WatchCredentialJob", jobId=job["jobId"])[
                        -1
                    ]["job"]["status"]
                    == "failed"
                )
            return api.run(call, kind, {"credential": invalid}, [{"key": "OPS-42"}])

        denied(incorrect)
    for node in kinds.values():
        flow = call("FlowService/CreateFlow", name="Retry check")["flow"]
        (start,) = flow["nodes"]
        step = {
            "id": "step",
            "type": node,
            "settings": {"retry": {"maxAttempts": 2}},
            "configJson": json.dumps(
                {"credential": account, "project": "OPS", "issue": "OPS-42"}
            ),
        }
        flow.update(nodes=[start, step], edges=[{"from": start["id"], "to": "step"}])
        for method, args in [
            (
                "FlowService/SaveFlow",
                {"flow": flow, "expectedDraftVersion": flow["draftVersion"]},
            ),
            (
                "RunService/StartRun",
                {"flowId": flow["id"], "draft": flow, "inputJson": "[{}]"},
            ),
        ]:
            try:
                call(method, **args)
            except RuntimeError as err:
                assert "retry" in str(err).lower(), err
            else:
                raise AssertionError("Automatic retry accepted")

    def revoke():
        call("PluginService/SetPluginActivation", **dict(activation, approvedTypes=[]))

    denied(
        lambda: api.resume_snapshot(
            call,
            kind,
            dict(NEW, credential=account, operation="create"),
            [{}],
            before_resume=revoke,
        )
    )
    call("PluginService/SetPluginActivation", **activation)
    assert not rec.calls
    print(
        "Invalid inputs, site, retry settings and post-admission revocation blocked HTTP"
    )
    for status in [400, 401, 403, 404, 409, 422, 429, 500, 503]:
        rec.expect(
            (
                status,
                {"errors": {"components": TOKEN}, "errorMessages": [JQL]},
                {"Retry-After": "9"},
            )
        )
        if status == 403:
            result = api.run(
                call,
                kinds["versions"],
                {"operation": "archive", "id": 201, "credential": account},
                [{}],
            )
        elif status == 422:
            result = run({"operation": "update", "components": [999]})
        else:
            result = run({"operation": "search", "jql": JQL})
        clean(result)
        message = result["error"]
        assert str(status) in message and JQL not in message and len(rec.calls) == 1
        if status == 429:
            assert "Retry-After: 9" in message
        if status == 422:
            assert "components" in message
        if status == 403:
            assert "administration" in message
    for reply in [(None, None), (201, b"bad"), (201, b"x" * (2 * 1024 * 1024 + 1))]:
        rec.expect(reply)
        result = run(dict(NEW, operation="create", summary="write-canary"))
        assert (
            "Check Jira" in result["error"] and "write-canary" not in result["error"]
        ), result.get("error")
        assert len(rec.calls) == 1 and rec.calls[0][0] == "POST"
    rec.expect((200, {}))
    denied(
        lambda: api.run(
            call,
            kinds["versions"],
            {"operation": "unresolved", "credential": account, "id": 201},
            [{}],
        )
    )
    items = [{"key": f"OPS-{n + 1}"} for n in range(17)]
    for index in (0, 15):
        responses = [(200, dict(ISSUE, key=item["key"])) for item in items]
        responses[index] = (404, {"message": TOKEN})
        rec.expect(*responses[: index + 1])
        denied(lambda: run({}, items))
        assert len(rec.calls) == index + 1
        rec.expect(*responses)
        result = run({}, items, True)
        clean(result)
        (failure,) = result["failures"]
        assert failure["item"] == items[index] and failure["error"].startswith(
            f"item {index}:"
        )
        assert [row["key"] for row in json.loads(result["itemsJson"])] == [
            item["key"] for i, item in enumerate(items) if i != index
        ]
        assert [c[1] for c in rec.calls] == ["/issue/" + item["key"] for item in items]
    print(
        "Safe failures, oversized and lost writes, stop and collect at indices 0 and 15 passed"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wormation", type=Path, default=Path("../../wormation"))
    parser.add_argument("--marketplace", action="store_true")
    parser.add_argument(
        "--bundle", type=Path, default=Path("target/jira.wormation-plugin")
    )
    parser.add_argument(
        "--suite",
        choices=["routes", "flows", "failures", "editor", "all"],
        default="all",
    )
    parser.add_argument("--export-smoke", type=Path)
    args = parser.parse_args()
    sys.path.insert(0, str(args.wormation.resolve() / "crates/plugin-host/fixtures"))
    import integration as api

    rec = Recorder()
    with tempfile.TemporaryFile() as logs:
        with api.tenant(rec.respond, log=logs, trace=True) as call:
            kinds, recipe, activation = install(api, call, args.bundle, args.marketplace)
            operations = discovery(call, kinds, recipe)
            account = credential(call, recipe)
            rec.expect((200, {"accountId": "fixture"}))
            job = call("CredentialService/TestCredential", id=account)
            events = call("CredentialService/WatchCredentialJob", jobId=job["jobId"])
            clean(events)
            assert events[-1]["job"]["status"] == "succeeded" and rec.calls == [
                ("GET", "/myself", {}, None)
            ]
            print(
                "Editor and MCP descriptors, scoped connection and credential job passed"
            )
            if args.suite in ("routes", "all"):
                routes(api, call, kinds, account, rec, operations)
            if args.suite in ("failures", "all"):
                failures(api, call, kinds, account, recipe, activation, rec)
            if args.suite in ("flows", "editor", "all"):
                import flows

                flows.check(call, kinds, account, recipe, rec, args)
            rec.expect()
            other = call("TeamService/CreateTenant", name="Other", slug="other")[
                "tenantId"
            ]
            call("TeamService/SwitchTenant", tenantId=other)
            assert not call("PluginService/ListPlugins").get("plugins")
            denied(
                lambda: api.run(
                    call, kinds["issues"], {"credential": account}, [{"key": "OPS-42"}]
                )
            )
            assert not rec.calls
        logs.seek(0)
        text = logs.read().decode(errors="replace")
        clean(text)
        assert JQL not in text and "write-canary" not in text
    print("Cross-tenant denial and log checks passed")


if __name__ == "__main__":
    main()
