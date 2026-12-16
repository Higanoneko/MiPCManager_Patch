//! 只修改页面正在使用的机型条件。每一组都需同时满足路由或 API 证据、
//! 唯一表达式和上下文。# 只接受压缩后的单个标识符，不跨运算符或属性访问。

use super::{Gate, Group};

const SHOW: &[u8] = b"||!0)";
const REMOVE_EXCLUSION: &[u8] = b"&&!1)";
const TOUCH_INPUT: &[u8] = br#"||"undefined"!=typeof navigator&&navigator.maxTouchPoints>0)"#;

pub(super) const GROUPS: &[Group] = &[
    Group {
        key: "RemoteFileManager",
        requires: &[
            b"smartshare.appSetting.getRemoteFileManagement",
            b"smartshare.appSetting.setRemoteFileManagement",
        ],
        gates: &[Gate {
            before: ".productModel,#=",
            expr: "Boolean(#&&function(#,#){var #;return!0===(null===(#=#(#).tabs.deviceConnect)||void 0===#?void 0:#.features.includes(#))}(#,#.RemoteFileManager))",
            after: ",",
            suffix: SHOW,
        }],
    },
    Group {
        key: "MeetingAssistant",
        requires: &[
            b".MeetingAssistant}}",
            b"voiceprint_record_info",
            b"voiceprint_record_start",
            b"get_meeting_bandwidth_protection",
            b"set_meeting_bandwidth_protection",
        ],
        gates: &[
            Gate {
                before: ".MeetingAssistant?",
                expr: "!0===(null===(#=#.tabs.meetingAssistant)||void 0===#?void 0:#.enabled)",
                after: ":",
                suffix: SHOW,
            },
            Gate {
                before: "=",
                expr: "#(#.MeetingAssistant,#.SmartNoiseCanceling)",
                after: ",",
                suffix: SHOW,
            },
            Gate {
                before: "=",
                expr: "#(#.MeetingAssistant,#.BandwidthProtection)",
                after: ";",
                suffix: SHOW,
            },
        ],
    },
    Group {
        key: "AnomalyRepair",
        requires: &[
            b".AnomalyRepair}}",
            b"get_application_anomaly_monitoring_and_repair",
            b"set_application_anomaly_monitoring_and_repair",
            b"get_abnormal_restart_environment_recovery",
            b"set_abnormal_restart_environment_recovery",
        ],
        gates: &[Gate {
            before: ".AnomalyRepair?",
            expr: "[#.P52,#.N56SR,#.N57SR,#.Q52,#.P58,#.P59].includes(#)",
            after: ":",
            suffix: SHOW,
        }],
    },
    Group {
        key: "DiskSpaceReminder",
        requires: &[
            b"moreSettingsType:",
            b"get_insufficient_disk_space_reminder",
            b"set_insufficient_disk_space_reminder",
        ],
        gates: &[Gate {
            before: "{productModel:#}=#(),#=",
            expr: "[#.P52,#.N56SR,#.N57SR,#.Q52].includes(#)",
            after: ",#=#((#=>#.cleanup.cleanupStage))",
            suffix: SHOW,
        }],
    },
    Group {
        key: "Touchpad",
        requires: &[
            b".Touchpad}}",
            b"get_touchpad_pressing_sensitivity",
            b"set_touchpad_pressing_sensitivity",
            b"get_single_finger_click_enable",
            b"set_single_finger_click_enable",
        ],
        gates: &[
            Gate {
                before: ".Touchpad?",
                expr: "!0===(null===(#=#.tabs.touchpad)||void 0===#?void 0:#.enabled)",
                after: ":",
                suffix: SHOW,
            },
            Gate {
                before: ".useMemo)((()=>",
                expr: "![#.P58,#.P59].includes(#)",
                after: "),[#])",
                suffix: SHOW,
            },
            // 三个条件中只更改轻触点击。第一个决定使用哪套手势协议，第三个决定控件样式。
            Gate {
                before: "{productModel:#}=#(),#=[#.P52,#.Q52].includes(#),#=",
                expr: "[#.P52,#.Q52].includes(#)",
                after: ",#=[#.P52,#.Q52].includes(#),[",
                suffix: SHOW,
            },
        ],
    },
    Group {
        key: "XiaomiNetworkModule",
        requires: &[
            b"xiaomi_network_module_supported",
            br#"case"xiaomiNetworkModule":return "#,
        ],
        gates: &[Gate {
            before: ".useMemo)((()=>",
            expr: "![#.M56,#.M57].includes(#)",
            after: "),[#])",
            suffix: SHOW,
        }],
    },
    Group {
        key: "AiBrightness",
        requires: &[
            b"is_support_ai_brightness",
            b"get_aibrightness_state",
            b"set_aibrightness",
        ],
        gates: &[Gate {
            // 取消跳过硬件探测的名单。保留管家对硬件探测结果的判断。
            before: ".AiBrightness),#=",
            expr: "[#.P58,#.P59,#.M56,#.M57].includes(#)",
            after: ",#=[",
            suffix: REMOVE_EXCLUSION,
        }],
    },
    Group {
        key: "ScreenTouch",
        requires: &[b"get_screen_touch", b"set_screen_touch"],
        gates: &[
            Gate {
                before: ".useEffect)((()=>{",
                expr: "[#.P52,#.Q52].includes(#)",
                after: "&&(console.log(",
                suffix: TOUCH_INPUT,
            },
            Gate {
                before: "]}),",
                expr: "[#.P52,#.Q52].includes(#)",
                after: r#"&&Object(#.jsx)(#.Fragment,{children:Object(#.jsx)("div",{className:#.a["setting-card-touch"]"#,
                suffix: TOUCH_INPUT,
            },
        ],
    },
    Group {
        key: "OsdNumLock",
        requires: &[
            b"get_osd_num_lock_enabled",
            b"register_osd_num_lock_enabled",
            b"set_osd_num_lock_enabled",
        ],
        gates: &[Gate {
            before: ".resolvedTheme)),#=",
            expr: "#.includes(#)",
            after: r#";return Object(#.useEffect)((()=>{(async function(){const #=await #("get_osd_caps_lock_enabled")"#,
            suffix: SHOW,
        }],
    },
];
