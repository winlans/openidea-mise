//! Narrow, transient projection of Mise's usage spec for both web views.
use crate::{OpenideaMise, mise, model, profile, validate_task_name};
use openidea_plugin::{Error, Invocation, host};
use serde_json::{Value, json};

pub const VIEW: &str = "mise-launch";

pub fn arguments(value: &Value) -> Result<Vec<String>, Error> {
    if value.is_null() {
        return Ok(vec![]);
    }
    let bad = || Error::Invalid("Invalid task arguments. Run one task at a time.".into());
    let args = value.as_array().ok_or_else(bad)?;
    if args.len() > 254 {
        return Err(bad());
    }
    args.iter()
        .map(|v| {
            v.as_str()
                .filter(|s| s.len() <= 32768 && !s.contains('\0') && *s != ":::")
                .map(String::from)
                .ok_or_else(bad)
        })
        .collect()
}

fn fields(text: &str) -> Result<Vec<Value>, Error> {
    let invalid = || Error::Invalid("Unsupported task usage. Enter arguments manually.".into());
    if text.len() > 2 * 1024 * 1024 {
        return Err(invalid());
    }
    let info: Value = serde_json::from_str(text).map_err(|_| invalid())?;
    let cmd = &info["usage_spec"]["cmd"];
    let mut fields = vec![];
    for group in ["args", "flags"] {
        for item in cmd[group].as_array().ok_or_else(invalid)? {
            if fields.len() >= 64 {
                return Err(invalid());
            }
            let name = item["name"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 128)
                .ok_or_else(invalid)?;
            let flag = group == "flags";
            let boolean = flag && item["arg"].is_null();
            let arg = if flag { &item["arg"] } else { item };
            if item["hide"] == true
                || arg["var"] == true
                || item["var"] == true
                || model::is_sensitive_name(name)
                || model::is_sensitive_name(arg["name"].as_str().unwrap_or(""))
            {
                return Err(invalid());
            }
            let option = if !flag {
                String::new()
            } else if let Some(long) = item["long"][0].as_str() {
                format!("--{long}")
            } else if let Some(short) = item["short"][0].as_str() {
                format!("-{short}")
            } else {
                return Err(invalid());
            };
            let choices: Vec<_> = arg["choices"]["choices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .take(257)
                .collect();
            if choices.len() > 256 || choices.iter().any(|v| v.len() > 512) || option.len() > 132 {
                return Err(invalid());
            }
            let default = item["default"][0]
                .as_str()
                .or_else(|| arg["default"][0].as_str());
            if boolean && default == Some("true") {
                return Err(invalid());
            }
            fields.push(json!({"name":name,"option":option,"boolean":boolean,
                "help":item["help_first_line"].as_str().unwrap_or("").chars().take(240).collect::<String>(),
                "required":item["required"]==true && default.is_none(),
                "hasDefault":default.is_some(),"choices":choices}));
        }
    }
    if serde_json::to_vec(&fields).map_err(|_| invalid())?.len() > 128 * 1024 {
        return Err(invalid());
    }
    Ok(fields)
}

fn describe(
    ctx: &Invocation,
    view: &str,
    req: &Value,
    plugin: &OpenideaMise,
) -> Result<Value, Error> {
    let (project, root, active) = plugin.view_context(ctx)?;
    let default = profile::selected(&root);
    let (dir, env) = if view == VIEW {
        (
            profile::directory(&root, req["cwd"].as_str().unwrap_or(""))?,
            req["profile"].as_str().unwrap_or(&default),
        )
    } else {
        (active, default.as_str())
    };
    profile::validate(env)?;
    let mut reply = json!({"profile":env,"defaultProfile":default,"context":dir});
    if view == VIEW && req["catalog"] == true {
        // Preview only. Never copy resolved variables into saved IDE overrides.
        if let Ok(entries) = mise::query(&project, &dir, env, &["env", "--json"])
            .and_then(|text| model::parse_environment(&text))
        {
            reply["environment"] = Value::Array(
                entries
                    .into_iter()
                    .map(|entry| {
                        let value = if entry.sensitive {
                            "••••••••".into()
                        } else {
                            entry.value
                        };
                        json!({"name":entry.name,"value":value})
                    })
                    .collect(),
            );
        }
        reply["profiles"] = json!(profile::choices(&project, &dir));
        let text =
            mise::query(&project, &dir, env, &["tasks", "ls", "--json"]).map_err(Error::Failed)?;
        let tasks = model::parse_tasks(&text).map_err(Error::Invalid)?;
        reply["tasks"] = json!(
            tasks
                .into_iter()
                .filter(|t| !t.hidden && t.name.len() <= 256)
                .map(|t| t.name)
                .collect::<Vec<_>>()
        );
    }
    if let Some(name) = req["task"].as_str().filter(|s| !s.is_empty()) {
        validate_task_name(name)?;
        reply["task"] = json!(name);
        match mise::query(&project, &dir, env, &["tasks", "info", name, "--json"])
            .map_err(|_| {
                Error::Failed(
                    "Task information unavailable. Check the task, environment and trust settings."
                        .into(),
                )
            })
            .and_then(|text| fields(&text))
        {
            Ok(items) => reply["fields"] = json!(items),
            Err(e) => reply["warning"] = json!(e.to_string()),
        }
    }
    Ok(reply)
}

pub fn reply(
    ctx: &Invocation,
    view: &str,
    req: &Value,
    plugin: &OpenideaMise,
) -> Result<(), Error> {
    if req["op"] == "pickPath" {
        let picked = if req["directory"] == true {
            let (_, root) = OpenideaMise::root(ctx)?;
            host::pick_directory("Mise working directory", Some(&root))
        } else {
            host::pick_file("Select task argument", &Default::default())
        };
        let msg = match picked {
            Ok(path) => json!({"op":"pickedPath","path":path}),
            Err(e) => json!({"op":"pickedPath","error":e.to_string()}),
        };
        return host::post_view_message(
            view,
            &crate::with_routing(
                msg,
                crate::message_session_id(req),
                crate::message_request_id(req),
            )
            .to_string(),
        );
    }
    if req["op"] != "taskForm" {
        return Ok(());
    }
    let mut data =
        describe(ctx, view, req, plugin).unwrap_or_else(|e| json!({"error":e.to_string()}));
    data["op"] = json!("taskForm");
    let routed = crate::with_routing(
        data,
        crate::message_session_id(req),
        crate::message_request_id(req),
    );
    host::post_view_message(view, &routed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::{ProcessOutput, mock::MockHost};
    #[test]
    fn usage_projection_drops_scripts_environment_and_defaults() {
        let info = json!({"env":["FOO=private"],"run":["echo private"],"usage_spec":{"cmd":{
          "args":[{"name":"stage","required":true,"choices":{"choices":["dev","test"]}}],
          "flags":[{"name":"version","long":["version"],"arg":{"name":"v","required":true},"default":["private"]},
                   {"name":"dry-run","long":["dry-run"]}]}}});
        let parsed = fields(&info.to_string()).unwrap();
        assert_eq!(parsed[0]["required"], true);
        assert_eq!(parsed[0]["choices"], json!(["dev", "test"]));
        assert_eq!(parsed[1]["option"], "--version");
        assert_eq!(parsed[1]["required"], false);
        assert_eq!(parsed[1]["hasDefault"], true);
        assert_eq!(parsed[2]["boolean"], true);
        assert!(!json!(parsed).to_string().contains("private"));
    }
    #[test]
    fn malformed_and_ambiguous_inputs_fail_closed() {
        for invalid in [
            json!({}),
            json!({"usage_spec":{"cmd":{"args":[{"name":"token"}],"flags":[]}}}),
            json!({"usage_spec":{"cmd":{"args":vec![json!({"name":"arg"});65],"flags":[]}}}),
        ] {
            assert!(fields(&invalid.to_string()).is_err());
        }
        for args in [
            json!([":::"]),
            json!([3]),
            json!(["a\0b"]),
            json!(vec![""; 255]),
        ] {
            assert!(arguments(&args).is_err());
        }
    }
    #[test]
    fn editor_uses_its_directory_profile_and_frame_route() {
        let host =
            MockHost::install().with_capabilities(&["storage", "project.read", "process:mise"]);
        host.set_project_root(Some("/p"));
        profile::set("/p", "dev").unwrap();
        host.on_process("mise", |args, _| {
            assert_eq!(&args[..4], ["-E", "test", "-C", "/p/api"]);
            let stdout = if args[4] == "env" {
                r#"{"DEMO_PROFILE":"test","API_TOKEN":"private"}"#
            } else if args[5] == "ls" {
                r#"[{"name":"serve","run":["private"]}]"#
            } else {
                assert_eq!(&args[4..], ["tasks", "info", "serve", "--json"]);
                r#"{"usage_spec":{"cmd":{"args":[],"flags":[]}}}"#
            };
            Ok(ProcessOutput {
                status: Some(0),
                stdout: stdout.into(),
                stderr: String::new(),
            })
        });
        reply(&host.invocation(),VIEW,&json!({"op":"taskForm","task":"serve","catalog":true,"profile":"test","cwd":"api","sessionId":"frame","requestId":7}),&OpenideaMise::default()).unwrap();
        let (view, text) = &host.view_messages()[0];
        assert_eq!(view, VIEW);
        let message: Value = serde_json::from_str(text).unwrap();
        assert_eq!(message["defaultProfile"], "dev");
        assert_eq!(
            message["environment"],
            json!([{"name":"API_TOKEN","value":"••••••••"},{"name":"DEMO_PROFILE","value":"test"}])
        );
        assert_eq!(message["tasks"], json!(["serve"]));
        assert_eq!(message["sessionId"], "frame");
        assert_eq!(message["requestId"], 7);
        assert!(!text.contains("private"));
    }
}
