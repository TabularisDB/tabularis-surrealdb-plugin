//! Live integration test: drives the plugin binary over JSON-RPC stdio, as
//! Tabularis does, against a running SurrealDB.
//!
//! Skipped (passes with a notice) unless `SURREAL_URL` is set. CI starts a
//! server and sets:
//!
//!   SURREAL_URL=ws://127.0.0.1:8000 SURREAL_USER=root SURREAL_PASS=root
//!   SURREAL_NS=test SURREAL_DB=test
//!   SURREALDB_PLUGIN_BIN=target/debug/surrealdb-plugin   (optional)
//!
//! Locally:
//!
//!   surreal start memory --user root --pass root --bind 127.0.0.1:8000
//!   SURREAL_URL=ws://127.0.0.1:8000 SURREAL_USER=root SURREAL_PASS=root \
//!     SURREAL_NS=test SURREAL_DB=test cargo test --test live_db -- --test-threads=1
//!
//! The test seeds `fixture/seed.surql` into `<ns>/<db>` and creates
//! `<ns>/<db>_iso` for the isolation check.

mod common;

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use common::Plugin;
use serde_json::{json, Value};

const SEED: &str = include_str!("../fixture/seed.surql");

struct Env {
    url: String,
    user: String,
    pass: String,
    ns: String,
    db: String,
}

fn env() -> Option<Env> {
    let url = std::env::var("SURREAL_URL").ok()?;
    let get = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
    Some(Env {
        url,
        user: get("SURREAL_USER", "root"),
        pass: get("SURREAL_PASS", "root"),
        ns: get("SURREAL_NS", "test"),
        db: get("SURREAL_DB", "test"),
    })
}

/// Skip the test when no server is configured.
macro_rules! live {
    () => {
        match env() {
            Some(e) => {
                seed_once(&e);
                e
            }
            None => {
                eprintln!("SURREAL_URL not set: skipping live SurrealDB test");
                return;
            }
        }
    };
}

fn connection(e: &Env, database: &str, connection_id: &str) -> Value {
    json!({
        "driver": "surrealdb",
        "host": e.url,
        "port": null,
        "database": database,
        "username": e.user,
        "password": e.pass,
        "connection_id": connection_id,
    })
}

fn main_db(e: &Env) -> String {
    format!("{}/{}", e.ns, e.db)
}

fn iso_db(e: &Env) -> String {
    format!("{}/{}_iso", e.ns, e.db)
}

fn query(p: &mut Plugin, conn: &Value, sql: &str) -> Value {
    p.ok(
        "execute_query",
        json!({ "params": conn, "query": sql, "limit": null, "page": 1 }),
    )
}

fn seed_once(e: &Env) {
    static SEEDED: OnceLock<()> = OnceLock::new();
    SEEDED.get_or_init(|| {
        let mut p = Plugin::start();
        // Root connection without a namespace: the script selects its own.
        let root = connection(e, "", "seed");
        let ns = &e.ns;
        let db = &e.db;
        let script = format!(
            "DEFINE NAMESPACE IF NOT EXISTS `{ns}`; USE NS `{ns}`;\n\
             DEFINE DATABASE IF NOT EXISTS `{db}`; DEFINE DATABASE IF NOT EXISTS `{db}_iso`;\n\
             USE DB `{db}`;\n{SEED}\n\
             CREATE marker:here SET db = 'main';\n\
             USE DB `{db}_iso`; REMOVE TABLE IF EXISTS marker; CREATE marker:here SET db = 'iso';"
        );
        query(&mut p, &root, &script);
    });
}

fn column_names(result: &Value) -> Vec<String> {
    result["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_string())
        .collect()
}

/// Value of `column` in `row`.
fn cell<'a>(result: &'a Value, row: usize, column: &str) -> &'a Value {
    let idx = column_names(result)
        .iter()
        .position(|c| c == column)
        .unwrap_or_else(|| panic!("no column {column} in {result}"));
    &result["rows"][row][idx]
}

#[test]
fn connects_and_authenticates() {
    let e = live!();
    let mut p = Plugin::start();

    let ok = p.ok(
        "test_connection",
        json!({ "params": connection(&e, &main_db(&e), "c") }),
    );
    assert_eq!(ok["success"], true);
    assert!(ok["server_version"]
        .as_str()
        .unwrap()
        .starts_with("surrealdb-"));
    eprintln!("server: {}", ok["server_version"]);

    // Wrong password: every sign-in level is named in the error.
    let mut bad = connection(&e, &main_db(&e), "bad");
    bad["password"] = json!("definitely-wrong");
    let (_, message) = p
        .call("test_connection", json!({ "params": bad }))
        .unwrap_err();
    assert!(
        message.starts_with("Authentication failed as database user"),
        "{message}"
    );
    assert!(message.contains("root user"), "{message}");

    // A database user signs in at database level.
    let mut reader = connection(&e, &main_db(&e), "reader");
    reader["username"] = json!("reader");
    reader["password"] = json!("reader-pass");
    let ok = p.ok("test_connection", json!({ "params": reader }));
    assert_eq!(ok["signed_in_as"], "database");

    // ...can read, but not change the schema: the error says who is signed
    // in. (SurrealDB 3.2 turns a VIEWER's data writes into silent no-ops,
    // so DDL is used to provoke the permission error.)
    let rows = query(&mut p, &reader, "SELECT * FROM person:alice");
    assert_eq!(rows["rows"].as_array().unwrap().len(), 1);
    let (_, message) = p
        .call(
            "execute_query",
            json!({ "params": reader, "query": "DEFINE TABLE not_allowed SCHEMALESS", "page": 1 }),
        )
        .unwrap_err();
    assert!(message.contains("Not enough permissions"), "{message}");
    assert!(
        message.contains("signed in as database user `reader`"),
        "{message}"
    );

    // ...and cannot sign in to another database.
    let mut elsewhere = reader.clone();
    elsewhere["database"] = json!(iso_db(&e));
    elsewhere["connection_id"] = json!("elsewhere");
    let (_, message) = p
        .call("test_connection", json!({ "params": elsewhere }))
        .unwrap_err();
    assert!(message.starts_with("Authentication failed"), "{message}");

    // Explicit auth level.
    let mut root = connection(&e, &main_db(&e), "root-explicit");
    root["extra"] = json!({ "auth_level": "root" });
    assert_eq!(
        p.ok("test_connection", json!({ "params": root }))["signed_in_as"],
        "root"
    );
}

#[test]
fn namespace_and_database_users_connect_through_a_connection_string() {
    let e = live!();
    let mut p = Plugin::start();
    query(
        &mut p,
        &connection(&e, &main_db(&e), "ns-viewer-setup"),
        "DEFINE USER IF NOT EXISTS ns_viewer ON NAMESPACE PASSWORD 'ns-viewer-pass' ROLES VIEWER",
    );
    let user = |database: &str, name: &str, password: &str, id: &str| {
        let mut conn = connection(&e, database, id);
        conn["username"] = json!(name);
        conn["password"] = json!(password);
        conn
    };

    // Tabularis's form has no Database field for this driver: with Host,
    // Port, Username and Password alone, Test Connection and Load Databases
    // send no namespace. The error says how to send one.
    let form = user("", "reader", "reader-pass", "form-only");
    for method in ["test_connection", "get_databases"] {
        let (_, message) = p.call(method, json!({ "params": form })).unwrap_err();
        assert!(
            message.starts_with("Authentication failed as root user `reader`."),
            "{method}: {message}"
        );
        assert!(
            message.contains("import a connection string") && message.contains("Databases tab"),
            "{method}: {message}"
        );
        assert!(!message.contains("Database field"), "{method}: {message}");
    }

    // An imported `surrealdb://reader:reader-pass@host:port/<ns>/<db>` sends
    // `<ns>/<db>` with Test Connection, Load Databases and every later call.
    let reader = user(&main_db(&e), "reader", "reader-pass", "imported-reader");
    let ok = p.ok("test_connection", json!({ "params": reader }));
    assert_eq!(ok["signed_in_as"], "database");
    assert_eq!(
        p.ok("get_databases", json!({ "params": reader })),
        json!([main_db(&e)])
    );

    // A namespace user's string ends at the namespace; Load Databases then
    // lists the databases to choose from.
    let ns_viewer = user(&e.ns, "ns_viewer", "ns-viewer-pass", "imported-ns");
    let ok = p.ok("test_connection", json!({ "params": ns_viewer }));
    assert_eq!(ok["signed_in_as"], "namespace");
    let dbs = p.ok("get_databases", json!({ "params": ns_viewer }));
    for db in [main_db(&e), iso_db(&e)] {
        assert!(dbs.as_array().unwrap().contains(&json!(db)), "{dbs}");
    }
}

/// Does `name` exist under `key` of `INFO FOR <level>`, asked on `conn`?
/// Read from the plain statement's result: 2.x cannot parse `INFO` as a
/// subquery.
fn defined(p: &mut Plugin, conn: &Value, level: &str, key: &str, name: &str) -> bool {
    let r = query(p, conn, &format!("INFO FOR {level}"));
    let column = column_names(&r)
        .iter()
        .position(|c| c == key)
        .unwrap_or_else(|| panic!("INFO FOR {level} has no {key}: {r}"));
    r["rows"][0][column]
        .as_object()
        .unwrap_or_else(|| panic!("INFO FOR {level}.{key}: {r}"))
        .contains_key(name)
}

#[test]
fn missing_namespace_or_database_is_refused_and_not_created() {
    let e = live!();
    let mut p = Plugin::start();
    let main = connection(&e, &main_db(&e), "ghost-check");
    // An EDITOR on the namespace may define databases, so on 3.x a plain
    // `use` would create the missing database for it.
    query(
        &mut p,
        &main,
        "DEFINE USER IF NOT EXISTS ns_editor ON NAMESPACE PASSWORD 'ns-editor-pass' ROLES EDITOR",
    );

    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let ghost_ns = format!("ghost_ns_{suffix}");
    let ghost_db = format!("ghost_db_{suffix}");
    let ns_missing = format!("The namespace '{ghost_ns}' does not exist");
    let db_missing = format!("The database '{ghost_db}' does not exist");

    let mut ns_editor = connection(&e, &format!("{}/{ghost_db}", e.ns), "ns-editor");
    ns_editor["username"] = json!("ns_editor");
    ns_editor["password"] = json!("ns-editor-pass");
    let mut root_pinned = connection(&e, &format!("{ghost_ns}/{}", e.db), "root-pinned");
    root_pinned["extra"] = json!({ "auth_level": "root" });

    let cases = [
        (
            connection(&e, &format!("{ghost_ns}/{}", e.db), "g1"),
            &ns_missing,
        ),
        (root_pinned, &ns_missing),
        (connection(&e, &ghost_ns, "g2"), &ns_missing),
        (
            connection(&e, &format!("{}/{ghost_db}", e.ns), "g3"),
            &db_missing,
        ),
        (ns_editor, &db_missing),
    ];
    for (conn, expected) in &cases {
        // "Test connection", and the cached session other requests use.
        for (method, params) in [
            ("test_connection", json!({ "params": conn })),
            ("ping", json!({ "params": conn })),
            (
                "execute_query",
                json!({ "params": conn, "query": "INFO FOR DB", "page": 1 }),
            ),
            ("get_databases", json!({ "params": conn })),
        ] {
            let (_, message) = p.call(method, params).unwrap_err();
            assert!(
                message.starts_with(expected.as_str()) && message.contains("never creates"),
                "{method} on {}: {message}",
                conn["database"]
            );
        }
    }

    // Nothing was created on the server.
    assert!(defined(&mut p, &main, "ROOT", "namespaces", &e.ns));
    assert!(!defined(&mut p, &main, "ROOT", "namespaces", &ghost_ns));
    assert!(defined(&mut p, &main, "NS", "databases", &e.db));
    assert!(!defined(&mut p, &main, "NS", "databases", &ghost_db));

    // A database without a namespace (`/<db>`) would select nothing, and a
    // root user would get an empty connection.
    let no_namespace = connection(&e, &format!("/{}", e.db), "no-namespace");
    for (method, params) in [
        ("test_connection", json!({ "params": no_namespace })),
        ("get_databases", json!({ "params": no_namespace })),
        (
            "execute_query",
            json!({ "params": no_namespace, "query": "INFO FOR DB", "page": 1 }),
        ),
    ] {
        let (code, message) = p.call(method, params).unwrap_err();
        assert_eq!(code, -32602, "{method}: {message}");
        assert!(
            message.starts_with(&format!("`/{}` has a database but no namespace.", e.db)),
            "{method}: {message}"
        );
    }

    // In a query typed in the editor, a missing namespace or database is
    // not the connection's: the server's message comes without the hint.
    for (sql, expected) in [
        (format!("REMOVE DATABASE {ghost_db}"), &db_missing),
        (format!("REMOVE NAMESPACE {ghost_ns}"), &ns_missing),
    ] {
        let (_, message) = p
            .call(
                "execute_query",
                json!({ "params": main, "query": sql, "page": 1 }),
            )
            .unwrap_err();
        let batch = p.ok(
            "execute_query_batch",
            json!({ "params": main, "queries": [sql], "page": 1 }),
        );
        for message in [message.as_str(), batch[0]["error"].as_str().unwrap()] {
            assert!(message.starts_with(expected.as_str()), "{sql}: {message}");
            assert!(
                !message.contains("Databases tab") && !message.contains("never creates"),
                "{sql}: {message}"
            );
        }
    }
}

#[test]
fn namespaces_and_databases_whose_names_need_quoting_are_found() {
    let e = live!();
    let mut p = Plugin::start();
    query(
        &mut p,
        &connection(&e, "", "quoting-setup"),
        "DEFINE NAMESPACE IF NOT EXISTS `my-ns`; USE NS `my-ns`;\n\
         DEFINE DATABASE IF NOT EXISTS `a b`;\n\
         DEFINE USER IF NOT EXISTS ns_editor ON NAMESPACE PASSWORD 'ns-editor-pass' ROLES EDITOR;",
    );
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let ghost_db = format!("ghost b {suffix}");
    let ghost_ns = format!("ghost-ns-{suffix}");

    // The check reads `INFO FOR ROOT` and `INFO FOR NS`, whose keys are the
    // raw names, and `use` takes them as they are.
    let root = connection(&e, "my-ns/a b", "quoting-root");
    assert_eq!(
        p.ok("test_connection", json!({ "params": root }))["signed_in_as"],
        "root"
    );
    query(&mut p, &root, "UPSERT marker:here SET db = 'a b'");
    assert_eq!(
        query(&mut p, &root, "SELECT db FROM marker:here")["rows"],
        json!([["a b"]])
    );
    let dbs = p.ok("get_databases", json!({ "params": root }));
    assert!(
        dbs.as_array().unwrap().contains(&json!("my-ns/a b")),
        "{dbs}"
    );
    // A namespace user runs only the `INFO FOR NS` check.
    let mut editor = connection(&e, "my-ns/a b", "quoting-editor");
    editor["username"] = json!("ns_editor");
    editor["password"] = json!("ns-editor-pass");
    assert_eq!(
        p.ok("test_connection", json!({ "params": editor }))["signed_in_as"],
        "namespace"
    );

    // Missing ones are still refused, and not created.
    let mut missing_db = editor.clone();
    missing_db["database"] = json!(format!("my-ns/{ghost_db}"));
    missing_db["connection_id"] = json!("quoting-editor-ghost");
    for (conn, expected) in [
        (
            connection(&e, &format!("my-ns/{ghost_db}"), "quoting-ghost-db"),
            format!("The database '{ghost_db}' does not exist"),
        ),
        (
            missing_db,
            format!("The database '{ghost_db}' does not exist"),
        ),
        (
            connection(&e, &format!("{ghost_ns}/a b"), "quoting-ghost-ns"),
            format!("The namespace '{ghost_ns}' does not exist"),
        ),
    ] {
        let (_, message) = p
            .call("test_connection", json!({ "params": conn }))
            .unwrap_err();
        assert!(
            message.starts_with(&expected),
            "{}: {message}",
            conn["database"]
        );
    }
    let my_ns = connection(&e, "my-ns", "quoting-ns");
    assert!(defined(&mut p, &my_ns, "NS", "databases", "a b"));
    assert!(!defined(&mut p, &my_ns, "NS", "databases", &ghost_db));
    assert!(!defined(&mut p, &my_ns, "ROOT", "namespaces", &ghost_ns));
    query(&mut p, &my_ns, "REMOVE NAMESPACE `my-ns`");
}

#[test]
fn unreachable_server_is_reported() {
    let e = live!();
    let mut p = Plugin::start();
    let mut conn = connection(&e, &main_db(&e), "nowhere");
    conn["host"] = json!("127.0.0.1");
    conn["port"] = json!(1);
    // An empty SSL mode would mean Required (wss://).
    conn["ssl_mode"] = json!("disabled");
    let (_, message) = p
        .call("test_connection", json!({ "params": conn }))
        .unwrap_err();
    assert!(message.contains("ws://127.0.0.1:1/rpc"), "{message}");

    // A user name and password in a Host URL are not shown.
    conn["host"] = json!("ws://reader:secret-pass@127.0.0.1:1");
    let (_, message) = p
        .call("test_connection", json!({ "params": conn }))
        .unwrap_err();
    assert!(message.contains("ws://127.0.0.1:1/rpc"), "{message}");
    assert!(!message.contains("secret-pass"), "{message}");
}

#[test]
fn discovers_databases_tables_columns_and_indexes() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "meta");

    let dbs = p.ok("get_databases", json!({ "params": conn }));
    let dbs: Vec<&str> = dbs
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_str().unwrap())
        .collect();
    assert!(dbs.contains(&main_db(&e).as_str()), "{dbs:?}");
    assert!(dbs.contains(&iso_db(&e).as_str()), "{dbs:?}");

    let tables = p.ok("get_tables", json!({ "params": conn, "schema": null }));
    let find = |name: &str| {
        tables
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("no table {name} in {tables}"))
            .clone()
    };
    assert_eq!(
        find("person")["comment"],
        "People (schemafull) · SCHEMAFULL"
    );
    assert_eq!(find("knows")["comment"], "SCHEMALESS relation");
    find("odd table");

    // SCHEMAFULL: declared top-level fields, nested ones folded into their parent.
    let cols = p.ok(
        "get_columns",
        json!({ "params": conn, "table": "person", "schema": null }),
    );
    let names: Vec<&str> = cols
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "id",
            "address",
            "age",
            "balance",
            "best_friend",
            "name",
            "tags"
        ]
    );
    let age = &cols[2];
    assert!(age["data_type"].as_str().unwrap().contains("int"));
    assert_eq!(age["is_nullable"], true);
    assert_eq!(cols[5]["comment"], "Display name");

    // SCHEMALESS: declared `kind` plus keys sampled from the records.
    let cols = p.ok(
        "get_columns",
        json!({ "params": conn, "table": "event", "schema": null }),
    );
    let by_name = |n: &str| {
        cols.as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == n)
            .unwrap_or_else(|| panic!("no column {n} in {cols}"))
            .clone()
    };
    assert_eq!(by_name("kind")["data_type"], "string");
    assert!(by_name("actor")["data_type"]
        .as_str()
        .unwrap()
        .contains("record<person>"));
    assert_eq!(by_name("payload")["data_type"], "object");
    assert_eq!(by_name("exact")["data_type"], "decimal");
    assert_eq!(by_name("at")["data_type"], "datetime");
    assert_eq!(by_name("nothing")["data_type"], "null");
    assert!(by_name("extra")["comment"]
        .as_str()
        .unwrap()
        .contains("inferred"));

    // Relation tables always show in/out.
    let cols = p.ok(
        "get_columns",
        json!({ "params": conn, "table": "knows", "schema": null }),
    );
    let names: Vec<&str> = cols
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert!(
        names.starts_with(&["id"])
            && names.contains(&"in")
            && names.contains(&"out")
            && names.contains(&"since")
    );

    let idx = p.ok(
        "get_indexes",
        json!({ "params": conn, "table": "person", "schema": null }),
    );
    let idx = idx.as_array().unwrap();
    assert!(idx.iter().any(|i| i["name"] == "person_name"
        && i["column_name"] == "name"
        && i["is_unique"] == true));
    assert!(idx.iter().any(|i| i["name"] == "person_city_age"
        && i["column_name"] == "age"
        && i["seq_in_index"] == 2));

    let (_, message) = p
        .call(
            "get_columns",
            json!({ "params": conn, "table": "missing", "schema": null }),
        )
        .unwrap_err();
    assert!(message.contains("does not exist"), "{message}");

    let batch = p.ok(
        "get_all_columns_batch",
        json!({ "params": conn, "schema": null }),
    );
    assert!(batch["person"].as_array().unwrap().len() >= 6);
}

#[test]
fn lists_functions_as_routines_with_arguments_and_definition() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "routines");

    let routines = p.ok("get_routines", json!({ "params": conn, "schema": null }));
    let names: Vec<&str> = routines
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    // Other tests define functions in the same database while this runs.
    assert!(
        names.contains(&"fn::greet") && names.contains(&"fn::util::double"),
        "{routines}"
    );
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "routines are sorted by name");
    assert!(routines
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["routine_type"] == "FUNCTION" && r.get("identity_args").is_none()));

    let greet =
        json!({ "params": conn, "schema": null, "routine": "fn::greet", "identity_args": null });
    assert_eq!(
        p.ok("get_routine_parameters", greet.clone()),
        json!([
            { "name": "", "data_type": "string", "mode": "OUT", "ordinal_position": 0 },
            { "name": "name", "data_type": "string", "mode": "IN", "ordinal_position": 1 },
        ])
    );
    let definition = p.ok("get_routine_definition", greet);
    let definition = definition.as_str().unwrap();
    assert!(definition.starts_with("DEFINE FUNCTION"), "{definition}");
    assert!(definition.contains("fn::greet"), "{definition}");
    assert!(definition.contains("string::concat"), "{definition}");

    let double = json!({ "params": conn, "schema": null, "routine": "fn::util::double" });
    let params = p.ok("get_routine_parameters", double);
    let params = params.as_array().unwrap();
    assert_eq!(params.len(), 2, "no return type, two arguments: {params:?}");
    assert_eq!(params[0]["name"], "n");
    assert_eq!(params[1]["name"], "times");
    assert!(
        params[1]["data_type"].as_str().unwrap().contains("int"),
        "{params:?}"
    );

    let (_, message) = p
        .call(
            "get_routine_definition",
            json!({ "params": conn, "schema": null, "routine": "fn::missing" }),
        )
        .unwrap_err();
    assert!(message.contains("does not exist"), "{message}");
}

#[test]
fn browses_tables_with_limit_and_offset() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "browse");

    // The exact query the host builds for a table tab: `SELECT * FROM <quoted>`.
    let mut seen = Vec::new();
    for (page, expected, more) in [(1, 10, true), (2, 10, true), (3, 5, false)] {
        let r = p.ok(
            "execute_query",
            json!({ "params": conn, "query": "SELECT * FROM `item`", "limit": 10, "page": page }),
        );
        assert_eq!(r["rows"].as_array().unwrap().len(), expected, "page {page}");
        assert_eq!(r["pagination"]["has_more"], more, "page {page}");
        assert_eq!(r["pagination"]["page"], page);
        for i in 0..expected {
            seen.push(cell(&r, i, "id").as_str().unwrap().to_string());
        }
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 25);

    // Host filter/sort clauses and its LIMIT wrapper.
    let r = p.ok(
        "execute_query",
        json!({ "params": conn,
            "query": "SELECT * FROM (SELECT * FROM `item` WHERE n > 20 ORDER BY n DESC LIMIT 3) AS limited_subset",
            "limit": 2, "page": 1 }),
    );
    assert_eq!(r["rows"].as_array().unwrap().len(), 2);
    assert_eq!(cell(&r, 0, "n"), 25);
    assert_eq!(r["pagination"]["has_more"], true);

    // A trailing line comment does not swallow the pagination clause.
    let r = p.ok(
        "execute_query",
        json!({ "params": conn, "query": "SELECT * FROM item -- all items", "limit": 10, "page": 1 }),
    );
    assert_eq!(r["rows"].as_array().unwrap().len(), 10);
    assert_eq!(r["pagination"]["has_more"], true);

    // A table name that needs quoting.
    let r = p.ok(
        "execute_query",
        json!({ "params": conn, "query": "SELECT * FROM `odd table`", "limit": 50, "page": 1 }),
    );
    assert_eq!(cell(&r, 0, "odd field"), "y");
    assert_eq!(cell(&r, 0, "id"), "`odd table`:x");

    // Templates from get_table_query_template are valid SurrealQL.
    for kind in ["select", "delete"] {
        let sql = p.ok(
            "get_table_query_template",
            json!({ "params": conn, "request": { "table": "odd table", "kind": kind, "columns": [], "limit": if kind == "select" { json!(5) } else { Value::Null } } }),
        );
        query(&mut p, &conn, sql.as_str().unwrap());
    }
    let r = query(&mut p, &conn, "SELECT * FROM `odd table`");
    assert_eq!(
        r["rows"].as_array().unwrap().len(),
        1,
        "the DELETE template must not match rows"
    );
}

#[test]
fn filtered_table_browses_keep_every_declared_column() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "declared");
    let browse = |p: &mut Plugin, sql: &str| {
        p.ok(
            "execute_query",
            json!({ "params": conn, "query": sql, "limit": 50, "page": 1 }),
        )
    };
    // person is SCHEMAFULL; person:bob has no `age` and no `best_friend`.
    let person = [
        "id",
        "address",
        "age",
        "balance",
        "best_friend",
        "name",
        "tags",
    ];
    for (sql, rows) in [
        // The grid's filter.
        ("SELECT * FROM `person` WHERE name = 'Bob'", 1),
        // Following person:alice's best_friend link.
        ("SELECT * FROM `person` WHERE `id` = 'person:bob'", 1),
        // A filter with a LIMIT set in the toolbar.
        (
            "SELECT * FROM (SELECT * FROM `person` WHERE name = 'Bob' LIMIT 5) AS limited_subset",
            1,
        ),
        // No record at all.
        ("SELECT * FROM `person` WHERE name = 'Nobody'", 0),
    ] {
        let r = browse(&mut p, sql);
        assert_eq!(column_names(&r), person, "{sql}");
        assert_eq!(r["rows"].as_array().unwrap().len(), rows, "{sql}");
        if rows == 1 {
            assert_eq!(cell(&r, 0, "id"), "person:bob", "{sql}");
            assert_eq!(cell(&r, 0, "age"), &Value::Null, "{sql}");
            assert_eq!(cell(&r, 0, "best_friend"), &Value::Null, "{sql}");
        }
    }

    // SCHEMALESS: the declared fields, then the fields the records have.
    let r = browse(&mut p, "SELECT * FROM `event` WHERE kind = 'odd'");
    assert_eq!(column_names(&r), ["id", "actor", "kind", "extra"]);
    assert_eq!(cell(&r, 0, "id"), "event:`weird-id`");

    // Free SurrealQL in the editor keeps the columns of its result.
    let r = query(&mut p, &conn, "SELECT * FROM person WHERE name = 'Bob'");
    assert_eq!(
        column_names(&r),
        ["id", "address", "balance", "name", "tags"]
    );
}

#[test]
fn converts_values_and_keeps_record_ids_usable() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "values");

    let r = query(&mut p, &conn, "SELECT * FROM event:1");
    assert_eq!(cell(&r, 0, "id"), "event:1");
    assert_eq!(cell(&r, 0, "actor"), "person:alice");
    assert_eq!(cell(&r, 0, "big"), "9223372036854775807");
    assert_eq!(cell(&r, 0, "exact"), "0.1");
    assert_eq!(cell(&r, 0, "ratio"), 1.5);
    assert_eq!(cell(&r, 0, "at"), "2024-01-02T03:04:05.123456789Z");
    assert_eq!(cell(&r, 0, "uid"), "0190d6c0-0000-7000-8000-000000000001");
    assert_eq!(cell(&r, 0, "took"), "1h30m");
    assert_eq!(cell(&r, 0, "nothing"), &Value::Null);
    // Nested NULL stays, nested objects/arrays are JSON.
    assert_eq!(
        cell(&r, 0, "payload"),
        &json!({ "steps": [1, 2, { "ok": true, "note": null }], "meta": {} })
    );

    let r = query(&mut p, &conn, "SELECT balance FROM person:alice");
    assert_eq!(cell(&r, 0, "balance"), "12.345678901234567890123");

    // Every record id the plugin shows can be pasted back into a query.
    let r = query(&mut p, &conn, "SELECT id, kind FROM event");
    let ids: Vec<String> = (0..r["rows"].as_array().unwrap().len())
        .map(|i| cell(&r, i, "id").as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 4);
    for id in &ids {
        let back = query(&mut p, &conn, &format!("SELECT id FROM {id}"));
        assert_eq!(
            cell(&back, 0, "id").as_str(),
            Some(id.as_str()),
            "round trip of {id}"
        );
    }

    // Heterogeneous records: the union of keys, missing keys are null.
    let r = query(&mut p, &conn, "SELECT * FROM event ORDER BY kind");
    let cols = column_names(&r);
    for c in ["id", "kind", "extra", "payload", "big"] {
        assert!(cols.contains(&c.to_string()), "{c} missing from {cols:?}");
    }
}

#[test]
fn runs_native_surrealql() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "native");

    // Graph traversal over the seeded relation.
    let r = query(
        &mut p,
        &conn,
        "SELECT name, ->knows->person.name AS friends FROM person:alice",
    );
    assert_eq!(cell(&r, 0, "friends"), &json!(["Bob"]));
    let r = query(
        &mut p,
        &conn,
        "SELECT <-knows<-person<-knows<-person.name AS two_hops FROM person:carol",
    );
    assert_eq!(cell(&r, 0, "two_hops"), &json!(["Alice"]));

    // Scalars, objects, mixed arrays and multi-statement queries.
    let r = query(&mut p, &conn, "RETURN 1 + 1");
    assert_eq!(r["columns"], json!(["result"]));
    assert_eq!(r["rows"], json!([[2]]));
    let r = query(&mut p, &conn, "RETURN [1, { a: 1 }, 'x', NONE, NULL]");
    assert_eq!(r["rows"], json!([[1], [{ "a": 1 }], ["x"], [null], [null]]));
    let r = query(&mut p, &conn, "INFO FOR DB");
    assert!(column_names(&r).contains(&"tables".to_string()));
    let r = query(
        &mut p,
        &conn,
        "LET $n = 2; SELECT * FROM item WHERE n <= $n ORDER BY n; RETURN 'done';",
    );
    // LET returns NONE and produces no result set: the SELECT is primary.
    assert_eq!(r["rows"].as_array().unwrap().len(), 2);
    let extra = r["additional_results"].as_array().unwrap();
    assert_eq!(extra.len(), 1);
    assert_eq!(extra[0]["rows"], json!([["done"]]));

    // Errors name the failing statement.
    let (_, message) = p
        .call(
            "execute_query",
            json!({ "params": conn, "query": "RETURN 1; SELECT * FROM;", "page": 1 }),
        )
        .unwrap_err();
    assert!(!message.is_empty());
    let (_, message) = p
        .call(
            "execute_query",
            json!({ "params": conn, "query": "RETURN 1; THROW 'boom'", "page": 1 }),
        )
        .unwrap_err();
    assert!(message.starts_with("Statement 2 of 2 failed"), "{message}");
    assert!(message.contains("boom"), "{message}");

    // Writes are not supported from the grid.
    let (code, message) = p
        .call(
            "insert_record",
            json!({ "params": conn, "table": "person", "data": {} }),
        )
        .unwrap_err();
    assert_eq!(code, -32601);
    assert!(message.starts_with("Method not found: insert_record"));
}

#[test]
fn connections_do_not_share_namespace_or_database() {
    let e = live!();
    let mut p = Plugin::start();
    let a = connection(&e, &main_db(&e), "conn-a");
    let b = connection(&e, &iso_db(&e), "conn-b");

    // Interleave requests on both connections in one plugin process.
    let ids: Vec<(u64, &str)> = (0..5)
        .flat_map(|_| {
            let ia = p.send(
                "execute_query",
                json!({ "params": a, "query": "SELECT db FROM marker:here", "page": 1 }),
            );
            let ib = p.send(
                "execute_query",
                json!({ "params": b, "query": "SELECT db FROM marker:here", "page": 1 }),
            );
            [(ia, "main"), (ib, "iso")]
        })
        .collect();
    for (id, expected) in ids {
        let r = p.wait(id, Duration::from_secs(30)).expect("response");
        assert_eq!(r["result"]["rows"][0][0], expected, "{r}");
    }

    // A USE inside a query applies to that query only.
    let target = format!("{}_iso", e.db);
    let r = query(
        &mut p,
        &a,
        &format!("USE DB `{target}`; SELECT db FROM marker:here"),
    );
    // USE produces no result set on 2.x and 3.x alike: the SELECT is the
    // primary result.
    assert_eq!(r["rows"][0][0], "iso", "{r}");
    assert!(r.get("additional_results").is_none(), "{r}");
    let r = query(&mut p, &a, "SELECT db FROM marker:here");
    assert_eq!(r["rows"][0][0], "main");
}

#[test]
fn cancel_stops_waiting_and_keeps_the_plugin_responsive() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "cancel");
    p.ok("ping", json!({ "params": conn }));

    let slow = p.send(
        "execute_query",
        json!({ "params": conn, "query": "RETURN sleep(2s)", "page": 1 }),
    );
    std::thread::sleep(Duration::from_millis(200));
    p.notify("cancel", json!({ "id": slow }));
    // Unknown ids are ignored.
    p.notify("cancel", json!({ "id": 987654 }));

    let started = Instant::now();
    p.ok("ping", json!({ "params": conn }));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "ping waited for the cancelled query"
    );
    assert!(
        p.wait(slow, Duration::from_secs(4)).is_none(),
        "a cancelled request must not get a response"
    );
    // The shared session still works after the cancellation.
    let r = query(&mut p, &conn, "RETURN 'still here'");
    assert_eq!(r["rows"], json!([["still here"]]));
}

/// A plugin process whose `initialize` set the given settings.
fn plugin_with_settings(settings: Value) -> Plugin {
    let mut p = Plugin::start();
    p.ok("initialize", json!({ "settings": settings }));
    p
}

#[test]
fn record_links_are_foreign_keys_and_navigable() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "fk");

    let fks = p.ok(
        "get_foreign_keys",
        json!({ "params": conn, "table": "person", "schema": null }),
    );
    assert_eq!(
        fks,
        json!([{ "name": "best_friend", "column_name": "best_friend", "ref_table": "person",
                 "ref_column": "id", "on_delete": null, "on_update": null, "seq_in_fk": 1 }])
    );
    let fks = p.ok(
        "get_foreign_keys",
        json!({ "params": conn, "table": "knows", "schema": null }),
    );
    let cols: Vec<&str> = fks
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["column_name"].as_str().unwrap())
        .collect();
    assert_eq!(cols, ["in", "out"]);
    let batch = p.ok(
        "get_all_foreign_keys_batch",
        json!({ "params": conn, "schema": null }),
    );
    assert_eq!(batch["event"][0]["column_name"], "actor");
    assert_eq!(batch["item"], json!([]));

    // The host follows a link with `SELECT * FROM <ref_table> WHERE <ref_column> = '<value>'`.
    for (table, id) in [
        ("person", "person:bob"),
        ("event", "event:`weird-id`"),
        ("event", "event:[2024, 'q1']"),
    ] {
        let sql = format!(
            "SELECT * FROM `{table}` WHERE `id` = '{}'",
            id.replace('\'', "''")
        );
        let r = p.ok(
            "execute_query",
            json!({ "params": conn, "query": sql, "limit": 100, "page": 1 }),
        );
        assert_eq!(r["rows"].as_array().unwrap().len(), 1, "{sql}");
        assert_eq!(cell(&r, 0, "id"), id);
    }
}

#[test]
fn filtering_by_a_record_link_value_finds_its_records() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "link-filter");
    let browse = |p: &mut Plugin, sql: &str| {
        p.ok(
            "execute_query",
            json!({ "params": conn, "query": sql, "limit": 50, "page": 1 }),
        )
    };
    let ids = |r: &Value| -> Vec<String> {
        (0..r["rows"].as_array().unwrap().len())
            .map(|i| cell(r, i, "id").as_str().unwrap().to_string())
            .collect()
    };

    // Clicking `person:bob` among the top values of `best_friend`: the host
    // makes it the tab's filter, quoted as text.
    let top = column_stats(
        &mut p,
        &conn,
        "person",
        "best_friend",
        Value::Null,
        json!({ "top_values": true }),
    )
    .unwrap();
    assert_eq!(
        top["top_values"],
        json!([{ "value": "person:bob", "count": 1 }])
    );
    let filter = "`best_friend` = 'person:bob'";
    let r = browse(&mut p, &format!("SELECT * FROM `person` WHERE {filter}"));
    assert_eq!(ids(&r), ["person:alice"]);
    // The statistics of the filtered tab count the same record.
    let stats = column_stats(
        &mut p,
        &conn,
        "person",
        "best_friend",
        json!(filter),
        json!({ "distinct": true }),
    )
    .unwrap();
    assert_eq!(
        (stats["row_count"].clone(), stats["distinct_count"].clone()),
        (json!(1), json!(1))
    );

    // Added to the tab's own filter, with its sort, and inside the host's
    // LIMIT wrapper.
    for sql in [
        "SELECT * FROM `person` WHERE (age > 1) AND `best_friend` = 'person:bob' ORDER BY name",
        "SELECT * FROM (SELECT * FROM `person` WHERE `best_friend` = 'person:bob' LIMIT 5) AS limited_subset",
    ] {
        assert_eq!(ids(&browse(&mut p, sql)), ["person:alice"], "{sql}");
    }

    // `option<record<person>>` on a SCHEMALESS table, a record id with an
    // array key (the grid's cell menu on `id`), and a relation's `in`.
    let r = browse(
        &mut p,
        "SELECT * FROM `event` WHERE `actor` = 'person:alice'",
    );
    assert_eq!(ids(&r), ["event:1"]);
    let r = browse(
        &mut p,
        "SELECT * FROM `event` WHERE (kind != 'x') AND `id` = 'event:[2024, ''q1'']'",
    );
    assert_eq!(ids(&r), ["event:[2024, 'q1']"]);
    let r = browse(&mut p, "SELECT * FROM `knows` WHERE `in` = 'person:alice'");
    assert_eq!(r["rows"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(cell(&r, 0, "out"), "person:bob");

    // Text that is not a record id of the linked table stays text: no
    // error, and no record (3.x would cast 'person:bob extra' to person:bob).
    for sql in [
        "SELECT * FROM `person` WHERE `best_friend` = 'person:bob extra'",
        "SELECT * FROM `person` WHERE `best_friend` = 'event:1'",
        "SELECT * FROM `person` WHERE `best_friend` = 'Bob'",
        "SELECT * FROM `person` WHERE `name` = 'person:bob'",
    ] {
        assert_eq!(browse(&mut p, sql)["rows"], json!([]), "{sql}");
    }
    let stats = column_stats(
        &mut p,
        &conn,
        "person",
        "best_friend",
        json!("`best_friend` = 'person:bob extra'"),
        json!({}),
    )
    .unwrap();
    assert_eq!(stats["row_count"], 0);

    // SurrealQL typed in the editor runs as written.
    let r = query(
        &mut p,
        &conn,
        "SELECT * FROM person WHERE best_friend = 'person:bob'",
    );
    assert_eq!(r["rows"], json!([]));
}

#[test]
fn batches_run_as_one_script_with_per_statement_results() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "batch");
    let run = |p: &mut Plugin, queries: Value| {
        p.ok(
            "execute_query_batch",
            json!({ "params": conn, "queries": queries, "limit": 10, "page": 1, "session_id": "tab-1" }),
        )
    };

    // LET carries over, an error stays with its statement, later
    // statements still run and show.
    let out = run(
        &mut p,
        json!([
            "LET $n = 3",
            "SELECT n FROM item WHERE n < $n ORDER BY n",
            "THROW 'boom'",
            "RETURN $n * 2",
            "SELECT * FROM item ORDER BY n"
        ]),
    );
    let out = out.as_array().unwrap();
    assert_eq!(out.len(), 5);
    assert_eq!(out[0]["result"]["columns"], json!([]));
    assert_eq!(out[1]["result"]["rows"], json!([[1], [2]]));
    assert!(out[2]["result"].is_null());
    assert!(out[2]["error"].as_str().unwrap().contains("boom"));
    assert_eq!(out[3]["result"]["rows"], json!([[6]]));
    assert_eq!(
        out[4]["result"]["rows"].as_array().unwrap().len(),
        10,
        "paged"
    );
    assert_eq!(out[4]["result"]["pagination"]["has_more"], true);
    assert!(out[1]["execution_time_ms"].as_f64().is_some());

    // A trailing line comment does not swallow the next statement.
    let out = run(&mut p, json!(["RETURN 1 -- note", "RETURN 2"]));
    assert_eq!(out[0]["result"]["rows"], json!([[1]]), "{out}");
    assert_eq!(out[1]["result"]["rows"], json!([[2]]), "{out}");

    // A function body the host's splitter cut at its inner `;`.
    let out = run(
        &mut p,
        json!([
            "REMOVE FUNCTION IF EXISTS fn::two",
            "DEFINE FUNCTION fn::two() { LET $a = 2",
            "RETURN $a }",
            "RETURN fn::two()"
        ]),
    );
    let out = out.as_array().unwrap();
    assert!(out.iter().all(|o| o["error"].is_null()), "{out:?}");
    assert_eq!(out[3]["result"]["rows"], json!([[2]]));

    // A cut block whose second piece starts with SELECT is not paginated
    // (a LIMIT after the `}` failed the whole script).
    let out = run(
        &mut p,
        json!([
            "DEFINE FUNCTION OVERWRITE fn::f() { LET $m = 9",
            "SELECT n FROM item WHERE n >= $m }",
            "RETURN fn::f()"
        ]),
    );
    let out = out.as_array().unwrap();
    assert_eq!(out.len(), 3);
    assert!(out.iter().all(|o| o["error"].is_null()), "{out:?}");

    // A transaction across statements.
    let out = run(
        &mut p,
        json!([
            "BEGIN TRANSACTION",
            "CREATE scratch:tx SET v = 1",
            "CANCEL TRANSACTION",
            "SELECT * FROM scratch:tx"
        ]),
    );
    assert_eq!(
        out[3]["result"]["rows"],
        json!([]),
        "cancelled transaction left no record: {out}"
    );
}

#[test]
fn result_shapes_writes_and_empty_results() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "shapes");

    // Writes report the records they returned as affected rows.
    query(&mut p, &conn, "DELETE scratch");
    let r = query(
        &mut p,
        &conn,
        "CREATE scratch:a SET v = 1; CREATE scratch:b SET v = 2;",
    );
    assert_eq!(r["affected_rows"], 1);
    assert_eq!(r["additional_results"][0]["affected_rows"], 1);
    let r = query(&mut p, &conn, "UPDATE scratch SET seen = true");
    assert_eq!(r["affected_rows"], 2);
    assert!(r["server_time_ms"].as_f64().is_some());
    let r = query(&mut p, &conn, "DELETE scratch");
    assert_eq!(r["affected_rows"], 0, "DELETE returns nothing by default");
    // Inside a transaction too (2.x answers BEGIN and COMMIT with no entry).
    let r = query(&mut p, &conn, "BEGIN; CREATE scratch:t SET v = 3; COMMIT;");
    assert_eq!(r["affected_rows"], 1, "{r}");
    query(&mut p, &conn, "DELETE scratch");

    // Statements that return nothing do not hide the result in a notebook
    // cell (which shows the primary result only).
    let r = query(
        &mut p,
        &conn,
        "LET $who = person:alice; SELECT name FROM $who",
    );
    assert_eq!(r["rows"], json!([["Alice"]]));
    assert!(r.get("additional_results").is_none());

    // Empty results.
    let r = p.ok(
        "execute_query",
        json!({ "params": conn, "query": "SELECT * FROM item WHERE n > 1000", "limit": 10, "page": 1 }),
    );
    assert_eq!(r["rows"], json!([]));
    assert_eq!(r["pagination"]["has_more"], false);

    // EXPLAIN typed in the editor returns the plan as data (2.x and 3.x
    // shapes differ; both render).
    let r = query(
        &mut p,
        &conn,
        "SELECT * FROM person WHERE name = 'Alice' EXPLAIN",
    );
    assert!(!r["rows"].as_array().unwrap().is_empty());
}

#[test]
fn selects_that_write_run_once_and_are_not_paged() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "select-writes");
    query(
        &mut p,
        &conn,
        "REMOVE TABLE IF EXISTS paged_write; DEFINE TABLE paged_write SCHEMALESS;\n\
         CREATE paged_write:1 SET n = 0; CREATE paged_write:2 SET n = 0;\n\
         CREATE paged_write:3 SET n = 0;",
    );
    let counts =
        |p: &mut Plugin| query(p, &conn, "SELECT VALUE n FROM paged_write")["rows"].clone();

    // The host runs a paged query again for every page, so a SELECT that
    // writes comes back whole, with no further page to ask for. 2.x and 3.x
    // also run the write after FROM without brackets.
    for (sql, n) in [
        ("SELECT * FROM (UPDATE paged_write SET n += 1)", 1),
        ("SELECT * FROM UPDATE paged_write SET n += 1", 2),
    ] {
        let r = p.ok(
            "execute_query",
            json!({ "params": conn, "query": sql, "limit": 2, "page": 1 }),
        );
        assert_eq!(r["rows"].as_array().unwrap().len(), 3, "{sql}: {r}");
        assert!(r["pagination"].is_null(), "{sql}: {r}");
        assert_eq!(counts(&mut p), json!([[n], [n], [n]]), "{sql}");
    }
    // The editor's "run all" too.
    let out = p.ok(
        "execute_query_batch",
        json!({ "params": conn, "queries": ["SELECT * FROM (UPDATE paged_write SET n += 1)"],
                "limit": 2, "page": 1 }),
    );
    assert_eq!(
        out[0]["result"]["rows"].as_array().unwrap().len(),
        3,
        "{out}"
    );
    assert!(out[0]["result"]["pagination"].is_null(), "{out}");
    assert_eq!(counts(&mut p), json!([[3], [3], [3]]));
    query(&mut p, &conn, "REMOVE TABLE paged_write");
}

#[test]
fn query_timeout_is_enforced_with_actionable_errors() {
    let e = live!();
    let mut p = plugin_with_settings(json!({ "query_timeout_seconds": 1 }));
    let conn = connection(&e, &main_db(&e), "timeout");

    // A paged SELECT carries TIMEOUT 1s: the server stops it.
    let started = Instant::now();
    let (_, message) = p
        .call(
            "execute_query",
            json!({ "params": conn, "query": "SELECT n FROM item WHERE sleep(100ms) = NONE", "limit": 50, "page": 1 }),
        )
        .unwrap_err();
    assert!(
        message.contains("exceeded the timeout") && message.contains("query timeout setting"),
        "{message}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));

    // Column statistics carry the same TIMEOUT: the server stops them too,
    // rather than counting on after the popover gave up.
    let started = Instant::now();
    let (_, message) = column_stats(
        &mut p,
        &conn,
        "item",
        "n",
        json!("sleep(100ms) = NONE"),
        json!({ "distinct": true }),
    )
    .unwrap_err();
    assert!(message.contains("exceeded the timeout"), "{message}");
    assert!(started.elapsed() < Duration::from_secs(5));

    // Anything else: the plugin stops waiting after the timeout (+1s).
    let started = Instant::now();
    let (_, message) = p
        .call(
            "execute_query",
            json!({ "params": conn, "query": "RETURN sleep(4s)", "page": 1 }),
        )
        .unwrap_err();
    assert!(message.contains("plugin's query timeout (1s)"), "{message}");
    assert!(started.elapsed() < Duration::from_secs(3));

    // The connection is still usable.
    let r = query(&mut p, &conn, "RETURN 'ok'");
    assert_eq!(r["rows"], json!([["ok"]]));
}

fn column_stats(
    p: &mut Plugin,
    conn: &Value,
    table: &str,
    column: &str,
    filter: Value,
    include: Value,
) -> Result<Value, (i64, String)> {
    p.call(
        "get_column_stats",
        json!({ "params": conn, "request": {
            "table": table, "schema": null, "column": column, "data_type": null,
            "filter": filter, "top_values_limit": 10, "include": include
        }}),
    )
}

#[test]
fn column_statistics_respect_the_filter_and_the_requested_parts() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "stats");
    let all = json!({ "distinct": true, "min_max": true, "top_values": true });
    query(
        &mut p,
        &conn,
        "REMOVE TABLE IF EXISTS stats_probe; DEFINE TABLE stats_probe SCHEMALESS;\n\
         CREATE stats_probe:1 SET k = 'a', d = d'2024-01-02T00:00:00Z', n = 5;\n\
         CREATE stats_probe:2 SET k = 'a', n = 9;\n\
         CREATE stats_probe:3 SET k = 'b', d = d'2023-05-01T00:00:00Z', n = 5;\n\
         CREATE stats_probe:4 SET k = NULL, n = 1.5;\n\
         CREATE stats_probe:5 SET `odd col` = 'x';",
    );

    // Every part: NONE (missing field) and NULL both count as NULL.
    let r = column_stats(&mut p, &conn, "stats_probe", "k", Value::Null, all.clone()).unwrap();
    assert_eq!(
        r,
        json!({
            "row_count": 5, "null_count": 2, "distinct_count": 2, "min": "a", "max": "b",
            "top_values": [{ "value": "a", "count": 2 }, { "value": "b", "count": 1 }]
        })
    );

    // Numbers and datetimes: min / max in the column's own ordering.
    let r = column_stats(&mut p, &conn, "stats_probe", "n", Value::Null, all.clone()).unwrap();
    assert_eq!((r["min"].clone(), r["max"].clone()), (json!(1.5), json!(9)));
    // Most frequent first, ties by value (2.x ignored this order once).
    assert_eq!(
        r["top_values"],
        json!([{ "value": 5, "count": 2 }, { "value": 1.5, "count": 1 },
               { "value": 9, "count": 1 }])
    );
    let r = column_stats(&mut p, &conn, "stats_probe", "d", Value::Null, all.clone()).unwrap();
    assert!(
        r["min"]
            .as_str()
            .unwrap()
            .starts_with("2023-05-01T00:00:00"),
        "{r}"
    );
    assert!(
        r["max"]
            .as_str()
            .unwrap()
            .starts_with("2024-01-02T00:00:00"),
        "{r}"
    );
    assert_eq!(r["null_count"], 3);

    // The tab's filter narrows every count, as in the grid.
    let r = column_stats(&mut p, &conn, "item", "n", json!("n > 20"), all.clone()).unwrap();
    assert_eq!(
        (
            r["row_count"].clone(),
            r["distinct_count"].clone(),
            r["min"].clone(),
            r["max"].clone()
        ),
        (json!(5), json!(5), json!(21), json!(25))
    );
    assert_eq!(r["top_values"].as_array().unwrap().len(), 5);
    assert!(r.get("sample_size").is_none());
    // A regex literal with a quote in it is one condition.
    let r = column_stats(
        &mut p,
        &conn,
        "stats_probe",
        "n",
        json!("k = /a'?/"),
        json!({}),
    )
    .unwrap();
    assert_eq!(r["row_count"], 2, "{r}");
    let r = column_stats(&mut p, &conn, "item", "n", json!("n > 1000"), all.clone()).unwrap();
    assert_eq!(
        r,
        json!({ "row_count": 0, "null_count": 0, "distinct_count": 0, "min": null,
                "max": null, "top_values": [] })
    );

    // A masked column asks for the distinct count only: no values come back.
    let r = column_stats(
        &mut p,
        &conn,
        "stats_probe",
        "k",
        Value::Null,
        json!({ "distinct": true, "min_max": false, "top_values": false }),
    )
    .unwrap();
    assert_eq!(
        (
            r["distinct_count"].clone(),
            r["min"].clone(),
            r["top_values"].clone()
        ),
        (json!(2), Value::Null, Value::Null)
    );

    // Quoted names, and a filter that would end the statement is refused.
    let r = column_stats(
        &mut p,
        &conn,
        "odd table",
        "odd field",
        Value::Null,
        all.clone(),
    )
    .unwrap();
    assert_eq!(r["top_values"], json!([{ "value": "y", "count": 1 }]));
    let (code, message) = column_stats(
        &mut p,
        &conn,
        "item",
        "n",
        json!("1; DELETE item"),
        all.clone(),
    )
    .unwrap_err();
    assert_eq!(code, -32602);
    assert!(message.contains("single SurrealQL condition"), "{message}");
    assert_eq!(
        query(&mut p, &conn, "SELECT count() FROM item GROUP ALL")["rows"],
        json!([[25]])
    );

    // Server errors (here an unknown function in the filter) are reported.
    let (_, message) =
        column_stats(&mut p, &conn, "item", "n", json!("nope::fn(n)"), all).unwrap_err();
    assert!(!message.is_empty());
}

#[test]
fn column_statistics_sample_large_tables_and_keep_exact_counts() {
    let e = live!();
    let mut p = Plugin::start();
    let conn = connection(&e, &main_db(&e), "stats-sample");
    query(
        &mut p,
        &conn,
        "REMOVE TABLE IF EXISTS stats_big; DEFINE TABLE stats_big SCHEMALESS;\n\
         CREATE |stats_big:1..100010| SET n = 1 RETURN NONE;\n\
         CREATE stats_big:x SET n = NULL RETURN NONE;",
    );
    let total = query(&mut p, &conn, "SELECT count() FROM stats_big GROUP ALL")["rows"][0][0]
        .as_u64()
        .unwrap();
    assert!(total > 100_001, "{total}");

    let r = column_stats(
        &mut p,
        &conn,
        "stats_big",
        "n",
        Value::Null,
        json!({ "distinct": true, "min_max": true, "top_values": true }),
    )
    .unwrap();
    // Counts are exact; the value statistics come from the first 100 000
    // non-NULL values, and the result says so.
    assert_eq!(r["row_count"], total);
    assert_eq!(r["null_count"], 1);
    assert_eq!(r["sample_size"], 100_000);
    assert_eq!(r["distinct_count"], 1);
    assert_eq!(r["top_values"], json!([{ "value": 1, "count": 100_000 }]));
    query(&mut p, &conn, "REMOVE TABLE stats_big");
}
