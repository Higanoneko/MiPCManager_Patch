//! 只读 ECMA-335 元数据。仅解析 Module 到 MethodDef 的布局和 IL 方法头。
//! 业务层决定目标类型、方法签名和修改策略。

use super::pe::PeImage;
use anyhow::{Context, Result, bail, ensure};
use std::ops::Range;

fn take<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N]> {
    data.get(at..at + N)
        .context("不完整的 .NET 元数据")?
        .try_into()
        .context("字段长度不符")
}

fn u16_at(data: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(take(data, at)?))
}

fn u32_at(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(take(data, at)?))
}

fn string(data: &[u8], start: usize) -> Result<&str> {
    let bytes = data.get(start..).context("字符串索引越界")?;
    let len = bytes
        .iter()
        .position(|&b| b == 0)
        .context("字符串缺少终止符")?;
    std::str::from_utf8(&bytes[..len]).context("无效的 UTF-8 字符串")
}

fn blob(data: &[u8], start: usize) -> Result<&[u8]> {
    let data = data.get(start..).context("Blob 索引越界")?;
    let first = *data.first().context("Blob 长度缺失")?;
    let (offset, len) = match first {
        0x00..=0x7f => (1, first as usize),
        0x80..=0xbf => (2, (u16::from_be_bytes(take(data, 0)?) & 0x3fff) as usize),
        0xc0..=0xdf => (
            4,
            (u32::from_be_bytes(take(data, 0)?) & 0x1fff_ffff) as usize,
        ),
        _ => bail!("无效的 Blob 长度"),
    };
    data.get(offset..offset + len).context("Blob 内容不完整")
}

struct Tables<'a> {
    data: &'a [u8],
    strings: &'a [u8],
    blobs: &'a [u8],
    table_offset: [usize; 7],
    row_count: [u32; 64],
    str_w: usize,
    blob_w: usize,
    guid_w: usize,
}

impl<'a> Tables<'a> {
    fn parse(pe: &'a PeImage) -> Result<Self> {
        let range = pe.metadata_range()?;
        let md = &pe.data[range.clone()];
        let mut p = 16 + u32_at(md, 12)? as usize;
        let count = u16_at(md, p + 2)?;
        p += 4;
        let (mut tables, mut strings, mut blobs) = (None, None, None);
        for _ in 0..count {
            let offset = u32_at(md, p)? as usize;
            let size = u32_at(md, p + 4)? as usize;
            let stream = md.get(offset..offset + size).context("元数据流越界")?;
            let name = string(md, p + 8)?;
            p = (p + 8 + name.len() + 4) & !3;
            match name {
                "#~" => ensure!(
                    tables.replace((stream, range.start + offset)).is_none(),
                    "重复表流"
                ),
                "#Strings" => ensure!(strings.replace(stream).is_none(), "重复字符串堆"),
                "#Blob" => ensure!(blobs.replace(stream).is_none(), "重复 Blob 堆"),
                "#-" => bail!("不支持未压缩的 .NET 元数据"),
                _ => (),
            }
        }
        let (t, base) = tables.context("缺少 #~ 表流")?;
        let heap_sizes = *t.get(6).context("缺少堆标志")?;
        let valid = u64::from_le_bytes(take(t, 8)?);
        let mut cursor = 24;
        let mut row_count = [0; 64];
        for (id, rows) in row_count.iter_mut().enumerate() {
            if valid & (1 << id) != 0 {
                *rows = u32_at(t, cursor)?;
                cursor += 4;
            }
        }
        ensure!(
            row_count[3] == 0 && row_count[5] == 0,
            "不支持 FieldPtr 或 MethodPtr 表"
        );
        ensure!(row_count[2] > 0 && row_count[6] > 0, "缺少类型或方法表");
        ensure!(heap_sizes & 0x40 == 0, "不支持包含额外元数据的表流");
        let mut this = Tables {
            data: &pe.data,
            strings: strings.context("缺少 #Strings 堆")?,
            blobs: blobs.context("缺少 #Blob 堆")?,
            table_offset: [0; 7],
            row_count,
            str_w: if heap_sizes & 1 != 0 { 4 } else { 2 },
            guid_w: if heap_sizes & 2 != 0 { 4 } else { 2 },
            blob_w: if heap_sizes & 4 != 0 { 4 } else { 2 },
        };
        for id in 0..=6 {
            this.table_offset[id] = base + cursor;
            cursor += this.rows(id) as usize * this.row_size(id)?;
            ensure!(cursor <= t.len(), "元数据表 {id} 不完整");
        }
        Ok(this)
    }

    fn rows(&self, tbl: usize) -> u32 {
        self.row_count[tbl]
    }
    /// 简单索引宽度：目标表行数 > 0xFFFF 则 4 字节，否则 2 字节。
    fn simple_w(&self, tbl: usize) -> usize {
        if self.rows(tbl) > 0xFFFF { 4 } else { 2 }
    }
    /// 编码索引宽度。
    fn coded_w(&self, tables: &[usize], tag_bits: u32) -> usize {
        let max = tables.iter().map(|&t| self.rows(t)).max().unwrap_or(0);
        if max as u64 >= (1u64 << (16 - tag_bits)) {
            4
        } else {
            2
        }
    }

    fn row_size(&self, tbl: usize) -> Result<usize> {
        // 编码索引集合（仅本范围用到的两个）。
        const TYPE_DEF_OR_REF: &[usize] = &[2, 1, 27]; // TypeDef,TypeRef,TypeSpec
        const RESOLUTION_SCOPE: &[usize] = &[0, 26, 35, 1]; // Module,ModuleRef,AssemblyRef,TypeRef
        let s = self.str_w;
        let g = self.guid_w;
        let b = self.blob_w;
        Ok(match tbl {
            0 => 2 + s + 3 * g,                             // Module
            1 => self.coded_w(RESOLUTION_SCOPE, 2) + 2 * s, // TypeRef
            2 => 4 + 2 * s + self.coded_w(TYPE_DEF_OR_REF, 2) + self.simple_w(4) + self.simple_w(6), // TypeDef
            3 => self.simple_w(4),                     // FieldPtr
            4 => 2 + s + b,                            // Field
            5 => self.simple_w(6),                     // MethodPtr
            6 => 4 + 2 + 2 + s + b + self.simple_w(8), // MethodDef
            other => bail!("未实现表 {other} 的行大小计算"),
        })
    }

    fn index(&self, offset: usize, width: usize) -> Result<usize> {
        match width {
            2 => Ok(u16_at(self.data, offset)? as usize),
            _ => Ok(u32_at(self.data, offset)? as usize),
        }
    }

    fn type_methods(&self, name: &str) -> Result<Range<usize>> {
        let width = self.row_size(2)?;
        let slot = self.simple_w(6);
        let mut found = None;
        let base = self.table_offset[2];
        let rows = self.rows(2) as usize;
        for row in 0..rows {
            let off = base + row * width;
            let idx = self.index(off + 4, self.str_w)?;
            if string(self.strings, idx)? == name {
                ensure!(found.is_none(), "存在多个同名类型 {name}，已中止");
                let start = self.index(off + width - slot, slot)?;
                let limit = self.rows(6) as usize + 1;
                let end = if row + 1 < rows {
                    self.index(off + 2 * width - slot, slot)?
                } else {
                    limit
                };
                ensure!(
                    start > 0 && start <= end && end <= limit,
                    "类型的方法列表无效"
                );
                found = Some(start - 1..end - 1);
            }
        }
        found.with_context(|| format!("未找到类型 {name}"))
    }
}

pub struct MethodLocation {
    pub body_rva: u32,
    pub rva_field_offset: usize,
}

pub struct Method<'a> {
    pub name: &'a str,
    pub signature: &'a [u8],
    pub attributes: u16,
    pub impl_flags: u16,
    pub location: MethodLocation,
}

/// 同时返回其他类型使用的方法体 RVA，调用方可以排除共享方法体。
pub struct TypeMethods<'a> {
    pub methods: Vec<Method<'a>>,
    pub other_rvas: std::collections::BTreeSet<u32>,
}

pub fn methods<'a>(pe: &'a PeImage, name: &str) -> Result<TypeMethods<'a>> {
    let t = Tables::parse(pe)?;
    let rows = t.type_methods(name)?;
    let width = t.row_size(6)?;
    let mut methods = Vec::new();
    let mut other_rvas = std::collections::BTreeSet::new();
    for row in 0..t.rows(6) as usize {
        let off = t.table_offset[6] + row * width;
        let body_rva = u32_at(t.data, off)?;
        if !rows.contains(&row) {
            other_rvas.insert(body_rva);
            continue;
        }
        let name = string(t.strings, t.index(off + 8, t.str_w)?)?;
        let signature = blob(t.blobs, t.index(off + 8 + t.str_w, t.blob_w)?)?;
        methods.push(Method {
            name,
            signature,
            attributes: u16_at(t.data, off + 6)?,
            impl_flags: u16_at(t.data, off + 4)?,
            location: MethodLocation {
                body_rva,
                rva_field_offset: off,
            },
        });
    }
    Ok(TypeMethods {
        methods,
        other_rvas,
    })
}

pub fn find_method(pe: &PeImage, type_name: &str, suffix: &str) -> Result<MethodLocation> {
    let mut matches = methods(pe, type_name)?
        .methods
        .into_iter()
        .filter(|m| m.name.rsplit('.').next() == Some(suffix));
    let method = matches
        .next()
        .with_context(|| format!("类型 {type_name} 中未找到方法 {suffix}"))?;
    ensure!(matches.next().is_none(), "目标方法 {suffix} 不唯一");
    ensure!(method.location.body_rva != 0, "目标方法无方法体");
    Ok(method.location)
}

pub struct MethodHeader {
    pub code: Range<usize>,
    pub max_stack: u16,
    pub local_signature: u32,
    pub init_locals: bool,
    pub more_sections: bool,
}

impl MethodHeader {
    pub fn parse(data: &[u8], off: usize) -> Result<Self> {
        let first = *data.get(off).context("方法头缺失")?;
        let header = match first & 3 {
            2 => Self {
                code: off + 1..off + 1 + (first >> 2) as usize,
                max_stack: 8,
                local_signature: 0,
                init_locals: false,
                more_sections: false,
            },
            3 => {
                let flags = u16_at(data, off)?;
                ensure!(flags >> 12 == 3 && flags & 0xfe4 == 0, "未知方法头标志");
                let start = off + 12;
                Self {
                    code: start..start + u32_at(data, off + 4)? as usize,
                    max_stack: u16_at(data, off + 2)?,
                    local_signature: u32_at(data, off + 8)?,
                    init_locals: flags & 0x10 != 0,
                    more_sections: flags & 0x08 != 0,
                }
            }
            _ => bail!("未知方法头格式"),
        };
        ensure!(header.code.end <= data.len(), "方法体不完整");
        Ok(header)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_blob_lengths_are_checked() {
        for buf in [&[2, 1, 2][..], &[0x80, 2, 1, 2], &[0xc0, 0, 0, 2, 1, 2]] {
            assert_eq!(blob(buf, 0).unwrap(), &[1, 2]);
        }
        for buf in [&[][..], &[2, 1], &[0x80], &[0xe0], &[0xc0, 1]] {
            assert!(blob(buf, 0).is_err());
        }
    }

    #[test]
    fn both_method_headers_reject_truncation() {
        assert_eq!(MethodHeader::parse(&[10, 0, 42], 0).unwrap().code, 1..3);
        assert!(MethodHeader::parse(&[10, 0], 0).is_err());
        assert!(MethodHeader::parse(&[3, 0x30, 0], 0).is_err());
        assert!(MethodHeader::parse(&[3, 0x30, 1, 0, 255, 0, 0, 0, 0, 0, 0, 0], 0).is_err());
    }
}
