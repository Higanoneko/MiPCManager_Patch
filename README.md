![Banner](assets/MiPCPlus_Banner.png)

# MIPCPlus

小米电脑管家与小米互联互通增强工具。支持 Windows 上的跨设备互联、小米互传、超级小爱安装和维护。可以使用图形界面、终端菜单或命令行。

[下载最新版](https://github.com/Higanoneko/MIPCPlus/releases/latest) · [构建状态](https://github.com/Higanoneko/MIPCPlus/actions/workflows/release.yml) · [技术说明](TechnicalIntroduce.md) · [2.0 归档](https://github.com/Higanoneko/MIPCPlus/tree/archive/2.0)

**MIPCPlus 3.0.6 将「手机查看电脑」和「电脑查看手机」分成了两个可单独选择的文件服务选项。** 管家 6.0 的功能解锁不改机型，驱动和性能调整仍随设备显示。启动和刷新状态直接使用 Windows 接口。

原项目 `MiPCManager_Patch` 从 3.0 起更名为 MIPCPlus，主线位于 `main`。旧版恢复记录和 `.orig.bak` 备份可继续使用。升级前请阅读[迁移说明](#从-2x-或其他工具迁移)。

![6.0 图形界面预览，使用模拟安装信息](assets/MIPCPlus_GUI_3.png)

*上图使用模拟的 6.0.2.47 安装信息，展示部分功能已应用时的界面。*

## 选择功能

| 遇到的情况 | 建议操作 | 适用范围 |
| --- | --- | --- |
| 控制中心没有 AI 降噪、智能跟踪拾音等入口，或字幕转录打不开 | 应用「功能解锁」，重新打开管家 | 完整版 6.0，仍需硬件、驱动和相关组件支持 |
| 手机上找不到电脑文件 | 勾选「文件服务（手机查看电脑）」，重开管家，在「设备互联 → 更多功能」里开启文件服务 | 完整版 6.0，[设置页覆盖情况](docs/SettingsFeatures.md) |
| 想在电脑上查看手机文件 | 查看「文件服务（电脑查看手机）」的状态 | 实验性选项，面向 6.0.2.47 的组件布局。仍需文件服务组件、虚拟文件系统驱动、设备连接和手机授权，尚未验证实际挂载 |
| 想从新版右键菜单或系统分享面板发送文件 | 在「小米互传」中核对并信任证书，再点「添加入口」 | Windows 11 x64，需安装管家或独立互联 |
| 手机复制能在电脑粘贴，反过来不行，且两端地区不同 | 在「互联地区」填写手机的两位地区代码并应用 | 完整版 6.0，不改 Windows 的国家或地区 |
| 开机后同一局域网里找不到手机，重开管家也无效 | 先检查「局域网互联」状态，再按需修复服务启动顺序 | 管家或装有 `micont_service` 的独立互联 |
| 旧版管家或独立互联需要指定地区 | 使用同一个「互联地区」入口，工具会识别旧方案 | 5.x、PcContinuity、HyperConnect |
| 想用鼠标中键、右键或侧键作快捷键 | 应用「鼠标快捷键」 | 有兼容设置页的完整版 |
| 音频流转需要指定无线或有线网卡 | 在「音频流转」选择 WiFi 或 LAN | 有兼容音频组件的完整版 |
| 旧版摄像头被误报不可用 | 选择「摄像头弹窗」 | 旧版管家，6.0 隐藏 |
| 需要手动设置或还原机型 | 选择「设备伪装」 | 完整版管家，独立于「功能解锁」 |
| 需要安装或维护超级小爱 | 选择安装包，或对已安装版本应用、还原补丁 | 独立探测超级小爱安装目录 |

## 快速开始

1. 下载并解压 Release 中的 Windows x64 整合包。保存正在处理的工作，打开 `MIPCPlus_GUI.exe`，先查看左侧的安装位置和状态。发布构建包含管理员清单，Windows 可能显示 UAC 提示。
2. 选择需要的操作。地区示例为 `CN`、`JP`、`US`，默认值为 `CN`。两端地区一致时通常无需应用地区覆盖。
3. 等待操作结束，查看日志。操作中窗口会阻止关闭，请在结束后再次关闭。撤销时使用对应的「还原」或「还原所选」。操作可能关闭相关进程，按日志提示重新打开应用。

无参数运行 `MIPCPlus_CLI.exe` 进入终端菜单。用方向键选中项目和按钮，按 `Enter` 执行。在互联地区行按 `C` 编辑地区，`S` 查看状态，`R` 刷新，`Q` 退出。

打开「功能解锁 → 选择功能…」，勾选要改动的项目，再点「应用所选」或「还原所选」。每次进入均默认不勾选，右侧的「已应用」表示当前状态。文件服务的两个方向可以分别勾选。终端二级菜单用 ↑↓ 移动、空格勾选，`S` 全选或清空，`A` 应用，`R` 还原，`Esc` 返回。

下载后可用 `Get-FileHash .\MIPCPlus_v*_x64.zip -Algorithm SHA256` 核对发布页上的整包摘要。两个主程序自身未签名，内嵌的互传扩展单独签名。只使用其他功能时无需安装证书。

### 电脑管家 6.0 命令

以下命令可以在 PowerShell 中按需单独执行。`status` 只读，`apply` 应用，`revert` 还原。MIPCPlus 在启动、刷新、下载、调整路由和管理任务时直接调用 Windows 接口。只有启用「登录后自检」时，Windows 才会在用户登录后运行该项固定的 PowerShell 脚本。

```powershell
.\MIPCPlus_CLI.exe status
.\MIPCPlus_CLI.exe control-center status
.\MIPCPlus_CLI.exe control-center apply --feature RemoteFileManager,MeetingAssistant
.\MIPCPlus_CLI.exe locale status
.\MIPCPlus_CLI.exe locale apply --region CN

# 需要撤销时选择对应的命令
.\MIPCPlus_CLI.exe locale revert
.\MIPCPlus_CLI.exe control-center revert --feature RemoteFileManager
```

`--feature` 使用 `control-center status` 列出的英文标识，可重复指定或用逗号分隔。`RemoteFileManager` 对应手机查看电脑，`PhoneDrive` 对应电脑查看手机。**省略 `--feature` 会处理全部兼容项，包括可用的手机盘组件。** 已有脚本只想调整部分功能时，请显式列出标识。空值、未知标识和明确指定的不可用项会中止本次操作。

`control-center status` 分开统计控制中心、设置页和手机盘组件。例如 `7/7`、`0/9`、`0/1` 表示只应用了七个控制中心判断。数量随版本而异。手机盘显示 `1/1` 只说明本地文件已修改，盘符和访问权限请在资源管理器中确认。

设置页有文件服务、会议助手、异常修复、磁盘空间不足提醒、触控板、小米网络模组、AI 屏幕亮度、屏幕触控和 NumLock 通知九组。可见性与实际可用性分开，补丁不自动打开文件服务，不授予相机权限，也不替代硬件检测。「鼠标快捷键」共用同一份脚本，可以单独还原。

自动探测结果不符时，可显式传入 `--dll`。两个文件位于不同的目录。以下示例的版本号请换成实际版本。

```powershell
$version = 'C:\Program Files\MI\XiaomiPCManager\6.0.2.47'
.\MIPCPlus_CLI.exe control-center status --dll "$version\XiaomiPCManager.dll"
.\MIPCPlus_CLI.exe locale status --dll "$version\MiSmartShare\micont_rtm.dll"
```

- `--no-kill` 跳过自动关闭进程和停止服务。文件仍被占用时，请先手动关闭相关应用。
- `locale apply --no-registry` 只修改 DLL，不写地区值。`locale revert --no-registry` 还原文件并留下现有配置。一般使用默认行为即可。
- 完整版 6.0 修改地区时，工具会尝试停止原先正在运行的 `micont_service`，完成后恢复其运行状态。原先停止的服务不会被主动启动。

### Windows 11 小米互传

完整构建把 MiDropExt 嵌入 CLI 和 GUI。文件或文件夹可通过 Windows 11 新版右键菜单「使用小米互传发送」或系统分享面板「小米互传」交给本机客户端。选择目标设备和确认传输仍在小米软件中完成。扩展只处理有本地路径的文件和文件夹，支持多选。

```powershell
.\MIPCPlus_CLI.exe midrop status
.\MIPCPlus_CLI.exe midrop trust
.\MIPCPlus_CLI.exe midrop apply

# 仅在要移除当前用户的扩展时执行
.\MIPCPlus_CLI.exe midrop revert
```

点击右上角「刷新」后，在左侧「安装状态」查看小米互传的版本、证书和客户端信息。终端按 `S` 查看。互传行的按钮表示下一步操作。首次使用自签整合版时，在「小米互传」选择「安装证书」。请先核对可信发布渠道的 SHA-256 指纹，再点「确认信任」。终端界面需按 Y，命令行需在交互式终端运行 `midrop trust` 并输入 `y`。不确定时请取消。

- **信任范围**为本地计算机的「受信任的人」，需要管理员权限，影响所有用户。同一证书签名的其他应用也可能受信任。工具只导入内嵌的公钥证书，不从旁边的文件读取证书，也不向根证书库写入。详见[安装说明](midrop/Install.zh-CN.txt)。
- **添加入口**是单独的操作。确认信任后再点「添加入口」，仅为当前用户注册。未通过签名检查前不释放扩展文件，开启开发者模式也不会跳过检查。后续使用相同签名证书的版本无需重复信任。
- **移除入口**仅移除工具添加的右键和系统分享入口，保留小米原生菜单和整机证书。若所有用户均不再需要，可在 `certlm.msc` 核对证书后手动移除。工具不会强制重启资源管理器。
- **从 MiPCM 3.0 测试版升级**时选择「迁移入口」，或运行 `midrop apply`。程序先注册并验证 MIPCPlus 的入口，再移除 MiPCM 的入口。遇到旧包清理失败，可以再次迁移。两版使用同一证书时无需重新信任。
- **独立版 MiDrop Ext** 由 cnbluefire 开发，和小米自带的 `MiDropShellExt.dll` 分开管理。独立版已注册时，只有「卸载旧版 MiDrop Ext」或 `uninstall msix` 会单独移除它并重启资源管理器。`midrop revert` 只移除 MIPCPlus 和 MiPCM 注册的入口。
- **客户端兼容**优先使用小米注册的发送命令。旧版缺少该命令时，使用原项目的兼容消息。4.x、5.x、自定义安装位置、PcContinuity 和 HyperConnect 已有路径测试，实际发送仍需对应客户端支持。详见[实现和验证说明](midrop/README.md)。

### 从 2.x 或其他工具迁移

- 若 6.0 已应用旧地区补丁，先执行 `locale revert` 还原 `XCN`，再按需应用新方案。遇到旧补丁提示时请勿叠加修改。
- 「设备伪装」由用户单独应用或还原。应用或还原 6.0 的「功能解锁」不会更改机型，也不会删除已有的设备代理。
- 本工具的原始备份名以 `.orig.bak` 结尾。其他工具的 `.bak` 不会被接管。若出现「需恢复」「外部修改」或备份不匹配，请保留文件与日志，先用原工具还原，或通过官方安装程序修复。不要用旧版本的 DLL 覆盖升级后的文件。

### 局域网互联

先确认手机和电脑已登录同一小米账号、网络可互通。若只有开机后无法发现手机，可先运行 `continuity status` 查看当前进程是否出现初始化超时。互联服务修复独立于地区、控制中心和机型，不会自动随这些功能启用。

```powershell
.\MIPCPlus_CLI.exe continuity status
.\MIPCPlus_CLI.exe continuity apply
.\MIPCPlus_CLI.exe continuity apply --no-restart --no-logon-guard
.\MIPCPlus_CLI.exe continuity revert
```

上面两条应用命令任选其一。图形界面可分别勾选「本次重启服务」和「登录后自检」。终端菜单选中「局域网互联」后，按 **N** 和 **G** 切换对应选项，按 Enter 执行。

- 默认应用会设置互联服务延迟启动，保留原有依赖，并按顺序重启之前运行的服务。现有连接可能短暂中断。加 `--no-restart` 跳过当次重启，也可用于还原。
- 默认应用还会为当前用户创建可见的 Windows 计划任务 `\MIPCPlus_ContinuityLogonGuard`。若已有匹配本次安装的 `\MiPCM_ContinuityLogonGuard`，则沿用旧任务，避免重复运行。它在登录 15 秒后以该用户的最高可用权限运行系统 PowerShell，只有当前服务进程连续两次显示登录初始化异常才尝试恢复。未找到日志或已主动退出登录时跳过。加 `--no-logon-guard` 可不创建该任务，并移除本次安装已有的自检。仅加 `--no-restart` 仍会启用登录检查。
- 还原使用安装根目录下的 `.mipcm_continuity_services` 记录，保留用户后续修改和不属于本次安装的任务。不要手工删除未完成的恢复记录。若自动探测结果冲突，用 `--dir` 指定安装根目录，应用和还原应使用同一路径。

### 其他功能

```powershell
.\MIPCPlus_CLI.exe hotkey apply
.\MIPCPlus_CLI.exe hotkey revert
.\MIPCPlus_CLI.exe audio apply --mode wifi
.\MIPCPlus_CLI.exe audio apply --mode lan
.\MIPCPlus_CLI.exe audio revert
.\MIPCPlus_CLI.exe --help
```

无线音频模式默认尝试配置 Wi-Fi 本地子网优先路由。仅切换广播模式时，可加 `--no-wifi-local-route`。有线模式和音频还原会尝试清理本工具记录的路由。

机型表维护在 [devicelist.yaml](src/devicelist/devicelist.yaml)，首项为默认值。完整版管家可以手动选择机型。摄像头弹窗补丁仅旧版提供。独立互联按实际安装情况提供地区设置和局域网互联修复，超级小爱独立维护。

## 导出识别和安装日志

遇到识别不到安装包、安装卡住或版本不对时，先在同一个 MIPCPlus 窗口里复现问题，再导出 JSON。怀疑文件名匹配有问题时，把安装包放在工具旁边并点「刷新」。

- **图形界面**在「运行日志」旁点「导出调试日志」。安装等待窗口也能直接导出，安装结束后可以再存一份对照。
- **终端菜单**在「安装」或「日志」页按 `E`，文件保存在工具旁，日志会显示路径。
- **命令行**在对应命令里加 `--debug-log`，使用新文件名。失败时仍会尝试导出，并保留原来的失败退出状态。

```powershell
# 只读探测，不启动安装器
.\MIPCPlus_CLI.exe status --debug-log .\detection.json

# 以下两条会实际启动安装器，按需选择一条，换成自己的安装包路径
.\MIPCPlus_CLI.exe install --installer .\XiaomiPCManager.exe --debug-log .\manager.json
.\MIPCPlus_CLI.exe xiaoai install --installer .\XiaoaiAgent_Setup.exe --debug-log .\xiaoai.json
```

日志记录候选文件名和匹配结果、版本目录选择依据、安装前后探测、进程号、退出码和错误链。默认仅在本次进程的内存中保留，退出或点击「清空日志」后清除，已导出的文件不受影响。不会自动上传。**文件包含本机路径和工具目录中的 EXE 文件名，分享前请检查用户名等个人信息。** 详见[日志字段说明](TechnicalIntroduce.md#识别和安装诊断)。

## 安装和卸载

把安装包放到工具旁边，刷新后即可选择。只检查文件名，忽略大小写。管家匹配含 `XiaomiPCManager` 的 `.exe`，小爱匹配含 `XiaoaiAgent` 的 `.exe`，独立互联沿用 `小米互联` 或 `HyperConnect`。例如 `XiaomiPCManager.exe`、`XiaoaiAgent_master_3.5.0.304.exe`、`vJ_O_XiaoaiAgent_3.0.4.289_988cf645.exe` 都能识别。

图形界面从下拉列表选包，或手动浏览、输入 URL。终端安装页按 ↑↓ 选择并按 Enter 启动。命令行 `install` 与 `xiaoai install` 在只有一个候选时直接启动，多个时列出供选择，也可用 `--installer` 或 `--url` 指定来源。手选文件名不含 `XiaoaiAgent` 的小爱安装包时仅普通启动，安装完成后可单独应用小爱补丁。

**请只选择你信任的安装包。** 管家入口会把手动指定且无法识别的安装包当作管家处理。若文件名含 `XiaoaiAgent`，工具会提示改用超级小爱入口。

安装管家或独立互联时，工具会在安装包旁写入 `msimg32.dll`，设置安装阶段机型，并将该文件加载到安装器中。这些文件和设置可能在安装器退出后保留。工具会重新读取版本目录，不会据此向运行目录自动写入文件。若提示需要重启，请先重启，再刷新状态并核实版本。

管家、独立互联和小爱的安装任务会等待安装器及其可追踪的安装子进程退出。图形界面和终端随后自动刷新状态，取消或报错后也会刷新。退出并不保证安装成功，升级取消后可能仍显示原版本，请核实安装器提示和版本目录。超级小爱操作结束后，按提示重启电脑。

卸载完整版管家或独立互联时，先核对确认窗口中的产品和版本目录。确认后如果检测到产品或版本目录变化，工具会停止卸载，刷新后再确认即可。确认主程序已卸载后，工具才清理对应的登录检查、服务和临时文件。清理失败时会列出异常项，并保留仍在目录中的恢复记录。

## 验证范围

- 已在 6.0.2.47 的临时副本上验证 7 项控制中心判断和 9 组设置入口，包含旧补丁升级、快捷键叠加和逐字节还原。真实硬件与各项服务的可用性仍需分别确认。
- 已在 Windows 11 实机从 MiPCM 3.0.1 迁移到 MIPCPlus 3.0.0，核对文件与文件夹右键命令的图标、系统分享入口及重复应用结果。尚未做手机端实际收发测试。
- Rust 版本使用合成 .NET 程序集、临时文件、模拟注册表和服务验证应用、重复应用及还原。另对旧版摄像头、音频和独立互联样本做了离线测试。
- 在临时目录与模拟注册表上验证了 5.8、6.0 和 7.x 版本目录的机型操作。手机盘使用合成文件验证了重复应用、备份冲突和还原。本轮没有运行真实安装包或验证手机挂载。
- 局域网互联经过模拟服务、日志和登录任务测试，未在用户设备上更改启动配置、注册计划任务或验证实际手机发现效果。
- [Gosoki 原方案](https://github.com/Gosoki/xiaomi-pcmanager-patch/tree/9587461b101b853a49cfe9ed4ec70027fad39819) 的作者记录了 6.0.0.39 的实机结果和 6.0.2.30 的离线检查。Rust 版本还需单独做实机联调。

软件更新可能覆盖补丁。修改后的文件也可能无法通过原始数字签名校验。

开发者可查阅[技术说明](TechnicalIntroduce.md)了解版本选择、操作流程、备份与测试。

## 致谢

- 感谢 [LimitKnow 的 PR #18](https://github.com/Higanoneko/MIPCPlus/pull/18) 提供互联启动竞态分析、修复思路及兼容性案例。
- 感谢 cnbluefire 的 [MiDropShellExtForWindows11](https://github.com/Higanoneko/MiDropShellExtForWindows11) 提供旧版互传兼容方案。相关许可见 [NOTICE](midrop/NOTICE.txt)。
- [Gosoki / xiaomi-pcmanager-patch](https://github.com/Gosoki/xiaomi-pcmanager-patch) 为 6.0 控制中心和互联地区适配提供了思路。
- Coolapk @Na1veMagic 提供了地区伪装的实现思路。
- @WWW4R4E 在 [Mi-transfer-station](https://github.com/WWW4R4E/Mi-transfer-station) 提供的 CecilDll 为摄像头补丁打下基础。
- @ChsBuffer 提供了设备伪装使用的 `msimg32.dll`。
- @FarMounTAI 提供了超级小爱专用的 `userenv.dll`。

## 免责声明

本工具所用图标归北京小米移动软件有限公司所有，受相关版权法律保护。未经授权，禁止任何形式的复制、分发、展示或使用这些图标。

本工具仅供学习和研究使用，作者不对因使用本工具而导致的任何直接或间接损失承担责任。使用者应自行承担使用本工具的风险，并确保其行为符合当地法律法规。
