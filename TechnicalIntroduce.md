# MIPCPlus 3.0 技术说明

项目使用 Rust 2024，目标平台为 Windows x64。日常使用、迁移步骤及命令示例见 [README](README.md)。

## 操作入口与边界

| 层次 | 入口 | 职责 |
| --- | --- | --- |
| 前端 | [CLI](src/main.rs)、[TUI](src/ui/tui/app.rs)、[GUI](src/ui/gui/app.rs) | 收集参数、展示状态、执行回调及输出日志 |
| 操作 | [ops](src/ops.rs)、[execution](src/ops/execution.rs) | 解析路径、安排进程策略、提交补丁计划、返回日志 |
| 补丁 | [patches](src/patches/mod.rs) | 按功能识别输入，生成预期结果，检查备份及兼容性 |
| 安装和文件 | [install](src/install/mod.rs)、[文件事务](src/install/transaction.rs) | 版本定位、原子写入、备份、失败回滚 |
| 基础设施 | [infra](src/infra/mod.rs) | 字节定位、PE 和 .NET 元数据、注册表、Windows 服务 |

`MIPCPlus_CLI` 无参数时运行 TUI，有参数时交给 clap。`MIPCPlus_GUI` 是独立的 Slint 程序。CLI、TUI 和 GUI 都通过 [installation_status](src/ops/status.rs) 获取状态。每次刷新使用同一个版本目录生成状态文本、控制中心入口、摄像头及设备伪装选项。

GUI 和 TUI 将耗时操作放入后台线程，任务完成前不接收第二次操作。GUI 忽略操作期间的关闭请求，操作结束后可以再次关闭。TUI 在终端读写失败时先恢复光标和键盘模式，再等待后台操作结束。终端的完整日志按显示宽度换行，确认框放不下全部内容时需要先放大终端。

启动和只读状态查询不会批量关闭进程。写入操作先解析目标并检查兼容性，再由 `PatchOp` / `run_patch` 根据目标决定进程处理方式。普通文件操作遇到访问冲突可以重试一次。`--no-kill` 禁止自动关闭进程和管理互联服务。只读子命令不主动请求运行时提权，Release 可执行文件仍带管理员清单。

### 函数式核心与执行边界

3.0 混合使用函数式与命令式编程。核心判断以输入数据为依据，返回结果或错误。与系统交互的外层负责读取快照、持久化和失败恢复。以局域网互联为例，给定相同的服务快照、恢复记录和用户选项，[计划函数](src/patches/continuity/plan.rs) 会得出相同的配置差异和重启顺序，测试无需启动任何 Windows 服务。局部可变集合用于构造结果，界面事件循环、文件写入和 Windows API 调用仍是有状态操作。

## 目录和版本

[版本定位](src/install/manager.rs) 优先使用有效的 6.0 卸载项推导已安装版本目录，只读取路径。该目录必须是绝对路径，包含 `XiaomiPCManager.dll`。否则按安装根下的数值版本选取最新目录。明确指定 `--dll` 或 `--dir` 时，以该路径为准并执行对应功能的检查。

| 产品 | 控制中心 | 互联地区和组件目录 |
| --- | --- | --- |
| 管家 6.0 | `<版本>\XiaomiPCManager.dll` | `<版本>\MiSmartShare` |
| 旧版管家 | 旧摄像头组件为 `PcControlCenter.dll` | `<版本>` |
| HyperConnect | 无 | `<版本>\resources\native-interconnect\win32` |
| PcContinuity | 无 | `<版本>` |

组件目录和各功能的适用版本分别判断。6.0 及以上版本按 `MiSmartShare` 布局探测组件，控制中心仅对 6.0 系列自动适配。设备伪装要求管家版本目录至少包含主、次版本号，排除 `MiSmartShare` 及其子目录。摄像头提示仍限旧版。快捷键依次查找版本根和组件目录中的 `dist\static\js\main.js`。超级小爱独立探测版本。

## 写入、备份和恢复

1. [FileSnapshot](src/install/transaction.rs) 读取当前文件及已有的 `.orig.bak`。状态查询可以复用读入的数据，计划写入时才创建 `FileChange` 保存变更前后的内容。检测到歧义、不可识别版本或不匹配的原件时先停止。普通文件补丁会校验能否从备份重建当前状态，快捷键另有局部还原规则。
2. [文件写入](src/install/files.rs) 使用同目录唯一临时文件，写完并同步后再发布。首次备份不覆盖已有原件。多文件补丁必须完成所有文件的预检和备份，才开始替换。
3. 每次写入都会读回检查。后续文件或关联配置失败时，按相反顺序恢复本次操作前的内容。切换音频模式等操作失败时，这个内容可能已经是用户选择过的模式。
4. 回滚前发现文件已被外部修改时，保留外部修改并报告错误。原始备份保留供后续核对和还原。单文件替换具有原子性，多文件与注册表操作依赖失败后的回滚，无法保证断电或强制结束进程后的整体原子性。

`.orig.bak` 与其他工具的 `.bak` 分开管理。如果旧工具已经修改文件且本工具没有可靠的原件，请先使用原工具还原。软件升级后不要沿用其他版本的备份。替换后的文件可能无法通过厂商原始数字签名校验。

## 6.0 控制中心和互联地区

两项功能的思路来自 [Gosoki 的 6.0 方案](https://github.com/Gosoki/xiaomi-pcmanager-patch/tree/9587461b101b853a49cfe9ed4ec70027fad39819)。3.0 沿用本项目的 PE 解析和 .NET 元数据读取能力，以 Rust 独立实现检查、修改和还原，不包含上游脚本。

### 控制中心功能解锁

[控制中心模块](src/patches/control_center/mod.rs) 使用 [PE 解析器](src/infra/pe.rs) 和 [.NET 元数据模块](src/infra/dotnet.rs) 读取 PE32、PE32+ 纯 IL 程序集。它检查唯一的 `DeviceModelConfig` 类型，选择签名为 `static bool Is*Supported(string)` 的支持判断方法。已知的驱动管理、固件更新和性能调整方法保留原有判断，其他可识别的方法体等长改为返回真。方法数和偏移均从当前文件解析。

遇到异常处理段、未知签名、非目标方法共享的方法体等情形时，输出跳过原因。重复目标类型、无可用方法、ReadyToRun 等不兼容输入不写回。`status` 汇总显示判断项名称和状态，`control-center status` 同时给出方法名和跳过原因。实际功能仍受硬件、驱动、依赖组件及服务状态影响。

6.0.2.47 的只读检查识别出触控板安装引导、人像居中、AI 降噪、智能跟踪拾音、字幕转录、NFC 分享和控制中心智能跟踪入口这 7 个判断项。智能跟踪的两个判断分别涉及功能和入口。[名称映射](src/i18n/mod.rs) 只用于显示，未知名称保留原方法名。判断项的数目随版本变化，不能直接推算可用功能数。

6.0 的「功能解锁」不依赖设备代理。单独应用或还原所选功能，不会写入 `SpoofDevice`、删除已有的设备代理或调整互联地区。机型由用户在「设备伪装」中手动选择。

### 设置页功能入口

[设置规则](src/patches/control_center/settings/rules.rs)核对页面、读写接口和唯一的机型表达式。6.0.2.47 识别到 9 组共 14 处入口条件。[完整扫描记录](docs/SettingsFeatures.md)列出了每一组的实际调用和仍保留的判断。文件服务由用户手动开启，驱动、固件、性能调节仍随设备显示。

三端调用 `control-center` 的同一份计划，按所选标识预检涉及的文件，再通过 `PatchOp` 提交一次文件事务。仅勾选设置页时不写入 DLL，反之亦然。还原时只恢复选中项，DLL 用初始备份重建当前选择并与现有文件逐字节比对，无法匹配时停止操作。已有七项 DLL 补丁时可以增量应用设置页。设置页有原始备份和可逆标记，支持先后叠加鼠标快捷键。某组不完整时跳过该组，备份不匹配或补丁标记损坏时停止并报告。

### 文件服务的两个方向

`RemoteFileManager` 属于设置页，控制手机查看电脑文件的入口。`PhoneDrive` 属于[手机盘组件](src/patches/phone_drive/mod.rs)，对应电脑查看手机。界面将两项相邻显示，状态和诊断日志分别统计。只有组件处于可操作状态时才提供勾选项。兼容性检查面向 6.0.2.47 的文件布局，未验证真实盘符挂载、手机授权或连接稳定性。

手机盘首次写入前保留 `.orig.bak`，还原前核对备份和当前文件。已修改却没有原件、备份冲突或读取失败都会中止本次组合操作，避免其他文件被部分还原。全量操作可以跳过缺失或不兼容的可选组件，明确指定不可用的 `PhoneDrive` 则报错。重复应用或还原已处于目标状态的组件无需写入。

### 互联地区

[地区模块](src/patches/locale/mod.rs) 在 `6.0.x.y\MiSmartShare\micont_rtm.dll` 中检查唯一、以 NUL 结束的 UTF-16LE 路径 `Control Panel\International\Geo`。它将读取路径换到 `Software\MI\micont\GeoOverride`，保留文件长度和原值名 `Name`。旧版管家和独立互联沿用 `XCN` 值名。已应用旧版 `XCN` 的 6.0 需要先还原，避免两套设置叠加。

- `--region` 接受两个 ASCII 字母，去掉两端空格并转为大写。地区应与手机一致。
- [地区配置](src/patches/locale/settings.rs) 对当前用户和 `HKEY_USERS\S-1-5-18` 的专用路径分别记录原有值与最近写入值。恢复时区分原值缺失、空字符串和已有字符串。原 Windows 地区值 `Geo\Name` 保持不变。
- [注册表批处理](src/infra/registry.rs) 在每步写入前后检查值。外部改动和记录冲突会阻止覆盖。`--no-registry` 跳过配置写入和清理，状态可能显示「部分应用」。
- [服务管理](src/infra/service.rs) 通过 Windows SCM 处理 `micont_service`。仅在 6.0 的文件或设置需要变更且服务原先运行时停止并恢复它。服务恢复失败会触发注册表和文件回滚，再尝试按原配置启动服务。地区功能本身不改服务启动类型、依赖和登录任务。如果已有运行中的协同服务依赖核心服务，会先暂停这些依赖方，处理完成后再按原顺序恢复。

## 局域网互联

这是对 [PR #18](https://github.com/Higanoneko/MIPCPlus/pull/18) 功能的独立实现。前端通过 [ops](src/ops/continuity.rs) 统一选择安装根目录，应用和还原经 `PatchOp` 执行。Windows SCM 控制服务，不按进程名强制终止。

1. [配置计划](src/patches/continuity/plan.rs) 只接手 `micont_service`、`dist_service`、`DistributedService` 和 `handoff_service`。核心服务在 `MiService` 存在且未禁用时才新增该依赖。其余成员依赖核心服务。原有依赖按原顺序保留，不区分大小写去重。只读查询 `MiService`，不重写它。缺失和禁用的成员不会被启用。
2. [配置接口](src/infra/service/windows.rs) 以一次 SCM 调用更新启动类型和依赖，单独处理延迟启动位。每一步都核对当前值和写入结果。先停依赖方，启动时反向执行。已停止的成员不列入重启清单。选择延后重启时记录当前 PID，避免下次启动后再重复重启。
3. [恢复记录](src/patches/continuity/state.rs) 写入安装根目录的 `.mipcm_continuity_services`。v3 使用 JSON 保存首次原值、最近目标值和未完成的变更，兼容读取 PR 的 v1、v2 记录。每接手一项先原子保存记录，再写服务配置。[执行器](src/patches/continuity/transaction.rs) 发生错误时反向撤销本轮修改。回滚也失败时保留记录，下次操作先核对中间值再尝试恢复。用户后续修改和未识别的任务均不覆盖。
4. [只读诊断](src/patches/continuity/health.rs) 仅分析当前 PID 对应的最新日志，单份上限 16 MiB。无法读取、没有明确异常、随后成功登录或主动退出时，不会触发自动重启。输出只包含诊断结论。
5. [任务适配器](src/infra/scheduler.rs) 通过 Windows Task Scheduler COM 查询、注册和移除当前用户的登录任务。操作互斥，按安装目录、用户 SID、执行内容和触发器核对。任务计划程序在用户登录 15 秒后才运行[固定自检脚本](src/patches/continuity/logon.ps1)，两次复核间隔 2 秒。新任务请求隐藏脚本窗口，任务本身在计划程序里可见。脚本使用系统 PowerShell 的完整路径，移动或删除便携版后仍能运行。`--no-logon-guard` 和 `--no-restart` 分别控制登录检查与当次重启。

新建登录自检任务使用 `\MIPCPlus_ContinuityLogonGuard`。为兼容原有记录，工具也会按相同的用户、安装目录和执行内容核对 `\MiPCM_ContinuityLogonGuard`。两项同时存在时停止修改，避免接管不属于当前安装的任务。

## 其他补丁

### 旧版摄像头提示

[摄像头模块](src/patches/camera/mod.rs) 只在旧版 `PcControlCenter.dll` 中处理相机协同服务 `SynergyUIService` 的 `ExceptionCallback`。针对 `kLOCAL_CAMERA_DISABLED` 的误报提前返回，保留权限提示、设备占用、连接断开等其他异常处理。6.0 起不再需要此补丁，自动探测和前端均按版本判断。

[共享元数据读取](src/infra/dotnet.rs) 提供 `MethodDef` 的 RVA 和字段位置。[方法体模块](src/patches/camera/dotnet/method_body.rs) 处理方法头和异常处理区间。旧版摄像头的改动需要额外空间，使用 [PE 模块](src/infra/pe.rs) 的 `.mipatch` 节和校验和更新逻辑。6.0 控制中心使用等长写入，不追加这个节。

### 鼠标快捷键

[快捷键模块](src/patches/hotkey/mod.rs) 修改设置页接收鼠标事件的映射。它识别打包工具生成的不同回调名称，支持没有搜索禁用开关的版本。左键保留为输入框聚焦操作。

| 鼠标输入 | 配置值 |
|---|---|
| 中键 | `MMouseButtonDown` |
| 右键 | `RMouseButtonDown` |
| 侧键 1（后退） | `XMouseButtonDown` |
| 侧键 2（前进） | `XMouseButtonDown2` |

应用前要求事件处理片段唯一且可识别。还原时先核对原始回调结构和搜索开关的存在性，再依据备份撤销本工具新增的映射和开关改动。备份中原有的侧键设置和脚本中不相关的改动均保留。缺少备份时停止，不写入脚本。

### 音频流转

[音频模块](src/patches/audio/mod.rs) 让 `MiPCAudio.exe` 和 `idmruntime.dll` 的三个网卡选择位置使用一致的接口类型，避免 Lyra 和 IDM 各自发布不同网卡的设备身份。

| 模式 | 接口类型 | 本地子网路由 |
| --- | --- | --- |
| `wifi` | 无线 | 默认尝试为 Wi-Fi 本地 IPv4 子网添加跃点为 1 的持久路由。用 `--no-wifi-local-route` 跳过 |
| `lan` | 有线 | 尝试清理本工具记录的 Wi-Fi 子网路由 |
| `audio revert` | 恢复两份原件 | 尝试清理本工具记录的路由 |

两块网卡在同一子网时，发现设备和建立媒体会话可能选中不同接口。[路由模块](src/patches/audio/route.rs) 只针对 Wi-Fi 本地前缀，不替换默认路由，不接管用户已有的路由。记录写入失败时尝试撤销新建路由。即使首次选择的模式与文件当前状态一致，工具也会保存两份原件，方便以后连同路由一起还原。

[Windows 网络适配器](src/infra/network.rs) 通过 WMI 直接访问 `ROOT\StandardCimv2`，筛选物理 Wi-Fi 接口的可用 IPv4 地址，先按接口跃点再按接口索引排序。使用 `MSFT_NetRoute` 默认创建活动和持久条目，查询和删除时明确选择持久存储，并比对接口、目的前缀、下一跳与路由跃点。

## MiDropExt

图形界面和终端共用[扩展操作映射](src/ops/midrop.rs)。全局刷新一次读取扩展状态，摘要置顶，版本、签名证书和发送客户端放在详情区。互传行只显示可执行的操作，无可用操作时保留原因提示。命令行仍可单独运行 `midrop status`。

[扩展工程](midrop/README.md)为 Windows 11 x64 提供文件、文件夹右键命令和 `StorageItems` 分享目标。它和 CLI、GUI 分开构建，最后作为内嵌资源一起交付。[客户端探测](src/patches/midrop/client.rs)区分旧机型的目录、独立互联和 6.0 的 `MiSmartShare` 组件。程序按用户选择发起一次分享，不运行常驻服务。

[证书信任](src/infra/certificate.rs)和[扩展部署](src/patches/midrop/deploy.rs)是独立操作。三端共用[确认计划](src/ops/midrop.rs)，展示发布者、有效期、SHA-256 和整机影响。确认后重新核对指纹与自签名，仅将内嵌的代码签名公钥证书添加到 `LocalMachine\TrustedPeople`，不替换现有证书。写入后重新打开证书库，逐字节对照 DER 并检查 Windows 证书链。用户取消时不写入任何内容。

应用前重新检查签名人的信任状态，验证通过才创建临时目录写入 MSIX。由 [Windows 包管理接口](src/infra/appx.rs)执行最终的包签名检查与当前用户注册。旧开发注册仅保留按目录和摘要回执清理的能力。还原不删除整机证书，不影响旧版 MiDrop Ext 或小米自带的原生菜单。

MIPCPlus 3.0.6 的注册包名为 `Higanoneko.MIPCPlus.MiDropExt`，使用独立的 COM 类和菜单标识。若检测到同一发布者的 `Higanoneko.MiPCM.MiDropExt`，先注册新版，再核对新包版本与健康状态、旧包完整身份。只有检查通过才移除旧包。若清理失败，下一次迁移只需重试清理。旧开发版回执和部署互斥锁保留原名，避免两代工具并发操作。

## 安装与卸载

两个产品共用[安装包命名和保存逻辑](src/install/download.rs)，由 [WinHTTP 下载器](src/infra/http.rs) 传输。只接收完整的 HTTP 200 响应，未声明长度时支持分块传输。下载到目标目录内的唯一临时文件，完成时禁止覆盖已经存在的目标。旧版互传扩展按包名和发布者通过 WinRT 移除，卸载后的服务清理直接使用 Windows 服务控制管理器。

[产品操作](src/ops/product.rs) 处理安装来源、安装目录共存检查和结果提示。安装包发现与安装策略分开处理。[候选扫描](src/install/installers.rs) 只查看同目录下的普通 `.exe` 文件，跳过工具本身，按文件名忽略大小写排序。管家和小爱分别匹配 `XiaomiPCManager` 与 `XiaoaiAgent` 子串。手选路径单独验证，不限制渠道和版本命名。

- [安装模块](src/install/pc_manager_installer.rs)负责产品识别和下载。误选文件名含 `XiaoaiAgent` 的安装包时会提示改用超级小爱入口。所有版本的管家和独立互联共用[安装启动器](src/patches/installer_launcher.rs)，不按文件名中的版本号分流。
- 启动器负责安装阶段的文件和机型设置。返回 PID 只表示启动成功。启动失败时尝试恢复原有内容，恢复失败时保留备份。启动后取消不会自动清理安装阶段设置。退出后只读取当前版本目录，读取失败与未找到安装分别报告。退出码 `0` 不能单独证明安装成功，`1641` 或 `3010` 提示重启，未获取到退出码时提示手动核实。
- [安装等待](src/install/wait.rs) 跟踪安装进程及其后代，排除已安装目录下启动的应用。引导程序退出后连续三次未观察到活动安装进程才结束等待。GUI 和 TUI 在后台操作返回后重新读取状态，失败或取消时同样刷新。安装器通过其他服务独立启动的任务可能不属于该进程树。
- 超级小爱使用独立安装器。临时文件恢复与安装后的目录探测分开，程序会在安装器退出后重新检查目标目录。相关维护仍使用 `xiaoai` 子命令。
- [产品卸载](src/uninstall/mod.rs) 先生成 `UninstallPlan` 供用户确认。执行前重新核对产品和版本目录，发现变化则中止。执行后核对主卸载器的退出结果及卸载器文件是否已移除。用户取消、非零退出或无法确认主卸载完成时终止后续清理。对子产品分别检查卸载结果，并保留无关产品的数据。只清理本次安装创建的登录检查。任务、服务和目录清理失败时合并报告异常项，保留互联恢复记录。MSIX 卸载是单独操作。

## 识别和安装诊断

[会话日志](src/install/diagnostics.rs)按事件记录安装识别和安装过程，三端通过[同一导出入口](src/ops/diagnostics.rs)保存 UTF-8 JSON。导出时复制当前快照，写入新文件，不覆盖同名记录。日志保留最近 512 条事件，事件数据按紧凑 JSON 计量，总预算 2 MiB。超出任一上限就淘汰最早的事件，`dropped_events` 给出淘汰数。单条数据超出预算时用 `omitted_bytes` 标记。

根对象包含 `schema_version`、`app_version`、平台、架构、导出时间和 `events`。每项含顺序号 `seq`、Unix 毫秒时间 `unix_ms`、事件名 `event`、原始字段 `data`。

| 事件 | 用途 |
| --- | --- |
| `discovery.*` | 工具所在目录的 EXE 名称、匹配产品、候选数和扫描错误。保留扫描到的前 128 个 EXE 及后续命中项，`omitted` 给出未列出的数量。 |
| `detection.*` | 产品根目录、选中版本、组件路径、可用功能和探测异常。`uninstall_entry` 表示使用卸载项指向的版本，`directory` 表示按版本目录选择。 |
| `detection.controls` | `source` 分为 `control_center`、`settings`、`phone_drive`。`applied` 和 `total` 统计该来源的本地改动与可识别项，`skipped` 记录跳过原因。手机盘状态不代表手机已连接。 |
| `download.*` | 下载目标目录、落盘路径、传输方式、传输结果、字节数、耗时和错误。 |
| `install.selection`、`install.request`、`install.validated`、`install.product`、`install.launch` | 命令行选包或取消、请求的产品、文件大小、名称匹配结果、解析路径和启动阶段。 |
| `process.started`、`process.root_exited`、`process.children`、`process.completed` | 引导进程 PID、退出时间、观测到的活动子孙进程 PID 变化、等待结束时取得的引导进程退出码。无法取得时为 `null`。 |
| `install.before`、`install.finished`、`install.after` | 对比安装前后的版本目录。任务的 `ok` 表示工具调用是否正常返回，仍需用户核实实际安装结果。出错时查看 `error.chain`、`os_code` 和 `io_kind`。 |

只记录工具自身观察到的字段，不读取安装器内部日志、其他进程命令行、环境变量集合或文件内容。下载 URL 不进入事件。导出保留原始本地路径，可能含用户名。每次 CLI 调用都是独立会话，需要在安装命令本身指定 `--debug-log` 才能导出该次安装过程。

## 构建与测试

在 Windows x64 上安装 rustup 和 MSVC 构建工具。[rust-toolchain.toml](rust-toolchain.toml) 固定本项目使用的 Rust 和 Cargo 版本。主程序与互传扩展共享 [Cargo.toml](Cargo.toml) 的 `workspace.package.version`。发版时同步更新 `Cargo.lock`、[MSIX 清单](midrop/AppxManifest.xml) 的四段版本和整合包安装说明。

[Windows 版本资源](resources/windows.rs)为 CLI、GUI、`MiDropShare.exe` 和 `mipcplus_midrop.dll` 写入同一版本。自建整合包时，[打包脚本](midrop/Build.ps1)在封装扩展和生成 ZIP 前分别核对文件原名、产品名、文件版本和产品版本。

完整内嵌构建还需要 PowerShell 7 和 Windows 11 SDK 中的 MakeAppx、SignTool。测试使用 Windows .NET Framework 的 `csc.exe` 在临时目录编译测试程序集。可执行文件位于 `target\release`，整合包位于 `target\releases`。只构建 CLI 时无需编译 Slint 界面。

```powershell
cargo fmt --all -- --check
cargo check --locked --lib --bin MIPCPlus_CLI --bin MIPCPlus_GUI
cargo check --locked --no-default-features --features cli --bin MIPCPlus_CLI
cargo check --locked --no-default-features --features gui --bin MIPCPlus_GUI
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
.\midrop\Build.ps1
```

- [控制中心集成测试](tests/control_center.rs) 从 [C# 样本](tests/fixtures/ControlCenter.cs) 生成 AnyCPU 和 x64 程序集。分别模拟含 6 项和 7 项判断的版本，检查跳过不兼容方法、重复应用、备份冲突和精确还原。样本中的方法数不是对厂商版本的假设。CLI 测试使用临时目录、`--no-kill` 和地区命令的 `--no-registry`。
- [互联测试](src/patches/continuity/tests.rs) 使用模拟服务和临时目录验证重试、冲突和恢复顺序。[任务身份测试](src/infra/scheduler.rs) 只构造内存中的 COM 定义。[登录自检测试](tests/logon.rs) 以离线对象验证固定脚本。测试不注册任务。
- 单独运行 `cargo test --locked --bin MIPCPlus_GUI -- tests::native_refresh_starts_no_child_processes --ignored --exact` 可以用本机只读状态和内存窗口检查启动、手动刷新和模拟操作后的刷新。Windows Job 累计进程数会计入瞬间退出的子进程。
- [地区测试](src/patches/locale/tests.rs) 和 [服务测试](src/infra/service.rs) 使用内存配置和模拟服务。测试包括地区切换、原值缺失、配置冲突、部分写入失败、服务原先停止及重启失败。
- [GUI 测试](src/ui/gui/tests.rs) 使用 Slint 软件渲染后端。设置 `MIPCM_GUI_SNAPSHOTS` 为输出目录后运行 `cargo test --locked --bin MIPCPlus_GUI` 可以保存中英文预览。[TUI 测试](src/ui/tui/app.rs) 使用内存终端，覆盖中英文换行、确认框、重复按键与工作线程退出。
- 外部厂商样本测试默认忽略。可通过 `MIPCM_CAMERA_FIXTURE` 指定旧版 `PcControlCenter.dll`，`MIPCM_AUDIO_FIXTURE` 指定音频文件目录，`MIPCM_PCC_FIXTURE` 指定独立互联的 `micont_rtm.dll`。用 `cargo test --locked --lib -- --ignored --list` 查看其他样本要求。

直接运行 `cargo build` 可以单独开发前端，未提供内嵌资源的构建只提供扩展状态和还原。PowerShell 7 下的 [Build.ps1](midrop/Build.ps1) 默认复用本地签名材料，只生成整合版。扩展内容未变且原包通过校验时无需重新签名。首次创建新身份需要显式指定 `-InitializeSigning`。已有签名包可用 `-SignedMsix`。构建时[校验包内容](midrop/Verify.ps1)，由 [build.rs](build.rs) 从实际签名中提取公钥证书，计算证书和 MSIX 的联合摘要。信任和部署前均会复核摘要。密钥保管、构建参数和 CI 配置见[扩展说明](midrop/README.md)。

6.0.2.47 已用临时副本验证控制中心、设置页、鼠标快捷键的组合及还原。额外测试通过 `MIPCM_SETTINGS_FIXTURE` 指定版本目录、`MIPCM_HOTKEY_FIXTURE` 指定 `main.js`。合成行为测试需要 Node.js。实机验收仍需分别检查设置开关、文件传输、剪贴板双向传输、服务运行状态及还原效果。6.0.0.39 的实机结果和 6.0.2.30 的离线记录来自 Gosoki 上游。

## 致谢

- [cnbluefire 的 MiDropShellExtForWindows11 及其 Fork](https://github.com/Higanoneko/MiDropShellExtForWindows11/tree/efa8195f3978ce969ed047ddd2a809273c63f15e)提供了旧版小米互传的兼容思路及消息格式。相关说明和 MIT 许可见 [NOTICE](midrop/NOTICE.txt)。

- Coolapk @Na1veMagic 提供了地区伪装的实现思路。
- @ChsBuffer 提供了设备伪装使用的 `msimg32.dll`。
- 感谢提供超级小爱专用 `userenv.dll`、整理安装补丁教程并完成实机验证的社区用户
