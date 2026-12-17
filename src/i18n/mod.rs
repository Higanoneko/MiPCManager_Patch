//! 系统语言检测与界面文本翻译。
//!
//! [`detect_lang`] 根据系统界面语言选择中文或英文。[`tr`] 返回静态翻译文本，
//! 找不到翻译时返回传入的键。[`crate::ops`] 的技术日志保持中文。

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Zh,
    En,
}

/// 检测系统语言.
///
/// Windows: 调用 `GetUserDefaultUILanguage`, 中文 LCID 包括
/// 0x0804(zh-CN)、0x0404(zh-TW)、0x0c04(zh-HK)、0x1004(zh-SG) 等.
/// 非 Windows: 读取 `LANG` 环境变量, `zh*` 视为中文.
pub fn detect_lang() -> Lang {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        // 简体/繁体中文及常见 zh 变体 LCID
        if lang_id == 0x0804 || lang_id == 0x0404 || lang_id == 0x0c04 || lang_id == 0x1004 {
            return Lang::Zh;
        }
        // 兜底: 检查系统 UI 语言是否为中文.
        // 某些 OEM/Region 变体可能上报其他 LCID 但仍是中文系统.
        // 通过 GEO 或 LANGID 主语言来判断.
        let primary = lang_id & 0x03FF;
        if primary == 0x0004 {
            return Lang::Zh;
        }
        Lang::En
    }
    #[cfg(not(windows))]
    {
        let lang = std::env::var("LANG").unwrap_or_default();
        if lang.to_lowercase().starts_with("zh") {
            Lang::Zh
        } else {
            Lang::En
        }
    }
}

/// 根据 key 和语言返回翻译字符串. 未匹配的 key 原样返回.
pub fn tr(key: &str, lang: Lang) -> &str {
    match lang {
        Lang::Zh => tr_zh(key),
        Lang::En => tr_en(key),
    }
}

macro_rules! tr_table {
    ($lang:ident, { $($key:expr => $val:expr),* $(,)? }) => {
        fn $lang(key: &str) -> &str {
            match key {
                $($key => $val,)*
                _ => key,
            }
        }
    };
}

tr_table!(tr_zh, {
    "IsPortraitCenterSupported" => "人像居中",
    "IsNoiseReductionSupported" => "AI 降噪",
    "IsSmartTrackSupported" => "智能跟踪拾音",
    "IsControlCenterSmartTrackSupported" => "控制中心智能跟踪入口",
    "IsSubtitleTranscriptionSupported" => "字幕转录",
    "IsNfcShareSupported" => "NFC 分享",
    "IsTouchpadInstallationGuideSupported" => "触控板安装引导",
    "RemoteFileManager" => "文件服务",
    "MeetingAssistant" => "会议助手（智能跟踪降噪、会议宽带保护）",
    "AnomalyRepair" => "异常修复（应用异常监控和修复、异常重启环境恢复）",
    "DiskSpaceReminder" => "磁盘空间不足提醒",
    "Touchpad" => "触控板设置和轻触点击",
    "XiaomiNetworkModule" => "小米网络模组（需检测到模组）",
    "AiBrightness" => "AI 屏幕亮度（保留硬件探测）",
    "ScreenTouch" => "屏幕触控（需触摸输入）",
    "OsdNumLock" => "OSD 数字锁定键通知（NumLock）",
    "control.choose" => "选择功能…",
    "control.select" => "全选",
    "control.clear" => "清空",
    "control.count" => "已选",
    "control.apply" => "应用所选",
    "control.revert" => "还原所选",
    "control.settings" => "设置页",
    "control.center" => "控制中心",
    "control.on" => "已应用",
    "control.off" => "未应用",
    "control.empty" => "当前没有可操作的功能，请刷新并查看状态。",
    "control.hint" => "勾选要操作的功能，未选项保持原样。驱动和性能调节随设备显示。",
    "control.keys" => "↑↓ 移动  空格 勾选  S 全选/清空  A 应用  R 还原  Esc 返回",
    "install.wait" => "等待安装程序退出，随后自动刷新",
    // ── 通用 ──
    "app.title" => "MIPCPlus",
    "btn.apply" => "应用",
    "btn.revert" => "还原",
    "btn.refresh" => "刷新",
    "btn.cancel" => "取消",
    "btn.wifi" => "WiFi",
    "btn.lan" => "LAN",
    "btn.select" => "选择",
    "btn.start-install" => "安装",
    "btn.confirm" => "确认卸载",
    "btn.clear-log" => "清空日志",
    "debug.export" => "导出调试日志",
    "debug.dialog" => "保存为新 JSON 文件（含本地路径，分享前请检查）",
    "debug.saved" => "调试日志已保存到 {path}，包含本地路径，分享前请检查。",
    "debug.failed" => "导出日志失败",
    "debug.wait" => "E 导出调试日志",
    "btn.browse" => "选择…",
    "hint.custom" => "自定义",
    "hint.model.code" => "机型代号",
    "hint.custom.confirmed" => "自定义机型已设置",
    "hint.custom.tui" => "c—自定义",
    "hint.preset.tui" => "m—切换预设",
    "hint.uninstall.msix" => "检测并移除 MiDrop Ext MSIX 包, 完成后重启资源管理器",
    "hint.uninstall.product" => "完整卸载主程序、子产品、移除服务、清理临时文件 (不可逆! ) ",
    "hint.uninstall.warn" => "注意: 卸载操作不可逆! ",
    "hint.log.empty" => "操作日志将显示在这里…",
    "hint.install.tui" => "💡 安装请使用命令行: MIPCPlus_CLI install",

    // ── 面板/章节标题 ──
    "section.status" => "安装状态",
    "section.patches" => "功能增强",
    "section.uninstall" => "卸载",
    "section.install" => "安装",
    "section.log" => "日志",
    "section.confirm.uninstall" => "确认卸载",
    "section.input.model" => "自定义机型 — {target_label}",
    "section.status.full" => "安装状态",

    // ── 补丁标签 ──
    "patch.locale" => "互联地区",
    "patch.continuity" => "局域网互联",
    "patch.continuity.desc" => "调整服务启动顺序，修复开机后无法发现手机的问题",
    "continuity.restart" => "本次重启服务",
    "continuity.guard" => "登录后自检",
    "op.continuity.apply" => "局域网互联 · 应用",
    "op.continuity.revert" => "局域网互联 · 还原",
    "patch.control" => "功能解锁",
    "patch.control.hint" => "控制中心和设置页，包括文件服务、会议助手等",
    "patch.control.detail" => "功能解锁 · 控制中心和设置页",
    "patch.control.desc" => "显示文件服务、会议助手等入口，驱动和性能调整随设备显示",
    "op.control.apply" => "功能解锁 · 应用",
    "op.control.revert" => "功能解锁 · 还原",
    "patch.midrop" => "小米互传",
    "patch.midrop.desc" => "未添加 · Windows 11 右键菜单和系统分享",
    "patch.midrop.invalid" => "签名异常，详情见安装状态",
    "patch.midrop.certificate" => "添加入口前，请先核对指纹并安装证书",
    "btn.midrop.add" => "添加入口",
    "btn.midrop.remove" => "移除入口",
    "btn.midrop.trust" => "安装证书",
    "btn.midrop.trust.confirm" => "确认信任",
    "op.midrop.trust" => "小米互传 · 安装签名证书",
    "midrop.trust.description" => "将为这台电脑的所有用户信任 CN=Higanoneko 的自签名代码签名证书。\n证书将添加到「本地计算机 → 受信任的人」，其他使用同一证书签名的应用也可能受信任。\n\n有效期至 {expires} UTC\nSHA-256 指纹\n{sha256}\n\n请与可信发布渠道的指纹核对。不确定时请选择取消。本次只安装证书。",
    "midrop.trust.already" => "已信任该证书，无需重复安装。",
    "midrop.trust.prompt" => "确认信任以上证书？输入 y 确认，其他输入取消 [y/N] ",
    "midrop.trust.cancelled" => "已取消，未安装证书。",
    "midrop.trust.interactive" => "必须在交互式终端中核对指纹并确认安装证书。",
    "patch.midrop.missing" => "未内嵌 MiDropExt，请使用完整构建",
    "patch.midrop.legacy" => "已安装旧版 MiDrop Ext，可在卸载区单独移除",
    "patch.midrop.restore" => "已添加 · 移除入口后保留小米原生菜单",
    "patch.midrop.migrate" => "迁移 MiPCM 的右键和分享入口，成功后移除旧版",
    "btn.midrop.migrate" => "迁移入口",
    "op.midrop.apply" => "小米互传 · 添加菜单和分享入口",
    "op.midrop.revert" => "小米互传 · 移除菜单和分享入口",
    "patch.camera" => "摄像头弹窗",
    "patch.hotkey" => "鼠标快捷键",
    "patch.audio" => "音频流转",
    "patch.legacy.restore" => "旧机型代理 · 仅还原",
    "patch.legacy.restore.desc" => "6.0 功能解锁无需伪装机型，可单独还原旧版代理",
    "patch.device" => "设备伪装",
    "patch.xiaoai" => "超级小爱",
    "patch.locale.detail" => "互联地区 (micont_rtm.dll)",
    "patch.camera.detail" => "摄像头弹窗抑制 (PcControlCenter.dll)",
    "patch.hotkey.detail" => "鼠标快捷键（含两个侧键）",
    "patch.audio.detail" => "音频流转广播模式",
    "patch.device.detail" => "设备伪装 (msimg32.dll)",
    "patch.xiaoai.detail" => "超级小爱 (userenv.dll)",
    "patch.locale.desc" => "设为与手机相同的两位地区代码，6.0 用于跨地区剪贴板",
    "region.input" => "手机地区（两位字母）",
    "region.shortcut" => "手机地区 {region} · 按 C 修改",
    "region.invalid" => "地区代码必须为两位英文字母，例如 CN、US。",
    "operation.wait" => "正在处理，请稍候…",
    "patch.camera.desc" => "抑制摄像头状态确认弹窗",
    "patch.hotkey.desc" => "允许将中键、右键及两个鼠标侧键设为快捷键",
    "patch.audio.desc" => "切换广播模式 / 修复双网卡音频断流",
    "patch.device.desc" => "释放 msimg32.dll 代理 + 写入机型注册表",
    "patch.xiaoai.desc" => "部署安装与运行所需的专用 userenv.dll；完成后需重启电脑",

    // ── CLI 命令 ──
    "cli.about" => "小米电脑管家与小米互联互通增强工具",
    "cli.cmd.status" => "查看安装信息与补丁状态",
    "cli.cmd.locale" => "地区伪装 (micont_rtm.dll) ",
    "cli.cmd.camera" => "抑制「请确认摄像头状态」弹窗 (PcControlCenter.dll) ",
    "cli.cmd.audio" => "MiPCAudio 音频流转广播模式 (无线/有线, 统一身份并修复双网卡媒体路由) ",
    "cli.cmd.device" => "设备伪装 (释放 msimg32.dll + 写入机型注册表) ",
    "cli.cmd.install" => "安装小米电脑管家 / 小米互联 (自动识别安装包所属产品) ",
    "cli.cmd.uninstall" => "卸载 MiDrop Ext MSIX 包 或 小米电脑管家 / 小米互联",
    "cli.cmd.apply" => "应用补丁",
    "cli.cmd.revert" => "还原补丁",
    "cli.cmd.audio.apply" => "切换广播模式",
    "cli.cmd.audio.revert" => "还原音频流转补丁",
    "cli.cmd.device.apply" => "应用设备伪装",
    "cli.cmd.device.revert" => "还原设备伪装",
    "cli.cmd.msix" => "卸载 MiDrop Ext MSIX 包 (完成后重启资源管理器) ",
    "cli.cmd.product" => "完整卸载小米电脑管家 / 小米互联 (主程序 + 子产品 + 服务 + 文件清理, 不可逆) ",

    // ── CLI 参数帮助 ──
    "cli.arg.dll" => "指定目标 DLL 路径 (默认自动探测安装目录) ",
    "cli.arg.no_kill" => "不自动关闭相关进程",
    "cli.arg.region" => "伪装地区代码 (默认 CN) ",
    "cli.arg.no_registry" => "不修改注册表",
    "cli.arg.mode" => "广播介质: wifi (无线, 默认) 或 lan  (有线) ",
    "cli.arg.dir" => "指定版本目录 (默认自动探测) ",
    "cli.arg.no_wifi_route" => "不自动管理 Wi-Fi 本地子网优先路由 (无线模式下用于修复双网卡同网段断流) ",
    "cli.arg.model" => "机型代号 (默认: 机型表首项) ",
    "cli.arg.installer" => "显式指定 .exe 安装包",
    "cli.arg.url" => "从 HTTP(S) 地址下载安装包",

    // ── CLI 运行时消息 ──
    "cli.error" => "错误: {error}",
    "cli.confirm.uninstall" => "确认卸载? 输入 y 继续: ",
    "cli.cancelled.uninstall" => "已取消卸载. ",
    "cli.cancelled.install" => "已取消安装. ",
    "cli.downloading" => "正在下载安装包到 {path}",
    "cli.found.installer" => "已找到{kind}安装包: {path}",
    "cli.found.xiaoai.installer" => "已找到超级小爱安装包: {path}",
    "cli.multiple.installers" => "找到多个安装包: ",
    "cli.choose.installer" => "请选择安装包: ",
    "cli.invalid.choice" => "无效的安装包选择",
    "cli.no.installer.found" => "同目录下没有文件名包含 XiaomiPCManager、HyperConnect 或小米互联的 .exe。",
    "cli.no.xiaoai.installer.found" => "同目录下没有文件名包含 XiaoaiAgent 的 .exe。",
    "cli.cancel.option" => "取消",
    "cli.choose.option" => "请选择: ",
    "cli.menu.download_url" => "输入下载网址",
    "cli.menu.local_file" => "指定本地 .exe 安装包",
    "cli.prompt.url" => "请输入 HTTP(S) 下载地址: ",
    "cli.prompt.path" => "请输入 .exe 安装包路径: ",
    "cli.invalid.selection" => "无效选择",

    // ── 安装包分类 ──
    "install.kind.manager" => "小米电脑管家 (XiaomiPCManager)",
    "install.kind.continuity" => "小米互联 / 互联互通 (HyperConnect / PcContinuity)",

    // ── 安装 GUI ──
    "install.title" => "安装小米电脑管家 / 小米互联",
    "install.kind.xiaoai" => "超级小爱",
    "install.local.choose" => "选择同目录下的安装包…",
    "install.local.empty" => "同目录下未找到安装包，放入文件后按 R 刷新。",
    "install.xiaoai.title" => "安装超级小爱",
    "install.xiaoai.note" => "识别到小爱安装包时，安装器退出后自动部署补丁。请核实安装结果并重启。",
    "install.download.placeholder" => "HTTP(S) 下载地址…",
    "install.file.placeholder" => "选择本地 .exe 安装包…",
    "install.download.and.install" => "下载并安装",

    // ── GUI 下载 ──
    "gui.downloading.start" => "开始下载: {url}",

    // ── GUI 安装操作标签 ──
    "gui.op.locale.apply" => "地区伪装",
    "gui.op.locale.revert" => "地区伪装·还原",
    "gui.op.device.apply" => "设备伪装({model})",
    "gui.op.device.revert" => "设备伪装·还原",
    "gui.op.camera.apply" => "摄像头",
    "gui.op.camera.revert" => "摄像头·还原",
    "gui.op.hotkey.apply" => "鼠标快捷键",
    "gui.op.hotkey.revert" => "鼠标快捷键·还原",
    "gui.op.audio.wifi" => "音频·WiFi",
    "gui.op.audio.lan" => "音频·LAN",
    "gui.op.audio.revert" => "音频·还原",
    "gui.op.uninstall.msix" => "卸载MSIX",
    "gui.op.uninstall.product" => "卸载产品",
    "gui.op.install" => "安装({path})",
    "gui.op.xiaoai.apply" => "超级小爱·应用",
    "gui.op.xiaoai.revert" => "超级小爱·还原",
    "gui.op.xiaoai.install" => "安装超级小爱({path})",

    // ── GUI 警告 ──
    "gui.warn.no_full" => "未检测到完整版小米电脑管家。通过本工具安装后会自动刷新。",
    "gui.warn.recent_error" => "最近错误: ",

    // ── GUI 运行日志面板 ──
    "gui.log.title" => "运行日志",

    // ── GUI 卸载对话框 ──
    "gui.uninstall.msix" => "卸载旧版 MiDrop Ext",
    "gui.uninstall.product" => "卸载小米电脑管家 / 小米互联",

    // ── GUI 文件选择对话框 ──
    "gui.browse.title" => "选择安装包",
    "gui.browse.filter" => "安装包",

    // ── TUI ──
    "tui.tab.patches" => "增强",
    "tui.tab.install" => "安装",
    "tui.tab.uninstall" => "卸载",
    "tui.tab.log" => "日志",
    "tui.header.ready" => "就绪",
    "tui.header.limited" => "受限",
    "tui.overlay.confirm" => "确认操作",
    "tui.overlay.resize" => "请放大终端以查看完整确认信息。",
    "tui.overlay.input.title" => "输入 — {target}",
    "tui.overlay.confirm.yn" => "按 Y 确认 / N 取消",
    "tui.overlay.input.hint" => "Enter 确认 / Esc 取消",
    "tui.shortcuts.global" => "退出",
    "tui.shortcuts.tab" => "切换面板",
    "tui.shortcuts.patches" => "Tab 切换面板  ↑↓ 选择  ←→ 按钮  Enter 执行  C 修改  S 状态  R 刷新  Q 退出",
    "tui.shortcuts.install" => "↑↓ 选包  Enter 安装  E 导出调试日志  R 刷新  Tab 切换  Q 退出",
    "tui.shortcuts.uninstall" => "Tab 切换面板  ↑↓ 选择  Enter 确认  R 刷新  Q 退出",
    "tui.shortcuts.log" => "E 导出调试日志  ↑↓/PgUp/PgDn 滚动  R 刷新  Tab 切换  Q 退出",
    "tui.shortcuts.input" => "Enter 确认  Esc 取消  Backspace 退格",
    "tui.shortcuts.confirm" => "Y 确认  N/Esc 取消",
    "tui.shortcuts.scroll" => "滚动",
    "tui.shortcuts.model.hint" => "m—切换预设  c—自定义",
    "tui.shortcuts.refresh" => "R — 刷新状态",

    // ── TUI 标签 ──
    "tui.model.custom" => "(自定义)",
    "tui.model.preset" => "机型",
    "tui.log.start" => "▶ 开始: {label}",
    "tui.log.done" => "✓ 完成: {label}",
    "tui.log.failed" => "{label} 失败: {error}",
    "tui.log.worker.failed" => "后台操作异常退出",
    "tui.log.cancelled" => "已取消操作",
    "tui.log.error" => "❌ 错误: {error}",

    // ── TUI 安装面板 ──
    "tui.install.title" => "支持从 URL 下载 或 指定本地安装包：",
    "tui.install.desc" => "文件名仅用于筛选候选。请核实安装包来源与安装结果。",
    "tui.install.hint.cmd1" => "  MIPCPlus_CLI install --url https://...",
    "tui.install.hint.cmd2" => "  MIPCPlus_CLI install --installer XiaomiPCManager.exe",
    "tui.install.hint.xiaoai1" => "  MIPCPlus_CLI xiaoai install --url https://...",
    "tui.install.hint.xiaoai2" => "  MIPCPlus_CLI xiaoai install --installer XiaoaiAgent_Setup.exe",

    // ── TUI 卸载提示 ──
    "tui.uninstall.msix.desc" => "只卸载旧版 MiDrop Ext，完成后重启资源管理器",
    "tui.uninstall.product.desc" => "完整卸载小米电脑管家 / 小米互联（不可逆，需二次确认）",
    "tui.uninstall.key.hint" => "  Enter — 执行  ",

    // ── TUI 日志面板 ──
    "tui.log.empty" => "尚无日志 — 执行操作后此处显示结果",
    "tui.log.scroll.hint" => "% — ↑↓/PgUp/PgDn/Home/End 滚动",
    "tui.log.count" => "{current}/{total} 条",

    // ── TUI 输入对话框 ──
    "tui.input.device" => "设备伪装",
    "tui.input.title" => " 自定义机型 — {target_label} ",

    // ── TUI 状态 ──
    "tui.status.loading" => " (正在加载…) ",
    "tui.confirm.title" => " ⚠ 确认卸载 ",

    // ── TUI 机型日志 ──
    "tui.log.model.set" => "已设置机型: {model}",
    "tui.log.model.switch" => "📱 设备伪装机型切换为: {code} [{name}]",
    "tui.log.uninstall.fetch.error" => "✗ 获取卸载信息失败: {error}",

    // ── TUI 操作标签 ──
    "tui.op.locale.apply" => "地区伪装 · 应用",
    "tui.op.locale.revert" => "地区伪装 · 还原",
    "tui.op.camera.apply" => "摄像头弹窗抑制 · 应用",
    "tui.op.camera.revert" => "摄像头弹窗抑制 · 还原",
    "tui.op.hotkey.apply" => "鼠标快捷键 · 应用",
    "tui.op.hotkey.revert" => "鼠标快捷键 · 还原",
    "tui.op.audio.wifi" => "音频流转 · WiFi",
    "tui.op.audio.lan" => "音频流转 · LAN",
    "tui.op.audio.revert" => "音频流转 · 还原",
    "tui.op.device.apply" => "设备伪装 · 应用({model})",
    "tui.op.device.revert" => "设备伪装 · 还原",
    "tui.op.xiaoai.apply" => "超级小爱 · 应用",
    "tui.op.xiaoai.revert" => "超级小爱 · 还原",
    "tui.op.xiaoai.install" => "超级小爱 · 安装并注入",
    "tui.op.uninstall.msix" => "卸载旧版 MiDrop Ext",
    "tui.op.uninstall.product" => "卸载小米电脑管家 / 小米互联",

    // ── 卸载模块 ──
    "uninstall.start.manager" => "开始卸载小米电脑管家: {root}",
    "uninstall.start.continuity" => "开始卸载小米互联 / PcContinuity: {root}",
    "uninstall.running.uninstaller" => "  正在运行卸载程序: {exe}",
    "uninstall.remover.not.removed" => "  ⚠ 卸载程序未删除自身, 卸载可能未完成: {exe}",
    "uninstall.main.done" => "  ✓ 主程序卸载完成",
    "uninstall.removing.services" => "  正在移除服务…",
    "uninstall.service.removed" => "    ✓ 已删除服务: {name}",
    "uninstall.service.failed" => "    ⚠ 删除服务 {name} 失败: {error}",
    "uninstall.cleaning.files" => "  正在清理文件…",
    "uninstall.done.manager" => "✓ 小米电脑管家卸载完成",
    "uninstall.done.continuity" => "✓ 小米互联 / PcContinuity 卸载完成",
    "uninstall.sub.not.installed" => "  - {label} 未安装, 跳过",
    "uninstall.sub.uninstalling" => "  正在卸载 {label}: {exe}",
    "uninstall.sub.done" => "    ✓ {label} 卸载完成",
    "uninstall.sub.not.removed" => "    ⚠ {label} 卸载程序未删除自身, 卸载可能未完成",
    "uninstall.sub.failed" => "    ⚠ 卸载 {label} 失败: {error}",
    "uninstall.sub.no.uninstaller" => "    ⚠ {label} 目录存在但未找到 uninstall.exe",
    "uninstall.sub.no.version" => "    ⚠ {label} 目录存在但无版本子目录",
    "uninstall.clean.programdata" => "    ✓ 已删除 C:\\ProgramData\\MI",
    "uninstall.clean.programdata.failed" => "    ⚠ 清理 C:\\ProgramData\\MI 失败: {error}",
    "uninstall.clean.dir" => "    ✓ 已删除 {path}",
    "uninstall.clean.dir.failed" => "    ⚠ 清理 {path} 失败: {error}",
    "uninstall.desc.manager" => "将卸载 小米电脑管家\n\n安装目录: {root}\n包含: 主程序, AIService, MiService\n将删除所有相关服务与临时文件\n\n此操作不可逆! ",
    "uninstall.desc.continuity" => "将卸载 小米互联 / PcContinuity\n\n安装目录: {root}\n将删除所有相关服务与临时文件\n\n此操作不可逆! ",
    "uninstall.desc.coexistence" => "同时检测到小米电脑管家和小米互联. \n当前不支持同时安装, 请逐一卸载. ",
    "uninstall.desc.none" => "未检测到已安装的小米电脑管家或小米互联",
    "uninstall.no.msix" => "未检测到 MiDrop Ext MSIX 包",
    "uninstall.msix.done" => "✓ 已卸载 MiDrop Ext MSIX 包: {pkg}",
    "uninstall.explorer.restarted" => "✓ 已重启资源管理器",

    // ── Ops 模块 ──
    "ops.restart.hint" => "提示: 补丁已完成, 请手动重新启动小米电脑管家使其生效. ",
});

tr_table!(tr_en, {
    "IsPortraitCenterSupported" => "Portrait centering",
    "IsNoiseReductionSupported" => "AI noise reduction",
    "IsSmartTrackSupported" => "Smart sound tracking",
    "IsControlCenterSmartTrackSupported" => "Smart tracking in Control Center",
    "IsSubtitleTranscriptionSupported" => "Subtitle transcription",
    "IsNfcShareSupported" => "NFC sharing",
    "IsTouchpadInstallationGuideSupported" => "Touchpad setup guide",
    "RemoteFileManager" => "File service",
    "MeetingAssistant" => "Meeting assistant (audio and bandwidth)",
    "AnomalyRepair" => "Anomaly repair and recovery after restart",
    "DiskSpaceReminder" => "Low disk space reminder",
    "Touchpad" => "Touchpad settings and tap to click",
    "XiaomiNetworkModule" => "Xiaomi network module (requires module)",
    "AiBrightness" => "AI brightness (requires compatible hardware)",
    "ScreenTouch" => "Touchscreen (requires touch input)",
    "OsdNumLock" => "Num Lock notification",
    "control.choose" => "Select features…",
    "control.select" => "Select all",
    "control.clear" => "Clear",
    "control.count" => "Selected",
    "control.apply" => "Apply selected",
    "control.revert" => "Restore selected",
    "control.settings" => "Settings",
    "control.center" => "Control Center",
    "control.on" => "Applied",
    "control.off" => "Original",
    "control.empty" => "No features available. Refresh and check the status.",
    "control.hint" => "Only selected features will change. Driver and performance settings follow your device.",
    "control.keys" => "↑↓ Move  Space Toggle  S All/None  A Apply  R Restore  Esc Back",
    "install.wait" => "Waiting for setup to exit and refresh",
    // ── 通用 ──
    "app.title" => "MIPCPlus",
    "btn.apply" => "Apply",
    "btn.revert" => "Revert",
    "btn.refresh" => "Refresh",
    "btn.cancel" => "Cancel",
    "btn.wifi" => "WiFi",
    "btn.lan" => "LAN",
    "btn.select" => "Select",
    "btn.start-install" => "Install",
    "btn.confirm" => "Confirm Uninstall",
    "btn.clear-log" => "Clear Log",
    "debug.export" => "Export JSON",
    "debug.dialog" => "Save new debug log (contains local paths, review before sharing)",
    "debug.saved" => "Debug log saved to {path}. Review local paths before sharing.",
    "debug.failed" => "Log export failed",
    "debug.wait" => "E Export debug log",
    "btn.browse" => "Browse…",
    "hint.custom" => "Custom",
    "hint.model.code" => "Model Code",
    "hint.custom.confirmed" => "Custom model set",
    "hint.custom.tui" => "c—Custom",
    "hint.preset.tui" => "m—Cycle Preset",
    "hint.uninstall.msix" => "Detect and remove MiDrop Ext MSIX package, then restart Explorer",
    "hint.uninstall.product" => "Complete uninstall: main program, sub-products, services, temp files (irreversible!)",
    "hint.uninstall.warn" => "Warning: uninstall is irreversible!",
    "hint.log.empty" => "Operation log will appear here…",
    "hint.install.tui" => "💡 Install via command line: MIPCPlus_CLI install",

    // ── 面板/章节标题 ──
    "section.status" => "Install Status",
    "section.patches" => "Enhancements",
    "section.uninstall" => "Uninstall",
    "section.install" => "Install",
    "section.log" => "Log",
    "section.confirm.uninstall" => "Confirm Uninstall",
    "section.input.model" => " Custom Model — {target_label} ",
    "section.status.full" => "Install Status",

    // ── 补丁标签 ──
    "patch.locale" => "Region",
    "patch.continuity" => "LAN Discovery",
    "patch.continuity.desc" => "Start services in order to restore phone discovery after boot.",
    "continuity.restart" => "Restart services",
    "continuity.guard" => "Check at logon",
    "op.continuity.apply" => "LAN discovery · Apply",
    "op.continuity.revert" => "LAN discovery · Revert",
    "patch.control" => "Unlock Features",
    "patch.control.hint" => "Control Center and Settings · File service, meetings",
    "patch.control.detail" => "Features · Control Center and Settings",
    "patch.control.desc" => "Show File service and meeting options. Driver and performance options follow the device.",
    "op.control.apply" => "Unlock Features · Apply",
    "op.control.revert" => "Unlock Features · Revert",
    "patch.midrop" => "Xiaomi Share",
    "patch.midrop.desc" => "Not added · Windows 11 context menu and Share",
    "patch.midrop.invalid" => "Invalid signature. See installation status.",
    "patch.midrop.certificate" => "Verify and trust the certificate before adding entries",
    "btn.midrop.add" => "Add entries",
    "btn.midrop.remove" => "Remove entries",
    "btn.midrop.trust" => "Trust certificate",
    "btn.midrop.trust.confirm" => "Confirm trust",
    "op.midrop.trust" => "Xiaomi Share · Trust signing certificate",
    "midrop.trust.description" => "Trust the self-signed code signing certificate for CN=Higanoneko for all users of this PC?\nIt will be added to Local Machine → Trusted People. Other apps signed with this certificate may also be trusted.\n\nValid until {expires} UTC\nSHA-256 fingerprint\n{sha256}\n\nCheck the fingerprint against a trusted release source. Cancel if unsure. This only installs the certificate.",
    "midrop.trust.already" => "This certificate is already trusted.",
    "midrop.trust.prompt" => "Trust this certificate? Enter y to confirm [y/N] ",
    "midrop.trust.cancelled" => "Cancelled. No certificate was installed.",
    "midrop.trust.interactive" => "Use an interactive terminal to verify and confirm the certificate.",
    "patch.midrop.missing" => "MiDropExt requires the bundled build",
    "patch.midrop.legacy" => "Remove legacy MiDrop Ext in Uninstall first",
    "patch.midrop.restore" => "Added · Removing entries keeps Xiaomi’s original menu",
    "patch.midrop.migrate" => "Replace the MiPCM menu and Share entries",
    "btn.midrop.migrate" => "Migrate entries",
    "op.midrop.apply" => "Xiaomi Share · Add menu and Share entries",
    "op.midrop.revert" => "Xiaomi Share · Remove extension",
    "patch.camera" => "Camera Toast",
    "patch.hotkey" => "Mouse Hotkeys",
    "patch.audio" => "Audio Stream",
    "patch.legacy.restore" => "Legacy device proxy · Restore only",
    "patch.legacy.restore.desc" => "6.0 keeps your device model. Restore the previous device proxy here.",
    "patch.device" => "Device Spoof",
    "patch.xiaoai" => "Super XiaoAI",
    "patch.locale.detail" => "Region (micont_rtm.dll)",
    "patch.camera.detail" => "Camera Toast Suppression (PcControlCenter.dll)",
    "patch.hotkey.detail" => "Mouse Hotkeys (including two side buttons)",
    "patch.audio.detail" => "Audio Stream Broadcast Mode",
    "patch.device.detail" => "Device Spoof (msimg32.dll)",
    "patch.xiaoai.detail" => "Super XiaoAI (userenv.dll)",
    "patch.locale.desc" => "Match the phone region for cross-device clipboard on 6.0.",
    "region.input" => "Phone region (two letters)",
    "region.shortcut" => "Phone region {region} · Press C to edit",
    "region.invalid" => "Use a two-letter region code, e.g. CN or US.",
    "operation.wait" => "Working…",
    "patch.camera.desc" => "Suppress camera status confirmation toast",
    "patch.hotkey.desc" => "Use middle, right, and both mouse side buttons as hotkeys",
    "patch.audio.desc" => "Switch broadcast mode / fix dual-NIC audio dropout",
    "patch.device.desc" => "Deploy msimg32.dll proxy + write registry model",
    "patch.xiaoai.desc" => "Deploy the dedicated userenv.dll required for install and runtime; reboot afterwards",

    // ── CLI 命令 ──
    "cli.about" => "Enhancements for Xiaomi PC Manager and Xiaomi HyperConnect",
    "cli.cmd.status" => "View installation info and patch status",
    "cli.cmd.locale" => "Locale spoof (micont_rtm.dll)",
    "cli.cmd.camera" => "Suppress camera toast (PcControlCenter.dll)",
    "cli.cmd.audio" => "MiPCAudio broadcast mode (wireless/wired, unified identity, dual-NIC fix)",
    "cli.cmd.device" => "Device spoof (deploy msimg32.dll + registry model)",
    "cli.cmd.install" => "Install MiPCManager / MiContinuity (auto-detect product type)",
    "cli.cmd.uninstall" => "Uninstall MiDrop Ext MSIX or MiPCManager / MiContinuity",
    "cli.cmd.apply" => "Apply patch",
    "cli.cmd.revert" => "Revert patch",
    "cli.cmd.audio.apply" => "Switch broadcast mode",
    "cli.cmd.audio.revert" => "Revert audio stream patch",
    "cli.cmd.device.apply" => "Apply device spoof",
    "cli.cmd.device.revert" => "Revert device spoof",
    "cli.cmd.msix" => "Uninstall MiDrop Ext MSIX package (restart Explorer afterwards)",
    "cli.cmd.product" => "Complete uninstall of MiPCManager / MiContinuity (main + sub-products + services + cleanup, irreversible)",

    // ── CLI 参数帮助 ──
    "cli.arg.dll" => "Specify target DLL path (auto-detect install dir by default)",
    "cli.arg.no_kill" => "Don't auto-close related processes",
    "cli.arg.region" => "Spoof region code (default CN)",
    "cli.arg.no_registry" => "Don't modify registry",
    "cli.arg.mode" => "Broadcast medium: wifi (wireless, default) or lan (wired)",
    "cli.arg.dir" => "Specify version directory (auto-detect by default)",
    "cli.arg.no_wifi_route" => "Don't auto-manage Wi-Fi local-subnet route (used in wireless mode for dual-NIC same-subnet fix)",
    "cli.arg.model" => "Model code (default: first entry in devicelist.yaml)",
    "cli.arg.installer" => "Explicitly specify .exe installer",
    "cli.arg.url" => "Download from HTTP(S) URL",

    // ── CLI 运行时消息 ──
    "cli.error" => "Error: {error}",
    "cli.confirm.uninstall" => "Confirm uninstall? Enter y to continue: ",
    "cli.cancelled.uninstall" => "Uninstall cancelled.",
    "cli.cancelled.install" => "Install cancelled.",
    "cli.downloading" => "Downloading installer to {path}",
    "cli.found.installer" => "Found {kind} installer: {path}",
    "cli.found.xiaoai.installer" => "Found Super XiaoAI installer: {path}",
    "cli.multiple.installers" => "Found multiple installers:",
    "cli.choose.installer" => "Choose installer: ",
    "cli.invalid.choice" => "Invalid installer selection",
    "cli.no.installer.found" => "No .exe containing XiaomiPCManager, HyperConnect or 小米互联 found beside this tool.",
    "cli.no.xiaoai.installer.found" => "No .exe containing XiaoaiAgent found beside this tool.",
    "cli.cancel.option" => "Cancel",
    "cli.choose.option" => "Choose: ",
    "cli.menu.download_url" => "Enter download URL",
    "cli.menu.local_file" => "Specify local .exe installer",
    "cli.prompt.url" => "Enter HTTP(S) download URL: ",
    "cli.prompt.path" => "Enter .exe installer path: ",
    "cli.invalid.selection" => "Invalid selection",

    // ── 安装包分类 ──
    "install.kind.manager" => "MiPCManager (XiaomiPCManager)",
    "install.kind.continuity" => "MiContinuity / Interconnection (HyperConnect / PcContinuity)",

    // ── 安装 GUI ──
    "install.title" => "Install MiPCManager / MiContinuity",
    "install.kind.xiaoai" => "Super XiaoAI",
    "install.local.choose" => "Choose an installer beside this tool…",
    "install.local.empty" => "No installer found. Add an installer beside this tool and press R.",
    "install.xiaoai.title" => "Install Super XiaoAI",
    "install.xiaoai.note" => "When a recognized installer exits, the tool patches Super XiaoAI. Verify the result and restart Windows.",
    "install.download.placeholder" => "HTTP(S) download URL…",
    "install.file.placeholder" => "Choose local .exe installer…",
    "install.download.and.install" => "Download & Install",

    // ── GUI 下载 ──
    "gui.downloading.start" => "Downloading: {url}",

    // ── GUI 安装操作标签 ──
    "gui.op.locale.apply" => "Locale Spoof",
    "gui.op.locale.revert" => "Locale Spoof · Revert",
    "gui.op.device.apply" => "Device Spoof({model})",
    "gui.op.device.revert" => "Device Spoof · Revert",
    "gui.op.camera.apply" => "Camera Toast",
    "gui.op.camera.revert" => "Camera Toast · Revert",
    "gui.op.hotkey.apply" => "Mouse Hotkeys",
    "gui.op.hotkey.revert" => "Mouse Hotkeys · Revert",
    "gui.op.audio.wifi" => "Audio · WiFi",
    "gui.op.audio.lan" => "Audio · LAN",
    "gui.op.audio.revert" => "Audio · Revert",
    "gui.op.uninstall.msix" => "Uninstall MSIX",
    "gui.op.uninstall.product" => "Uninstall Product",
    "gui.op.install" => "Install({path})",
    "gui.op.xiaoai.apply" => "Super XiaoAI · Apply",
    "gui.op.xiaoai.revert" => "Super XiaoAI · Revert",
    "gui.op.xiaoai.install" => "Install Super XiaoAI({path})",

    // ── GUI 警告 ──
    "gui.warn.no_full" => "Full XiaomiPCManager not detected. Setup launched here refreshes the status automatically.",
    "gui.warn.recent_error" => "Recent error: ",

    // ── GUI 运行日志面板 ──
    "gui.log.title" => "Operation Log",

    // ── GUI 卸载对话框 ──
    "gui.uninstall.msix" => "Remove legacy MiDrop Ext",
    "gui.uninstall.product" => "Uninstall MiPCManager / MiContinuity",

    // ── GUI 文件选择对话框 ──
    "gui.browse.title" => "Choose Installer",
    "gui.browse.filter" => "Installer",

    // ── TUI ──
    "tui.tab.patches" => "Enhance",
    "tui.tab.install" => "Install",
    "tui.tab.uninstall" => "Uninstall",
    "tui.tab.log" => "Log",
    "tui.header.ready" => "Ready",
    "tui.header.limited" => "Limited",
    "tui.overlay.confirm" => "Confirm",
    "tui.overlay.resize" => "Enlarge the terminal to review all details.",
    "tui.overlay.input.title" => "Enter — {target}",
    "tui.overlay.confirm.yn" => "Y to confirm / N to cancel",
    "tui.overlay.input.hint" => "Enter to confirm / Esc to cancel",
    "tui.shortcuts.global" => "Quit",
    "tui.shortcuts.tab" => "Switch Panel",
    "tui.shortcuts.patches" => "Tab Panel  Up/Down Select  Left/Right Button  Enter Run  C Edit  S Status  R Refresh  Q Quit",
    "tui.shortcuts.install" => "↑↓ Choose  Enter Install  E Export JSON  R Refresh  Tab Panels  Q Quit",
    "tui.shortcuts.uninstall" => "Tab Panel  Up/Down Select  Enter Run  R Refresh  Q Quit",
    "tui.shortcuts.log" => "E Export JSON  ↑↓/PgUp/PgDn Scroll  R Refresh  Tab Panels  Q Quit",
    "tui.shortcuts.input" => "Enter Confirm  Esc Cancel  Backspace Delete",
    "tui.shortcuts.confirm" => "Y Confirm  N/Esc Cancel",
    "tui.shortcuts.scroll" => "Scroll",
    "tui.shortcuts.model.hint" => "m—Cycle Preset  c—Custom",
    "tui.shortcuts.refresh" => "R — Refresh",

    // ── TUI 标签 ──
    "tui.model.custom" => "(Custom)",
    "tui.model.preset" => "Model",
    "tui.log.start" => "▶ Start: {label}",
    "tui.log.done" => "✓ Done: {label}",
    "tui.log.failed" => "{label} failed: {error}",
    "tui.log.worker.failed" => "Background operation ended unexpectedly",
    "tui.log.cancelled" => "Operation cancelled",
    "tui.log.error" => "❌ Error: {error}",

    // ── TUI 安装面板 ──
    "tui.install.title" => "Download from URL or specify local installer:",
    "tui.install.desc" => "File names only identify candidates. Check the source and installation result.",
    "tui.install.hint.cmd1" => "  MIPCPlus_CLI install --url https://...",
    "tui.install.hint.cmd2" => "  MIPCPlus_CLI install --installer XiaomiPCManager.exe",
    "tui.install.hint.xiaoai1" => "  MIPCPlus_CLI xiaoai install --url https://...",
    "tui.install.hint.xiaoai2" => "  MIPCPlus_CLI xiaoai install --installer XiaoaiAgent_Setup.exe",

    // ── TUI 卸载提示 ──
    "tui.uninstall.msix.desc" => "Remove only the legacy MiDrop Ext and restart Explorer",
    "tui.uninstall.product.desc" => "Complete uninstall of MiPCManager / MiContinuity (irreversible, confirmation required)",
    "tui.uninstall.key.hint" => "  Enter — Run  ",

    // ── TUI 日志面板 ──
    "tui.log.empty" => "No logs yet — results will appear here after operations",
    "tui.log.scroll.hint" => "% — Up/Down/PgUp/PgDn/Home/End to scroll",
    "tui.log.count" => "{current}/{total}",

    // ── TUI 输入对话框 ──
    "tui.input.device" => "Device Spoof",
    "tui.input.title" => " Custom Model — {target_label} ",

    // ── TUI 状态 ──
    "tui.status.loading" => "(Loading…)",
    "tui.confirm.title" => " ⚠ Confirm Uninstall ",

    // ── TUI 机型日志 ──
    "tui.log.model.set" => "Model set: {model}",
    "tui.log.model.switch" => "📱 Device model switched to: {code} [{name}]",
    "tui.log.uninstall.fetch.error" => "✗ Failed to get uninstall info: {error}",

    // ── TUI 操作标签 ──
    "tui.op.locale.apply" => "Locale Spoof · Apply",
    "tui.op.locale.revert" => "Locale Spoof · Revert",
    "tui.op.camera.apply" => "Camera Toast · Apply",
    "tui.op.camera.revert" => "Camera Toast · Revert",
    "tui.op.hotkey.apply" => "Mouse Hotkeys · Apply",
    "tui.op.hotkey.revert" => "Mouse Hotkeys · Revert",
    "tui.op.audio.wifi" => "Audio Stream · WiFi",
    "tui.op.audio.lan" => "Audio Stream · LAN",
    "tui.op.audio.revert" => "Audio Stream · Revert",
    "tui.op.device.apply" => "Device Spoof · Apply({model})",
    "tui.op.device.revert" => "Device Spoof · Revert",
    "tui.op.xiaoai.apply" => "Super XiaoAI · Apply",
    "tui.op.xiaoai.revert" => "Super XiaoAI · Revert",
    "tui.op.xiaoai.install" => "Super XiaoAI · Install and Inject",
    "tui.op.uninstall.msix" => "Remove legacy MiDrop Ext",
    "tui.op.uninstall.product" => "Uninstall MiPCManager / MiContinuity",

    // ── 卸载模块 ──
    "uninstall.start.manager" => "Starting uninstall of MiPCManager: {root}",
    "uninstall.start.continuity" => "Starting uninstall of MiContinuity / PcContinuity: {root}",
    "uninstall.running.uninstaller" => "  Running uninstaller: {exe}",
    "uninstall.remover.not.removed" => "  ⚠ Uninstaller did not delete itself, uninstall may be incomplete: {exe}",
    "uninstall.main.done" => "  ✓ Main program uninstall complete",
    "uninstall.removing.services" => "  Removing services…",
    "uninstall.service.removed" => "    ✓ Service removed: {name}",
    "uninstall.service.failed" => "    ⚠ Failed to remove service {name}: {error}",
    "uninstall.cleaning.files" => "  Cleaning files…",
    "uninstall.done.manager" => "✓ MiPCManager uninstall complete",
    "uninstall.done.continuity" => "✓ MiContinuity / PcContinuity uninstall complete",
    "uninstall.sub.not.installed" => "  - {label} not installed, skipped",
    "uninstall.sub.uninstalling" => "  Uninstalling {label}: {exe}",
    "uninstall.sub.done" => "    ✓ {label} uninstall complete",
    "uninstall.sub.not.removed" => "    ⚠ {label} uninstaller did not delete itself, uninstall may be incomplete",
    "uninstall.sub.failed" => "    ⚠ {label} uninstall failed: {error}",
    "uninstall.sub.no.uninstaller" => "    ⚠ {label} directory exists but uninstall.exe not found",
    "uninstall.sub.no.version" => "    ⚠ {label} directory exists but no version subdirectory",
    "uninstall.clean.programdata" => "    ✓ Removed C:\\ProgramData\\MI",
    "uninstall.clean.programdata.failed" => "    ⚠ Failed to clean C:\\ProgramData\\MI: {error}",
    "uninstall.clean.dir" => "    ✓ Removed {path}",
    "uninstall.clean.dir.failed" => "    ⚠ Failed to clean {path}: {error}",
    "uninstall.desc.manager" => "Will uninstall MiPCManager\n\nInstall dir: {root}\nIncludes: main app, AIService, MiService\nWill remove all services and temp files\n\nThis is irreversible!",
    "uninstall.desc.continuity" => "Will uninstall MiContinuity / PcContinuity\n\nInstall dir: {root}\nWill remove all services and temp files\n\nThis is irreversible!",
    "uninstall.desc.coexistence" => "Both MiPCManager and MiContinuity detected.\nCurrently does not support co-installation. Please uninstall one first.",
    "uninstall.desc.none" => "No installed MiPCManager or MiContinuity detected",
    "uninstall.no.msix" => "MiDrop Ext MSIX package not detected",
    "uninstall.msix.done" => "✓ Uninstalled MiDrop Ext MSIX: {pkg}",
    "uninstall.explorer.restarted" => "✓ Explorer restarted",

    // ── Ops 模块 ──
    "ops.restart.hint" => "Hint: Patches applied. Please restart MiPCManager manually for changes to take effect.",
});
