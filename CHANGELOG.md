# Changelog

## [0.3.1](https://github.com/winlans/openidea-mise/compare/v0.3.0...v0.3.1) (2026-12-29)


### Features

* add Mise environment selection and task argument forms for Run and Debug ([5ef1330](https://github.com/winlans/openidea-mise/commit/5ef1330f2673ba2d2328a450e1fc8b8f8180237e))
* add Mise tool management, project diagnostics and module launches ([4c776cc](https://github.com/winlans/openidea-mise/commit/4c776cc8317f498fa8b01cfd24f77eaf262cbe9f))


### Miscellaneous Chores

* prepare Mise 0.3.1 release notes ([9e836da](https://github.com/winlans/openidea-mise/commit/9e836da386fc323c88c579a81caf78d4550f8898))

## [0.3.0](https://github.com/winlans/openidea-mise/compare/v0.2.0...v0.3.0) (2026-12-29)


### ⚠ BREAKING CHANGES

* Requires OpenIDEA Plugin API 1.26 (v0.1.63). The Mise Run Target has been removed. Use Mise: Migrate Legacy Targets to Local Machine to update saved project selections.

### Features

* run and debug the same Mise task and sync the module JDK ([55d68fe](https://github.com/winlans/openidea-mise/commit/55d68fe4adf2ab2e50ce3cf80e2beea2d93e2ef4))

## [0.2.0](https://github.com/winlans/openidea-mise/compare/v0.1.1...v0.2.0) (2026-11-18)

* add compatible Run/Launch Configuration exports with task debugger metadata
  and overrides
* improve Mise hierarchy-aware tools, TOML/File Task support, and project
  context handling
* upgrade to OpenIDEA CLI v0.1.47 / Plugin API 1.10 and harden task execution,
  Run Target discovery, trust handling, and WebView refresh

## [0.1.1](https://github.com/winlans/openidea-mise/compare/v0.1.0...v0.1.1) (2026-11-16)


### Bug Fixes

* keep completion ranges on unicode boundaries ([8bcdaee](https://github.com/winlans/openidea-mise/commit/8bcdaeeb75749097b491ca4bdedb6852d1b63104))

## 0.1.0 (2026-11-16)


### Features

* add OpenIDEA mise integration ([41bbd0b](https://github.com/winlans/openidea-mise/commit/41bbd0b40e20d66af20a060883ac3c3058a5a66d))
* adopt OpenIDEA API 1.8 editor features ([3d1fe33](https://github.com/winlans/openidea-mise/commit/3d1fe332602b7b9a6f27759ac2fa99f3e577a4ae))
* group mise tools by configuration source ([e703030](https://github.com/winlans/openidea-mise/commit/e703030189fbd6191d3a969ce29eea5ac39a9efc))
* support mise configuration hierarchy ([acfcb6e](https://github.com/winlans/openidea-mise/commit/acfcb6ef499ea2c4a9fdb1d8aabf279412846224))


### Bug Fixes

* isolate shell injection providers ([203111d](https://github.com/winlans/openidea-mise/commit/203111dff2ea2409b1f76343dfc62dca3e84a556))
* load mise panel as static web view ([dee48f3](https://github.com/winlans/openidea-mise/commit/dee48f3ce1d96c371d28ead4850ef95a0da321a2))
* load mise tasks for run configurations ([302e84f](https://github.com/winlans/openidea-mise/commit/302e84fb8beb3ce3a5df66a51c6c63ebdb11f862))
* make mise view and task runs resilient ([4704d4d](https://github.com/winlans/openidea-mise/commit/4704d4da19cc42dfe916edc626ad8a522fba3893))
* offer TOML 1.0 task env compatibility ([0561110](https://github.com/winlans/openidea-mise/commit/0561110fddfe452ae95c216b829868b6348e968d))
* preserve mise icon color ([8cda70d](https://github.com/winlans/openidea-mise/commit/8cda70d96fe310011d1b87bfa29f94cf62a741d5))
* render mise view and use official icon ([f2f36e9](https://github.com/winlans/openidea-mise/commit/f2f36e9420a3416f6b752dac13cb742b739d7b99))
* simplify mise task presentation ([f4618eb](https://github.com/winlans/openidea-mise/commit/f4618ebc3b3d88036bec0d18acfe5ac2e4555b0d))
* sync mise view across project windows ([f5a3af8](https://github.com/winlans/openidea-mise/commit/f5a3af828ba3e393aa8c98c1ace1152091ec8ba1))

## Changelog

All notable changes to this project will be documented in this file.
