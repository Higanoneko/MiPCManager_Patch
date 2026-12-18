//! 最小化的 PE (Portable Executable) 读取与变换工具。
//!
//! 仅实现本项目所需的能力：解析节表、RVA↔文件偏移映射、读取数据目录、
//! 追加新节并把一段载荷（重定位后的方法体）写入其中，同时维护 `SizeOfImage`、
//! 节数量、丢弃 Authenticode 证书并重算 PE 校验和。
//!
//! 支持 PE32 和 PE32+ 的托管程序集。原有摄像头补丁仍限定为 PE32+。

use anyhow::{Context, Result, bail, ensure};

/// PE32+ 可选头中各字段相对“可选头起始”的偏移。
mod opt {
    pub const MAGIC: usize = 0;
    pub const SECTION_ALIGNMENT: usize = 32;
    pub const FILE_ALIGNMENT: usize = 36;
    pub const SIZE_OF_IMAGE: usize = 56;
    pub const SIZE_OF_HEADERS: usize = 60;
    pub const CHECKSUM: usize = 64;
}

/// 数据目录索引。
pub mod dir {
    pub const IMPORT: usize = 1; // 导入表
    pub const SECURITY: usize = 4; // Authenticode 证书（值为文件偏移，非 RVA）
    pub const CLR: usize = 14; // COM 描述符（.NET CLI 头）
}

const PE32PLUS_MAGIC: u16 = 0x20B;
const SECTION_HEADER_SIZE: usize = 40;

/// 一份载入内存、可就地修改的 PE 镜像。
pub struct PeImage<B = Vec<u8>> {
    pub data: B,
    coff_offset: usize,
    opt_offset: usize,
    section_table_offset: usize,
    num_sections: usize,
    directories: usize,
    directory_count: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct Section {
    pub virtual_size: u32,
    pub virtual_address: u32,
    pub raw_size: u32,
    pub raw_pointer: u32,
}

#[inline]
fn rd_u16(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}
#[inline]
fn rd_u32(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}
#[inline]
fn rd_u64(d: &[u8], o: usize) -> u64 {
    u64::from_le_bytes([
        d[o],
        d[o + 1],
        d[o + 2],
        d[o + 3],
        d[o + 4],
        d[o + 5],
        d[o + 6],
        d[o + 7],
    ])
}

fn read_cstr(data: &[u8], start: usize) -> Option<String> {
    let end = data[start..].iter().position(|&b| b == 0)?;
    Some(String::from_utf8_lossy(&data[start..start + end]).to_string())
}

impl PeImage {
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        Self::parse_inner(data, false)
    }

    pub fn parse_managed(data: Vec<u8>) -> Result<Self> {
        Self::parse_inner(data, true)
    }
}

impl<'a> PeImage<&'a [u8]> {
    /// 借用现有字节解析只读 PE，用于状态检查等不需要复制整个文件的场景。
    pub fn parse_ref(data: &'a [u8]) -> Result<Self> {
        Self::parse_inner(data, false)
    }
}

/// 纯读取既可借用现有字节，也可与后续编辑共用同一个缓冲区。
impl<B: AsRef<[u8]>> PeImage<B> {
    fn parse_inner(input: B, allow_pe32: bool) -> Result<Self> {
        let data = input.as_ref();
        ensure!(data.len() > 0x40, "文件过小，不是有效 PE");
        ensure!(&data[0..2] == b"MZ", "缺少 MZ 头");
        let pe_offset = rd_u32(data, 0x3C) as usize;
        ensure!(
            pe_offset + 26 <= data.len() && &data[pe_offset..pe_offset + 4] == b"PE\0\0",
            "缺少 PE 签名"
        );
        let coff_offset = pe_offset + 4;
        let opt_offset = coff_offset + 20;
        let magic = rd_u16(data, opt_offset + opt::MAGIC);
        let directory_base = match magic {
            PE32PLUS_MAGIC => 112,
            0x10b if allow_pe32 => 96,
            _ => bail!("不支持此 PE 格式，magic=0x{magic:X}"),
        };
        let num_sections = rd_u16(data, coff_offset + 2) as usize;
        let size_of_optional = rd_u16(data, coff_offset + 16) as usize;
        let section_table_offset = opt_offset + size_of_optional;
        ensure!(
            size_of_optional >= directory_base
                && num_sections > 0
                && num_sections <= 96
                && section_table_offset + num_sections * SECTION_HEADER_SIZE <= data.len(),
            "PE 可选头或节表不完整"
        );
        let directories = opt_offset + directory_base;
        let directory_count = rd_u32(data, directories - 4) as usize;
        ensure!(
            directory_count <= (size_of_optional - directory_base) / 8,
            "PE 目录越界"
        );
        let pe = Self {
            data: input,
            coff_offset,
            opt_offset,
            section_table_offset,
            num_sections,
            directories,
            directory_count,
        };
        ensure!(
            pe.size_of_headers() as usize <= pe.data.as_ref().len(),
            "PE 头大小无效"
        );
        for section in pe.sections() {
            ensure!(
                section.raw_pointer as usize + section.raw_size as usize <= pe.data.as_ref().len()
                    && section
                        .virtual_address
                        .checked_add(section.virtual_size.max(section.raw_size))
                        .is_some(),
                "PE 节范围无效"
            );
        }
        Ok(pe)
    }

    fn opt_u32(&self, field: usize) -> u32 {
        rd_u32(self.data.as_ref(), self.opt_offset + field)
    }
    pub fn file_alignment(&self) -> u32 {
        self.opt_u32(opt::FILE_ALIGNMENT)
    }
    pub fn section_alignment(&self) -> u32 {
        self.opt_u32(opt::SECTION_ALIGNMENT)
    }
    pub fn size_of_headers(&self) -> u32 {
        self.opt_u32(opt::SIZE_OF_HEADERS)
    }

    pub fn section(&self, i: usize) -> Section {
        let o = self.section_table_offset + i * SECTION_HEADER_SIZE;
        let d = self.data.as_ref();
        Section {
            virtual_size: rd_u32(d, o + 8),
            virtual_address: rd_u32(d, o + 12),
            raw_size: rd_u32(d, o + 16),
            raw_pointer: rd_u32(d, o + 20),
        }
    }

    pub fn sections(&self) -> Vec<Section> {
        (0..self.num_sections).map(|i| self.section(i)).collect()
    }

    /// RVA → 文件偏移。
    pub fn rva_to_offset(&self, rva: u32) -> Option<usize> {
        self.rva_range(rva, 1).map(|range| range.start)
    }

    /// 要求整个范围位于同一节的文件数据内，虚拟补零区域不可作为文件偏移。
    pub fn rva_range(&self, rva: u32, size: usize) -> Option<std::ops::Range<usize>> {
        for i in 0..self.num_sections {
            let section = self.section(i);
            let Some(relative) = rva.checked_sub(section.virtual_address) else {
                continue;
            };
            if (relative as usize).checked_add(size)? <= section.raw_size as usize {
                let start = section.raw_pointer as usize + relative as usize;
                return Some(start..start + size);
            }
        }
        None
    }

    /// 文件偏移 → RVA，只接受节内实际存在的文件数据。
    pub fn offset_to_rva(&self, offset: usize) -> Option<u32> {
        (0..self.num_sections).find_map(|i| {
            let section = self.section(i);
            section_rva(
                section.virtual_address,
                section.raw_pointer as usize,
                section.raw_size as usize,
                offset,
            )
        })
    }

    /// 读取第 `i` 个节的名称。名称最多 8 字节，按 PE 约定以 NUL 截断。
    pub fn section_name(&self, i: usize) -> Option<&str> {
        if i >= self.num_sections {
            return None;
        }
        // parse_inner 已验证整个节表的长度。节表之后的文件内容不能作为节名读取。
        let start = self.section_table_offset + i * SECTION_HEADER_SIZE;
        let raw = self.data.as_ref().get(start..start + 8)?;
        let end = raw.iter().position(|&byte| byte == 0).unwrap_or(raw.len());
        std::str::from_utf8(&raw[..end]).ok()
    }
}

impl PeImage {
    fn set_opt_u32(&mut self, field: usize, v: u32) {
        self.data[self.opt_offset + field..self.opt_offset + field + 4]
            .copy_from_slice(&v.to_le_bytes());
    }

    /// 读取数据目录项 (rva/offset, size)。
    pub fn data_directory(&self, index: usize) -> (u32, u32) {
        if index >= self.directory_count {
            return (0, 0);
        }
        let o = self.directories + index * 8;
        (rd_u32(&self.data, o), rd_u32(&self.data, o + 4))
    }
    fn set_data_directory(&mut self, index: usize, rva: u32, size: u32) {
        let o = self.directories + index * 8;
        self.data[o..o + 4].copy_from_slice(&rva.to_le_bytes());
        self.data[o + 4..o + 8].copy_from_slice(&size.to_le_bytes());
    }

    /// 在指定文件偏移写入一个小端 u32。
    pub fn write_u32_at(&mut self, offset: usize, v: u32) {
        self.data[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// 在指定文件偏移写入一个小端 u64。
    pub fn write_u64_at(&mut self, offset: usize, v: u64) {
        self.data[offset..offset + 8].copy_from_slice(&v.to_le_bytes());
    }

    /// 寻找指向指定 IAT RVA 的 `call [rip+disp32]` 指令。
    ///
    /// 返回 `(call 指令文件偏移, call 指令 RVA)`。
    pub fn find_call_to_iat(&self, iat_rva: u32) -> Result<(usize, u32)> {
        for s in self.sections() {
            if s.raw_size == 0 {
                continue;
            }
            let raw_ptr = s.raw_pointer as usize;
            let raw_size = s.raw_size as usize;
            let mut off = raw_ptr;
            let end = raw_ptr + raw_size.min(self.data.len().saturating_sub(raw_ptr));
            while off + 6 <= end {
                if self.data[off] == 0xFF && self.data[off + 1] == 0x15 {
                    let disp32 = rd_u32(&self.data, off + 2) as i32;
                    let call_rva = s.virtual_address + (off - raw_ptr) as u32;
                    let next_rip = call_rva.wrapping_add(6);
                    let target = next_rip.wrapping_add_signed(disp32);
                    if target == iat_rva {
                        return Ok((off, call_rva));
                    }
                }
                off += 1;
            }
        }
        bail!("未找到指向 IAT 0x{:X} 的 call [rip+disp32] 指令", iat_rva)
    }

    /// 在 PE 导入表中查找指定 DLL 中指定函数的 IAT 条目。
    ///
    /// 返回 `(IAT条目文件偏移, IAT条目RVA, 当前IAT值)`。
    pub fn find_iat_entry(&self, module_lower: &str, func_name: &str) -> Result<(usize, u32, u64)> {
        let (import_rva, _import_size) = self.data_directory(dir::IMPORT);
        ensure!(import_rva != 0, "PE 无导入表");

        let import_off = self
            .rva_to_offset(import_rva)
            .context("导入表 RVA 无法映射到文件偏移")?;

        // IMAGE_IMPORT_DESCRIPTOR 大小 20 字节
        let mut desc_off = import_off;
        loop {
            if desc_off + 20 > self.data.len() {
                bail!("导入描述符越界");
            }
            let name_rva = rd_u32(&self.data, desc_off + 12);
            let iat_rva = rd_u32(&self.data, desc_off + 16);
            let ilt_rva = rd_u32(&self.data, desc_off); // OriginalFirstThunk / Characteristics

            if iat_rva == 0 || ilt_rva == 0 {
                // 空描述符 — 迭代结束
                break;
            }

            // 读 DLL 名
            let dll_name = self
                .rva_to_offset(name_rva)
                .and_then(|off| read_cstr(&self.data, off))
                .unwrap_or_default();
            if dll_name.to_lowercase().replace(".dll", "")
                != module_lower.to_lowercase().replace(".dll", "")
            {
                desc_off += 20;
                continue;
            }

            // 找到目标 DLL，遍历其 ILT 匹配函数名
            let ilt_off = self.rva_to_offset(ilt_rva).context("ILT RVA 无法映射")?;
            let iat_off = self.rva_to_offset(iat_rva).context("IAT RVA 无法映射")?;

            let mut idx: usize = 0;
            loop {
                let entry_pos = ilt_off + idx * 8;
                if entry_pos + 8 > self.data.len() {
                    break;
                }
                let entry_val = rd_u64(&self.data, entry_pos);
                if entry_val == 0 {
                    break;
                }
                // 检查是名称导入还是序号导入
                let is_ordinal = (entry_val >> 63) != 0;
                let match_name = if is_ordinal {
                    false
                } else {
                    let hint_name_rva = (entry_val & 0x7FFF_FFFF) as u32;
                    self.rva_to_offset(hint_name_rva)
                        .and_then(|off| {
                            if off + 2 > self.data.len() {
                                return None;
                            }
                            // hint(2) + name(zero-terminated)
                            read_cstr(&self.data, off + 2)
                        })
                        .is_some_and(|n| n == func_name)
                };

                if match_name {
                    let iat_entry_off = iat_off + idx * 8;
                    let current_val = rd_u64(&self.data, iat_entry_off);
                    let iat_rva_value = iat_rva + (idx * 8) as u32;
                    return Ok((iat_entry_off, iat_rva_value, current_val));
                }

                idx += 1;
            }

            bail!("在 {} 的导入中未找到函数 {}", dll_name, func_name);
        }

        bail!("未找到 {} 的导入表条目", module_lower);
    }

    /// 追加一个新节并写入载荷，返回新节的 RVA（即载荷起始 RVA）。
    ///
    /// 同时：丢弃文件尾部的 Authenticode 证书（若有）并清零安全目录，
    /// 因为任何修改都会使签名失效；维护节数量、`SizeOfImage`；
    /// 最后重算 PE 校验和。
    pub fn append_section(
        &mut self,
        name: &str,
        payload: &[u8],
        characteristics: u32,
    ) -> Result<u32> {
        let file_align = self.file_alignment();
        let sect_align = self.section_alignment();
        ensure!(
            file_align.is_power_of_two()
                && file_align <= 65536
                && sect_align.is_power_of_two()
                && sect_align <= 0x1000000,
            "对齐值非法"
        );

        // 1) 确认节表后仍有 40 字节容纳新节头（不能超过 SizeOfHeaders）。
        let new_header_end =
            self.section_table_offset + (self.num_sections + 1) * SECTION_HEADER_SIZE;
        ensure!(
            new_header_end <= self.size_of_headers() as usize,
            "节头区空间不足，无法新增节（需要扩展 SizeOfHeaders，当前未实现）"
        );

        // 2) 丢弃尾部证书：截断到证书前并清零安全目录。
        let (sec_off, sec_size) = self.data_directory(dir::SECURITY);
        if sec_off != 0 && sec_size != 0 {
            let end = sec_off as usize + sec_size as usize;
            ensure!(
                sec_off >= self.size_of_headers() && end <= self.data.len(),
                "证书目录范围无效"
            );
            if end == self.data.len() {
                self.data.truncate(sec_off as usize);
            }
            self.set_data_directory(dir::SECURITY, 0, 0);
        }

        // 3) 计算新节的 RVA 与文件位置。
        let mut max_rva_end = 0u32;
        for s in self.sections() {
            max_rva_end = max_rva_end.max(s.virtual_address + s.virtual_size.max(s.raw_size));
        }
        ensure!(
            max_rva_end as u64 + 2 * sect_align as u64 + payload.len() as u64 <= u32::MAX as u64
                && self.data.len() as u64 + payload.len() as u64 + 2 * file_align as u64
                    <= u32::MAX as u64,
            "PE 追加节超出大小限制"
        );
        let new_va = align_up(max_rva_end, sect_align);
        let raw_ptr = align_up(self.data.len() as u32, file_align);
        let raw_size = align_up(payload.len() as u32, file_align);
        let virtual_size = payload.len() as u32;

        // 4) 追加原始数据（含对齐填充）。
        self.data.resize(raw_ptr as usize, 0);
        self.data.extend_from_slice(payload);
        self.data.resize((raw_ptr + raw_size) as usize, 0);

        // 5) 写入新节头。
        let ho = self.section_table_offset + self.num_sections * SECTION_HEADER_SIZE;
        let mut nm = [0u8; 8];
        let nb = name.as_bytes();
        nm[..nb.len().min(8)].copy_from_slice(&nb[..nb.len().min(8)]);
        self.data[ho..ho + 8].copy_from_slice(&nm);
        self.data[ho + 8..ho + 12].copy_from_slice(&virtual_size.to_le_bytes());
        self.data[ho + 12..ho + 16].copy_from_slice(&new_va.to_le_bytes());
        self.data[ho + 16..ho + 20].copy_from_slice(&raw_size.to_le_bytes());
        self.data[ho + 20..ho + 24].copy_from_slice(&raw_ptr.to_le_bytes());
        // PointerToRelocations/LineNumbers/Numbers = 0
        for b in &mut self.data[ho + 24..ho + 36] {
            *b = 0;
        }
        self.data[ho + 36..ho + 40].copy_from_slice(&characteristics.to_le_bytes());

        // 6) 更新节数量与 SizeOfImage。
        self.num_sections += 1;
        let new_count = self.num_sections as u16;
        self.data[self.coff_offset + 2..self.coff_offset + 4]
            .copy_from_slice(&new_count.to_le_bytes());
        let new_size_of_image = align_up(new_va + virtual_size, sect_align);
        self.set_opt_u32(opt::SIZE_OF_IMAGE, new_size_of_image);

        // 7) 重算校验和。
        self.update_checksum();

        Ok(new_va)
    }

    /// 按标准算法重算 PE 校验和并写回。
    pub fn update_checksum(&mut self) {
        let checksum_field = self.opt_offset + opt::CHECKSUM;
        // 计算时校验和字段视为 0。
        self.data[checksum_field..checksum_field + 4].copy_from_slice(&[0, 0, 0, 0]);
        let mut sum: u64 = 0;
        let mut i = 0;
        let len = self.data.len();
        while i + 1 < len {
            sum += rd_u16(&self.data, i) as u64;
            if sum > 0xFFFF_FFFF {
                sum = (sum & 0xFFFF_FFFF) + (sum >> 32);
            }
            i += 2;
        }
        if i < len {
            sum += self.data[i] as u64;
        }
        sum = (sum & 0xFFFF) + (sum >> 16);
        sum += sum >> 16;
        sum &= 0xFFFF;
        let checksum = sum as u32 + len as u32;
        self.write_u32_at(checksum_field, checksum);
    }

    pub fn cli_header(&self) -> Result<&[u8]> {
        let (rva, size) = self.data_directory(dir::CLR);
        ensure!(rva != 0 && size >= 0x48, "不是 .NET 程序集（无 CLR 头）");
        let range = self.rva_range(rva, 0x48).context("CLR 头不完整")?;
        Ok(&self.data[range])
    }

    pub fn metadata_range(&self) -> Result<std::ops::Range<usize>> {
        let cli = self.cli_header()?;
        let range = self
            .rva_range(rd_u32(cli, 8), rd_u32(cli, 12) as usize)
            .context("元数据目录越界")?;
        ensure!(
            self.data[range.clone()].starts_with(b"BSJB"),
            "元数据签名 BSJB 缺失"
        );
        Ok(range)
    }

    pub fn metadata_root_offset(&self) -> Result<usize> {
        Ok(self.metadata_range()?.start)
    }
}

#[inline]
pub fn align_up(v: u32, align: u32) -> u32 {
    (v + align - 1) & !(align - 1)
}

// 只读 PE32+ 节表视图，与可编辑镜像共用 PE 头解析。
type PeSection = (Vec<u8>, u32, u32, usize, usize); // name, va, vsize, rawptr, rawsize

pub(crate) fn parse_pe_sections(pe: &[u8]) -> Result<(Vec<PeSection>, u64)> {
    let image = PeImage::parse_inner(pe, false)?;
    let image_base = rd_u64(pe, image.opt_offset + 24);
    let sections = (0..image.num_sections)
        .map(|index| {
            let offset = image.section_table_offset + index * SECTION_HEADER_SIZE;
            let section = image.section(index);
            (
                pe[offset..offset + 8].to_vec(),
                section.virtual_address,
                section.virtual_size,
                section.raw_pointer as usize,
                section.raw_size as usize,
            )
        })
        .collect();
    Ok((sections, image_base))
}

fn section_rva(va: u32, raw_start: usize, raw_size: usize, offset: usize) -> Option<u32> {
    let relative = offset.checked_sub(raw_start)?;
    if relative >= raw_size {
        return None;
    }
    va.checked_add(u32::try_from(relative).ok()?)
}

pub(crate) fn off_to_rva(sections: &[PeSection], off: usize) -> Option<u32> {
    sections
        .iter()
        .find_map(|&(_, va, _, ptr, size)| section_rva(va, ptr, size, off))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_and_owned_views_use_the_same_section_table() {
        let mut sample = vec![0u8; 0x300];
        sample[..2].copy_from_slice(b"MZ");
        sample[0x3c] = 0x40;
        sample[0x40..0x44].copy_from_slice(b"PE\0\0");
        sample[0x46] = 1;
        sample[0x54] = 0xf0;
        let opt = 0x58;
        sample[opt..opt + 2].copy_from_slice(&PE32PLUS_MAGIC.to_le_bytes());
        sample[opt + 24..opt + 32].copy_from_slice(&0x140000000_u64.to_le_bytes());
        let first = opt + 0xf0;
        sample[first..first + 5].copy_from_slice(b".data");
        sample[first + 12..first + 16].copy_from_slice(&0x1000_u32.to_le_bytes());
        sample[first + 16..first + 20].copy_from_slice(&0x40_u32.to_le_bytes());
        sample[first + 20..first + 24].copy_from_slice(&0x200_u32.to_le_bytes());
        let (sections, base) = parse_pe_sections(&sample).unwrap();
        assert_eq!(base, 0x140000000);
        assert_eq!(sections[0].0, b".data\0\0\0");
        let borrowed = PeImage::parse_ref(&sample).unwrap();
        assert_eq!(borrowed.section_name(0), Some(".data"));
        assert_eq!(borrowed.section_name(1), None);
        assert_eq!(borrowed.section_name(usize::MAX), None);
        let owned = PeImage::parse(sample.clone()).unwrap();
        let address = off_to_rva(&sections, 0x213).unwrap();
        assert_eq!(owned.rva_to_offset(address), Some(0x213));
        assert_eq!(borrowed.rva_to_offset(address), Some(0x213));
        assert_eq!(borrowed.offset_to_rva(0x213), Some(address));
        assert_eq!(borrowed.offset_to_rva(0x1ff), None);
        assert_eq!(borrowed.offset_to_rva(0x240), None);
        assert_eq!(borrowed.offset_to_rva(usize::MAX), None);
        assert!(borrowed.rva_range(0x103f, 2).is_none());
        assert!(off_to_rva(&sections, 0x240).is_none());
        for end in [0x40, opt, opt + 2, first + 32, 0x23f] {
            assert!(parse_pe_sections(&sample[..end]).is_err());
            assert!(PeImage::parse(sample[..end].to_vec()).is_err());
        }
    }
}
