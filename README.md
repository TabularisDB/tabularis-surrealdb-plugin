<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/TabularisDB/tabularis/main/.github/assets/banner-dark.png" />
    <img src="https://raw.githubusercontent.com/TabularisDB/tabularis/main/.github/assets/banner-light.png" alt="tabularis — the database client your AI agent can actually use" width="600" />
  </picture>

  <br/>

  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/TabularisDB/tabularis-surrealdb-plugin/main/assets/surrealdb-banner-dark.png" />
    <img src="https://raw.githubusercontent.com/TabularisDB/tabularis-surrealdb-plugin/main/assets/surrealdb-banner-light.png" alt="Native SurrealDB support" width="600" />
  </picture>
</div>

# tabularis-surrealdb-plugin

<p align="center">

![Release](https://img.shields.io/github/v/release/TabularisDB/tabularis-surrealdb-plugin?style=flat)
![Downloads](https://img.shields.io/github/downloads/TabularisDB/tabularis-surrealdb-plugin/total.svg?style=flat)
![CI](https://github.com/TabularisDB/tabularis-surrealdb-plugin/actions/workflows/ci.yml/badge.svg)
![SurrealDB](https://img.shields.io/badge/SurrealDB-2.x%20%7C%203.x-ff00a0?style=flat)

</p>

A [SurrealDB](https://surrealdb.com) plugin for
[Tabularis](https://github.com/TabularisDB/tabularis), the open-source
database client.

Pick a namespace and database, browse tables, fields and indexes, open
records in the grid, and run native SurrealQL from the editor and SQL
notebooks. The plugin is a standalone Rust binary. It talks to SurrealDB
over its WebSocket RPC protocol and is tested against live SurrealDB 2.x and
3.x servers in CI.

> **Requires Tabularis 0.26.0 or later.** Column statistics need 0.29.0.
> The Namespace/Database field for namespace and database users needs a
> Tabularis release newer than 0.31.0.

## Table of Contents

- [Quick start](#quick-start)
- [Features](#features)
- [Supported SurrealDB versions](#supported-surrealdb-versions)
- [Connecting](#connecting)
  - [Connection fields](#connection-fields)
  - [Choosing databases](#choosing-databases)
  - [Namespace and database users](#namespace-and-database-users)
  - [TLS](#tls)
  - [Plugin settings](#plugin-settings)
- [Browsing and querying](#browsing-and-querying)
- [Limitations](#limitations)
- [Installation](#installation)
- [Development](#development)
- [License](#license)

## Quick start

1. In Tabularis, open **Settings → Plugins**, search for **SurrealDB** and
   click **Install**.
2. Create a connection and pick **SurrealDB**. Enter the host
   (`localhost`), port (`8000`), user name and password.
3. For a local server without TLS, set **SSL mode** to **Disabled**.
4. Click **Test Connection**, then **Save**. Your namespaces and databases
   appear in the explorer.

## Features

| | Feature | What you get |
|---|---|---|
| 🔌 | **Sign-in** | A root, namespace or database user, or a token. Every Tabularis connection gets its own SurrealDB session. |
| 🗂️ | **Explorer** | `namespace/database` pairs, tables (SCHEMAFULL, SCHEMALESS, relations), fields and indexes. SCHEMALESS tables also show fields inferred from their first 100 records. |
| 📋 | **Grid** | Tables open with paging. Filter and sort text typed in the grid is passed through as SurrealQL. |
| ⚡ | **SurrealQL** | Any SurrealQL, including graph traversals and scripts. **Run all** sends the script as one query, so `LET` variables and transactions work across statements, and each statement gets its own result tab or error. |
| 🔗 | **Record links** | `record<table>` fields and relation `in`/`out` appear as foreign keys. The ER diagram shows them, and the grid opens the linked record. |
| 🧩 | **Functions** | Database functions (`DEFINE FUNCTION`) under **Routines**, with their arguments, return type and definition. |
| 📊 | **Column statistics** | Row, NULL and distinct counts, min / max and top values in the column menu, computed in SurrealQL ([details](docs/DESIGN.md#column-statistics)). |
| 🔒 | **TLS** | The connection's SSL tab, including private CA certificates. |
| 🔢 | **Exact values** | Record ids as `table:id` text you can paste into a query. Objects and arrays open in the JSON viewer. Decimals and large integers keep their exact digits. |
| ⏱️ | **Query timeout** | Optional, in the plugin settings. |
| 👁️ | **Read-only** | Grid edits and schema changes are off. SurrealQL typed in the editor runs with your user's own permissions, so editor queries can still write. |

## Supported SurrealDB versions

| Version | Status |
|---|---|
| 3.x | ✅ Supported. Tested against 3.2.3, 3.2.6 and 3.3.5 locally, and against `surrealdb/surrealdb:v3` in CI. |
| 2.x | ✅ Supported. Tested against 2.7.0 locally, and against `surrealdb/surrealdb:v2` in CI. |
| 1.x | ❌ Not supported. |

The plugin connects over SurrealDB's WebSocket RPC protocol (`/rpc`) with
CBOR encoding. See [docs/DESIGN.md](docs/DESIGN.md#supported-surrealdb-versions).

## Connecting

### Connection fields

| Field | Value |
|---|---|
| Host | A host name (`localhost`), or a URL: `ws://…`, `wss://…`, `http://…`, `https://…` |
| Port | The port for a plain host name. Default 8000. Ignored when Host is a URL. |
| Username | A SurrealDB system user (root, namespace or database level) |
| Password | That user's password. To sign in with a token, leave Username empty and paste the JWT here. |

The namespace and database must exist. The plugin checks this before it
selects them and reports a missing one, instead of letting SurrealDB 3.x
create it. A database needs its namespace: `/database` is refused.

**Sign-in level.** The plugin tries a database user, then a namespace user,
then a root user. If all fail, it reports every level it tried. Namespace
and database users need the namespace (and database); see
[Namespace and database users](#namespace-and-database-users).

### Choosing databases

Tabularis shows a **Databases** tab for this driver instead of a Database
field:

- **All databases** (the default) lists every `namespace/database` the user
  can see. No namespace is sent, so only a root user can sign in this way.
- **Choose databases**: **Load Databases** lists them, and you pick the
  ones the explorer shows.

### Namespace and database users

Namespace and database users sign in to a namespace (and database). Enter
it in **Namespace/Database** at the top of the Databases tab:
`namespace/database` for a database user, `namespace` for a namespace user.
Load Databases and Test Connection then sign in there, and both modes work:
**All databases** signs in to that value, and a chosen database takes its
place. This field needs a Tabularis release newer than 0.31.0.

<details>
<summary><b>On Tabularis 0.31.0 and older</b>: use a connection string</summary>

The form has no Namespace/Database field. Create the connection from a
connection string instead:

```text
surrealdb://reader:reader-pass@localhost:8000/namespace/database
```

The import selects **Choose databases** with `namespace/database`; keep it
selected. For a namespace user, end the string at the namespace
(`surrealdb://user:pass@localhost:8000/namespace`) and pick its databases
from the list. Without either, Test Connection and Load Databases sign in as
a root user, so they fail for a namespace or database user.

The imported connection has an empty SSL mode, which is Required (see
[TLS](#tls)). Set Disabled for a server without TLS, or Verify Identity to
check the certificate.

</details>

### TLS

Use the SSL tab, or put a `wss://` (or `https://`) URL in Host, for example
`wss://my-instance.aws-euw1.surreal.cloud`.

| SSL mode | Connection |
|---|---|
| Disabled, Preferred | `ws://`, no TLS |
| Required (also when the mode is empty) | `wss://`, certificate not checked |
| Verify CA | `wss://`, certificate must chain to a trusted CA |
| Verify Identity | `wss://`, chain and host name checked (default for `wss://` URLs) |

> [!TIP]
> The SSL tab shows **Required** until you pick a mode, and that is what the
> plugin does: a new connection to a host name uses TLS. For a local server
> without TLS (`surreal start` without `--web-crt`), set SSL mode to
> **Disabled**, or put a `ws://` URL in Host. With an empty mode, a URL's
> scheme decides.

<details>
<summary><b>Private and self-signed CAs</b></summary>

Trusted CAs are the usual public roots. When **CA certificate** (PEM) is
set, only the CAs in that file are trusted: for a server with a private or
self-signed CA, a certificate from any other CA is refused (as with
PostgreSQL's `sslrootcert`). Required checks no certificate, so it ignores
the file. SurrealDB does not use client certificates, so they are rejected.

</details>

### Plugin settings

**Settings → SurrealDB plugin**:

| Setting | Effect |
|---|---|
| Query timeout (seconds) | Stop waiting for a query after this long and say so. Table-grid SELECTs also get a SurrealQL `TIMEOUT`, so the server fails them at that point. 0 or empty: off (the Tabularis call timeout still applies). |

## Browsing and querying

- **Opening a table** runs `SELECT * FROM <table>` with `LIMIT … START …`
  for the current page.
- **A SELECT with a write inside it**, such as
  `SELECT * FROM (UPDATE person SET seen = true)`, is not paged. Tabularis
  runs the query again for every page, so this one runs once and shows every
  row.
- **Results in the grid**: an array of records becomes rows with the union
  of their fields (`id` first, missing fields empty). A single object
  becomes one row. Scalars and mixed arrays use one `result` column.
- **A table tab** shows every declared field of the table, after `id` and
  in declared order, even when no record on the page has it. So a filter or
  a followed record link does not hide columns. Other fields of the records
  follow. Queries typed in the editor show the fields of their result.
- **Scripts**: statements that never return data (`USE`, `LET`, `DEFINE`,
  `REMOVE`, `BEGIN`, `COMMIT`, …) produce no result tab, so a notebook cell
  shows the first real result. This goes by statement, so the result is the
  same on SurrealDB 2.x and 3.x.
- **Writes** (CREATE, UPDATE, …) report the records they returned as
  affected rows.
- **Record links**: the query Tabularis builds to follow a link
  (`WHERE id = 'person:alice'`) is cast to a record id, so it finds the
  linked record. So is a filter from the column statistics popover or a
  grid cell on a record id or record link column
  (`` `best_friend` = 'person:bob' ``), in the grid and in the column
  statistics.
- **`USE NS … DB …`** inside a query applies to that query only. The
  connection keeps its namespace and database.
- **Generate SQL** (SELECT, UPDATE, DELETE templates) produces SurrealQL.
- **Column statistics** apply the tab's filter, like the grid.

Values in the grid:

| SurrealDB | Shown as |
|---|---|
| record id | `person:alice`, `` event:`weird-id` ``, `event:[2024, 'q1']` |
| object, array | JSON |
| decimal, int beyond ±2^53 | exact digits, as text |
| datetime | `2024-01-02T03:04:05.123456789Z` |
| duration | `1h30m` |
| geometry | GeoJSON |
| NONE, NULL | empty (NULL) |

## Limitations

- **Read-only**: no grid edits, no table or index management.
- **Cancel**: cancelling a query (the Tabularis call timeout) stops waiting
  for it, but the statement keeps running on the server. See
  [Cancellation](docs/DESIGN.md#cancellation-and-timeouts).
- **NONE and NULL** both show as NULL in grid cells. Inside objects (JSON
  viewer) a NONE field is absent and a NULL field is `null`.
- **SCHEMALESS fields** that appear only after the first 100 records are not
  listed in the column inspector. They still appear in query results.
- **Visual EXPLAIN** is off, because SurrealDB's plan format differs between
  versions and is documented as subject to change. Typing `EXPLAIN` in the
  editor works. See [EXPLAIN](docs/DESIGN.md#explain).
- **Transactions** cannot span separate runs. Keep `BEGIN … COMMIT` in one
  run.
- **Grid filter bar**: it may generate SQL operators SurrealQL does not have
  (for example `LIKE`). Type the filter as SurrealQL instead.
- **Filter values from the column statistics popover or a grid cell** are
  quoted as text. The plugin casts that text for record ids and record
  links, but SurrealQL never equals a datetime, duration or UUID (nor, from
  the popover, a boolean) with text. Type those filters with a typed
  literal, for example `d = d'2024-01-02T00:00:00Z'`. See
  [Column statistics](docs/DESIGN.md#column-statistics).
- **Sign-in level**: the connection form has no field to pin it; `auto` is
  used.
- **Tabularis 0.31.0 and older**: the connection form has no namespace or
  database field, so namespace and database users connect through an
  imported connection string (see
  [Namespace and database users](#namespace-and-database-users)).

## Installation

### From the plugin registry

In Tabularis, open **Settings → Plugins**, search for **SurrealDB** and
install it. You can also pick SurrealDB in the new-connection catalogue and
install it from there, or open `tabularis://install/surrealdb`. Tabularis
downloads the archive for your platform, checks it against the registry's
signed SHA-256, and loads the driver without a restart. Updates show up in
the same place.

The plugin's registry page:
[registry.tabularis.dev/plugins/surrealdb](https://registry.tabularis.dev/plugins/surrealdb).

<details>
<summary><b>Manual install from a release archive</b></summary>

Every [GitHub release](https://github.com/TabularisDB/tabularis-surrealdb-plugin/releases)
has one archive per platform:

| Platform | Archive |
|---|---|
| Linux x86-64 | `surrealdb-plugin-linux-x64.zip` |
| Linux ARM64 | `surrealdb-plugin-linux-arm64.zip` |
| macOS, Apple Silicon | `surrealdb-plugin-darwin-arm64.zip` |
| macOS, Intel | `surrealdb-plugin-darwin-x64.zip` |
| Windows x86-64 | `surrealdb-plugin-win-x64.zip` |

An archive holds the executable (`surrealdb-plugin`, or
`surrealdb-plugin.exe` on Windows) and the `.tabularium` manifest, with no
folder around them. Extract it into this folder, and create the folder if
needed:

| OS | Folder |
|---|---|
| Linux | `~/.local/share/tabularis/plugins/drivers/surrealdb/` |
| macOS | `~/Library/Application Support/tabularis/plugins/drivers/surrealdb/` |
| Windows | `%APPDATA%\tabularis\plugins\drivers\surrealdb\` |

Linux (on macOS, use the macOS folder and archive name):

```bash
dir="$HOME/.local/share/tabularis/plugins/drivers/surrealdb"
mkdir -p "$dir"
unzip -o surrealdb-plugin-linux-x64.zip -d "$dir"
```

Windows (PowerShell):

```powershell
$dir = Join-Path $env:APPDATA "tabularis\plugins\drivers\surrealdb"
New-Item -ItemType Directory -Force -Path $dir | Out-Null
Expand-Archive surrealdb-plugin-win-x64.zip -DestinationPath $dir -Force
```

Then restart Tabularis. SurrealDB appears in the new-connection catalogue.

- `unzip` keeps the executable bit. If you extract the archive another way
  on Linux or macOS, run `chmod +x surrealdb-plugin` in that folder.
- On macOS, a browser marks downloaded files as quarantined. If macOS
  refuses to run the plugin after a manual install, clear the flag:
  `xattr -dr com.apple.quarantine "$HOME/Library/Application Support/tabularis/plugins/drivers/surrealdb"`.
- To update, quit Tabularis, extract the new archive over the old files
  and start it again. To uninstall, remove the plugin in Settings or delete
  the folder.

</details>

## Development

Requires Rust (stable), [just](https://github.com/casey/just) and, for the
live test, the `surreal` CLI or Docker.

```bash
just build          # cargo build
just test           # unit tests
just lint           # cargo clippy --all-targets -- -D warnings
just dev-install    # build and copy into the Tabularis plugins folder
```

Live test against a local server (seeds `fixture/seed.surql` into
`test/test` and `test/test_iso`):

```bash
just surreal        # terminal 1: in-memory SurrealDB on 127.0.0.1:8000
just live-test      # terminal 2
```

<details>
<summary><b>TLS test, Docker, REPL and source layout</b></summary>

TLS test (needs the `surreal` and `openssl` CLIs; it creates a private CA,
starts its own TLS server on a free port and stops it):

```bash
just tls-test
```

With Docker instead of the CLI, for example to check 2.x:

```bash
docker run --rm -p 8000:8000 surrealdb/surrealdb:v2 start --user root --pass root memory
```

Interactive JSON-RPC session against the same server, using the real plugin
binary:

```bash
cargo build && just repl
> test
> tables
> columns person
> SELECT ->knows->person.name AS friends FROM person:alice
```

Layout:

```text
src/
├── main.rs            entry point
├── server.rs          stdio loop, concurrent requests, cancel
├── rpc.rs             method routing
├── models.rs          connection fields → endpoint, namespace/database, sign-in
├── handlers/          metadata, routines, query execution, result mapping, templates, column stats
├── surreal/           WebSocket RPC client, TLS, sessions, error messages
├── utils/             SurrealQL scanner, DEFINE parsing, value conversion
└── bin/test_plugin.rs REPL
tests/live_db.rs       live integration test
tests/live_tls.rs      live TLS test (private CA, SSL modes)
fixture/seed.surql     test data
```

</details>

Releases are cut by pushing a tag. The steps, including the registry
submission, are in [docs/RELEASING.md](docs/RELEASING.md). Design decisions
and their evidence are in [docs/DESIGN.md](docs/DESIGN.md). Scope and
progress:
[TabularisDB/tabularis#1019](https://github.com/TabularisDB/tabularis/issues/1019).

## License

Apache-2.0
