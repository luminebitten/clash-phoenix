<!-- Release-notes skeleton. Entries accumulate in ./Changelog.md as PRs land;
     before publishing a release, distill them:
     - user-visible changes only — no dev tooling, CI fixes, or refactors whose
       effect is already covered by another entry
     - describe outcomes, not internals: no internal module names, IPC or
       protocol details, or implementation mechanics — write what the user
       observes, not how the code achieves it
     - one line per theme: merge entries that share a root cause
     - each entry fits a single readable line (about 60 CJK characters); if it
       overflows, it is packing multiple themes or detail that belongs in the
       linked issue/PR — split it or drop the detail
     - line grammar: open with a verb (修复/新增/优化), with the platform
       first (Windows/macOS/Linux) when the change is platform-specific;
       merge sub-symptoms as 主题：症状、症状; full-width punctuation,
       「」 for UI labels, backticks for config keys and commands
     - omit the redundant suffix 「的问题」; end with the concrete symptom
       or outcome instead
     - platform entries sit under their platform heading (bold, emoji
       prefixed, ordered Windows/macOS/Linux, combined for pairs like
       macOS/Linux) at the end of their section;
       scripts/release/group-platforms.sh regroups, --check verifies
     HTML comments are stripped by the update dialog's sanitizer and hidden on
     GitHub, so they never reach users. -->
## v2.9.1

<details>
<summary><strong> 🐞 修复问题 </strong></summary>

- 修复部分服务商不识别 Phoenix，导入的订阅没有节点
- 修复新建订阅时填写的用户代理、代理、证书和超时设置没有保存，更新时失效
- 修复粘贴的部分 REALITY 节点无法连接

**🐧 Linux**

- 修复 Linux 上停止旧内核时，极少数情况下可能误停其他程序

</details>

<details>
<summary><strong> ✨ 新增功能 </strong></summary>

- 新增 v2rayN 节点列表订阅：自动转换为 Clash 配置，跳过内核不支持的节点，并在订阅卡片上标明
- 新增「订阅用户代理」：在「杂项设置」中选择下载订阅时使用的客户端名称，适用于没有单独设置的订阅

</details>

### English

<details>
<summary><strong> 🐞 Bug Fixes </strong></summary>

- Fixed subscriptions importing without nodes when the provider does not recognize Phoenix
- Fixed the User Agent, proxy, certificate and timeout settings of a new subscription not being saved, so updates ignored them
- Fixed some pasted REALITY nodes failing to connect

**🐧 Linux**

- Fixed a rare case on Linux where stopping an old core could stop another program instead

</details>

<details>
<summary><strong> ✨ New Features </strong></summary>

- Added subscriptions that arrive as a v2rayN node list: they become a Clash profile without the nodes your core does not support, and their card says so
- Added Subscription User Agent under Miscellaneous: choose which app providers see when subscriptions without their own User Agent are downloaded

</details>
