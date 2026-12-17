# 小米电脑管家 6.0 设置页功能入口

完整版电脑管家的功能入口分布在两个文件中。运行 `control-center status` 可以分别查看 `XiaomiPCManager.dll` 的判断方法和 `dist\static\js\main.js` 的设置页入口。6.0.2.47 的样本分别有 7 个方法和 9 组入口。计数只表示补丁覆盖的条件，同一功能可能出现在多处，实际可用性还取决于设备、服务和用户选择。

3.0.5 在「功能解锁 → 选择功能…」中分别显示控制中心和设置页项目。每组作为一个整体应用或还原。已经应用控制中心补丁的用户可以只勾选「文件服务」，或使用 `control-center apply --feature RemoteFileManager`。撤销这一项用 `control-center revert --feature RemoteFileManager`。重启管家后，到**设备互联 → 更多功能 → 文件服务**查看开关。互联总开关关闭时，仍需先按管家的提示启用互联。补丁不会启用文件服务、更改共享内容或建立设备配对。

![3.0.5 功能选择界面，使用模拟状态](../assets/MIPCPlus_Controls_3.png)

图中勾选了智能跟踪拾音和会议助手。点击「应用所选」会保留已应用的智能跟踪拾音并应用会议助手。点击「还原所选」则会撤销智能跟踪拾音。未勾选的文件服务和屏幕触控始终保留。

## 6.0.2.47 的 9 组设置

| 入口 | 机型条件数 | 作用和保留条件 |
| --- | ---: | --- |
| 文件服务 | 1 | 放宽 `RemoteFileManager` 入口。原机型为 P52、Q52、N56SR、N57SR、P58、P59。保留 `smartshare.appSetting.getRemoteFileManagement` 和 `setRemoteFileManagement` 的读写流程。 |
| 会议助手 | 3 | 显示页面、智能跟踪降噪和会议宽带保护。声纹录入、网络状态和开关由原应用处理。 |
| 异常修复 | 1 | 显示应用异常监控和修复、异常重启环境恢复，沿用管家对两项设置的读写。 |
| 电脑清理 → 更多设置项 | 1 | 显示磁盘空间不足提醒。保留 `get_insufficient_disk_space_reminder` 和对应设置接口。 |
| 触控板 | 3 | 显示页面和单指轻触点击。保留压力、振动等硬件能力判断，沿用不同机型的手势协议及超级小爱安装检查。 |
| 小米网络模组 | 1 | 取消对 M56 和 M57 的额外排除。仍检查模组、固件、连接状态和权限。 |
| AI 屏幕亮度 | 1 | 允许 P58、P59、M56、M57 继续探测硬件。保留 `is_support_ai_brightness` 返回值判断。 |
| 屏幕触控 | 2 | 同时处理读取和显示。保留 P52、Q52 的原有逻辑，其他机型只有在浏览器上报 `navigator.maxTouchPoints > 0` 时才尝试展示。仍由管家访问触控接口。 |
| OSD 数字锁定键通知 | 1 | 将原来限于 P58 的 NumLock 提醒设置扩展到其他机型。保留原来的读取、事件监听和开关。 |

## 如何核对入口

在本机 6.0.2.47 的 `dist\static\js` 目录中只有一份 `main.js`。本次静态核对的原文件为 3,222,023 字节，SHA-256 为 `D962D21D7AF52CC762EE0C73DD4297A8EAE7DF84F41FBE0C43303A3A6D6F52F1`。这个摘要仅用于复核样本，不参与补丁匹配。

用 Acorn 解析完整脚本后，从 25 份机型配置及默认值追踪到 18 个设置菜单组件，再核对 `hasTab`、`hasFeature` 的调用、53 个含机型枚举的数组和 7 个含 TM 型号的列表。该版本的配置、查表、标签判断、设置菜单和二次筛选分别可从 `Db`、`Bb`、`Rb`、`vk`、`ZH`、`qH` 附近复核。压缩标识符会随构建变化。[匹配规则](../src/patches/control_center/settings/rules.rs)使用表达式上下文、页面或接口特征，并检查每处条件是否唯一。

例如，会议助手原本有 13 个机型可见，其中 4 个同时带两项功能，7 个只有降噪，2 个只有宽带保护。单改页面条件会留下空白页面，因此三个条件按一组处理。部分构建如果缺少其中一处，该组整体跳过，状态中列明原因。未识别的设置脚本不会阻止原有 DLL 补丁应用。

以下项目维持原行为。

- 驱动、固件更新和性能调节按设备显示。DLL 仅按明确的方法名排除，并保护共用的方法体。普通电量提醒和电源通知仍可单独识别。
- 文件搜索和相机有枚举或状态，但本版设置菜单没有对应的可挂载页面。启动提醒也缺少完整的菜单和读写入口。它们不计入已支持组数。
- 高级色域涉及文案，色域列表由 `get_screen_gamut` 返回。护眼模式的不同版本、快捷键布局和触控板手势使用不同控制协议。工具箱的机型分支会替换整套卡片，涉及驱动和性能设置，换机助手已有顶部入口。
- 真实机型、地区处理、账户、相机权限、设备配对、联网状态、底层硬件支持和用户开关均沿用原逻辑。

## 文件与还原

- 只在 6.0 版本目录中联动设置页，优先使用版本根目录的 `dist\static\js\main.js`，其次使用同版本 `MiSmartShare` 下的脚本。单独指定版本目录外的 DLL 时仅处理该 DLL。
- 仅预检选择涉及的文件。跨 DLL 和脚本的选择经同一次文件事务写入，写入失败时尝试回滚。设置页和鼠标快捷键共用首次生成的 `main.js.orig.bak`，可以任意顺序应用和还原。
- 设置页补丁在原条件外添加带版本标记的括号。还原时只移除核对过的包装，保留快捷键和无关编辑。已有标记损坏、缺失原始脚本备份或条件与备份不符时停止写入。
- 若应用前 DLL 已由其他工具修改且没有原始备份，工具不会补建假的原件。此时还原只撤销可验证的设置页修改并提示保留 DLL。

## 离线复核

Windows 上安装 Rust、.NET Framework 的 C# 编译器和 Node.js 后，可在仓库根目录运行以下测试。将样本目录改为本地 6.0.2.47 的路径。

```powershell
$env:MIPCM_SETTINGS_FIXTURE = 'C:\Program Files\MI\XiaomiPCManager\6.0.2.47'
$env:MIPCM_HOTKEY_FIXTURE = Join-Path $env:MIPCM_SETTINGS_FIXTURE 'dist\static\js\main.js'
cargo test --locked --no-default-features --features cli --test control_center -- --include-ignored
cargo test --locked --no-default-features --features cli --lib -- --include-ignored patches::control_center::settings patches::hotkey infra::bytes
```

[集成测试](../tests/control_center.rs)在临时目录验证 16 个选项的逐项应用与还原、旧补丁升级、重复应用、两种补丁的四种先后顺序、文件占用回滚和逐字节还原。实样脚本只用 `node --check` 做语法检查。行为测试执行的是[合成页面](../tests/fixtures/Settings.js)和[模拟接口](../tests/fixtures/SettingsProbe.cjs)。这些检查没有启动管家，也没有验证真实硬件上的服务响应。
