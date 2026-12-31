// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 存档相对路径规范化与安全校验（方案 2.3 / T16）。
//! 统一分隔符 '/'；禁止绝对路径、盘符、'..' 穿越、非法字符；
//! 保留原始大小写（Windows 不区分大小写，比较时用大小写不敏感）。

use thiserror::Error;

/// 路径规范化错误。
#[derive(Debug, Error)]
pub enum PathError {
    /// 路径为空或规范化后为空。
    #[error("存档相对路径不能为空: {0}")]
    Empty(String),
    /// 绝对路径（含 UNC）。
    #[error("存档路径不允许是绝对路径: {0}")]
    Absolute(String),
    /// 含盘符。
    #[error("存档路径不允许包含盘符: {0}")]
    DrivePrefix(String),
    /// 含 `..` 穿越。
    #[error("存档路径不允许包含 '..' 路径穿越: {0}")]
    Traversal(String),
    /// 含非法字符。
    #[error("存档路径包含非法字符: {0}")]
    InvalidChar(String),
}

/// Windows 文件名非法字符（`/` `\` `:` 单独处理）。
fn is_invalid_file_name_char(c: char) -> bool {
    matches!(c, '<' | '>' | '"' | '|' | '?' | '*' | '\0')
        || (c as u32) < 0x20
}

/// 将用户/系统提供的相对路径规范化为仓库规范路径。非法时返回错误。
pub fn normalize(relative_path: &str) -> Result<String, PathError> {
    let trimmed = relative_path.trim();
    if trimmed.is_empty() {
        return Err(PathError::Empty(relative_path.to_owned()));
    }

    let normalized = trimmed.replace('\\', "/");

    if normalized.starts_with('/') {
        if normalized.starts_with("//") {
            return Err(PathError::Absolute(relative_path.to_owned()));
        }
        return Err(PathError::Absolute(relative_path.to_owned()));
    }
    if normalized.chars().nth(1) == Some(':') {
        return Err(PathError::DrivePrefix(relative_path.to_owned()));
    }

    let mut segments: Vec<String> = Vec::new();
    for raw in normalized.split('/').filter(|s| !s.is_empty()) {
        let seg = raw.trim();
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(PathError::Traversal(relative_path.to_owned()));
        }
        if seg.chars().any(is_invalid_file_name_char) {
            return Err(PathError::InvalidChar(relative_path.to_owned()));
        }
        let seg = seg.trim_end_matches([' ', '.']);
        if seg.is_empty() {
            continue;
        }
        segments.push(seg.to_owned());
    }

    if segments.is_empty() {
        return Err(PathError::Empty(relative_path.to_owned()));
    }

    Ok(segments.join("/"))
}

/// 尝试规范化，失败返回 None。
pub fn try_normalize(relative_path: &str) -> Option<String> {
    normalize(relative_path).ok()
}

/// 判断一个绝对路径是否位于根目录之下（不跟随符号链接语义由扫描器保证）。
pub fn is_under_root(full_path: &str, root_path: &str) -> bool {
    let root = normalize_lexical_abs(root_path);
    let root_with_sep = if root.ends_with(['\\', '/']) {
        root.clone()
    } else {
        format!("{root}{}", std::path::MAIN_SEPARATOR)
    };
    let full = normalize_lexical_abs(full_path);
    full.to_lowercase().starts_with(&root_with_sep.to_lowercase())
}

/// 词法层面规范化绝对路径（不访问磁盘，不解引用符号链接）。
fn normalize_lexical_abs(path: &str) -> String {
    let replaced = path.replace('/', std::path::MAIN_SEPARATOR_STR);
    let mut out = String::new();
    let bytes = replaced.as_bytes();
    let mut is_unc = false;
    let mut idx = 0;
    // 处理 UNC 前缀 \\server\share
    if replaced.starts_with("\\\\") {
        is_unc = true;
        out.push_str("\\\\");
        idx = 2;
    }
    let has_root = replaced.starts_with(std::path::MAIN_SEPARATOR_STR) || is_unc;
    let mut parts: Vec<&str> = Vec::new();
    for part in replaced[idx..].split(['\\', '/']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let prefix = if is_unc {
        String::new()
    } else if replaced.len() >= 2 && bytes[1] == b':' {
        format!("{}:", &replaced[..1])
    } else if has_root {
        String::from(std::path::MAIN_SEPARATOR)
    } else {
        String::new()
    };
    let joined = parts.join(std::path::MAIN_SEPARATOR_STR);
    if joined.is_empty() {
        if prefix.is_empty() {
            String::new()
        } else {
            prefix
        }
    } else if prefix.is_empty() {
        joined
    } else if prefix.ends_with(['\\', '/']) {
        format!("{prefix}{joined}")
    } else {
        format!("{prefix}{}{joined}", std::path::MAIN_SEPARATOR)
    }
}

/// 比较两个规范化路径是否相等（Windows 大小写不敏感）。
pub fn paths_equal(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_illegal_paths() {
        let illegal = [
            "C:/x",
            "C:\\x",
            "c:/x",
            "/etc/passwd",
            "\\\\server\\share\\f",
            "..",
            "../x",
            "..\\x",
            "a/../b",
            "a\\..\\b",
            "saves/../../x",
            "",
            "   ",
            "./",
            ".",
        ];
        for path in illegal {
            assert!(normalize(path).is_err(), "应拒绝非法路径: {path:?}");
            assert!(try_normalize(path).is_none(), "TryNormalize 应返回 None: {path:?}");
        }
    }

    #[test]
    fn normalizes_valid_paths() {
        let cases = [
            ("saves\\slot1.sav", "saves/slot1.sav"),
            ("a\\b\\c.bin", "a/b/c.bin"),
            ("plain.sav", "plain.sav"),
            ("Saves/FILE.SAV", "Saves/FILE.SAV"),
            ("a/./b.sav", "a/b.sav"),
            (" saves/slot1.sav ", "saves/slot1.sav"),
        ];
        for (input, expected) in cases {
            assert_eq!(normalize(input).unwrap(), expected);
            assert_eq!(try_normalize(input).unwrap(), expected);
        }
    }

    #[test]
    fn rejects_invalid_file_name_chars() {
        assert!(normalize("a<b.sav").is_err());
        assert!(normalize("x|y.bin").is_err());
        assert!(try_normalize("x?.dat").is_none());
    }

    #[test]
    fn paths_equal_is_case_insensitive() {
        assert!(paths_equal("Saves/Slot1.SAV", "saves/slot1.sav"));
        assert!(!paths_equal("saves/a.sav", "saves/b.sav"));
    }

    #[test]
    fn is_under_root_detects_escape() {
        let root = std::env::temp_dir().join("ek-pn-test-root");
        let inside = root.join("sub").join("file.dat");
        let outside = root.join("..").join("escape.dat");
        assert!(is_under_root(&inside.to_string_lossy(), &root.to_string_lossy()));
        assert!(!is_under_root(&outside.to_string_lossy(), &root.to_string_lossy()));
    }
}
