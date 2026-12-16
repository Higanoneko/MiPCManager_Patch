pub mod dotnet;

use self::dotnet::{InjectOutcome, inject_guard_return};
use super::PatchState;
use crate::{
    infra::pe::PeImage,
    install::{FilePlan, FileSnapshot},
};
use anyhow::Result;
use std::path::Path;

/// 目标程序集文件名。
pub const TARGET_DLL: &str = "PcControlCenter.dll";

/// 目标类型简单名。
const TYPE_NAME: &str = "SynergyUIService";
/// 目标方法名后缀（显式接口实现，元数据中带接口全名前缀）。
const METHOD_SUFFIX: &str = "ExceptionCallback";
/// 实例方法参数下标：arg0=this，arg1=exception_id。
const ARG_INDEX: u8 = 1;
/// `CameraExceptionId.kLOCAL_CAMERA_DISABLED` 的枚举值。
const KLOCAL_CAMERA_DISABLED: i32 = 3;
/// 注入方法体所在新节名（≤8 字节）。
const SECTION_NAME: &str = ".mipatch";

fn patch_bytes(data: &mut Vec<u8>) -> Result<InjectOutcome> {
    let mut pe = PeImage::parse(std::mem::take(data))?;
    let outcome = inject_guard_return(
        &mut pe,
        TYPE_NAME,
        METHOD_SUFFIX,
        ARG_INDEX,
        KLOCAL_CAMERA_DISABLED,
        SECTION_NAME,
    )?;
    *data = pe.data;
    Ok(outcome)
}

pub(crate) fn plan_apply(path: &Path) -> Result<FilePlan<InjectOutcome>> {
    let snapshot = FileSnapshot::read(path)?;
    snapshot.validate_backup(patch_bytes)?;
    let mut file = snapshot.edit();
    let outcome = patch_bytes(&mut file.after)?;
    Ok(FilePlan::new([file], outcome))
}

pub fn apply(path: &Path) -> Result<InjectOutcome> {
    plan_apply(path)?.commit()
}

pub(crate) fn plan_revert(path: &Path) -> Result<FilePlan<()>> {
    let snapshot = FileSnapshot::read(path)?;
    snapshot.validate_backup(patch_bytes)?;
    let file = snapshot.restore()?;
    Ok(FilePlan::new([file], ()))
}

pub fn revert(path: &Path) -> Result<()> {
    plan_revert(path)?.commit()
}

pub fn current_state(path: &Path) -> Result<PatchState> {
    if !path.try_exists()? {
        return Ok(PatchState::Missing);
    }
    let snapshot = FileSnapshot::read(path)?;
    if snapshot.validate_backup(patch_bytes).is_err() {
        return Ok(PatchState::External);
    }
    let has_original = snapshot.has_distinct_backup();
    let state = match patch_bytes(&mut snapshot.into_bytes()) {
        Ok(InjectOutcome::Patched) => PatchState::Original,
        Ok(InjectOutcome::AlreadyPatched) if !has_original => PatchState::NeedsRecovery,
        Ok(InjectOutcome::AlreadyPatched) => PatchState::Applied,
        Err(_) => PatchState::Incompatible,
    };
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn truncated_assembly_cannot_leave_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(TARGET_DLL);
        let mut bytes = vec![0u8; 0x40 + 25];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c] = 0x40;
        bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
        fs::write(&path, &bytes).unwrap();
        assert!(apply(&path).is_err());
        assert!(!crate::install::backup_path(&path).exists());
        assert_eq!(fs::read(path).unwrap(), bytes);
    }

    #[test]
    #[ignore = "requires MIPCM_CAMERA_FIXTURE"]
    fn camera_sample_round_trip() {
        let bytes = fs::read(std::env::var_os("MIPCM_CAMERA_FIXTURE").unwrap()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(TARGET_DLL);
        fs::write(&path, &bytes).unwrap();
        assert_eq!(current_state(&path).unwrap(), PatchState::Original);
        assert_eq!(apply(&path).unwrap(), InjectOutcome::Patched);
        assert_eq!(current_state(&path).unwrap(), PatchState::Applied);
        assert_eq!(apply(&path).unwrap(), InjectOutcome::AlreadyPatched);
        revert(&path).unwrap();
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}
