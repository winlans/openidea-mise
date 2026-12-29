use crate::model::{
    EnvironmentValue, MiseConfigFile, MiseTask, MiseTool, parse_config_files, parse_environment,
    parse_tasks, parse_tools,
};
use crate::profile;
use openidea_plugin::{Error, Project, host};
use serde_json::{Value, json};

const PROGRAM: &str = "mise";

pub fn tasks(project: &Project, context: &str) -> Result<Vec<MiseTask>, String> {
    run(project, context, &["tasks", "ls", "--json"]).and_then(|text| parse_tasks(&text))
}

pub fn tools(project: &Project, context: &str) -> Result<Vec<MiseTool>, String> {
    run(project, context, &["ls", "--json"]).and_then(|text| parse_tools(&text))
}

pub fn environment(project: &Project, context: &str) -> Result<Vec<EnvironmentValue>, String> {
    run(project, context, &["env", "--json"]).and_then(|text| parse_environment(&text))
}

pub fn config_files(
    project: &Project,
    context: &str,
    project_root: &str,
) -> Result<Vec<MiseConfigFile>, String> {
    run(project, context, &["config", "ls", "--json"])
        .and_then(|text| parse_config_files(&text, project_root))
}

pub fn trust(project: &Project, context: &str) -> Result<(), String> {
    run(project, context, &["--yes", "trust"]).map(|_| ())
}

pub fn requires_trust(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("not trusted") || error.contains("untrusted-config")
}

fn run(project: &Project, context: &str, args: &[&str]) -> Result<String, String> {
    let root = project.root().map_err(friendly_error)?;
    query(project, context, &profile::selected(&root), args)
}

pub fn query(project: &Project, context: &str, env: &str, args: &[&str]) -> Result<String, String> {
    let root = project.root().map_err(friendly_error)?;
    let mut command_args = profile::prefix(env);
    if normalize_path(context) != normalize_path(&root) {
        command_args.push("-C".into());
        command_args.push(context.into());
    }
    command_args.extend(args.iter().map(|arg| (*arg).to_owned()));
    let output = project
        .run_process(PROGRAM, &command_args, None)
        .map_err(friendly_error)?;
    if output.status == Some(0) {
        return Ok(output.stdout);
    }
    let detail = if output.stderr.trim().is_empty() {
        output.stdout.trim()
    } else {
        output.stderr.trim()
    };
    let detail = truncate(detail, 800);
    Err(match output.status {
        Some(status) if detail.is_empty() => format!("mise exited with status {status}"),
        Some(status) => format!("mise exited with status {status}: {detail}"),
        None if detail.is_empty() => "mise was terminated".to_owned(),
        None => format!("mise was terminated: {detail}"),
    })
}

pub fn terminal(title: &str, args: &[String]) -> Result<(), Error> {
    host::open_terminal(title, PROGRAM, args)
}

// doctor exits with 1 when it finds problems. Never forward raw JSON, stderr,
// environment, settings, paths or free-form diagnostic text to the web view.
pub fn doctor(project: &Project, context: &str) -> Result<Value, Error> {
    let root = project.root()?;
    let mut args = profile::prefix(&profile::selected(&root));
    args.extend([
        "-C".into(),
        context.into(),
        "doctor".into(),
        "--json".into(),
    ]);
    let out = project.run_process(PROGRAM, &args, None)?;
    doctor_summary(&out)
}

fn doctor_summary(out: &openidea_plugin::ProcessOutput) -> Result<Value, Error> {
    let bad = || {
        Error::Invalid(
            "Could not read mise doctor --json. Check your Mise version and project trust.".into(),
        )
    };
    if !matches!(out.status, Some(0 | 1)) || out.stdout.len() > 2 * 1024 * 1024 {
        return Err(bad());
    }
    let report: Value = serde_json::from_str(&out.stdout).map_err(|_| bad())?;
    if !report["version"].is_string() {
        return Err(bad());
    }
    let count = |key: &str| match report.get(key) {
        None => Ok(0),
        Some(v) => v.as_array().map(Vec::len).ok_or_else(bad),
    };
    let version = report["version"]
        .as_str()
        .and_then(|s| s.split_whitespace().next())
        .filter(|s| s.len() <= 48 && s.bytes().all(|b| b.is_ascii_digit() || b".-".contains(&b)))
        .unwrap_or("unknown");
    Ok(
        json!({"version":version,"errors":count("errors")?.max(usize::from(out.status==Some(1))),"warnings":count("warnings")?,
        "shims":report["shims_on_path"].as_bool(),"activated":report["activated"].as_bool()}),
    )
}

fn normalize_path(path: &str) -> String {
    let normalized = path.replace('\\', "/").trim_end_matches('/').to_owned();
    if normalized.as_bytes().get(1) == Some(&b':') || normalized.starts_with("//") {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    }
}

fn friendly_error(error: Error) -> String {
    match error {
        Error::Denied(_) => "permission to run mise is not granted".to_owned(),
        Error::NotFound(_) => "mise was not found on PATH".to_owned(),
        Error::Cancelled => "mise was cancelled".to_owned(),
        other => other.to_string(),
    }
}

fn truncate(value: &str, max: usize) -> String {
    if value.len() <= max {
        return value.to_owned();
    }
    let mut end = max;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &value[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctor_limits_and_redacts_output() {
        let parse = |status, stdout: String| {
            doctor_summary(&openidea_plugin::ProcessOutput {
                status: Some(status),
                stdout,
                stderr: "secret".into(),
            })
        };
        let clean = parse(
            0,
            json!({"version":"2026.12.20 secret","env_vars":{"TOKEN":"secret"}}).to_string(),
        )
        .unwrap();
        assert_eq!(clean["errors"], 0);
        assert_eq!(clean["warnings"], 0);
        assert!(!clean.to_string().contains("secret"));
        let problem = parse(
            1,
            json!({"version":"1","warnings":["secret"],"errors":["secret","secret"]}).to_string(),
        )
        .unwrap();
        assert_eq!(problem["errors"], 2);
        assert_eq!(problem["warnings"], 1);
        assert!(!problem.to_string().contains("secret"));
        assert!(parse(0, "{".into()).is_err());
        assert!(parse(0, json!({"version":"1","warnings":"secret"}).to_string()).is_err());
        assert!(
            parse(
                0,
                json!({"version":"1","large":"a".repeat(2*1024*1024)}).to_string()
            )
            .is_err()
        );
    }

    #[test]
    fn recognizes_mise_trust_errors() {
        assert!(requires_trust(
            "mise ERROR Config files in /project/mise.toml are not trusted."
        ));
        assert!(requires_trust("untrusted-config: /project/.mise.toml"));
        assert!(!requires_trust("mise was not found on PATH"));
    }
}
