//! Workspace variables API (R10.1–R10.6): look up a workspace's variables
//! and create or update one by key and category.
//!
//! Redaction boundary: [`SetOutcome`] is the only value rendered to the
//! user, and it is built here with sensitive values already replaced by
//! [`SENSITIVE`]. A sensitive value never leaves this module in an
//! outcome.

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::client::Client;
use crate::error::{Error, Result};

/// Marker shown in place of a sensitive value (same marker as plans).
pub const SENSITIVE: &str = "(sensitive)";

/// Variable category: a Terraform input variable or an environment
/// variable. A key can exist once per category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Terraform,
    Env,
}

impl Category {
    pub fn as_api(self) -> &'static str {
        match self {
            Category::Terraform => "terraform",
            Category::Env => "env",
        }
    }

    /// Human label used in table output.
    pub fn label(self) -> &'static str {
        match self {
            Category::Terraform => "terraform variable",
            Category::Env => "environment variable",
        }
    }

    fn from_api(s: &str) -> Option<Self> {
        match s {
            "terraform" => Some(Category::Terraform),
            "env" => Some(Category::Env),
            _ => None,
        }
    }
}

/// One workspace variable as the API reports it. `value` is `None` for
/// sensitive variables (the API never returns them).
#[derive(Debug, Clone)]
pub struct Var {
    pub id: String,
    pub key: String,
    pub value: Option<String>,
    pub category: Category,
    pub hcl: bool,
    pub sensitive: bool,
    pub description: Option<String>,
}

/// What `vars set` asks for. `hcl` and `description` are `None` when the
/// user did not pass the flag: on update, that leaves the attribute as
/// it is. `sensitive: false` likewise leaves an existing variable's
/// sensitivity unchanged — the API cannot un-set it.
#[derive(Debug, Clone)]
pub struct SetRequest {
    pub key: String,
    pub value: String,
    pub category: Category,
    pub hcl: Option<bool>,
    pub sensitive: bool,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SetAction {
    Created,
    Updated,
    Unchanged,
}

/// Result of `vars set` — also the documented `--format json` shape.
#[derive(Debug, Clone, Serialize)]
pub struct SetOutcome {
    pub action: SetAction,
    pub workspace: String,
    pub id: String,
    pub key: String,
    pub category: Category,
    pub hcl: bool,
    pub sensitive: bool,
    pub description: Option<String>,
    /// The new value, or [`SENSITIVE`].
    pub value: String,
    /// The value before an update, or [`SENSITIVE`]; omitted on create.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_value: Option<String>,
}

/// List the workspace's own variables (variable sets are not included).
pub async fn list(client: &Client, workspace_id: &str) -> Result<Vec<Var>> {
    let doc = map_forbidden(
        client
            .get_json(&format!("/api/v2/workspaces/{workspace_id}/vars"))
            .await,
        "read",
    )?;
    Ok(doc
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(parse_var)
        .collect())
}

/// Find the variable with this key in this category.
pub fn find<'a>(vars: &'a [Var], key: &str, category: Category) -> Option<&'a Var> {
    vars.iter().find(|v| v.key == key && v.category == category)
}

/// Create the variable, or update `existing` in place. Skips the request
/// when the update would change nothing (only decidable for
/// non-sensitive variables).
pub async fn set(
    client: &Client,
    workspace: &str,
    workspace_id: &str,
    req: &SetRequest,
    existing: Option<&Var>,
) -> Result<SetOutcome> {
    match existing {
        None => {
            let attributes = json!({
                "key": req.key,
                "value": req.value,
                "category": req.category.as_api(),
                "hcl": req.hcl.unwrap_or(false),
                "sensitive": req.sensitive,
                "description": req.description.clone().unwrap_or_default(),
            });
            let body = json!({ "data": { "type": "vars", "attributes": attributes } });
            let resp = map_forbidden(
                client
                    .post(
                        &format!("/api/v2/workspaces/{workspace_id}/vars"),
                        Some(body),
                    )
                    .await,
                "create",
            )?;
            let created = response_var(resp).await?;
            Ok(outcome(SetAction::Created, workspace, &created, req, None))
        }
        Some(old) if is_noop(old, req) => Ok(outcome(
            SetAction::Unchanged,
            workspace,
            old,
            req,
            Some(old),
        )),
        Some(old) => {
            let mut attributes = Map::new();
            attributes.insert("value".into(), json!(req.value));
            if let Some(hcl) = req.hcl {
                attributes.insert("hcl".into(), json!(hcl));
            }
            if req.sensitive {
                attributes.insert("sensitive".into(), json!(true));
            }
            if let Some(d) = &req.description {
                attributes.insert("description".into(), json!(d));
            }
            let body = json!({
                "data": { "id": old.id, "type": "vars", "attributes": attributes }
            });
            let resp = map_forbidden(
                client
                    .patch(
                        &format!("/api/v2/workspaces/{workspace_id}/vars/{}", old.id),
                        body,
                    )
                    .await,
                "update",
            )?;
            let updated = response_var(resp).await?;
            Ok(outcome(
                SetAction::Updated,
                workspace,
                &updated,
                req,
                Some(old),
            ))
        }
    }
}

fn is_noop(old: &Var, req: &SetRequest) -> bool {
    !old.sensitive
        && !req.sensitive
        && old.value.as_deref() == Some(req.value.as_str())
        && req.hcl.is_none_or(|h| h == old.hcl)
        && req
            .description
            .as_deref()
            .is_none_or(|d| d == old.description.as_deref().unwrap_or(""))
}

/// Build the user-visible outcome. `var` is the variable as it now
/// stands; its value comes from the request because the API withholds
/// sensitive values from responses.
fn outcome(
    action: SetAction,
    workspace: &str,
    var: &Var,
    req: &SetRequest,
    previous: Option<&Var>,
) -> SetOutcome {
    // A variable that is sensitive now redacts its old value too: marking
    // it sensitive means the user treats the value as secret.
    let redact = var.sensitive;
    let shown = |v: Option<&str>| -> String {
        if redact {
            SENSITIVE.to_string()
        } else {
            v.unwrap_or_default().to_string()
        }
    };
    SetOutcome {
        action,
        workspace: workspace.to_string(),
        id: var.id.clone(),
        key: var.key.clone(),
        category: var.category,
        hcl: var.hcl,
        sensitive: var.sensitive,
        description: var.description.clone().filter(|d| !d.is_empty()),
        value: shown(Some(&req.value)),
        previous_value: previous.map(|p| {
            if p.sensitive {
                SENSITIVE.to_string()
            } else {
                shown(p.value.as_deref())
            }
        }),
    }
}

async fn response_var(resp: reqwest::Response) -> Result<Var> {
    let doc: Value = resp
        .json()
        .await
        .map_err(|e| Error::Other(format!("invalid JSON from the variables API: {e}")))?;
    doc.get("data")
        .and_then(parse_var)
        .ok_or_else(|| Error::Other("variables API response missing the variable".into()))
}

fn parse_var(v: &Value) -> Option<Var> {
    let attr = v.get("attributes")?;
    let str_attr = |k: &str| attr.get(k).and_then(Value::as_str).map(str::to_string);
    let bool_attr = |k: &str| attr.get(k).and_then(Value::as_bool).unwrap_or(false);
    Some(Var {
        id: v.get("id")?.as_str()?.to_string(),
        key: str_attr("key")?,
        value: str_attr("value"),
        category: Category::from_api(attr.get("category")?.as_str()?)?,
        hcl: bool_attr("hcl"),
        sensitive: bool_attr("sensitive"),
        description: str_attr("description"),
    })
}

/// R10.5: a 403 names the missing permission instead of a generic error.
fn map_forbidden<T>(result: Result<T>, verb: &str) -> Result<T> {
    match result {
        Err(Error::Api { status: 403, .. }) => Err(Error::Auth(format!(
            "the token lacks permission to {verb} variables on the workspace \
             (needs \"read and write variables\")"
        ))),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(value: Option<&str>, sensitive: bool) -> Var {
        Var {
            id: "var-1".into(),
            key: "region".into(),
            value: value.map(str::to_string),
            category: Category::Terraform,
            hcl: false,
            sensitive,
            description: None,
        }
    }

    fn req(value: &str) -> SetRequest {
        SetRequest {
            key: "region".into(),
            value: value.into(),
            category: Category::Terraform,
            hcl: None,
            sensitive: false,
            description: None,
        }
    }

    #[test]
    fn same_value_without_flags_is_a_noop() {
        assert!(is_noop(&var(Some("us-east-1"), false), &req("us-east-1")));
    }

    #[test]
    fn changed_value_or_attribute_is_not_a_noop() {
        let old = var(Some("us-east-1"), false);
        assert!(!is_noop(&old, &req("us-west-2")));
        let mut r = req("us-east-1");
        r.hcl = Some(true);
        assert!(!is_noop(&old, &r));
        let mut r = req("us-east-1");
        r.description = Some("primary".into());
        assert!(!is_noop(&old, &r));
        let mut r = req("us-east-1");
        r.sensitive = true;
        assert!(!is_noop(&old, &r));
    }

    #[test]
    fn sensitive_variables_always_update() {
        assert!(!is_noop(&var(None, true), &req("anything")));
    }

    #[test]
    fn outcome_redacts_new_and_previous_values_when_sensitive() {
        let old = var(Some("plain-old"), false);
        let now = var(None, true);
        let mut r = req("secret-new");
        r.sensitive = true;
        let o = outcome(SetAction::Updated, "ws", &now, &r, Some(&old));
        assert_eq!(o.value, SENSITIVE);
        assert_eq!(o.previous_value.as_deref(), Some(SENSITIVE));
        let shown = serde_json::to_string(&o).unwrap();
        assert!(!shown.contains("secret-new"), "{shown}");
        assert!(!shown.contains("plain-old"), "{shown}");
    }
}
