# MiDropExt

MIPCPlus 3.0 中的 Windows 11 x64 扩展，为文件、文件夹和多选提供「使用小米互传发送」命令，同时接入系统分享面板。安装用的图形界面或命令行可以在注册后退出。文件选择与发给哪台设备仍由用户决定。

## 区分扩展

| 组件 | 负责的工作 | 由谁管理 |
| --- | --- | --- |
| 小米的 `MiDropShellExt.dll` | 电脑管家的原生 Explorer 发送命令 | 小米安装器。6.0.2.47 的安装配置将它列在 `MiSmartShare` 下 |
| [旧版 MiDrop Ext](https://github.com/Higanoneko/MiDropShellExtForWindows11/tree/efa8195f3978ce969ed047ddd2a809273c63f15e) | 独立的 Windows 11 分享扩展，包名为 `5f71dad9-3e77-4ada-9fad-12c2e761288f` | 系统设置或 `uninstall msix` |
| MiPCM 3.0 测试版 | 改名前的内嵌扩展，包名为 `Higanoneko.MiPCM.MiDropExt` | 在新版中选择「迁移入口」或运行 `midrop apply` |
| 此目录中的 Rust 实现 | 新菜单与文件分享目标，包名为 `Higanoneko.MIPCPlus.MiDropExt` | 3.0 的 `midrop status`、`midrop trust`、`midrop apply`、`midrop revert` |

独立版 MiDrop Ext 已安装时会阻止重复注册，需单独卸载。内嵌版不接管小米的 DLL 或独立版的目录、证书与包身份。它只处理小米互传。

MiPCM 3.0 测试版可直接迁移。工具先注册 MIPCPlus，再确认新包版本、状态和旧包身份，最后移除 MiPCM 的入口。新包注册失败时仍能使用旧包。若新旧包同时存在，重试「迁移入口」即可继续清理。迁移过程不强制重启资源管理器。

## 互传图标

小米电脑管家 6.0.2.47 的经典右键菜单为文件和文件夹返回同一个 `MiSmartShare\Assets\midrop_logo.ico`。MIPCPlus 的 Windows 11 右键菜单和 `MiDropShare.exe` 使用这份[多尺寸 ICO](../assets/MiDrop.ico)，系统分享入口使用从中原样取出的 [256 × 256 PNG](../assets/MiDrop.png)。两份资源都随扩展签名，打开菜单时不需要查找小米安装目录。MIPCPlus 主程序仍使用原图标。

「移除入口」只处理本工具添加的 Windows 11 右键菜单和系统分享入口。小米在「显示更多选项」中注册的命令仍由它自己的安装程序管理。

## 发送路径

1. [COM 服务器](src/shell.rs) 在系统代理进程中提供 [IExplorerCommand](https://learn.microsoft.com/windows/apps/desktop/modernize/integrate-packaged-app-with-file-explorer)。[应用清单](AppxManifest.xml) 声明文件、目录和 [StorageItems 分享目标](https://learn.microsoft.com/windows/apps/develop/windows-integration/integrate-sharesheet-receive)。菜单构建时不枚举小米进程，不唤起客户端。
2. 用户点击菜单后，扩展通过匿名管道把 UTF-16 路径传给同目录的 `MiDropShare.exe`。系统分享通过 WinRT 读取文件和文件夹。两种来源都要求完整、有效的路径。拒绝空选择、相对路径、截断数据和超过 512 Ki 个 UTF-16 单元的清单。路径不进入子进程命令行，也不写入缓存文件。
3. [客户端定位](../src/patches/midrop/client.rs) 识别 4.x、5.x 以来的两组 COM 注册项。先检查本机安装，再查当前用户的本地安装路径，最后尝试默认安装目录。当前用户的注册信息只用来定位客户端。6.0 的启动器在版本根目录，`MiSmartShareHost.exe` 在组件目录。独立客户端支持 `MiPcContinuity.exe` 和 `HyperConnect.exe`，后者会从 `native-interconnect` 向上查找启动器，不要求固定子目录层级。
4. 原生文件和文件夹处理器均匹配时，普通用户进程将选择还原成 `IShellItemArray`，调用[小米已注册的命令](src/dispatch.rs)。若客户端明确禁用命令或已调用过发送，不再走第二条路径。没有对应命令的旧版使用[兼容消息](src/dispatch/compatibility.rs)，核对接收窗口所属程序的完整路径，必要时启动客户端并限时等待。命令已交接只代表发送请求已经交给客户端。
5. 兼容约定参考 cnbluefire 的 [XiaomiPcManagerHelper.cs](https://github.com/Higanoneko/MiDropShellExtForWindows11/blob/efa8195f3978ce969ed047ddd2a809273c63f15e/src/MiDrop.Core/XiaomiPcManagerHelper.cs)，保留了 [MIT 声明](NOTICE.txt)。

## 安装与还原

3.0 只分发内嵌扩展的主工具。GUI 和 CLI 各自携带完整的签名 MSIX 和对应公钥证书，任选一个即可。工具不会从工作目录读取或导入外部证书。完整步骤见[安装说明](Install.zh-CN.txt)。

1. 点击「刷新」后查看「安装状态」，在终端按 `S` 或运行 `midrop status`。先核对软件来源和签名证书的 SHA-256 指纹。从使用一次性证书的旧版升级时，需要重新核对指纹。
2. 自签名版本选择「安装证书」并再次确认。终端界面必须完整显示确认信息后才能按 Y。命令行运行 `midrop trust`，需要交互式输入 `y`，不能用参数或管道跳过确认。此操作只安装证书。
3. 确认信任后选择「添加入口」或运行 `midrop apply`。只有签名校验通过才会临时写出 MSIX，交由 Windows 为当前用户注册。无需开发者模式。若菜单未刷新，请手动重启资源管理器或重新登录。
4. 选择「移除入口」或运行 `midrop revert`。旧开发版遗留文件只按安装回执清理，保留其他内容。切换不同版本时，如提示已注册其他版本，请先移除入口再重新添加。使用同一证书时无需重复信任。

按 [Microsoft 的自签名包要求](https://learn.microsoft.com/windows/msix/package/create-certificate-package-signing)，工具只向本地计算机「受信任的人」添加该张公钥证书。信任会影响所有用户，同证书签名的其他应用也可能受信任。证书仅用于代码签名，不具有 CA 资格，不会加入根证书库。还原扩展会保留此证书。确认所有用户都不再使用后，可在 `certlm.msc` 中核对并移除它。

## 构建整合版

需要 Windows x64、MSVC、稳定版 Rust、PowerShell 7 和 Windows 11 SDK。以下命令从仓库根目录运行。

```powershell
# 正常发版，复用已有签名身份
.\midrop\Build.ps1 -SelfSigned

# 仅新发布者首次初始化，在仓库之外指定自己的专用目录
.\midrop\Build.ps1 -InitializeSigning -SigningDirectory 'D:\Signing\MIPCPlus'

# 继续使用自定义目录
.\midrop\Build.ps1 -SigningDirectory 'D:\Signing\MIPCPlus'

# 已在其他机器完成签名，构建机只需要包和对应公钥证书
.\midrop\Build.ps1 -SignedMsix '.\signed\MiDropExt.msix' -PublicCertificate '.\signed\MiDropExt.cer'
```

- [构建脚本](Build.ps1)默认复用 `D:\WorkFiles\AppSignature\Windows` 下的 `MiDropExt.cer` 和 `MiDropExt.pfx.dpapi`。缺失或不匹配时会停止，显式初始化也不会覆盖现有文件。已由 Windows 信任的公信签名包可省略 `-PublicCertificate`。
- [本地签名脚本](LocalRelease.ps1)用 RSA 4096 和 SHA-256，只签署 MSIX，主工具 EXE 本身未签名。有效期至 3001-01-01 07:59:59 UTC，这是本机 Windows SDK 10.0.28000.0 的 SignTool 实测可接受的最晚时间。没有使用时间戳。签名、证书和六个输入均通过校验时复用原包，无需打开私钥。内容变化时自动重新打包签名，证书指纹保持不变。
- 新目录仅授权创建账户访问。私钥通过 [Windows DPAPI CurrentUser](https://learn.microsoft.com/dotnet/api/system.security.cryptography.dataprotectionscope) 加密保存，签名时临时打开密钥容器。请保护原 Windows 账户及其 DPAPI 恢复材料，仅复制加密文件不能保证换机或重装后仍能使用。切勿把私钥、加密密钥文件或恢复材料放进仓库、发布包或日志。
- [构建校验](Verify.ps1)核对清单、签名、代码签名用途、有效期和各文件的签名数据块。打包脚本还逐一比对原始输入。Cargo 只嵌入已验证的 MSIX 和从签名中取得的公钥证书。单独运行 `cargo build` 时默认不嵌入扩展，仍能检查状态和还原。
- `target\midrop\` 是编译中间目录。发布物位于 `target\releases\MIPCPlus-<版本>-x64-<UTC 时间>\`，只有整合版 ZIP 和 SHA-256 文件。ZIP 随附的 `.cer` 仅供独立核验。

### 持续集成

[Windows 工作流](../.github/workflows/release.yml) 在推送到 `main`、向 `main` 提交 PR 或手动运行时执行。两个托管任务并行检查格式、Clippy、独立前端、无扩展构建、完整整合包和测试。临时签名身份只在运行器内使用，测试不安装证书。工作流只保留 GUI 测试截图，版本号不变也可以重复构建。

正式发布使用已通过检查的 `main` 提交。在本地使用固定证书运行 `Build.ps1 -SelfSigned`，核对指纹与 ZIP 摘要，创建对应的 `v<版本>` 标签。向 GitHub Release 上传整合版 ZIP 和同名的 `.sha256` 文件，发布说明中列出签名证书的 SHA-256。无需单独上传 MSIX。

如需由 Actions 发布，先将仓库变量 `MIPCPLUS_RELEASE_RUNNER` 设为隔离的受控 Windows 运行器标签。在运行器中设置 `MIPCM_MIDROP_PAYLOAD` 和 `MIPCM_MIDROP_LOCAL_CERTIFICATE` 可使用已签名的 MSIX 和对应公钥证书。没有预签名输入时，运行账户须有固定签名身份。在 `main` 手动运行并勾选 `publish`，两项检查通过且已有标签指向本次提交后才会发布。请勿将私钥或 DPAPI 文件上传到 GitHub。

## 验证

```powershell
cargo test --locked -p mipcplus-midrop
cargo test --locked --lib -- midrop appx certificate

# 自签构建后，使用刚验证的包测试内存证书库和三端确认界面
$env:MIPCM_MIDROP_PAYLOAD = (Resolve-Path 'target\midrop\MiDropExt.msix').Path
$env:MIPCM_MIDROP_LOCAL_CERTIFICATE = 'D:\WorkFiles\AppSignature\Windows\MiDropExt.cer'
cargo test --locked --workspace
Remove-Item Env:MIPCM_MIDROP_PAYLOAD, Env:MIPCM_MIDROP_LOCAL_CERTIFICATE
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
