use crate::{mise, model::Snapshot, same_path};
use openidea_plugin::{Project, ProjectStructure, StructureModule};

pub fn sync(project: &Project, root: &str, fresh: Option<&Snapshot>) -> Result<(), String> {
    // A nested editor can select a different JDK. Only use fresh root data.
    let fresh = fresh.filter(|s| same_path(&s.context, root));
    let root_env;
    let env = if let Some(snapshot) = fresh {
        &snapshot.environment
    } else {
        root_env = mise::environment(project, root)?;
        &root_env
    };
    let home = env
        .iter()
        .find(|entry| entry.name == "JAVA_HOME" && !entry.value.is_empty());
    let root_tools;
    let path = if let Some(home) = home {
        Some(home.value.as_str())
    } else {
        let tools = if let Some(snapshot) = fresh {
            &snapshot.tools
        } else {
            root_tools = mise::tools(project, root)?;
            &root_tools
        };
        tools
            .iter()
            .find(|t| t.name == "java" && t.active && t.installed)
            .and_then(|t| t.install_path.as_deref())
    };

    let mut structure = ProjectStructure::default();
    if let Some(path) = path {
        let sdks = project
            .sdks(Some("jdk"))
            .map_err(|_| "Cannot list JDKs. Check project trust and build.read permission.")?;
        if let Some(sdk) = sdks.into_iter().find(|sdk| {
            same_path(path, &sdk.path)
                || sdk
                    .home
                    .as_deref()
                    .is_some_and(|home| same_path(path, home))
        }) {
            structure.modules.push(StructureModule {
                path: ".".into(),
                jdk: Some(sdk.path),
                ..Default::default()
            });
        }
    }
    project.set_structure(&structure).map_err(
        |_| "Cannot apply the module JDK. Check project trust and project.structure permission.",
    )?;
    if path.is_some() && structure.modules.is_empty() {
        return Err(
            "OpenIDEA does not list the Mise JDK. Check SDK discovery, then refresh Mise.".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OpenideaMise, model};
    use openidea_plugin::{Event, Plugin, ProcessOutput, SdkInfo, host, mock::MockHost};

    fn setup() -> (MockHost, Project) {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "process:mise",
            "build.read",
            "project.structure",
            "storage",
        ]);
        host.set_project_root(Some("/project"));
        host.set_sdks(vec![SdkInfo {
            kind: "jdk".into(),
            name: "Java 21".into(),
            path: "/jdk21".into(),
            version: Some("21".into()),
            source: "mise".into(),
            home: Some("/jdk21".into()),
            active: false,
        }]);
        host.on_process("mise", |args, _| {
            let stdout = match args.first().map(String::as_str) {
                Some("env") => r#"{"JAVA_HOME":"/jdk21/","MAVEN_OPTS":"private"}"#,
                Some("ls") => "{}",
                Some("config" | "tasks") => "[]",
                _ => panic!("expected root Mise calls only"),
            };
            Ok(ProcessOutput {
                status: Some(0),
                stdout: stdout.into(),
                stderr: String::new(),
            })
        });
        (host, host::project_of("/project").unwrap())
    }

    #[test]
    fn opt_in_contributes_and_withdraws_only_the_root_module() {
        let (host, project) = setup();
        let mut plugin = OpenideaMise::default();
        plugin.refresh_context(&project, "/project", "/project", &[]);
        assert!(host.project_structure().is_none());
        host.set_setting("syncJavaSdk", "true");
        plugin.handle_events(
            &[Event::FileSaved("/project/mise.toml".into())],
            &host.invocation(),
        );
        assert_eq!(
            host.project_structure(),
            Some(ProjectStructure {
                modules: vec![StructureModule {
                    path: ".".into(),
                    jdk: Some("/jdk21".into()),
                    ..Default::default()
                }],
                ..Default::default()
            })
        );
        host.set_setting("syncJavaSdk", "false");
        plugin.handle_events(
            &[Event::Other {
                kind: "settings-changed".into(),
                data: r#"["syncJavaSdk"]"#.into(),
            }],
            &host.invocation(),
        );
        assert!(host.project_structure().is_none());
    }

    #[test]
    fn nested_editor_uses_root_and_unknown_jdk_clears_previous_selection() {
        let (host, project) = setup();
        let mut snapshot = Snapshot {
            context: "/project/sub".into(),
            environment: model::parse_environment(r#"{"JAVA_HOME":"/nested"}"#).unwrap(),
            ..Default::default()
        };
        sync(&project, "/project", Some(&snapshot)).unwrap();
        assert_eq!(
            host.project_structure().unwrap().modules[0].jdk.as_deref(),
            Some("/jdk21")
        );
        snapshot.context = "/project".into();
        assert!(sync(&project, "/project", Some(&snapshot)).is_err());
        assert!(host.project_structure().is_none());
    }

    #[test]
    fn active_install_is_ephemeral_and_requires_host_permissions() {
        let (host, project) = setup();
        let mut snapshot = Snapshot{context:"/project".into(),tools:model::parse_tools(r#"{"java":[{"version":"17","active":false,"installed":true,"install_path":"/jdk17"},{"version":"21","active":true,"installed":true,"install_path":"/jdk21"}]}"#).unwrap(), ..Default::default()};
        assert!(
            !serde_json::to_string(&snapshot.tools)
                .unwrap()
                .contains("/jdk21")
        );
        sync(&project, "/project", Some(&snapshot)).unwrap();
        assert!(host.project_structure().is_some());
        snapshot.tools.clear();
        sync(&project, "/project", Some(&snapshot)).unwrap();
        assert!(host.project_structure().is_none());
        host.set_restricted(true);
        assert!(sync(&project, "/project", None).is_err());
        host.set_restricted(false);
        let host = host.with_capabilities(&["project.read", "process:mise", "build.read"]);
        assert!(
            sync(&project, "/project", None)
                .unwrap_err()
                .contains("project.structure")
        );
        assert!(host.project_structure().is_none());
    }
}
