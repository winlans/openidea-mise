//! OpenIDEA calls this only for a toolbar launch, before it starts the process.
//! Patches are transient. Keep the configured program, environment and task intact.
use crate::{
    OpenideaMise, command_basename, mise, model::MiseTask, profile, same_path, validate_task_name,
};
use openidea_plugin::{Error, Invocation};
use serde_json::{Value, json};

const SPRING_AGENT: &str = "-Dspring-boot.run.jvmArguments=-agentlib:jdwp=transport=dt_socket,server=y,suspend=y,address=127.0.0.1:0";

// Mise passes each inline command as a separate argument to this fixed
// interpreter. Keep the Java function local to that shell, so neither Maven
// nor child processes inherit a debug agent. No task text is interpolated.
const JAVA_SHELL: &str = r#"bash -ec 'case "$1" in "java "*) java() { command java -agentlib:jdwp=transport=dt_socket,server=y,suspend=y,address=127.0.0.1:0 "$@"; }; script=$1; shift; source /dev/fd/3 3<<<"$script";; *) exec sh -ec "$@";; esac' mise-debug"#;

pub fn prepare(ctx: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
    let request: Value = serde_json::from_str(arg.unwrap_or_default())
        .map_err(|_| Error::Invalid("Missing Mise launch configuration".into()))?;
    if request["command"] != "mise" {
        return Ok(None);
    }
    let Some(args) = request["args"].as_array() else {
        return Ok(None);
    };
    let [run, Value::String(name), extra @ ..] = args.as_slice() else {
        return Ok(None);
    };
    if run != "run" || name.starts_with('-') {
        return Ok(None);
    }
    validate_task_name(name)?;
    let (project, root) = OpenideaMise::root(ctx)?;
    let params = &request["params"];
    let env = params["miseProfile"]
        .as_str()
        .map(|name| {
            if name == "@none" {
                String::new()
            } else {
                name.to_owned()
            }
        })
        .unwrap_or_else(|| profile::selected(&root));
    profile::validate(&env)?;
    let options: Vec<String> = match params["miseOptions"].as_str() {
        None => vec![],
        Some(raw) => {
            serde_json::from_str(raw).map_err(|_| Error::Invalid("Invalid Mise options".into()))?
        }
    };
    validate_options(&options)?;
    if request["mode"] == "debug" && options.iter().any(|s| s == "--output=keep-order") {
        return Err(Error::Invalid(
            "Use streaming output for Debug so the IDE can read the JDWP port.".into(),
        ));
    }
    let cwd = request["cwd"].as_str().unwrap_or("");
    let dir = profile::directory(&root, cwd)?;
    let mut patch = json!({});
    if !cwd.is_empty() && !same_path(cwd, &dir) {
        patch["cwd"] = json!(dir)
    }
    let debugger = params["miseDebugger"].as_str().unwrap_or("auto");
    if request["mode"] == "debug" {
        if debugger == "disabled" {
            return Err(Error::Invalid(
                "Debug is disabled for this configuration".into(),
            ));
        }
        let automatic = debugger == "auto"
            && !params["debugAttach"].is_string()
            && request["debugAdapter"]
                .as_str()
                .is_none_or(|s| s.is_empty() || s == "java-debug")
            && !crate::debug_rule(&crate::debug_task_rules(), &root, &dir, name)
                .is_some_and(|r| r.debugger != "auto");
        if (automatic || debugger == "java") && !extra.iter().any(|a| a == ":::") {
            let text = mise::query(&project, &dir, &env, &["tasks", "ls", "--json"])
                .map_err(Error::Failed)?;
            let tasks = crate::model::parse_tasks(&text).map_err(Error::Failed)?;
            let prepared = tasks
                .iter()
                .find(|t| t.name == *name)
                .and_then(|t| debug_patch(t, args));
            if let Some(debug) = prepared {
                if debug["args"][1] == "--shell" && !root.starts_with('/') {
                    return Err(Error::Invalid(
                        "Automatic Java task debugging requires Bash on a Unix host.".into(),
                    ));
                }
                patch["args"] = debug["args"].clone();
                patch["javaDebug"] = debug["javaDebug"].clone();
                if request["debugAdapter"].is_string() {
                    patch["debugAdapter"] = Value::Null
                }
                if params["debugAttach"].is_string() {
                    patch["params"] = json!({"debugAttach":null})
                }
            } else if debugger == "java" || request["debugAdapter"] == "java-debug" {
                return Err(Error::Invalid("Cannot safely inject JDWP for this task. Check the working directory, environment and Java command.".into()));
            }
        }
    }
    if !env.is_empty() || !options.is_empty() {
        let mut launch = patch["args"].as_array().unwrap_or(args).clone();
        launch.splice(1..1, options.into_iter().map(Value::String));
        launch.splice(0..0, profile::prefix(&env).into_iter().map(Value::String));
        if launch.len() > 256 {
            return Err(Error::Invalid("Too many Mise arguments".into()));
        }
        patch["args"] = Value::Array(launch);
    }
    Ok((patch != json!({})).then(|| patch.to_string()))
}

// Keep options before the task. Do not allow another context, shell or task.
fn validate_options(options: &[String]) -> Result<(), Error> {
    for opt in options {
        if !matches!(
            opt.as_str(),
            "--force"
                | "--skip-deps"
                | "--skip-tools"
                | "--continue-on-error"
                | "--verbose"
                | "--quiet"
                | "--raw"
                | "--locked"
        ) && !opt
            .strip_prefix("--jobs=")
            .and_then(|v| v.parse::<u16>().ok())
            .is_some_and(|n| n > 0)
            && !matches!(
                opt.as_str(),
                "--output=prefix"
                    | "--output=interleave"
                    | "--output=keep-order"
                    | "--output=quiet"
            )
        {
            return Err(Error::Invalid(
                "Unsupported Mise run option. Use the options shown in the editor.".into(),
            ));
        }
    }
    Ok(())
}

fn debug_patch(task: &MiseTask, args: &[Value]) -> Option<Value> {
    let (command, before) = task.run.split_last()?;
    if !before.is_empty() {
        let [build] = before else { return None };
        let mut tokens = build.split_ascii_whitespace();
        if !command.starts_with("java ")
            || !matches!(tokens.next(), Some("mvn" | "mvnw" | "./mvnw"))
            || !tokens.any(|word| matches!(word, "package" | "install" | "compile"))
            || build.contains(['\n', '\r', ';', '|', '&', '`', '>', '<', '#'])
            || build.contains("$(")
            || build.contains("jdwp")
        {
            return None;
        }
    }
    if !task.file.is_empty()
        || task.custom_launch
        || (task.has_usage && !command.starts_with("java "))
        || command.contains('#')
        || command.contains(['\n', '\r', ';', '|', '&', '`', '>', '<'])
        || command.contains("$(")
        || command.contains("{{")
        || command.contains("jdwp")
        || command.contains("--debug-jvm")
        || command.contains("spring-boot.run.jvmArguments")
        || args.iter().skip(2).filter_map(Value::as_str).any(|a| {
            a.contains("jdwp") || a.contains("spring-boot.run.jvmArguments") || a == "--debug-jvm"
        })
    {
        return None;
    }
    let mut words = command.split_ascii_whitespace();
    let program = command_basename(words.next()?);
    let rest: Vec<_> = words.collect();
    let option = match program.as_str() {
        "java"
            if command.starts_with("java ")
                && !rest.is_empty()
                && task.depends.is_empty()
                && task.depends_post.is_empty()
                && task.wait_for.is_empty()
                && !rest.iter().any(|w| {
                    matches!(*w, "-version" | "--version" | "-help" | "--help" | "-h")
                }) =>
        {
            let mut launch = args.to_vec();
            launch.splice(1..1, [json!("--shell"), json!(JAVA_SHELL)]);
            return Some(json!({"args":launch,"javaDebug":{"host":"127.0.0.1"}}));
        }
        "mvn" | "mvnw" | "mvn.cmd" | "mvnw.cmd" if rest.contains(&"spring-boot:run") => {
            SPRING_AGENT
        }
        "gradle" | "gradlew" | "gradle.bat" | "gradlew.bat"
            if rest
                .last()
                .is_some_and(|w| matches!(w.rsplit(':').next(), Some("bootRun" | "run"))) =>
        {
            "--debug-jvm"
        }
        _ => return None,
    };
    // Mise forwards trailing argv to the selected task. Target the forked app
    // only, never suspend the Maven launcher or the Gradle daemon.
    if args.iter().skip(2).any(|arg| arg == "--") {
        return None;
    }
    let mut args = args.to_vec();
    args.push(json!(option));
    Some(json!({"args":args,"javaDebug":{"host":"127.0.0.1"}}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_tasks;
    use openidea_plugin::{Plugin, ProcessOutput, mock::MockHost};

    fn patch(command: &str) -> Option<Value> {
        let task = MiseTask {
            run: vec![command.into()],
            ..Default::default()
        };
        debug_patch(&task, &[json!("run"), json!("dev")])
    }

    #[test]
    fn prepare_is_debug_only_and_preserves_the_task() {
        let host = MockHost::install().with_capabilities(&["project.read", "process:mise"]);
        host.set_project_root(Some("/project"));
        host.on_process("mise", |args, _| {
            assert_eq!(args, ["tasks", "ls", "--json"]);
            Ok(ProcessOutput {
                status: Some(0),
                stdout: r#"[{"name":"dev","run":["java -jar app.jar"]}]"#.into(),
                stderr: String::new(),
            })
        });
        let mut plugin = OpenideaMise::default();
        let mut run = |mode: &str| {
            let request = json!({"mode":mode,"command":"mise","cwd":"/project","args":["run","dev"],"env":{"TOKEN":"private"}});
            plugin
                .run_command(
                    "prepare-task",
                    &host.invocation(),
                    Some(&request.to_string()),
                )
                .unwrap()
        };
        assert_eq!(run("run"), None);
        assert_eq!(
            run("debug"),
            Some(
                json!({"args":["run","--shell",JAVA_SHELL,"dev"],"javaDebug":{"host":"127.0.0.1"}})
                    .to_string()
            )
        );
        assert_eq!(run("run"), None);
        host.set_setting(
            "debugTaskRules",
            r#"[{"task":"dev","debugger":"disabled"}]"#,
        );
        assert_eq!(run("debug"), None);
    }

    #[test]
    fn saved_java_adapter_on_maven_then_jar_never_uses_loader_environment() {
        let host = MockHost::install().with_capabilities(&["project.read", "process:mise"]);
        host.set_project_root(Some("/project"));
        host.on_process("mise",|_,_| Ok(ProcessOutput{status:Some(0),stdout:r#"[{"name":"dev","run":["mvn -pl $MODULE -am package -DskipTests","java -Dprofile=$PROFILE -jar server.jar"]}]"#.into(),stderr:String::new()}));
        let mut request = json!({"mode":"debug","command":"mise","args":["run","dev","arg with spaces"],"cwd":"/project","debugAdapter":"java-debug"});
        let patch: Value = serde_json::from_str(
            &prepare(&host.invocation(), Some(&request.to_string()))
                .unwrap()
                .expect("saved java-debug would cause JAVA_TOOL_OPTIONS to be rejected"),
        )
        .unwrap();
        assert_eq!(patch.get("debugAdapter"), Some(&Value::Null));
        assert!(patch.get("env").is_none());
        assert_eq!(patch["javaDebug"]["host"], "127.0.0.1");
        assert_eq!(patch["args"][1], "--shell");
        assert_eq!(patch["args"][3], "dev");
        assert_eq!(patch["args"][4], "arg with spaces");
        request["mode"] = json!("run");
        assert!(
            prepare(&host.invocation(), Some(&request.to_string()))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn wrappers_pass_the_agent_only_to_the_application() {
        for command in ["mvn spring-boot:run", "./mvnw -q spring-boot:run"] {
            assert_eq!(
                patch(command),
                Some(json!({"args":["run","dev",SPRING_AGENT],"javaDebug":{"host":"127.0.0.1"}}))
            );
        }
        for command in [
            "./gradlew bootRun",
            "gradle :app:run",
            "gradlew.bat --offline run",
        ] {
            assert_eq!(
                patch(command),
                Some(json!({"args":["run","dev","--debug-jvm"],"javaDebug":{"host":"127.0.0.1"}}))
            );
        }
        let task = MiseTask {
            run: vec!["mvn spring-boot:run".into()],
            ..Default::default()
        };
        let prepared = debug_patch(&task, &[json!("run"), json!("dev"), json!("-Ptest")]).unwrap();
        assert_eq!(
            prepared["args"],
            json!(["run", "dev", "-Ptest", SPRING_AGENT])
        );
        assert!(debug_patch(&task, prepared["args"].as_array().unwrap()).is_none());
    }

    #[test]
    fn gradle_boot_run_with_heap_options_prepares_debugger() {
        let host = MockHost::install().with_capabilities(&["project.read", "process:mise"]);
        host.set_project_root(Some("/project"));
        host.on_process("mise", |args, _| {
            assert_eq!(args, ["tasks", "ls", "--json"]);
            Ok(ProcessOutput {
                status: Some(0),
                stdout: json!([{"name":"dev","run":["./gradlew --console=plain bootRun"],
                    "env":["JAVA_TOOL_OPTIONS=-Xms128m -Xmx512m"]}])
                .to_string(),
                stderr: String::new(),
            })
        });
        let request =
            json!({"mode":"debug","command":"mise","args":["run","dev"],"cwd":"/project"});
        let patch = prepare(&host.invocation(), Some(&request.to_string()))
            .unwrap()
            .expect("Gradle bootRun needs a JDWP launch patch");
        let value: Value = serde_json::from_str(&patch).unwrap();
        assert_eq!(value["args"], json!(["run", "dev", "--debug-jvm"]));
        assert_eq!(value["javaDebug"]["host"], "127.0.0.1");
        assert!(value.get("env").is_none());
    }

    #[test]
    fn leaves_manual_agents_and_ambiguous_tasks_alone() {
        for command in [
            "java -version",
            "java -agentlib:jdwp=server=y Demo",
            "java Demo && java Another",
            "mvn package",
            "gradle build",
            "npm run dev",
            "mvn spring-boot:run -Dspring-boot.run.jvmArguments=-Xmx1g",
            "gradle run --debug-jvm",
        ] {
            assert_eq!(patch(command), None, "{command}");
        }
        for task in parse_tasks(
            r#"[
            {"name":"build","depends":["compile"],"run":["java Demo"]},
            {"name":"two","run":["javac Demo.java","java Demo"]},
            {"name":"env","env":["JAVA_TOOL_OPTIONS=-Dtest=1"],"run":["java Demo"]},
            {"name":"agent","env":["JAVA_TOOL_OPTIONS=-Xmx512m -agentlib:jdwp=server=y"],"run":["./gradlew bootRun"]},
            {"name":"dynamic","env":["JAVA_TOOL_OPTIONS=-Xmx512m $OPTIONS"],"run":["./gradlew bootRun"]},
            {"name":"custom","usage":"arg <name>","run":["mvn spring-boot:run"]}
        ]"#,
        )
        .unwrap()
        {
            assert!(debug_patch(&task, &[json!("run"), json!(task.name)]).is_none());
        }
    }
    #[test]
    fn both_modes_share_options_argv_profile_and_cwd() {
        let host =
            MockHost::install().with_capabilities(&["storage", "project.read", "process:mise"]);
        host.set_project_root(Some("/p"));
        profile::set("/p", "dev").unwrap();
        host.on_process("mise", |args, _| {
            assert_eq!(
                args,
                ["-E", "test", "-C", "/p/api", "tasks", "ls", "--json"]
            );
            Ok(ProcessOutput {
                status: Some(0),
                stdout:
                    r#"[{"name":"serve","usage":"arg <name>","run":["java Demo $usage_name"]}]"#
                        .into(),
                stderr: String::new(),
            })
        });
        let mut req = json!({"mode":"run","command":"mise","args":["run","serve","one two"],"cwd":"api","params":{"miseOptions":"[\"--force\",\"--skip-deps\"]"}});
        let resolve = |req: &Value| -> Value {
            serde_json::from_str(
                &prepare(&host.invocation(), Some(&req.to_string()))
                    .unwrap()
                    .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(
            resolve(&req)["args"],
            json!([
                "-E",
                "dev",
                "run",
                "--force",
                "--skip-deps",
                "serve",
                "one two"
            ])
        );
        req["params"]["miseProfile"] = json!("@none");
        assert_eq!(resolve(&req)["args"][0], "run");
        req["params"]["miseProfile"] = json!("test");
        req["mode"] = json!("debug");
        let debug = resolve(&req);
        assert_eq!(
            debug["args"],
            json!([
                "-E",
                "test",
                "run",
                "--force",
                "--skip-deps",
                "--shell",
                JAVA_SHELL,
                "serve",
                "one two"
            ])
        );
        assert_eq!(debug["cwd"], "/p/api");
        assert_eq!(debug["javaDebug"]["host"], "127.0.0.1");
        req["params"]["miseDebugger"] = json!("disabled");
        assert!(prepare(&host.invocation(), Some(&req.to_string())).is_err());
        assert_eq!(profile::selected("/p"), "dev");
        for opt in ["--shell", "--cd=/tmp", "--env=prod", "another", "--jobs=0"] {
            assert!(validate_options(&[opt.into()]).is_err());
        }
    }
}
