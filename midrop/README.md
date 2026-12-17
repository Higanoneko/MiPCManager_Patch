# MiDropExt

MiPCM Patch 3.0 中的 Windows 11 x64 扩展，为文件、文件夹和多选提供「使用小米互传发送」命令，同时接入系统分享面板。安装用的图形界面或命令行可以在注册后退出。文件选择与发给哪台设备仍由用户决定。

## 三种组件

| 组件 | 负责的工作 | 由谁管理 |
| --- | --- | --- |
| 小米的 `MiDropShellExt.dll` | 电脑管家的原生 Explorer 发送命令 | 小米安装器。6.0.2.47 的安装配置将它列在 `MiSmartShare` 下 |
| [旧版 MiDrop Ext](https://github.com/Higanoneko/MiDropShellExtForWindows11/tree/efa8195f3978ce969ed047ddd2a809273c63f15e) | 独立的 Windows 11 分享扩展，包名为 `5f71dad9-3e77-4ada-9fad-12c2e761288f` | 系统设置或 `uninstall msix` |
| 此目录中的 Rust 实现 | 新菜单与文件分享目标，包名为 `Higanoneko.MiPCM.MiDropExt` | 3.0 的 `midrop status`、`midrop apply`、`midrop revert` |

旧版扩展已安装时会阻止重复注册。确认要迁移后再单独卸载旧版。内嵌版不接管小米的 DLL、旧版的目录、证书或包身份。它只做小米互传，不包含华为或荣耀的扩展。

## 发送路径

1. [COM 服务器](src/shell.rs) 在系统代理进程中提供 [IExplorerCommand](https://learn.microsoft.com/windows/apps/desktop/modernize/integrate-packaged-app-with-file-explorer)。[应用清单](AppxManifest.xml) 声明文件、目录和 [StorageItems 分享目标](https://learn.microsoft.com/windows/apps/develop/windows-integration/integrate-sharesheet-receive)。菜单构建时不枚举小米进程，不唤起客户端。
2. 用户点击菜单后，扩展通过匿名管道把 UTF-16 路径传给同目录的 `MiDropShare.exe`。系统分享通过 WinRT 读取文件和文件夹。两种来源都要求完整、有效的路径。拒绝空选择、相对路径、截断数据和超过 512 Ki 个 UTF-16 单元的清单。路径不进入子进程命令行，也不写入缓存文件。
3. [客户端定位](../src/patches/midrop/client.rs) 识别 4.x、5.x 以来的两组 COM 注册项。先检查本机安装，再查当前用户的本地安装路径，最后尝试默认安装目录。当前用户的注册信息只用来定位客户端。6.0 的启动器在版本根目录，`MiSmartShareHost.exe` 在组件目录。独立客户端支持 `MiPcContinuity.exe` 和 `HyperConnect.exe`，后者会从 `native-interconnect` 向上查找启动器，不要求固定子目录层级。
4. 原生文件和文件夹处理器均匹配时，普通用户进程将选择还原成 `IShellItemArray`，调用[小米已注册的命令](src/dispatch.rs)。若客户端明确禁用命令或已调用过发送，不再走第二条路径。没有对应命令的旧版使用[兼容消息](src/dispatch/compatibility.rs)，核对接收窗口所属程序的完整路径，必要时启动客户端并限时等待。命令已交接只代表发送请求已经交给客户端。
5. 兼容约定参考 cnbluefire 的 [XiaomiPcManagerHelper.cs](https://github.com/Higanoneko/MiDropShellExtForWindows11/blob/efa8195f3978ce969ed047ddd2a809273c63f15e/src/MiDrop.Core/XiaomiPcManagerHelper.cs)，保留了 [MIT 声明](NOTICE.txt)。

## 构建和注册

在仓库根目录使用 Windows x64、MSVC、稳定版 Rust 和 Windows 11 SDK。

```powershell
# 先用 SDK 校验清单，再把扩展编进两个前端
.\midrop\Build.ps1

# 只生成扩展和供签名的 target\midrop\MiDropExt.msix
.\midrop\Build.ps1 -ExtensionOnly

# PowerShell 7，本地自签 Release，同时生成独立扩展和内嵌扩展的主程序
.\midrop\Build.ps1 -SelfSigned

# 仅生成本地自签扩展，无需编译 CLI 和 GUI
.\midrop\Build.ps1 -SelfSigned -ExtensionOnly

# 使用已单独签名并受本机信任、清单与源码一致的包
.\midrop\Build.ps1 -SignedMsix '.\signed\MiDropExt.msix'
```

- 开发构建使用 [Windows 开发注册](https://learn.microsoft.com/windows/apps/dev-tools/winapp-cli/security)。系统需要已启用开发者模式。文件保存在当前用户的 `%LOCALAPPDATA%\Higanoneko.MiPCM.MiDropExt`，期间应保留这个目录。还原先注销，再按 SHA-256 回执清理本工具的文件，保留目录下的其他内容。
- 正式分发需使用受信任的 MSIX 签名。发布者应与清单一致。工具不导入根证书或更改系统策略。Git 提交签名与应用包签名彼此独立。[Windows 的未签名测试包](https://learn.microsoft.com/windows/msix/package/unsigned-package)涉及所有用户，本工具不使用该安装路径。
- 安装和还原只处理当前用户，不强制结束资源管理器。如果菜单尚未更新，请手动重启资源管理器或重新登录。管家升级后再次发送时会重新定位客户端。开发文件被修改时先核对状态，勿使用其他版本的文件覆盖。
- 单独运行 `cargo build` 不会递归编译辅助程序。调试已有开发布局可先设置 `$env:MIPCM_MIDROP_PAYLOAD=(Resolve-Path 'target/midrop/layout').Path`，再运行 `cargo run --locked --bin MiPCM_CLI -- midrop status`。

### 本地自签 Release

每次构建在 `target\midrop\release-<版本>-<UTC 时间>\` 生成独立目录。两种压缩包使用同一个 MSIX 和同一张证书，选择其中一个即可。

| 压缩包 | 使用方式 |
| --- | --- |
| `MiDropExt_v<版本>_x64.zip` | 解压后核对证书，再双击 `MiDropExt.msix` 安装 |
| `MiPCM_Patch_v<版本>_x64.zip` | 在「小米互传」中查看状态、应用或还原。GUI 和 CLI 内嵌相同的自签 MSIX，两个主程序自身未签名 |

[本地签名脚本](LocalRelease.ps1)使用 Windows SDK SignTool 和一次性的不可导出密钥，仅签署本次 MSIX。它核对签名、随包公钥证书与构建输入，释放临时密钥，给每个压缩包写入 SHA-256 清单。证书限代码签名，有效期一年，未添加时间戳。后续重新构建会生成不同证书。[Microsoft 的签名说明](https://learn.microsoft.com/windows/msix/package/signing-package-overview)列出了正式分发和时间戳方案。

使用前按[安装说明](Install.zh-CN.txt)从可信来源核对 `MiDropExt.cer` 的 SHA-256。确认来源后，可由管理员手动将证书导入本地计算机的「受信任的人」。这会影响整台计算机上的所有用户。[Microsoft 安装排查说明](https://learn.microsoft.com/windows/msix/app-installer/troubleshoot-appinstaller-issues)说明了计算机证书存储的要求。工具只读核对完整证书，Windows 在部署时独立验证签名。此路径无需开启开发者模式。卸载扩展保留证书。

## 验证

```powershell
cargo test --locked -p mipcm-midrop
cargo test --locked --lib -- midrop appx
```

测试覆盖 COM 引用计数、Shell 选择、匿名管道、Windows 隐藏测试窗口、接收者身份、模拟包注册失败回滚及受控清理。下列兼容测试使用临时目录、模拟注册表和测试窗口，不向真实客户端发送文件。

| 客户端 | 定位依据 | 测试覆盖 |
| --- | --- | --- |
| 管家 4.x | 旧版注册项 | 自定义目录、较新注册项失效时回退。菜单 DLL 已移除时，最后尝试仍存在的启动器 |
| 管家 5.x | 新版注册项 | 含空格及中文的目录、无原生命令时选用兼容消息 |
| 管家 6.0 | 版本目录和 `MiSmartShare` | 区分启动器与接收进程，校验原生命令 |
| PcContinuity | `MiPcContinuity.exe` | 用户级安装、没有完整管家和菜单 DLL 时定位客户端 |
| HyperConnect | `HyperConnect.exe` | 标准布局和其他层级的 `native-interconnect` |

兼容范围取决于小米客户端是否仍提供原生命令或兼容消息窗口。这里的版本号指小米软件，系统仍要求 Windows 11 x64。

实机验收应分别核对新版菜单、系统分享、同名文件跨目录多选、客户端未启动时的响应，以及还原后小米原生入口是否保留。
