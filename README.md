# Jira Cloud for Wormation

`jira` 0.1.0 adds three nodes under **Integrations**:
**Jira Issues**, **Jira Releases** and **Jira Components**. They use Jira
Cloud REST v3. Data Center, OAuth, Compass, Agile, Service Management,
attachments, triggers, deletion and bulk endpoints are outside this version.

## Connect a site

1. Open `https://YOUR-SITE.atlassian.net/_edge/tenant_info` and copy `cloudId`.
   Create a [scoped API token for Jira](https://support.atlassian.com/atlassian-account/docs/manage-api-tokens-for-your-atlassian-account/)
   with the scopes for your workflow. Check the token expiration date.
2. Verify the package digest and the server and worker protocol before
   enabling it. Approve only `api.atlassian.com` and the package's **Jira
   Cloud connection**. Each node requires an explicit account.
3. Enter `https://api.atlassian.com/ex/jira/<cloudId>` with the UUID in
   place of `<cloudId>`. Omit the trailing slash and REST path. Save the
   account email and scoped token in the connection. The worker sends
   Basic authentication. Keep the token out of node configuration.
4. Test the connection. The worker calls `GET /rest/api/3/myself` under
   the stored gateway path. It checks the approved origin and network
   policy. Execution additionally checks the exact Jira path and UUID.
   Verify project access separately with a read operation.

| Action | Classic Jira scope | Account permissions |
|---|---|---|
| Test connection | `read:jira-user` | Access Jira |
| Get or search issues, list comments and transitions | `read:jira-work` | Browse Projects, applicable issue security and comment visibility; transition availability also depends on the workflow |
| Create or update issue | `write:jira-work` | Browse Projects and Create Issues or Edit Issues; the fields must be available on the relevant screen |
| Add comment or transition issue | `write:jira-work` | Browse Projects and Add Comments or Transition Issues; satisfy workflow conditions |
| List or get releases and components, count unresolved work | `read:jira-work` | Browse Projects |
| Create or change releases and components, including release and archive flags | `manage:jira-project` | Administer Projects or Administer Jira |

Use a separate privileged connection for project administration. Assigning
existing components or versions to an issue only needs issue editing rights.
Check the [REST v3 documentation](https://developer.atlassian.com/cloud/jira/platform/rest/v3/intro/)
for field-specific permissions and granular scope equivalents.

## Read and change issues

Import `smoke.json` as a draft for the matching component, bind the two Jira
steps to your account, and replace `OPS` in the JQL with a visible project.
The draft only reads data. Search uses `POST /search/jql`. **Split Out**
reads `issues` into `issue`, and **Get issue** maps `{{ $json.issue.key }}`.
The search page stays intact until Split Out. For the next page, branch
from Search before splitting. Repeat the same query and fields with
`{{ $json.nextPageToken }}` only while that value is present and non-null.
Set a maximum iteration count and stop on a repeated token.

- **Get issue** takes a key such as `OPS-42` or a positive ID. Its default
  is `{{ $json.key }}`. **Search issues** requires JQL. The default field
  list is `summary,status,assignee`.
- **Create issue** needs a project key, issue type ID and summary. Its result
  includes `id` and `key`. **Update issue** sends only supplied changes.
  Supply a JSON object such as `{"customfield_10001": 7}` in Additional
  fields. Use the dedicated inputs for summary, description, versions and
  components. Enter plain multiline text for descriptions and comments;
  the plugin constructs Atlassian Document Format v1.
- **Fix versions**, **Affects versions** and **Components** accept a mapped
  ID, comma-separated IDs or an array such as `["201","202"]`. These set
  `fixVersions`, `versions` and `components`. A list replaces that whole
  field. Leave it blank to omit it or enter `[]` to clear it on update.
  Check that all IDs belong to the issue's project.
- **List comments** returns a page with `comments`. Connect **Create issue**
  to **Add comment** using `{{ $json.key }}`. Use **List transitions** to
  read `transitions`, then provide the numeric transition ID and required
  fields to **Transition issue**.

## Release a project

1. **List releases** and **List components** take a project ID or key and an
   optional name query. Components use `componentSource=jira`. Filter releases
   by unreleased, released or archived status. Use **Get release** and
   **Get component** with numeric IDs to check details.
2. **Create release** needs the numeric project ID and name. **Update release**
   changes only the supplied name, description or dates (`YYYY-MM-DD`).
   A planned release date leaves the release flag unchanged.
3. **Create component** needs the project key and name. On **Update component**,
   provide its numeric ID and changes. Use **Remove component lead** to
   explicitly clear the lead. The project stays fixed. Both resource names
   are limited to 255 characters.
4. In a chain with node IDs `version` and `component`, use **Update issue**
   with Fix versions = `{{ $('version').linked().id }}` and Components =
   `{{ $json.id }}` immediately after creating the component.
5. **Count unresolved issues** takes the version ID. Route the true output of
   an **If** checking `{{ $json.issuesUnresolvedCount }}` equals `0` to
   **Release**, mapping the same version ID. A missing count fails the step.
   Release can set the actual release date. **Unrelease**, **Archive** and
   **Unarchive** change only their respective flags. No action moves issues.

## Output, limits and recovery

Every action sends one request per valid input. Empty input sends none.
Pages stay nested. For comments, versions and components, start at offset
0 and request 1–100 results (default 50). For subsequent pages add the
returned `maxResults` to `startAt`. Stop on `isLast`, an empty page or the
end of `total`. No node fetches another page automatically.

Read returned objects directly from `main`. HTTP 204 becomes `{}`. **Raw
data (full response)** returns `{status, headers, body}` with sensitive
headers removed and `body: null` for 204. Limits are 1,024 inputs, 2 MiB
per HTTP body and 16 MiB of serialized output per execution. Host limits
may stop execution sooner. Item errors stop execution unless collection
is enabled. A failed write may have taken effect. Check Jira before
resubmitting; automatic retries are disabled on all three nodes.

## Build and check

Use Rust with `wasm32-unknown-unknown`, `wasm-tools`, SDK `=0.3.0` and a
protocol 0.3.0 server and worker with expressions, batch and HTTP support.
The tested host revision is `85d8f4c0ce24de08271675166faac6fd070b45cb`.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
sh build.sh
wasm-tools component wit plugin.wasm
export WORMATION_SERVER="$PWD/../../wormation/target/debug/wormation-server"
"$WORMATION_SERVER" plugin pack --manifest manifest.toml --component plugin.wasm --output target/check.wormation-plugin
python3 -Bu parity.py --bundle target/check.wormation-plugin --export-smoke target/check-smoke.json
python3 -Bu parity.py --bundle target/check.wormation-plugin --suite editor --export-smoke target/editor-smoke.json
```

Use a fresh output filename for each pack. The offline CLI has no HTTP
grants. For the installed checks, use Python 3.11+, Docker, the compatible
debug server, the Admin UI dependencies including `buf`, and the fixture
worker built by running `python3 -B crates/plugin-host/fixtures/mock_worker.py`
from the core checkout. The editor check also uses Chromium through
Playwright. The fixtures use a disposable database and synthetic responses.
They never need an Atlassian account. Omit `--export-smoke` to compare with
the committed example when testing the matching component. For a published
bundle, add `--marketplace` to check the release origin, signature status
and digest during installation.

The tag workflow uses the shared release action. After publication, compare
the Marketplace digest with the approved release, verify signature policy,
install into a clean tenant and repeat the read-only example with its matching
pin. Preserve prior package pins and flow revisions. To roll back, restore
the prior revision without replaying writes.
