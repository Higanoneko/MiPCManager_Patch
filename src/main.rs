//! MIPCPlus 命令行与终端界面入口。

mod ui;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use mipcplus::{devicelist, elevate, i18n, ops};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    name = "MIPCPlus_CLI",
    about = "小米电脑管家与小米互联互通增强工具",
    version
)]
struct Cli {
    /// 将本次识别和安装诊断写入新 JSON 文件（含本地路径，失败时也导出）
    #[arg(long, global = true, value_name = "JSON")]
    debug_log: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 查看安装信息与补丁状态
    Status,
    /// Windows 11 的小米互传右键菜单与系统分享入口
    Midrop {
        #[command(subcommand)]
        action: MidropAction,
    },
    /// 6.0 控制中心、设置页和文件服务（不修改机型，驱动与性能调整随设备显示）
    ControlCenter {
        #[command(subcommand)]
        action: ControlAction,
    },
    /// 局域网互联服务启动顺序与登录检查
    Continuity {
        #[command(subcommand)]
        action: ContinuityAction,
    },
    /// 互联地区（6.0 跨地区剪贴板及旧版地区兼容）
    Locale {
        #[command(subcommand)]
        action: PatchAction,
        /// 手机的两位地区代码，例如 CN、US、JP
        #[arg(long, default_value = "CN", global = true)]
        region: String,
        /// 不修改注册表
        #[arg(long, global = true)]
        no_registry: bool,
    },
    /// 抑制「请确认摄像头状态」弹窗（PcControlCenter.dll，6.0 及以上版本不再需要）
    Camera {
        #[command(subcommand)]
        action: PatchAction,
    },
    /// 允许在快捷键设置中使用鼠标中键、右键和侧键
    Hotkey {
        #[command(subcommand)]
        action: DirectoryPatchAction,
    },
    /// MiPCAudio 音频流转广播模式（无线/有线，统一身份并修复双网卡媒体路由）
    Audio {
        #[command(subcommand)]
        action: AudioAction,
    },
    /// 完整版管家设备伪装（独立操作，6.0 功能解锁无需修改机型）
    Device {
        #[command(subcommand)]
        action: DeviceAction,
    },
    /// 安装小米电脑管家 / 小米互联（自动识别安装包所属产品）
    Install {
        /// 显式指定 .exe 安装包
        #[arg(long, value_name = "EXE", conflicts_with = "url")]
        installer: Option<PathBuf>,
        /// 从 HTTP(S) 地址下载安装包
        #[arg(long, value_name = "URL", conflicts_with = "installer")]
        url: Option<String>,
    },
    /// 安装或维护超级小爱（userenv.dll）
    Xiaoai {
        #[command(subcommand)]
        action: XiaoaiAction,
    },
    /// 卸载旧版 MiDrop Ext MSIX 包或小米电脑管家 / 小米互联
    Uninstall {
        #[command(subcommand)]
        action: UninstallAction,
    },
}

#[derive(Subcommand)]
enum MidropAction {
    /// 只读检查新旧扩展、当前用户的包注册及可用客户端
    Status,
    /// 核对指纹并交互确认后，将内嵌公钥证书加入本地计算机的「受信任的人」
    Trust,
    /// 信任签名后注册小米互传入口，检测到 MiPCM 时一并迁移
    Apply,
    /// 移除 MIPCPlus 和 MiPCM 的入口，保留小米原生菜单和独立版 MiDrop Ext
    Revert,
}

#[derive(Subcommand)]
enum ContinuityAction {
    /// 只读检查服务配置和当前进程的登录状态
    Status {
        /// 安装根目录（保存服务恢复记录）
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// 配置延迟启动和依赖，默认重启正在运行的服务并启用当前用户登录检查
    Apply {
        /// 安装根目录（保存服务恢复记录）
        #[arg(long)]
        dir: Option<PathBuf>,
        /// 跳过本次服务重启，登录检查由 --no-logon-guard 单独控制
        #[arg(long)]
        no_restart: bool,
        /// 不注册登录检查，移除本次安装已创建的检查任务
        #[arg(long)]
        no_logon_guard: bool,
    },
    /// 还原本工具改动的服务配置并删除对应登录检查
    Revert {
        /// 原安装根目录
        #[arg(long)]
        dir: Option<PathBuf>,
        /// 跳过本次服务重启
        #[arg(long)]
        no_restart: bool,
    },
}

#[derive(Subcommand, Clone)]
enum ControlAction {
    /// 查看各项状态和可用于 --feature 的标识
    Status {
        #[arg(long)]
        dll: Option<PathBuf>,
    },
    /// 应用指定功能，不指定时兼容旧版全量应用
    Apply(ControlOptions),
    /// 还原指定功能，不指定时兼容旧版全量还原
    Revert(ControlOptions),
}

#[derive(clap::Args, Clone)]
struct ControlOptions {
    #[arg(long)]
    dll: Option<PathBuf>,
    #[arg(long)]
    no_kill: bool,
    /// 功能标识，可重复传入或用逗号分隔，例如 RemoteFileManager,MeetingAssistant,PhoneDrive
    #[arg(long = "feature", value_delimiter = ',', value_parser = clap::builder::NonEmptyStringValueParser::new())]
    features: Vec<String>,
}

impl ControlOptions {
    fn execute(self, apply: bool) -> Result<Vec<String>> {
        if !self.features.is_empty() {
            ops::update_selected_features(self.dll, self.no_kill, &self.features, apply)
        } else if apply {
            ops::apply_control_center(self.dll, self.no_kill)
        } else {
            ops::revert_control_center(self.dll, self.no_kill)
        }
    }
}

#[derive(Subcommand, Clone)]
enum PatchAction {
    /// 只检查兼容性和补丁状态
    Status {
        #[arg(long)]
        dll: Option<PathBuf>,
    },
    /// 应用补丁
    Apply {
        /// 指定目标 DLL 路径（默认自动探测安装目录）
        #[arg(long)]
        dll: Option<PathBuf>,
        /// 不自动关闭相关进程
        #[arg(long)]
        no_kill: bool,
    },
    /// 还原补丁
    Revert {
        #[arg(long)]
        dll: Option<PathBuf>,
        #[arg(long)]
        no_kill: bool,
    },
}

#[derive(Subcommand, Clone)]
enum DirectoryPatchAction {
    /// 应用补丁
    Apply {
        /// 指定版本目录（默认自动探测）
        #[arg(long)]
        dir: Option<PathBuf>,
        /// 不自动关闭相关进程
        #[arg(long)]
        no_kill: bool,
    },
    /// 还原补丁
    Revert {
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        no_kill: bool,
    },
}

#[derive(Subcommand, Clone)]
enum AudioAction {
    /// 切换广播模式
    Apply {
        /// 广播介质：wifi（无线，默认）或 lan（有线）
        #[arg(long, value_enum, default_value_t = ModeArg::Wifi)]
        mode: ModeArg,
        /// 指定版本目录（默认自动探测）
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        no_kill: bool,
        /// 不自动管理 Wi-Fi 本地子网优先路由（无线模式下用于修复双网卡同网段断流）
        #[arg(long)]
        no_wifi_local_route: bool,
    },
    /// 还原音频流转补丁
    Revert {
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        no_kill: bool,
    },
}

#[derive(Subcommand, Clone)]
enum DeviceAction {
    /// 将所选机型应用到指定的管家版本目录
    Apply {
        /// 机型代号（默认取 devicelist.yaml 首项）
        #[arg(long, default_value = devicelist::default_code())]
        model: String,
        /// 指定版本目录（默认自动探测）
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        no_kill: bool,
    },
    /// 还原设备伪装
    Revert {
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        no_kill: bool,
    },
}

#[derive(Subcommand, Clone)]
enum XiaoaiAction {
    /// 安装超级小爱，等待安装器结束后自动注入运行补丁
    Install {
        /// 显式指定 .exe 安装包
        #[arg(long, value_name = "EXE", conflicts_with = "url")]
        installer: Option<PathBuf>,
        /// 从 HTTP(S) 地址下载安装包
        #[arg(long, value_name = "URL", conflicts_with = "installer")]
        url: Option<String>,
    },
    /// 向已安装的最新版本目录应用补丁
    Apply {
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        no_kill: bool,
    },
    /// 还原已安装目录中的补丁
    Revert {
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        no_kill: bool,
    },
}

#[derive(Subcommand, Clone)]
enum UninstallAction {
    /// 卸载旧版 MiDrop Ext MSIX 包（3.0 内嵌扩展请使用 midrop revert）
    Msix,
    /// 完整卸载小米电脑管家 / 小米互联（主程序 + 子产品 + 服务 + 文件清理，不可逆）
    Product,
}

#[derive(ValueEnum, Clone, Copy)]
enum ModeArg {
    Wifi,
    Lan,
}

impl From<ModeArg> for ops::BroadcastMode {
    fn from(m: ModeArg) -> Self {
        match m {
            ModeArg::Wifi => ops::BroadcastMode::Wireless,
            ModeArg::Lan => ops::BroadcastMode::Wired,
        }
    }
}

fn main() {
    let mut cli = Cli::parse();
    if cli.command.is_none() && cli.debug_log.is_some() {
        cli.command = Some(Command::Status);
    }
    if !matches!(
        cli.command,
        Some(
            Command::Status
                | Command::Midrop {
                    action: MidropAction::Status
                }
                | Command::Continuity {
                    action: ContinuityAction::Status { .. }
                }
                | Command::ControlCenter {
                    action: ControlAction::Status { .. }
                }
                | Command::Camera {
                    action: PatchAction::Status { .. }
                }
                | Command::Locale {
                    action: PatchAction::Status { .. },
                    ..
                }
        )
    ) {
        elevate::ensure_elevated();
    }
    let lang = i18n::detect_lang();
    let result = match cli.command {
        Some(cmd) => run_cli(cmd, lang, cli.debug_log.as_deref()),
        #[cfg(feature = "cli")]
        None => ui::tui::run(),
        #[cfg(not(feature = "cli"))]
        None => {
            eprintln!("TUI 未编译（需启用 cli feature），请使用子命令: status / install / ...");
            std::process::exit(1);
        }
    };
    if let Err(e) = result {
        eprintln!(
            "{}",
            i18n::tr("cli.error", lang).replace("{error}", &format!("{e:#}"))
        );
        std::process::exit(1);
    }
}

fn run_cli(cmd: Command, lang: i18n::Lang, output: Option<&Path>) -> Result<()> {
    let Some(path) = output else {
        return run(cmd, lang);
    };
    if path.try_exists()? {
        bail!("日志文件已存在，请更换文件名：{}", path.display());
    }
    let is_status = matches!(&cmd, Command::Status);
    let result = run(cmd, lang);
    if !is_status {
        // CLI 没有界面自动刷新，失败后也补一次只读探测。
        ops::installation_status();
    }
    match ops::export_debug_log(path, lang) {
        Ok(lines) => print_log(lines),
        Err(error) if result.is_err() => eprintln!("{error:#}"),
        Err(error) => return Err(error),
    }
    result
}

fn run(cmd: Command, lang: i18n::Lang) -> Result<()> {
    match cmd {
        Command::Status => {
            print_log(ops::status_lines());
            Ok(())
        }
        Command::Midrop { action } => {
            print_log(match action {
                MidropAction::Status => ops::midrop_status()?,
                MidropAction::Trust => confirm_midrop_trust(lang)?,
                MidropAction::Apply => ops::apply_midrop()?,
                MidropAction::Revert => ops::revert_midrop()?,
            });
            Ok(())
        }
        Command::Continuity { action } => {
            print_log(match action {
                ContinuityAction::Status { dir } => ops::continuity_status(dir)?,
                ContinuityAction::Apply {
                    dir,
                    no_restart,
                    no_logon_guard,
                } => ops::apply_continuity(dir, no_restart, !no_logon_guard)?,
                ContinuityAction::Revert { dir, no_restart } => {
                    ops::revert_continuity(dir, no_restart)?
                }
            });
            Ok(())
        }
        Command::ControlCenter { action } => {
            print_log(match action {
                ControlAction::Status { dll } => ops::control_center_status(dll)?,
                ControlAction::Apply(options) => options.execute(true)?,
                ControlAction::Revert(options) => options.execute(false)?,
            });
            Ok(())
        }
        Command::Locale {
            action,
            region,
            no_registry,
        } => match action {
            PatchAction::Status { dll } => {
                print_log(ops::locale_status(dll)?);
                Ok(())
            }
            PatchAction::Apply { dll, no_kill } => {
                print_log(ops::apply_locale(dll, &region, !no_registry, no_kill)?);
                Ok(())
            }
            PatchAction::Revert { dll, no_kill } => {
                print_log(ops::revert_locale(dll, !no_registry, no_kill)?);
                Ok(())
            }
        },
        Command::Camera { action } => match action {
            PatchAction::Status { dll } => {
                print_log(ops::camera_status(dll)?);
                Ok(())
            }
            PatchAction::Apply { dll, no_kill } => {
                print_log(ops::apply_camera(dll, no_kill)?);
                Ok(())
            }
            PatchAction::Revert { dll, no_kill } => {
                print_log(ops::revert_camera(dll, no_kill)?);
                Ok(())
            }
        },
        Command::Hotkey { action } => match action {
            DirectoryPatchAction::Apply { dir, no_kill } => {
                print_log(ops::apply_mouse_hotkeys(dir, no_kill)?);
                Ok(())
            }
            DirectoryPatchAction::Revert { dir, no_kill } => {
                print_log(ops::revert_mouse_hotkeys(dir, no_kill)?);
                Ok(())
            }
        },
        Command::Audio { action } => match action {
            AudioAction::Apply {
                mode,
                dir,
                no_kill,
                no_wifi_local_route,
            } => {
                print_log(ops::apply_audio_with_options(
                    mode.into(),
                    dir,
                    no_kill,
                    no_wifi_local_route,
                )?);
                Ok(())
            }
            AudioAction::Revert { dir, no_kill } => {
                print_log(ops::revert_audio(dir, no_kill)?);
                Ok(())
            }
        },
        Command::Device { action } => match action {
            DeviceAction::Apply {
                model,
                dir,
                no_kill,
            } => {
                print_log(ops::apply_device(&model, dir, no_kill)?);
                Ok(())
            }
            DeviceAction::Revert { dir, no_kill } => {
                print_log(ops::revert_device(dir, no_kill)?);
                Ok(())
            }
        },
        Command::Install { installer, url } => {
            install(ops::InstallerFamily::Manager, installer, url, lang)
        }
        Command::Xiaoai { action } => match action {
            XiaoaiAction::Install { installer, url } => {
                install(ops::InstallerFamily::Xiaoai, installer, url, lang)
            }
            XiaoaiAction::Apply { dir, no_kill } => {
                print_log(ops::apply_xiaoai(dir, no_kill)?);
                Ok(())
            }
            XiaoaiAction::Revert { dir, no_kill } => {
                print_log(ops::revert_xiaoai(dir, no_kill)?);
                Ok(())
            }
        },
        Command::Uninstall { action } => match action {
            UninstallAction::Msix => {
                print_log(ops::uninstall_msix(false)?);
                Ok(())
            }
            UninstallAction::Product => {
                let plan = ops::prepare_uninstall_product()?;
                println!("{}", plan.description());
                println!();
                let input = prompt(i18n::tr("cli.confirm.uninstall", lang))?;
                if input.to_lowercase() != "y" {
                    println!("{}", i18n::tr("cli.cancelled.uninstall", lang));
                    return Ok(());
                }
                print_log(ops::uninstall_product(plan)?);
                Ok(())
            }
        },
    }
}

fn print_log(lines: Vec<String>) {
    for line in lines {
        println!("{line}");
    }
}

fn confirm_midrop_trust(lang: i18n::Lang) -> Result<Vec<String>> {
    use std::io::{IsTerminal, Write};
    let Some(plan) = ops::prepare_midrop_trust()? else {
        return Ok(vec![i18n::tr("midrop.trust.already", lang).into()]);
    };
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("{}", i18n::tr("midrop.trust.interactive", lang));
    }
    println!("{}\n", plan.description(lang));
    print!("{}", i18n::tr("midrop.trust.prompt", lang));
    std::io::stdout().flush()?;
    let mut input = String::new();
    std::io::stdin().read_line(&mut input)?;
    if !input.trim().eq_ignore_ascii_case("y") {
        return Ok(vec![i18n::tr("midrop.trust.cancelled", lang).into()]);
    }
    ops::trust_midrop_certificate(plan)
}

// ===================== 安装（交互式选择安装包） =====================

fn install(
    family: ops::InstallerFamily,
    explicit: Option<PathBuf>,
    url: Option<String>,
    lang: i18n::Lang,
) -> Result<()> {
    let selection = ops::patcher_dir()
        .and_then(|dir| choose_installer(family, explicit, url.as_deref(), &dir, lang));
    ops::record_installer_selection(family, &selection);
    let Some(installer) = selection? else {
        println!("{}", i18n::tr("cli.cancelled.install", lang));
        return Ok(());
    };
    print_log(family.install(&installer)?);
    Ok(())
}

fn choose_installer(
    family: ops::InstallerFamily,
    explicit: Option<PathBuf>,
    url: Option<&str>,
    patcher_dir: &Path,
    lang: i18n::Lang,
) -> Result<Option<PathBuf>> {
    if let Some(path) = explicit {
        return Ok(Some(path));
    }
    if let Some(url) = url {
        println!(
            "{}",
            i18n::tr("cli.downloading", lang).replace("{path}", &patcher_dir.display().to_string())
        );
        return family.download(url, patcher_dir).map(Some);
    }

    let candidates = family.find_in(patcher_dir)?;
    match candidates.as_slice() {
        [only] => {
            println!(
                "{}",
                i18n::tr("cli.found.installer", lang)
                    .replace("{kind}", family.label_for(only, lang))
                    .replace("{path}", &only.display().to_string())
            );
            Ok(Some(only.clone()))
        }
        [] => prompt_installer_source(family, patcher_dir, lang),
        _ => prompt_installer_candidate(family, &candidates, lang),
    }
}

// ── 数据驱动的安装包选择菜单 ────────────────────────────────────

/// 菜单动作：定义每个菜单项对应的业务逻辑。
/// 新增菜单项时在此添加变体并在 [`INSTALLER_SOURCE_MENU`] 中注册。
enum InstallerSourceAction {
    DownloadUrl,
    SpecifyPath,
}

/// 声明式菜单项：key 匹配用户输入，description 为显示文本，action 为对应逻辑。
struct MenuEntry {
    key: &'static str,
    description: &'static str,
    action: InstallerSourceAction,
}

/// 安装包来源选择菜单 — 新增选项只需在此切片追加一条记录。
const INSTALLER_SOURCE_MENU: &[MenuEntry] = &[
    MenuEntry {
        key: "1",
        description: "cli.menu.download_url",
        action: InstallerSourceAction::DownloadUrl,
    },
    MenuEntry {
        key: "2",
        description: "cli.menu.local_file",
        action: InstallerSourceAction::SpecifyPath,
    },
];

fn prompt_installer_candidate(
    family: ops::InstallerFamily,
    candidates: &[PathBuf],
    lang: i18n::Lang,
) -> Result<Option<PathBuf>> {
    println!("{}", i18n::tr("cli.multiple.installers", lang));
    for (index, path) in candidates.iter().enumerate() {
        println!(
            "  {}) [{}] {}",
            index + 1,
            family.label_for(path, lang),
            path.display()
        );
    }
    println!("  0) {}", i18n::tr("cli.cancel.option", lang));
    let choice = prompt(i18n::tr("cli.choose.installer", lang))?;
    selected_installer(candidates, &choice, lang)
}

fn selected_installer(
    candidates: &[PathBuf],
    choice: &str,
    lang: i18n::Lang,
) -> Result<Option<PathBuf>> {
    if choice == "0" || choice.is_empty() {
        return Ok(None);
    }
    let index = choice
        .parse::<usize>()
        .ok()
        .filter(|index| (1..=candidates.len()).contains(index))
        .context(i18n::tr("cli.invalid.choice", lang))?;
    Ok(Some(candidates[index - 1].clone()))
}

fn prompt_installer_source(
    family: ops::InstallerFamily,
    patcher_dir: &Path,
    lang: i18n::Lang,
) -> Result<Option<PathBuf>> {
    let missing = match family {
        ops::InstallerFamily::Manager => "cli.no.installer.found",
        ops::InstallerFamily::Xiaoai => "cli.no.xiaoai.installer.found",
    };
    println!("{}", i18n::tr(missing, lang));
    for entry in INSTALLER_SOURCE_MENU {
        println!("  {}) {}", entry.key, i18n::tr(entry.description, lang));
    }
    println!("  0) {}", i18n::tr("cli.cancel.option", lang));
    let choice = prompt(i18n::tr("cli.choose.option", lang))?;
    let action = INSTALLER_SOURCE_MENU
        .iter()
        .find(|e| e.key == choice)
        .map(|e| &e.action);
    match action {
        Some(InstallerSourceAction::DownloadUrl) => {
            let url = prompt(i18n::tr("cli.prompt.url", lang))?;
            if url.is_empty() {
                return Ok(None);
            }
            println!(
                "{}",
                i18n::tr("cli.downloading", lang)
                    .replace("{path}", &patcher_dir.display().to_string())
            );
            family.download(&url, patcher_dir).map(Some)
        }
        Some(InstallerSourceAction::SpecifyPath) => {
            let input = prompt(i18n::tr("cli.prompt.path", lang))?;
            let path = input.trim().trim_matches(['"', '\'']);
            if path.is_empty() {
                Ok(None)
            } else {
                Ok(Some(PathBuf::from(path)))
            }
        }
        None if choice == "0" || choice.is_empty() => Ok(None),
        None => bail!(i18n::tr("cli.invalid.selection", lang)),
    }
}

fn prompt(msg: &str) -> Result<String> {
    use std::io::Write;
    print!("{msg}");
    std::io::stdout().flush().ok();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

#[cfg(test)]
mod install_routing_tests {
    use super::*;

    #[test]
    fn midrop_and_legacy_msix_have_separate_commands() {
        for name in ["status", "trust", "apply", "revert"] {
            assert!(matches!(
                Cli::try_parse_from(["MIPCPlus_CLI", "midrop", name])
                    .unwrap()
                    .command,
                Some(Command::Midrop { .. })
            ));
        }
        assert!(
            Cli::try_parse_from(["MIPCPlus_CLI", "midrop", "apply", "--dll", "other.dll"]).is_err()
        );
        for arg in ["--yes", "--force", "other.cer"] {
            assert!(Cli::try_parse_from(["MIPCPlus_CLI", "midrop", "trust", arg]).is_err());
        }
        assert!(matches!(
            Cli::try_parse_from(["MIPCPlus_CLI", "uninstall", "msix"])
                .unwrap()
                .command,
            Some(Command::Uninstall {
                action: UninstallAction::Msix
            })
        ));
    }

    #[test]
    fn continuity_cli_keeps_restart_and_logon_policy_independent() {
        for args in [
            vec![],
            vec!["--no-restart"],
            vec!["--no-logon-guard"],
            vec!["--no-restart", "--no-logon-guard"],
        ] {
            let cli = Cli::try_parse_from(
                ["MIPCPlus_CLI", "continuity", "apply", "--dir", "fixture"]
                    .into_iter()
                    .chain(args.iter().copied()),
            )
            .unwrap();
            let Some(Command::Continuity {
                action:
                    ContinuityAction::Apply {
                        dir,
                        no_restart,
                        no_logon_guard,
                    },
            }) = cli.command
            else {
                panic!("expected continuity apply")
            };
            assert_eq!(dir.as_deref(), Some(Path::new("fixture")));
            assert_eq!(no_restart, args.contains(&"--no-restart"));
            assert_eq!(no_logon_guard, args.contains(&"--no-logon-guard"));
        }
        assert!(
            Cli::try_parse_from(["MIPCPlus_CLI", "continuity", "status", "--no-restart"]).is_err()
        );
        assert!(
            Cli::try_parse_from(["MIPCPlus_CLI", "continuity", "revert", "--no-restart"]).is_ok()
        );
    }

    #[test]
    fn installer_selection_is_explicit_and_cancellable_for_both_families() {
        let lang = i18n::Lang::Zh;
        for family in [ops::InstallerFamily::Manager, ops::InstallerFamily::Xiaoai] {
            let files = [PathBuf::from("first.exe"), PathBuf::from("second.exe")];
            assert_eq!(
                selected_installer(&files, "2", lang).unwrap(),
                Some(files[1].clone())
            );
            assert!(selected_installer(&files, "0", lang).unwrap().is_none());
            assert!(selected_installer(&files, "3", lang).is_err());
            assert_eq!(
                choose_installer(
                    family,
                    Some(files[0].clone()),
                    None,
                    Path::new("unused"),
                    lang
                )
                .unwrap(),
                Some(files[0].clone())
            );
        }
    }

    #[test]
    fn install_cli_accepts_exactly_one_package_source() {
        assert!(Cli::try_parse_from(["MIPCPlus_CLI", "install"]).is_ok());
        assert!(
            Cli::try_parse_from([
                "MIPCPlus_CLI",
                "install",
                "--installer",
                "XiaomiPCManager.exe"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "MIPCPlus_CLI",
                "install",
                "--url",
                "https://example.com/XiaomiPCManager.exe"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "MIPCPlus_CLI",
                "install",
                "--installer",
                "local.exe",
                "--url",
                "https://example.com/remote.exe"
            ])
            .is_err()
        );
    }
}

#[cfg(test)]
mod device_list_tests {
    use super::*;

    #[test]
    fn device_apply_default_model_comes_from_device_list() {
        let cli = Cli::try_parse_from(["MIPCPlus_CLI", "device", "apply"]).unwrap();
        let Some(Command::Device {
            action: DeviceAction::Apply { model, .. },
        }) = cli.command
        else {
            panic!("expected device apply");
        };
        assert_eq!(model, devicelist::default_code());
    }
}
