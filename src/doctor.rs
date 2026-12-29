//! Explicit diagnostics. Return statuses, never actual environment values.
use crate::{migration, mise, model::Snapshot, same_path, toolchain};
use openidea_plugin::{Error, Project, host};
use serde_json::{Value, json};

pub fn report(project: &Project, snapshot: &Snapshot) -> Value {
    let mut rows = Vec::new();
    let mut check = |name: &str, status: &str, detail: &str| {
        rows.push(json!({"name":name,"status":status,"detail":detail}))
    };
    if snapshot.trust_required {
        check(
            "Configuration",
            "warn",
            "Trust the selected Mise configuration before running checks.",
        );
    } else {
        match mise::doctor(project, &snapshot.context) {
            Ok(summary) => {
                check(
                    "Mise",
                    "ok",
                    summary["version"].as_str().unwrap_or("unknown"),
                );
                let errors = summary["errors"].as_u64().unwrap_or_default();
                let warnings = summary["warnings"].as_u64().unwrap_or_default();
                check(
                    "CLI diagnostics",
                    if errors + warnings == 0 { "ok" } else { "warn" },
                    &format!(
                        "Errors {errors}, warnings {warnings}. Use mise doctor locally for details."
                    ),
                );
                let ready = summary["activated"] == true || summary["shims"] == true;
                check(
                    "Shell integration",
                    if ready { "ok" } else { "info" },
                    if ready {
                        "Shell activation or shims detected."
                    } else {
                        "No activation or shims detected. Mise tasks can still run directly."
                    },
                );
            }
            Err(Error::Denied(_)) => {
                check("Mise", "warn", "Grant process:mise in plugin permissions.")
            }
            Err(Error::NotFound(_)) => check(
                "Mise",
                "warn",
                "Select the installed Mise executable in plugin permissions.",
            ),
            Err(_) => check(
                "Mise",
                "warn",
                "Could not read mise doctor --json. Check Mise version and trust.",
            ),
        }
        if snapshot
            .errors
            .iter()
            .any(|s| !s.starts_with("Mise JDK:") && !s.contains("retired Mise target"))
        {
            check(
                "Project data",
                "warn",
                "Refresh failed for one or more sections. Review the errors before making changes.",
            );
        } else {
            check(
                "Configuration",
                "ok",
                &format!(
                    "{} configuration files, {} tasks",
                    snapshot.configs.len(),
                    snapshot.tasks.len()
                ),
            );
            let missing = snapshot
                .tools
                .iter()
                .filter(|t| toolchain::missing(t))
                .count();
            check(
                "Toolchain",
                if missing == 0 { "ok" } else { "warn" },
                &format!("{missing} missing tools. Review the Tools tab for sources and versions."),
            );
            for (tool, label) in [("java", "Java"), ("maven", "Maven")] {
                if let Some(t) = snapshot
                    .tools
                    .iter()
                    .find(|t| t.name == tool && t.active && t.installed)
                {
                    check(label, "ok", &format!("Mise selected {}", t.version));
                } else {
                    check(label, "info", "No active installation reported by Mise.")
                }
            }
            let home = snapshot
                .environment
                .iter()
                .find(|v| v.name == "JAVA_HOME" && !v.value.is_empty())
                .map(|v| v.value.as_str());
            let tool = snapshot
                .tools
                .iter()
                .find(|t| t.name == "java" && t.active && t.installed)
                .and_then(|t| t.install_path.as_deref());
            if let (Some(a), Some(b)) = (home, tool)
                && !same_path(a, b)
            {
                check(
                    "JAVA_HOME",
                    "warn",
                    "Path differs from the active Java installation. Check aliases and overrides.",
                );
            }
            if let Some(path) = home.or(tool) {
                match project.sdks(Some("jdk")) {
                    Ok(sdks)
                        if sdks.iter().any(|sdk| {
                            same_path(path, &sdk.path)
                                || sdk.home.as_ref().is_some_and(|h| same_path(path, h))
                        }) =>
                    {
                        check(
                            "IDE JDK discovery",
                            "ok",
                            "The selected JDK is listed by OpenIDEA.",
                        )
                    }
                    Ok(_) => check(
                        "IDE JDK discovery",
                        "warn",
                        "Add the Mise JDK to OpenIDEA and refresh.",
                    ),
                    Err(_) => check(
                        "IDE JDK discovery",
                        "info",
                        "Requires project trust and build.read permission.",
                    ),
                }
            }
            check(
                "Root JDK sync",
                "info",
                if host::setting_bool("syncJavaSdk").unwrap_or(false) {
                    "Enabled for the root module. Check refresh errors for failures."
                } else {
                    "Off. Enable in Mise settings to sync the root module."
                },
            );
        }
    }
    if migration::needed(project) {
        check(
            "Legacy target",
            "warn",
            "Run Mise: Migrate Legacy Targets to Local Machine.",
        )
    }
    Value::Array(rows)
}
