//! R10: `vars set` — create vs update by key and category, no-op
//! detection, value sources, sensitive redaction, and error exit codes.

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::{json, Value};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const WS_VARS: &str = "/api/v2/workspaces/ws-1/vars";

/// Project dir pointing tfrm at the mock server with `platform` selected.
fn project(server_uri: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".tfrm.toml"),
        format!("org = \"acme\"\nhostname = \"{server_uri}\"\nworkspace = \"platform\"\n"),
    )
    .unwrap();
    dir
}

fn tfrm_in(dir: &std::path::Path) -> Command {
    let mut cmd = Command::cargo_bin("tfrm").unwrap();
    cmd.current_dir(dir).args(["--token", "test-token"]);
    cmd
}

async fn run_blocking(mut cmd: Command) -> assert_cmd::assert::Assert {
    tokio::task::spawn_blocking(move || cmd.assert())
        .await
        .unwrap()
}

fn stdout(assert: &assert_cmd::assert::Assert) -> String {
    String::from_utf8(assert.get_output().stdout.clone()).unwrap()
}

fn var(id: &str, key: &str, value: Option<&str>, category: &str, sensitive: bool) -> Value {
    json!({
        "id": id,
        "type": "vars",
        "attributes": {
            "key": key,
            "value": value,
            "category": category,
            "hcl": false,
            "sensitive": sensitive,
            "description": "",
        }
    })
}

/// Mount the workspace lookup and the variables listing.
async fn mount_workspace(server: &MockServer, vars: Vec<Value>) {
    Mock::given(method("GET"))
        .and(path("/api/v2/organizations/acme/workspaces/platform"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {"id": "ws-1", "type": "workspaces", "attributes": {"name": "platform"}}
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(WS_VARS))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": vars })))
        .mount(server)
        .await;
}

async fn writes(server: &MockServer) -> Vec<(String, Value)> {
    server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method.as_str() != "GET")
        .map(|r| {
            (
                r.method.to_string(),
                serde_json::from_slice(&r.body).unwrap_or(Value::Null),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn creates_a_missing_terraform_variable() {
    let server = MockServer::start().await;
    // An env var with the same key must not be mistaken for the target.
    mount_workspace(
        &server,
        vec![var("var-env", "region", Some("x"), "env", false)],
    )
    .await;
    Mock::given(method("POST"))
        .and(path(WS_VARS))
        .and(body_partial_json(
            json!({"data": {"type": "vars", "attributes": {
                "key": "region", "value": "us-west-2", "category": "terraform",
                "hcl": false, "sensitive": false, "description": "Primary region"
            }}}),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "data": var("var-new", "region", Some("us-west-2"), "terraform", false)
        })))
        .expect(1)
        .mount(&server)
        .await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["vars", "set", "region", "us-west-2", "-d", "Primary region"]);
    let assert = run_blocking(cmd).await.success();
    assert_eq!(
        stdout(&assert),
        "created terraform variable region in platform: us-west-2\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn updates_an_existing_variable_and_shows_old_to_new() {
    let server = MockServer::start().await;
    mount_workspace(
        &server,
        vec![var("var-1", "AWS_REGION", Some("us-east-1"), "env", false)],
    )
    .await;
    Mock::given(method("PATCH"))
        .and(path(format!("{WS_VARS}/var-1")))
        .and(body_partial_json(
            json!({"data": {"id": "var-1", "type": "vars",
            "attributes": {"value": "us-west-2"}}}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": var("var-1", "AWS_REGION", Some("us-west-2"), "env", false)
        })))
        .expect(1)
        .mount(&server)
        .await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["vars", "set", "AWS_REGION", "us-west-2", "--env"]);
    let assert = run_blocking(cmd).await.success();
    assert_eq!(
        stdout(&assert),
        "updated environment variable AWS_REGION in platform: us-east-1 → us-west-2\n"
    );
    // Omitted flags leave attributes alone: only the value is sent.
    let sent = writes(&server).await;
    let attrs = sent[0].1["data"]["attributes"].as_object().unwrap();
    assert_eq!(attrs.keys().collect::<Vec<_>>(), vec!["value"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn same_value_skips_the_request() {
    let server = MockServer::start().await;
    mount_workspace(
        &server,
        vec![var(
            "var-1",
            "region",
            Some("us-east-1"),
            "terraform",
            false,
        )],
    )
    .await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["vars", "set", "region", "us-east-1"]);
    let assert = run_blocking(cmd).await.success();
    assert!(stdout(&assert).contains("nothing to update"));
    assert!(writes(&server).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn sensitive_value_from_stdin_never_reaches_output() {
    let server = MockServer::start().await;
    mount_workspace(&server, vec![]).await;
    Mock::given(method("POST"))
        .and(path(WS_VARS))
        .and(body_partial_json(json!({"data": {"attributes": {
            "key": "db_password", "value": "hunter2-secret", "sensitive": true
        }}})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "data": var("var-s", "db_password", None, "terraform", true)
        })))
        .expect(1)
        .mount(&server)
        .await;

    for format in ["table", "json"] {
        let dir = project(&server.uri());
        let mut cmd = tfrm_in(dir.path());
        cmd.args([
            "vars",
            "set",
            "db_password",
            "--sensitive",
            "--stdin",
            "--format",
            format,
        ])
        .write_stdin("hunter2-secret\n");
        let assert = run_blocking(cmd).await.success();
        let out = stdout(&assert);
        let err = String::from_utf8(assert.get_output().stderr.clone()).unwrap();
        assert!(!out.contains("hunter2"), "{out}");
        assert!(!err.contains("hunter2"), "{err}");
        assert!(out.contains("(sensitive)"), "{out}");
        if format == "json" {
            let doc: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(doc["action"], "created");
            assert_eq!(doc["workspace"], "platform");
            assert_eq!(doc["category"], "terraform");
            assert_eq!(doc["sensitive"], true);
            assert_eq!(doc["value"], "(sensitive)");
            assert!(doc.get("previous_value").is_none());
        }
        server.reset().await;
        mount_workspace(&server, vec![]).await;
        Mock::given(method("POST"))
            .and(path(WS_VARS))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "data": var("var-s", "db_password", None, "terraform", true)
            })))
            .mount(&server)
            .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn updating_a_sensitive_variable_keeps_it_sensitive_and_redacted() {
    let server = MockServer::start().await;
    mount_workspace(
        &server,
        vec![var("var-s", "db_password", None, "terraform", true)],
    )
    .await;
    Mock::given(method("PATCH"))
        .and(path(format!("{WS_VARS}/var-s")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": var("var-s", "db_password", None, "terraform", true)
        })))
        .expect(1)
        .mount(&server)
        .await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["vars", "set", "db_password", "rotated-secret"]);
    let assert = run_blocking(cmd).await.success();
    assert_eq!(
        stdout(&assert),
        "updated terraform variable db_password in platform: (sensitive)\n"
    );
    let sent = writes(&server).await;
    assert!(sent[0].1["data"]["attributes"].get("sensitive").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_value_without_a_terminal_exits_2() {
    let server = MockServer::start().await;
    mount_workspace(&server, vec![]).await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["vars", "set", "region"]).write_stdin("");
    run_blocking(cmd)
        .await
        .code(2)
        .stderr(predicate::str::contains("--stdin"));
    assert!(writes(&server).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn forbidden_names_the_variables_permission_and_exits_3() {
    let server = MockServer::start().await;
    mount_workspace(&server, vec![]).await;
    Mock::given(method("POST"))
        .and(path(WS_VARS))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "errors": [{"status": "403", "title": "forbidden"}]
        })))
        .mount(&server)
        .await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["vars", "set", "region", "us-west-2"]);
    run_blocking(cmd)
        .await
        .code(3)
        .stderr(predicate::str::contains("read and write variables"));
}

#[test]
fn value_and_stdin_conflict() {
    Command::cargo_bin("tfrm")
        .unwrap()
        .args(["vars", "set", "region", "x", "--stdin"])
        .assert()
        .code(2);
}
