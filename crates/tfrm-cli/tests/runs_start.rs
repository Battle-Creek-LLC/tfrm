//! `runs start` — creates a plan-and-apply run through POST /api/v2/runs
//! without auto-apply, and reports the new run id and status.

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::{json, Value};
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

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

fn output(assert: &assert_cmd::assert::Assert) -> String {
    let out = assert.get_output();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

async fn mount_workspace(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/api/v2/organizations/acme/workspaces/platform"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {"id": "ws-1", "type": "workspaces", "attributes": {"name": "platform"}}
        })))
        .mount(server)
        .await;
}

fn expected_body(message: &str) -> Value {
    json!({
        "data": {
            "type": "runs",
            "attributes": {"message": message},
            "relationships": {
                "workspace": {"data": {"type": "workspaces", "id": "ws-1"}}
            }
        }
    })
}

async fn mount_create(server: &MockServer, body: Value) {
    Mock::given(method("POST"))
        .and(path("/api/v2/runs"))
        .and(body_json(body))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "data": {
                "id": "run-new1",
                "type": "runs",
                "attributes": {"status": "pending", "message": "rotate keys"}
            }
        })))
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn creates_a_run_without_auto_apply_and_prints_id_and_status() {
    let server = MockServer::start().await;
    mount_workspace(&server).await;
    // body_json matches exactly, so any auto-apply attribute fails the match.
    mount_create(&server, expected_body("rotate keys")).await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["runs", "start", "-m", "rotate keys"]);
    let assert = run_blocking(cmd).await.success().stdout(
        predicate::str::contains("run-new1")
            .and(predicate::str::contains("pending"))
            .and(predicate::str::contains("platform"))
            .and(predicate::str::contains("tfrm runs apply run-new1")),
    );
    assert!(!output(&assert).contains("test-token"));
}

#[tokio::test(flavor = "multi_thread")]
async fn json_output_is_one_document() {
    let server = MockServer::start().await;
    mount_workspace(&server).await;
    mount_create(&server, expected_body("rotate keys")).await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["runs", "start", "-m", "rotate keys", "--format", "json"]);
    let assert = run_blocking(cmd).await.success();
    let doc: Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    assert_eq!(
        doc,
        json!({
            "id": "run-new1",
            "status": "pending",
            "workspace": "platform",
            "message": "rotate keys",
            "plan_only": false
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn plan_only_sends_the_plan_only_attribute() {
    let server = MockServer::start().await;
    mount_workspace(&server).await;
    let mut body = expected_body("check drift");
    body["data"]["attributes"]["plan-only"] = json!(true);
    mount_create(&server, body).await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["runs", "start", "-m", "check drift", "--plan-only"]);
    run_blocking(cmd)
        .await
        .success()
        .stdout(predicate::str::contains("Plan-only run"));
}

#[test]
fn missing_message_is_a_usage_error() {
    Command::cargo_bin("tfrm")
        .unwrap()
        .args(["runs", "start"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--message"));
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_message_is_a_usage_error_and_sends_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v2/runs"))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&server)
        .await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["runs", "start", "-m", "  "]);
    run_blocking(cmd)
        .await
        .code(2)
        .stderr(predicate::str::contains("non-empty"));
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_workspace_exits_4_and_sends_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v2/organizations/acme/workspaces/nope"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "errors": [{"status": "404", "title": "not found"}]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v2/runs"))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&server)
        .await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["runs", "start", "-w", "nope", "-m", "rotate keys"]);
    run_blocking(cmd)
        .await
        .code(4)
        .stderr(predicate::str::contains("workspace nope not found"));
}

#[tokio::test(flavor = "multi_thread")]
async fn api_error_reports_the_detail() {
    let server = MockServer::start().await;
    mount_workspace(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/v2/runs"))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({
            "errors": [{"status": "422", "title": "invalid attribute",
                        "detail": "Workspace is locked"}]
        })))
        .mount(&server)
        .await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["runs", "start", "-m", "rotate keys"]);
    let assert = run_blocking(cmd).await.code(1).stderr(
        predicate::str::contains("HTTP 422").and(predicate::str::contains("Workspace is locked")),
    );
    assert!(!output(&assert).contains("test-token"));
}

#[tokio::test(flavor = "multi_thread")]
async fn forbidden_exits_3_naming_the_permission() {
    let server = MockServer::start().await;
    mount_workspace(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/v2/runs"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "errors": [{"status": "403", "title": "forbidden"}]
        })))
        .mount(&server)
        .await;

    let dir = project(&server.uri());
    let mut cmd = tfrm_in(dir.path());
    cmd.args(["runs", "start", "-m", "rotate keys"]);
    run_blocking(cmd)
        .await
        .code(3)
        .stderr(predicate::str::contains("permission to queue runs"));
}

#[test]
fn there_is_no_auto_apply_flag() {
    let assert = Command::cargo_bin("tfrm")
        .unwrap()
        .args(["runs", "start", "--help"])
        .assert()
        .success();
    let help = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    assert!(!help.contains("--auto-apply"), "{help}");
    Command::cargo_bin("tfrm")
        .unwrap()
        .args(["runs", "start", "-m", "x", "--auto-apply"])
        .assert()
        .code(2);
}
