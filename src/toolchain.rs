//! Only explicit user actions can launch a tool management command.
use crate::{
    is_config_path, mise, model::MiseTool, normalize_path, path_is_within, profile, same_path,
};
use openidea_plugin::{Error, Project, host};
use serde_json::Value;

fn valid(value: &str, tool: bool) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && !value.contains("..")
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric() || b"._+-".contains(&b) || (tool && b":/".contains(&b))
        })
}

pub fn missing(tool: &MiseTool) -> bool {
    !tool.installed
        && !tool.source.is_empty()
        && tool.version != "system"
        && tool.requested_version != "system"
}

fn plan(root: &str, tools: &[MiseTool], request: &Value) -> Result<Vec<String>, Error> {
    let action = request["action"].as_str().unwrap_or_default();
    let name = request["tool"].as_str().unwrap_or_default();
    let version = request["version"].as_str().unwrap_or_default();
    let invalid = || {
        Error::Invalid(
            "Select a configured tool and a plain version such as 22.1.0 or latest.".into(),
        )
    };
    let project_tool = |t: &&MiseTool| {
        path_is_within(&t.source, root) && profile::directory(root, &t.source).is_ok()
    };
    if action == "missing" {
        let mut names = tools
            .iter()
            .filter(project_tool)
            .filter(|t| missing(t))
            .map(|t| t.name.clone())
            .collect::<Vec<_>>();
        names.sort();
        names.dedup();
        if names.is_empty() || names.len() > 128 || names.iter().any(|n| !valid(n, true)) {
            return Err(invalid());
        }
        names.insert(0, "install".into());
        return Ok(names);
    }
    if !valid(name, true) || !tools.iter().any(|t| t.name == name) {
        return Err(invalid());
    }
    let selected = tools.iter().filter(project_tool).find(|t| t.name == name);
    Ok(match action {
        "outdated" => vec!["outdated".into(), name.into()],
        "versions" => vec!["ls-remote".into(), name.into()],
        "upgrade" if selected.is_some() => vec!["upgrade".into(), "--no-prune".into(), name.into()],
        "install" if valid(version, false) => vec!["install".into(), format!("{name}@{version}")],
        "use" if valid(version, false) => {
            // Write to the exact effective project manifest, never a parent or global config.
            let source = request["source"].as_str().ok_or_else(invalid)?;
            let path = profile::directory(root, source)?;
            if !is_config_path(&path)
                || !tools
                    .iter()
                    .filter(project_tool)
                    .any(|t| t.name == name && same_path(&t.source, &path))
            {
                return Err(invalid());
            }
            vec![
                "use".into(),
                "--path".into(),
                normalize_path(&path),
                format!("{name}@{version}"),
            ]
        }
        _ => return Err(invalid()),
    })
}

pub fn execute(
    project: &Project,
    root: &str,
    context: &str,
    request: &Value,
) -> Result<bool, Error> {
    if request["context"] != context
        || request["profile"] != profile::selected(root)
        || request["project"] != root
    {
        return Err(Error::Invalid(
            "Mise context changed. Refresh before managing tools.".into(),
        ));
    }
    let tools = mise::tools(project, context).map_err(Error::Failed)?;
    let args = plan(root, &tools, request)?;
    if request["action"] == "use" {
        // The host checks the resolved file against project read boundaries.
        project.read_file(&args[2])?;
    }
    let title = format!("Mise: {}", args[0]);
    let mut command = profile::prefix(&profile::selected(root));
    command.extend(["-C".into(), context.into()]);
    command.extend(args);
    if matches!(
        request["action"].as_str(),
        Some("missing" | "install" | "use" | "upgrade")
    ) {
        let description = if request["action"] == "use" {
            "Install if needed and change the indicated project file. Existing version requests may be replaced."
        } else {
            "Mise may download tools, run installation hooks and update lockfiles."
        };
        let preview = command
            .iter()
            .map(|s| format!("{s:?}"))
            .collect::<Vec<_>>()
            .join(" ");
        if !host::confirm(&title, &format!("{description}\n\nmise {preview}"))? {
            return Ok(false);
        }
    }
    mise::terminal(&title, &command)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::{ProcessOutput, mock::MockHost};
    use serde_json::json;

    #[test]
    fn missing_is_project_scoped_and_deduplicated() {
        let tool = |name: &str, source: &str, version: &str| MiseTool {
            name: name.into(),
            source: source.into(),
            version: version.into(),
            ..Default::default()
        };
        let tools = [
            tool("node", "/p/mise.toml", "22"),
            tool("node", "/p/mise.toml", "23"),
            tool("rust", "/p/../mise.toml", "1"),
            tool("java", "/p2/mise.toml", "21"),
            tool("go", "/p/mise.toml", "system"),
        ];
        assert_eq!(
            plan("/p", &tools, &json!({"action":"missing"})).unwrap(),
            ["install", "node"]
        );
        assert_eq!(
            plan("/p", &tools, &json!({"action":"upgrade","tool":"node"})).unwrap(),
            ["upgrade", "--no-prune", "node"]
        );
        for request in [
            json!({"action":"upgrade","tool":"java"}),
            json!({"action":"use","tool":"node","version":"22","source":"/p/api/mise.toml"}),
            json!({"action":"use","tool":"rust","version":"1","source":"/p/../mise.toml"}),
            json!({"action":"install","tool":"node","version":"22 --force"}),
            json!({"action":"install","tool":"node","version":"../../bin"}),
            json!({"action":"install","tool":"--help","version":"22"}),
        ] {
            assert!(plan("/p", &tools, &request).is_err());
        }
    }

    #[test]
    fn switching_requires_current_context_project_file_and_confirmation() {
        let h = MockHost::install().with_capabilities(&["process:mise", "storage", "project.read"]);
        h.set_project_root(Some("/p"));
        profile::set("/p", "test").unwrap();
        h.on_process("mise", |args, _| {
            assert_eq!(args, ["-E", "test", "-C", "/p/web", "ls", "--json"]);
            Ok(ProcessOutput {
                status: Some(0),
                stdout: r#"{"node":[{"version":"22","source":{"path":"/p/web/mise.toml"}}]}"#
                    .into(),
                stderr: String::new(),
            })
        });
        let project = host::project_of("/p").unwrap();
        let request = json!({"project":"/p","context":"/p/web","profile":"test","action":"use","tool":"node","source":"/p/web/mise.toml","version":"24"});
        let run = |dir| execute(&project, "/p", dir, &request);
        assert!(run("/p").is_err());
        assert!(run("/p/web").is_err());
        h.add_file("web/mise.toml", "");
        assert!(!run("/p/web").unwrap());
        assert!(h.terminals().is_empty());
        h.answer_next_prompt(Some(&["ok"]));
        assert!(run("/p/web").unwrap());
        assert_eq!(
            h.terminals()[0].args,
            [
                "-E",
                "test",
                "-C",
                "/p/web",
                "use",
                "--path",
                "/p/web/mise.toml",
                "node@24"
            ]
        );
    }
}
