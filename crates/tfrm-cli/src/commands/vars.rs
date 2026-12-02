//! `tfrm vars set` (R10.1–R10.6).

use std::io::{IsTerminal, Read};

use serde_json::Value;
use tfrm_core::vars::{self, Category, SetAction, SetRequest};
use tfrm_core::{workspaces, Error, Result};

use crate::app::App;

pub struct SetArgs {
    pub key: String,
    pub value: Option<String>,
    pub env: bool,
    pub hcl: Option<bool>,
    pub sensitive: bool,
    pub description: Option<String>,
    pub stdin: bool,
}

pub async fn set(app: &App, args: SetArgs) -> Result<()> {
    let client = app.client()?;
    let (workspace, _) = app.ctx.resolve_workspace(app.global.workspace.as_deref())?;
    let org = app.org()?;
    let ws = workspaces::get_by_name(&client, &org, &workspace).await?;
    let ws_id = ws
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Other(format!("workspace {workspace}: response missing id")))?;

    let category = if args.env {
        Category::Env
    } else {
        Category::Terraform
    };
    let existing_vars = vars::list(&client, ws_id).await?;
    let existing = vars::find(&existing_vars, &args.key, category);

    // Hide the prompt when the variable is or will become sensitive.
    let hidden = args.sensitive || existing.is_some_and(|v| v.sensitive);
    let value = match (args.value, args.stdin) {
        (Some(v), _) => v,
        (None, true) => read_stdin()?,
        (None, false) => prompt(&args.key, category, &workspace, hidden)?,
    };

    let req = SetRequest {
        key: args.key,
        value,
        category,
        hcl: args.hcl,
        sensitive: args.sensitive,
        description: args.description,
    };
    let outcome = vars::set(&client, &workspace, ws_id, &req, existing).await?;

    if app.json_output() {
        println!(
            "{}",
            serde_json::to_string_pretty(&outcome)
                .map_err(|e| Error::Other(format!("cannot serialize result: {e}")))?
        );
        return Ok(());
    }

    let what = format!(
        "{} {} in {}",
        outcome.category.label(),
        outcome.key,
        outcome.workspace
    );
    match (outcome.action, &outcome.previous_value) {
        (SetAction::Created, _) => println!("created {what}: {}", outcome.value),
        (SetAction::Unchanged, _) => {
            println!("{what} is already {}; nothing to update", outcome.value)
        }
        (SetAction::Updated, Some(prev)) if !outcome.sensitive => {
            println!("updated {what}: {prev} → {}", outcome.value)
        }
        (SetAction::Updated, _) => println!("updated {what}: {}", outcome.value),
    }
    Ok(())
}

/// Read the whole of stdin, stripping one trailing newline so
/// `echo value | tfrm vars set KEY --stdin` stores `value`.
fn read_stdin() -> Result<String> {
    let mut buf = String::new();
    std::io::stdin()
        .read_to_string(&mut buf)
        .map_err(|e| Error::Other(format!("cannot read value from stdin: {e}")))?;
    Ok(strip_trailing_newline(buf))
}

fn strip_trailing_newline(mut s: String) -> String {
    if s.ends_with('\n') {
        s.pop();
        if s.ends_with('\r') {
            s.pop();
        }
    }
    s
}

fn prompt(key: &str, category: Category, workspace: &str, hidden: bool) -> Result<String> {
    if !std::io::stdin().is_terminal() {
        return Err(Error::Usage(
            "missing VALUE: pass it as an argument, use --stdin, or run interactively".into(),
        ));
    }
    let text = format!("Value for {} {key} in {workspace}: ", category.label());
    if hidden {
        return rpassword::prompt_password(text)
            .map_err(|e| Error::Other(format!("cannot read value: {e}")));
    }
    eprint!("{text}");
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| Error::Other(format!("cannot read value: {e}")))?;
    Ok(strip_trailing_newline(line))
}

#[cfg(test)]
mod tests {
    use super::strip_trailing_newline;

    #[test]
    fn strips_exactly_one_trailing_newline() {
        assert_eq!(strip_trailing_newline("v\n".into()), "v");
        assert_eq!(strip_trailing_newline("v\r\n".into()), "v");
        assert_eq!(strip_trailing_newline("v\n\n".into()), "v\n");
        assert_eq!(strip_trailing_newline("v".into()), "v");
    }
}
