# Allow version managers to supply the project JDK and Maven settings

## Motivation

A project pins Java and Maven through Mise. Users expect native Maven reload,
Build and Run to agree with the selected tools even before opening a plugin
view. The plugin should not need permission to rewrite IDE settings files.

In OpenIDEA 0.1.63, Project::sdks lists detected tools. Project::set_structure
can assign an existing JDK to a module. A root module assignment does not
select the project default used by other consumers. The Maven APIs can query
projects, reload them and run goals, but cannot select the distribution or
user settings file.

## Proposed SDK contract

These are proposed capabilities, not existing methods.

1. Expose the effective project JDK, Maven distribution (including wrapper and
   daemon), and Maven user settings file, with the origin of each selection.
2. Let a trusted plugin propose a JDK home, Maven home and user settings path
   independently. Validate paths on the host, including custom Mise install
   directories outside the workspace. Allow the host to discover a valid JDK
   missing from the list. Require explicit permission and show conflicts with
   user selections before applying them.
3. Support project-scoped, plugin-owned overrides. Apply a validated change
   atomically, report what took effect, and refresh affected Java services and
   Maven imports once. An unchanged request should cause no reload. Clear the
   overrides on withdrawal or plugin disable, preserving user preferences.
4. Provide a project-scoped callback before initial build import so plugins can
   supply these values without a view or editor. Report missing permissions
   without blocking startup.

## Plugin responsibilities

Resolve tools in the project root. Skip ambiguous selections. Recheck on
configuration changes and offer manual sync. Auto-apply an unset JDK or an
update to a selection the plugin still manages. Ask before replacing an
explicit choice. Treat Maven user settings separately from Maven home so
wrapper users can keep their wrapper. Extract only the settings path from
MAVEN_ARGS (-s or --settings), with MAVEN_SETTINGS as a fallback for issue 4.
Never persist raw arguments or environment values.

## Acceptance tests

- Open two trusted projects using different Java versions. Verify the JDK
  reported by native Maven and Java builds in each without opening Mise.
- Keep a project wrapper and select a settings file with a space in its path.
  Verify native reload uses that file and retains the wrapper.
- Change a version pin, decline a conflict, then explicitly accept it. Confirm
  the previous user choice returns when the plugin is disabled.
- Reject invalid paths, untrusted projects and missing permissions without
  partial changes. Repeated refreshes cause no import loop.

## References

- [Mise issue 4](https://github.com/winlans/openidea-mise/issues/4)
- [OpenIDEA project structure](https://github.com/l0ng-ai/openidea/blob/v0.1.63/wit/project-structure.wit)
- [OpenIDEA build API](https://github.com/l0ng-ai/openidea/blob/v0.1.63/wit/workspace.wit)
- [IntelliJ Mise SDK selection](https://github.com/134130/intellij-mise/blob/main/modules/core/src/main/kotlin/com/github/l34130/mise/core/setup/AbstractProjectSdkSetup.kt)
- [IntelliJ Mise Maven integration](https://github.com/134130/intellij-mise/blob/main/modules/products/maven/src/main/kotlin/com/github/l34130/mise/maven/MiseProjectMavenSetup.kt)
