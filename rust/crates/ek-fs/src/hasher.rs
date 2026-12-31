// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 文件 SHA256 计算器（内容寻址与完整性校验的基础）。
//! 64KB 缓冲流式计算，不整文件读入内存。

use std::fs::File;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::scanner::FsError;

/// 流式读取大小常量。
const BUFFER_SIZE: usize = 64 * 1024;

/// 文件 SHA256 计算器。
pub struct FileHasher;

impl FileHasher {
    /// 流式计算文件 SHA256（小写十六进制）。
    pub fn compute_sha256(file_path: impl AsRef<Path>) -> Result<String, FsError> {
        let file = File::open(file_path)?;
        Self::compute_sha256_from_reader(file)
    }

    /// 从任意读取器流式计算 SHA256（小写十六进制）。
    pub fn compute_sha256_from_reader(mut reader: impl Read) -> Result<String, FsError> {
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; BUFFER_SIZE];
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        let digest = hasher.finalize();
        let mut out = String::with_capacity(64);
        for b in digest {
            out.push_str(&format!("{b:02x}"));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ek_core::json;

    fn temp_file(tag: &str, content: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir()
            .join("ek-fs-hasher-tests")
            .join(format!("{tag}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.bin");
        std::fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn hasher_matches_known_content() {
        let path = temp_file("known", b"hello world");
        let hash = FileHasher::compute_sha256(&path).unwrap();
        assert_eq!(hash, json::sha256_hex(b"hello world"));
        assert_eq!(hash.len(), 64);
        assert_eq!(hash, hash.to_ascii_lowercase());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn hasher_handles_empty_file() {
        let path = temp_file("empty", b"");
        let hash = FileHasher::compute_sha256(&path).unwrap();
        assert_eq!(hash, json::sha256_hex(b""));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn hasher_streams_multi_block_file() {
        // 跨越多个 64KB 缓冲块。
        let content: Vec<u8> = (0..(BUFFER_SIZE * 3 + 123))
            .map(|i| (i % 251) as u8)
            .collect();
        let path = temp_file("multi", &content);
        let hash = FileHasher::compute_sha256(&path).unwrap();
        assert_eq!(hash, json::sha256_hex(&content));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn hasher_missing_file_returns_error() {
        let missing = std::env::temp_dir().join("ek-fs-hasher-tests").join("missing-file-xyz");
        assert!(FileHasher::compute_sha256(&missing).is_err());
    }
}
