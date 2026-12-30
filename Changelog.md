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

## v2.9.0

- **Mihomo 内核升级至 v1.19.36**
- **Clash Phoenix 改用自己的系统服务和内核，不再与 Clash Verge 共用。Linux 和 macOS 用户更新后，请在「设置」>「Clash 内核」中安装一次服务**

<details>
<summary><strong> 🐞 修复问题 </strong></summary>

- 修复「安装服务」等确认框被设置窗口挡住，点击后没有反应
- 修复在确认框中按 Esc 会连同下面的设置窗口一起关闭
- 修复卸载 Clash Verge 后，Phoenix 的虚拟网卡模式无法使用
- 修复「连接」页的搜索会匹配没有显示出来的进程路径和连接 ID
- 修复首页与侧边栏的流量图比例不同，短时高速下载会压平首页的曲线
- 修复切换虚拟网卡模式等操作重启内核后，流量图被清空
- 修复窗口失去焦点后流量图暂停；如需暂停，请在「界面设置」中重新开启
- 修复刚关闭虚拟网卡模式就开启系统代理时，提示内核未运行

**🖥️ Windows**

- 修复 Windows 上只有页面标题能拖动窗口，现在整个窗口顶部都可以拖动

**🐧 Linux**

- 修复 Linux 上窗口有两个标题栏或缺少窗口按钮，边框改由应用自己绘制

</details>

<details>
<summary><strong> ✨ 新增功能 </strong></summary>

- 新增内核选择：在「Clash 内核」中下载并切换 Clash Rust、Meow 或各内核的 Alpha 版本，切换前先检查当前配置
- 新增 Smart 代理组：选中 Clash Rust 时可在「编辑代理组」中创建，使用其他内核时自动选择延迟最低的节点
- 新增修改订阅自带的代理组：更改类型、成员或选项，或把自己的代理组加入其中；订阅更新后修改仍然有效
- 新增与 Clash Verge 同时运行：两个应用互不影响，代理端口相同时会提示
- 新增提示：内核已经运行，但虚拟网卡没有启动

**🐧 Linux**

- 新增 Arch Linux 软件包：可从 AUR 安装 `clash-phoenix-bin`

</details>

<details>
<summary><strong> 🚀 优化改进 </strong></summary>

- 优化日志：操作失败的原因都会写入日志，其中的网址只保留域名
- 优化「代理」页：默认只在点击时切换代理组，悬停切换可在「界面设置」中重新开启
- 优化「编辑代理组」：左侧选择代理组，右侧直接修改；类型附有说明，可批量选择节点，并显示过滤条件匹配的节点数

</details>

### English

- **Mihomo core v1.19.36**
- **Clash Phoenix now has its own system service and core instead of sharing them with Clash Verge. On Linux and macOS, install the service once after updating, under Settings > Clash Core**

<details>
<summary><strong> 🐞 Bug Fixes </strong></summary>

- Fixed confirmations such as Install Service opening behind the settings dialog, so that nothing seemed to happen
- Fixed Esc in a confirmation also closing the settings dialog below it
- Fixed TUN mode in Phoenix failing after Clash Verge was uninstalled
- Fixed the search on the Connections page matching process paths and connection IDs that are not shown
- Fixed the traffic graphs on Home and in the sidebar using different scales, so one fast download flattened the graph on Home
- Fixed the traffic graphs being cleared when the core restarts, for example when TUN mode is switched
- Fixed the traffic graphs pausing while another window has the focus; if you want that, turn it on again under Layout Setting
- Fixed an error that the core is not running when turning on the system proxy right after turning off TUN mode

**🖥️ Windows**

- Fixed only the page title moving the window on Windows; the whole top of the window now does

**🐧 Linux**

- Fixed two title bars or missing window buttons on Linux; the app now draws its own window frame

</details>

<details>
<summary><strong> ✨ New Features </strong></summary>

- Added a choice of cores: download Clash Rust, Meow, or the alpha build of any core under Clash Core and switch between them; your profile is checked first
- Added Smart proxy groups: create them under Edit Proxy Groups while Clash Rust is selected; on other cores they use the node with the lowest delay
- Added editing of the groups that a subscription brings: change their type, members or options, or put your own group into them; your changes stay when the subscription updates
- Added support for running beside Clash Verge without affecting it, with a warning when both use the same proxy port
- Added a notice when the core is running but TUN did not start

**🐧 Linux**

- Added an Arch Linux package: install `clash-phoenix-bin` from the AUR

</details>

<details>
<summary><strong> 🚀 Improvements </strong></summary>

- Improved the logs: the reason for every failed action is recorded, with web addresses reduced to their host
- Improved the Proxies page: only a click switches to another group by default; turn switching on hover back on under Layout Setting
- Improved Edit Proxy Groups: pick a group on the left and change it on the right, with explained types, selecting many nodes at once, and a count of the nodes that a filter matches

</details>
