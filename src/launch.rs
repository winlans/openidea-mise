//! OpenIDEA calls this only for a toolbar launch, before it starts the process.
//! Patches are transient. Keep the configured program, environment and task intact.
use crate::{OpenideaMise, command_basename, mise, model::MiseTask, same_path, validate_task_name};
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
    if request["mode"] != "debug" || request["command"] != "mise" {
        return Ok(None);
    }
    let Some(args) = request["args"].as_array() else {
        return Ok(None);
    };
    let [run, Value::String(name), extra @ ..] = args.as_slice() else {
        return Ok(None);
    };
    if run != "run" || name.starts_with('-') || extra.iter().any(|arg| arg == ":::") {
        return Ok(None);
    }
    validate_task_name(name)?;
    // Explicit overrides and existing attach configurations own their debugger.
    if request["params"]["debugAttach"].is_string()
        || request["debugAdapter"]
            .as_str()
            .is_some_and(|adapter| !adapter.is_empty() && adapter != "java-debug")
    {
        return Ok(None);
    }
    let (project, root) = OpenideaMise::root(ctx)?;
    if request["cwd"]
        .as_str()
        .is_some_and(|cwd| !cwd.is_empty() && !same_path(cwd, &root))
    {
        return Ok(None);
    }
    if crate::debug_task_rules()
        .iter()
        .rev()
        .find(|r| r.task == *name)
        .is_some_and(|rule| rule.debugger != "auto")
    {
        return Ok(None);
    }
    // The persistent cache deliberately omits scripts. Check the current task,
    // including after edits, rather than guessing from a task name.
    let tasks = mise::tasks(&project, &root).map_err(Error::Failed)?;
    let Some(task) = tasks.iter().find(|task| task.name == *name) else {
        return Ok(None);
    };
    let mut patch = debug_patch(task, args);
    if request["debugAdapter"] == "java-debug" {
        // The IDE would otherwise add JAVA_TOOL_OPTIONS to a saved plugin
        // configuration, which its plugin process validator rejects.
        let Some(patch) = patch.as_mut() else {
            return Err(Error::Invalid("Cannot safely prepare this Java task. Use a simple java command or an explicit JDWP task with the Java child debugger.".into()));
        };
        patch["debugAdapter"] = Value::Null;
    }
    if patch.as_ref().is_some_and(|p| p["args"][1] == "--shell") && !root.starts_with('/') {
        return Err(Error::Invalid(
            "Automatic Java task debugging requires Bash on a Unix host.".into(),
        ));
    }
    Ok(patch.map(|patch| patch.to_string()))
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
            {"name":"custom","usage":"arg <name>","run":["mvn spring-boot:run"]}
        ]"#,
        )
        .unwrap()
        {
            assert!(debug_patch(&task, &[json!("run"), json!(task.name)]).is_none());
        }
    }
}
