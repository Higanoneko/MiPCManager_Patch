//! 音频流转补丁：统一 IfType 广播身份 + Wi-Fi 本地子网路由修复。
//!
//! MiPCAudio / idmruntime 中的 IfType 补丁控制设备发现时的广播身份（无线 MAC / 有线 MAC）。
//! 但在无线广播且有线+Wi-Fi 位于同一 IPv4 子网时，Windows 会因有线跃点更低而将
//! MiPlayCastService 的 WFD 音频 TCP 会话从有线网卡出站；手机看到 PLAY 请求的
//! 来源 IP 与发现身份不一致，会立即 TEARDOWN。此时需在 Wi-Fi 子网上添加 metric=1
//! 的持久路由，强制媒体会话走 Wi-Fi。

use crate::infra;
use crate::install::{FilePlan, FileSnapshot};
use anyhow::{Result, ensure};
use std::path::Path;

mod route;
pub use route::{apply_wifi_route, revert_wifi_route, wifi_route_state};

// ── IfType 补丁（原 mipcaudio_lan）──────────────────────────────

pub const TARGET_MIPCAUDIO: &str = "MiPCAudio.exe";
pub const TARGET_IDMRUNTIME: &str = "idmruntime.dll";

/// IF_TYPE_IEEE80211：无线。
const IFTYPE_WIFI: u8 = 0x47;
/// IF_TYPE_ETHERNET_CSMACD：有线。
const IFTYPE_ETHERNET: u8 = 0x06;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BroadcastMode {
    Wireless,
    Wired,
}

impl BroadcastMode {
    fn iftype(self) -> u8 {
        match self {
            BroadcastMode::Wireless => IFTYPE_WIFI,
            BroadcastMode::Wired => IFTYPE_ETHERNET,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            BroadcastMode::Wireless => "无线 (WiFi)",
            BroadcastMode::Wired => "有线 (LAN)",
        }
    }
}

/// 一处"选 WiFi 网卡"判定的指令块特征：
/// 匹配 `prefix` ++ (值字节∈{0x47,0x06}) ++ `suffix`，待改写的就是中间那个值字节。
struct Site {
    file: &'static str,
    prefix: &'static [u8],
    suffix: &'static [u8],
}

/// 三处 IfType 选择器。`suffix` 取其后的条件跳转，确保特征唯一。
const SITES: &[Site] = &[
    // MiPCAudio.exe: cmp dword [r9+0x64], 0x47 ; jne (short)
    Site {
        file: TARGET_MIPCAUDIO,
        prefix: &[0x41, 0x83, 0x79, 0x64],
        suffix: &[0x75],
    },
    // idmruntime.dll: cmp dword [r14+0x64], 0x47 ; jne (near)
    Site {
        file: TARGET_IDMRUNTIME,
        prefix: &[0x41, 0x83, 0x7e, 0x64],
        suffix: &[0x0F, 0x85],
    },
    // idmruntime.dll: cmp dword [rbx+0x64], 0x47 ; jne (short)
    Site {
        file: TARGET_IDMRUNTIME,
        prefix: &[0x83, 0x7b, 0x64],
        suffix: &[0x75],
    },
];

/// 单个文件的处理结果。
#[derive(Default)]
pub struct FileOutcome {
    pub patched: usize,
    pub already: usize,
}

type Outcomes = Vec<(String, FileOutcome)>;

fn locate(data: &[u8], site: &Site) -> Result<usize> {
    infra::bytes::locate_single_byte(
        data,
        site.prefix,
        site.suffix,
        &[IFTYPE_WIFI, IFTYPE_ETHERNET],
    )
}

fn target(dir: &Path, file: &str) -> Result<(FileSnapshot, Vec<usize>)> {
    let snapshot = FileSnapshot::read(&dir.join(file))?;
    let mut indices: Vec<_> = SITES
        .iter()
        .filter(|site| site.file == file)
        .map(|site| locate(snapshot.bytes(), site))
        .collect::<Result<_>>()?;
    if let Some(original) = snapshot.backup() {
        // 只允许指定的 IfType 字节不同，直接比较各段，避免复制整份音频文件。
        indices.sort_unstable();
        ensure!(
            indices
                .iter()
                .all(|&i| matches!(original.get(i), Some(&IFTYPE_WIFI | &IFTYPE_ETHERNET))),
            "{file} 备份与当前版本不符"
        );
        ensure!(
            infra::bytes::equal_except(original, snapshot.bytes(), &indices),
            "{file} 已被外部修改或升级，请先核对备份"
        );
    }
    Ok((snapshot, indices))
}

pub(crate) fn plan_apply(dir: &Path, mode: BroadcastMode) -> Result<FilePlan<Outcomes>> {
    let mut changes = Vec::new();
    let mut results = Vec::new();
    for file in [TARGET_MIPCAUDIO, TARGET_IDMRUNTIME] {
        let (snapshot, indices) = target(dir, file)?;
        let mut change = snapshot.edit();
        let mut outcome = FileOutcome::default();
        for index in indices {
            if change.after[index] == mode.iftype() {
                outcome.already += 1;
            } else {
                change.after[index] = mode.iftype();
                outcome.patched += 1;
            }
        }
        changes.push(change);
        results.push((file.into(), outcome));
    }
    Ok(FilePlan::new(changes, results).backup_unchanged())
}

pub fn apply(dir: &Path, mode: BroadcastMode) -> Result<Outcomes> {
    plan_apply(dir, mode)?.commit()
}

pub(crate) fn plan_revert(dir: &Path) -> Result<FilePlan<()>> {
    let mut files = Vec::new();
    for file in [TARGET_MIPCAUDIO, TARGET_IDMRUNTIME] {
        ensure!(dir.join(file).is_file(), "目标文件 {file} 不存在");
        ensure!(
            crate::install::backup_path(&dir.join(file)).is_file(),
            "缺少 {file} 备份文件"
        );
    }
    for file in [TARGET_MIPCAUDIO, TARGET_IDMRUNTIME] {
        let (snapshot, _) = target(dir, file)?;
        files.push(snapshot.restore()?);
    }
    Ok(FilePlan::new(files, ()))
}

pub fn revert(dir: &Path) -> Result<()> {
    plan_revert(dir)?.commit()
}

pub fn current_state(dir: &Path) -> Vec<(String, String)> {
    [TARGET_MIPCAUDIO, TARGET_IDMRUNTIME]
        .into_iter()
        .map(|file| {
            let state = match target(dir, file) {
                Ok((snapshot, indices)) => {
                    if indices.iter().all(|&i| snapshot.bytes()[i] == IFTYPE_WIFI) {
                        BroadcastMode::Wireless.label().to_string()
                    } else if indices
                        .iter()
                        .all(|&i| snapshot.bytes()[i] == IFTYPE_ETHERNET)
                    {
                        BroadcastMode::Wired.label().to_string()
                    } else {
                        "部分应用（网卡选择不一致）".into()
                    }
                }
                Err(err) => format!("无法识别（{err}）"),
            };
            (file.into(), state)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install;
    use std::fs;

    #[test]
    fn incompatible_second_file_leaves_audio_untouched() {
        let dir = std::env::temp_dir().join(format!("mipcm_audio_group_{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let exe = dir.join(TARGET_MIPCAUDIO);
        let dll = dir.join(TARGET_IDMRUNTIME);
        let original = [SITES[0].prefix, &[IFTYPE_WIFI], SITES[0].suffix].concat();
        fs::write(&exe, &original).unwrap();
        fs::write(&dll, b"unsupported").unwrap();
        assert!(apply(&dir, BroadcastMode::Wired).is_err());
        assert_eq!(fs::read(&exe).unwrap(), original);
        assert!(!install::backup_path(&exe).exists());
        assert!(!install::backup_path(&dll).exists());

        let original_dll = [
            SITES[1].prefix,
            &[IFTYPE_WIFI],
            SITES[1].suffix,
            SITES[2].prefix,
            &[IFTYPE_WIFI],
            SITES[2].suffix,
        ]
        .concat();
        fs::write(&dll, &original_dll).unwrap();
        let result = apply(&dir, BroadcastMode::Wired).unwrap();
        assert_eq!(
            result.iter().map(|(_, item)| item.patched).sum::<usize>(),
            3
        );
        assert!(
            apply(&dir, BroadcastMode::Wired)
                .unwrap()
                .iter()
                .all(|(_, r)| r.patched == 0)
        );
        revert(&dir).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), original);
        assert_eq!(fs::read(&dll).unwrap(), original_dll);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn revert_requires_all_target_backups() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("mipcm_audio_rev_{}_{}", std::process::id(), nonce));
        fs::create_dir_all(&dir).unwrap();
        let dll = dir.join(TARGET_IDMRUNTIME);
        let exe = dir.join(TARGET_MIPCAUDIO);
        fs::write(&exe, b"changed-exe").unwrap();
        fs::write(&dll, b"changed").unwrap();
        fs::write(install::backup_path(&dll), b"original-dll").unwrap();

        let err = revert(&dir).unwrap_err();
        assert!(format!("{err:#}").contains(TARGET_MIPCAUDIO));
        assert_eq!(
            fs::read(&dll).unwrap(),
            b"changed",
            "缺少第二个备份时绝不能部分还原"
        );
        assert_eq!(fs::read(&exe).unwrap(), b"changed-exe");

        fs::write(install::backup_path(&exe), b"original-exe").unwrap();
        assert!(revert(&dir).is_err(), "不能用不匹配的备份覆盖新版本文件");
        assert_eq!(fs::read(&exe).unwrap(), b"changed-exe");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn revert_aborts_without_recreating_missing_exe() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("mipcm_audio_miss_{}_{}", std::process::id(), nonce));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(TARGET_MIPCAUDIO);
        let dll = dir.join(TARGET_IDMRUNTIME);
        fs::write(install::backup_path(&exe), b"original-exe").unwrap();
        fs::write(&dll, b"changed-dll").unwrap();
        fs::write(install::backup_path(&dll), b"original-dll").unwrap();

        let err = revert(&dir).unwrap_err();
        assert!(format!("{err:#}").contains("不存在"));
        assert!(!exe.exists(), "不得凭空重建已缺失的目标 EXE");
        assert_eq!(fs::read(&dll).unwrap(), b"changed-dll");

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "requires MIPCM_AUDIO_FIXTURE with MiPCAudio.exe and idmruntime.dll"]
    fn audio_sample_round_trip() {
        let src = std::path::PathBuf::from(std::env::var_os("MIPCM_AUDIO_FIXTURE").unwrap());
        let dir = tempfile::tempdir().unwrap();
        let exe = fs::read(src.join(TARGET_MIPCAUDIO)).unwrap();
        let dll = fs::read(src.join(TARGET_IDMRUNTIME))
            .or_else(|_| {
                fs::read(
                    src.join("OtherFileMaybeShouldPatch")
                        .join(TARGET_IDMRUNTIME),
                )
            })
            .unwrap();
        fs::write(dir.path().join(TARGET_MIPCAUDIO), &exe).unwrap();
        fs::write(dir.path().join(TARGET_IDMRUNTIME), &dll).unwrap();
        for mode in [BroadcastMode::Wired, BroadcastMode::Wireless] {
            apply(dir.path(), mode).unwrap();
            assert!(
                apply(dir.path(), mode)
                    .unwrap()
                    .iter()
                    .all(|(_, v)| v.patched == 0)
            );
        }
        revert(dir.path()).unwrap();
        assert_eq!(fs::read(dir.path().join(TARGET_MIPCAUDIO)).unwrap(), exe);
        assert_eq!(fs::read(dir.path().join(TARGET_IDMRUNTIME)).unwrap(), dll);
    }
}
