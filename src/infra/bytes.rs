//! 字节序列搜索与单字节定位工具。
//!
//! - [`find_bytes`]：统一子串查找，替代分散在各模块中的重复实现。
//! - [`locate_single_byte`]：按「前缀 + 可变值字节 + 后缀」定位唯一的候选字节下标，
//!   覆盖原先 `locate_value_byte` 的场景并支持多候选值匹配与唯一性校验。

use anyhow::{Result, bail};

/// 在 `haystack` 中查找 `needle` 首次出现的位置。
///
/// 返回字节下标，未找到返回 `None`。空 needle 或 needle 长于 haystack 返回 `None`。
///
/// # 示例
///
/// ```
/// use mipcmanager_patch::infra::bytes::find_bytes;
///
/// assert_eq!(find_bytes(b"hello world", b"world"), Some(6));
/// assert_eq!(find_bytes(b"abc", b""), None);
/// assert_eq!(find_bytes(b"ab", b"abc"), None);
/// ```
pub fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    memchr::memmem::find(haystack, needle)
}

/// 所有不重叠的匹配起点。与 `find_bytes` 一致，空特征不匹配。
pub(crate) fn offsets<'a>(
    haystack: &'a [u8],
    needle: &'a [u8],
) -> impl Iterator<Item = usize> + 'a {
    (!needle.is_empty())
        .then(|| memchr::memmem::find_iter(haystack, needle))
        .into_iter()
        .flatten()
}

/// 压缩 JavaScript 中简短的 ASCII 标识符。
pub(crate) fn read_js_ident(slice: &[u8]) -> Option<(&[u8], usize)> {
    let first = *slice.first()?;
    if !first.is_ascii_alphabetic() && first != b'_' && first != b'$' {
        return None;
    }
    let mut len = 1;
    while let Some(&b) = slice.get(len) {
        if len == 32 || (!b.is_ascii_alphanumeric() && b != b'_' && b != b'$') {
            break;
        }
        len += 1;
    }
    Some((&slice[..len], len))
}

/// 比较两份等长数据，忽略指定的单字节位置。下标必须严格递增且位于数据内。
pub(crate) fn equal_except(a: &[u8], b: &[u8], offsets: &[usize]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut start = 0;
    for &end in offsets {
        if end < start || end >= a.len() || a[start..end] != b[start..end] {
            return false;
        }
        start = end + 1;
    }
    a[start..] == b[start..]
}

/// 允许缺失，但不能有第二处相同特征（包括部分重叠的匹配）。
pub fn unique_offset(data: &[u8], signature: &[u8]) -> Result<Option<usize>> {
    let offset = find_bytes(data, signature);
    if let Some(start) = offset
        && find_bytes(&data[start + 1..], signature).is_some()
    {
        bail!("特征不唯一，已中止修改");
    }
    Ok(offset)
}

pub fn utf16z(value: &str) -> Vec<u8> {
    value
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// 在海量字节中唯一定位一个候选值字节。
///
/// 搜索模式：`prefix ++ [value ∈ candidates] ++ suffix`。
///
/// - 未找到任何匹配 → 返回错误。
/// - 找到多处匹配 → 返回错误（唯一性约束，防止误改）。
/// - 找到恰好一处 → 返回该候选字节在 `haystack` 中的下标。
///
/// # 示例
///
/// ```
/// use mipcmanager_patch::infra::bytes::locate_single_byte;
///
/// let data = vec![0xAA, 0xBB, 0x47, 0xCC, 0xDD];
/// let idx = locate_single_byte(&data, &[0xAA, 0xBB], &[0xCC, 0xDD], &[0x47, 0x06]).unwrap();
/// assert_eq!(idx, 2);
/// ```
pub fn locate_single_byte(
    haystack: &[u8],
    prefix: &[u8],
    suffix: &[u8],
    candidates: &[u8],
) -> Result<usize> {
    let span = prefix.len() + 1 + suffix.len();
    if haystack.len() < span {
        bail!(
            "缓冲区过小（{}），不足以容纳搜索模式（{span}）",
            haystack.len()
        );
    }

    let mut found: Option<usize> = None;
    let mut start = 0;
    while start <= haystack.len() - span {
        let Some(relative) = memchr::memmem::find(&haystack[start..], prefix) else {
            break;
        };
        let i = start + relative;
        if i > haystack.len() - span {
            break;
        }
        start = i + 1;
        let vi = i + prefix.len();
        let v = haystack[vi];
        if candidates.contains(&v) && &haystack[vi + 1..vi + 1 + suffix.len()] == suffix {
            if found.is_some() {
                bail!("特征不唯一（找到多处匹配），已中止以免误改");
            }
            found = Some(vi);
        }
    }
    found.ok_or_else(|| anyhow::anyhow!("未找到匹配的特征序列（候选值：{candidates:?}）"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_and_javascript_identifiers() {
        assert_eq!(offsets(b"abcabc", b"ab").collect::<Vec<_>>(), [0, 3]);
        assert_eq!(offsets(b"aaaa", b"aa").collect::<Vec<_>>(), [0, 2]);
        assert_eq!(offsets(b"abc", b"").next(), None);
        assert_eq!(read_js_ident(b"$a_73()").unwrap().0, b"$a_73");
        assert!(read_js_ident(b"3ident").is_none());
        assert!(read_js_ident(b"").is_none());
    }

    #[test]
    fn equal_except_checks_every_other_byte_and_rejects_bad_indices() {
        assert!(equal_except(b"abcd", b"xbcz", &[0, 3]));
        assert!(equal_except(b"abcd", b"axyz", &[1, 2, 3]));
        assert!(equal_except(b"", b"", &[]));
        for invalid in [&[2, 1][..], &[1, 1], &[4], &[usize::MAX]] {
            assert!(!equal_except(b"abcd", b"abcd", invalid));
        }
        for changed in [b"aXcde", b"abXde", b"abcXe"] {
            assert!(!equal_except(b"abcde", changed, &[0, 4]));
        }
        assert!(!equal_except(b"abcd", b"abc", &[]));
    }

    // ── find_bytes ───────────────────────────────────────────────

    #[test]
    fn find_bytes_basic() {
        assert_eq!(find_bytes(b"abcdef", b"cd"), Some(2));
        assert_eq!(find_bytes(b"abcdef", b"xyz"), None);
    }

    #[test]
    fn find_bytes_empty_needle() {
        assert_eq!(find_bytes(b"abc", b""), None);
    }

    #[test]
    fn find_bytes_needle_longer_than_haystack() {
        assert_eq!(find_bytes(b"ab", b"abc"), None);
    }

    #[test]
    fn find_bytes_needle_at_start() {
        assert_eq!(find_bytes(b"abc", b"ab"), Some(0));
    }

    #[test]
    fn find_bytes_needle_at_end() {
        assert_eq!(find_bytes(b"abc", b"bc"), Some(1));
    }

    #[test]
    fn find_bytes_haystack_empty() {
        assert_eq!(find_bytes(b"", b"a"), None);
    }

    // ── locate_single_byte ──────────────────────────────────────────

    #[test]
    fn locate_single_byte_finds_unique() {
        let data = vec![0x01, 0x02, 0x47, 0x03, 0x04];
        let idx = locate_single_byte(&data, &[0x01, 0x02], &[0x03, 0x04], &[0x47, 0x06]).unwrap();
        assert_eq!(idx, 2);
    }

    #[test]
    fn locate_single_byte_zero_match() {
        let data = vec![0x01, 0x02, 0x99, 0x03, 0x04];
        let result = locate_single_byte(&data, &[0x01, 0x02], &[0x03, 0x04], &[0x47, 0x06]);
        assert!(result.is_err());
    }

    #[test]
    fn locate_single_byte_multiple_matches() {
        let data = vec![0x01, 0x02, 0x47, 0x03, 0x04, 0x01, 0x02, 0x06, 0x03, 0x04];
        let result = locate_single_byte(&data, &[0x01, 0x02], &[0x03, 0x04], &[0x47, 0x06]);
        assert!(result.is_err());
    }

    #[test]
    fn locate_single_byte_haystack_too_small() {
        let data = vec![0x01, 0x02];
        let result = locate_single_byte(&data, &[0x01, 0x02], &[0x03, 0x04], &[0x47]);
        assert!(result.is_err());
    }

    #[test]
    fn locate_single_byte_single_candidate() {
        let data = vec![0xAA, 0xFF, 0xBB];
        let idx = locate_single_byte(&data, &[0xAA], &[0xBB], &[0xFF]).unwrap();
        assert_eq!(idx, 1);
    }
}
