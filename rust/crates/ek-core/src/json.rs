// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 仓库元数据的确定性 JSON 序列化（方案 4.1）。
//! 固定字段顺序（struct 声明顺序）、2 空格缩进、UTF-8 无 BOM、
//! 时间统一 UTC `RFC3339` 字符串；内容相同的快照在所有设备上生成相同的 manifestHash。

use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use crate::models::Manifest;
use crate::protocol::RepoSchemaError;

/// 确定性紧凑序列化（无缩进）。
pub fn to_canonical_vec<T: Serialize>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(value)
}

/// 确定性可读序列化（2 空格缩进，UTF-8 无 BOM）。
pub fn to_pretty_vec<T: Serialize>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec_pretty(value)
}

/// 确定性可读 JSON 字符串。
pub fn to_pretty_string<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(value)
}

/// 反序列化；失败时返回带上下文的 schema 错误。
pub fn from_slice_or_schema_error<T: DeserializeOwned>(
    bytes: &[u8],
    context: &str,
) -> Result<T, RepoSchemaError> {
    serde_json::from_slice(bytes).map_err(|err| RepoSchemaError::Parse {
        context: context.to_owned(),
        reason: err.to_string(),
    })
}

/// 对字节计算小写 SHA256 十六进制。
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// 规范化 Manifest：文件条目按 path 的字节序（Ordinal）升序排序。
pub fn canonicalize_manifest(manifest: &Manifest) -> Manifest {
    let mut files = manifest.files.clone();
    files.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    Manifest {
        schema_version: manifest.schema_version,
        game_id: manifest.game_id.clone(),
        files,
    }
}

/// Manifest 的确定性字节序列（排序后的可读 JSON）。
pub fn manifest_bytes(manifest: &Manifest) -> Result<Vec<u8>, serde_json::Error> {
    to_pretty_vec(&canonicalize_manifest(manifest))
}

/// Manifest 的确定性哈希（manifestHash）。
pub fn manifest_hash(manifest: &Manifest) -> Result<String, serde_json::Error> {
    Ok(sha256_hex(&manifest_bytes(manifest)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{CommitInfo, ManifestFileEntry};

    fn sample_manifest() -> Manifest {
        Manifest {
            schema_version: crate::protocol::SCHEMA_VERSION,
            game_id: "0b6f3e2a-1111-4c2e-9f01-000000000001".to_owned(),
            files: vec![
                ManifestFileEntry {
                    path: "saves/slot1.sav".to_owned(),
                    sha256: "b".repeat(64),
                    size: 56,
                    last_write_utc: None,
                },
                ManifestFileEntry {
                    path: "saves/config.cfg".to_owned(),
                    sha256: "a".repeat(64),
                    size: 1234,
                    last_write_utc: Some("2026-01-02T03:04:05Z".to_owned()),
                },
            ],
        }
    }

    #[test]
    fn canonical_bytes_are_stable_for_equal_content() {
        let a = to_pretty_vec(&sample_manifest()).unwrap();
        let b = to_pretty_vec(&sample_manifest()).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn output_has_no_bom_and_starts_with_brace() {
        let bytes = to_pretty_vec(&sample_manifest()).unwrap();
        assert!(!(bytes.len() >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF));
        assert_eq!(bytes[0], b'{');
    }

    #[test]
    fn pretty_output_uses_camel_case_and_two_space_indent() {
        let json = to_pretty_string(&sample_manifest()).unwrap().replace("\r\n", "\n");
        assert!(json.contains("\"schemaVersion\": 20"));
        assert!(json.contains("\"gameId\":"));
        assert!(json.contains("\"sha256\":"));
        assert!(json.contains("\"lastWriteUtc\":"));
        assert!(json.contains("\n  \"files\": ["));
        assert!(json.contains("\n      \"path\":"));
    }

    #[test]
    fn roundtrip_manifest_preserves_all_entries() {
        let manifest = sample_manifest();
        let bytes = to_pretty_vec(&manifest).unwrap();
        let restored: Manifest = from_slice_or_schema_error(&bytes, "test").unwrap();
        assert_eq!(restored, manifest);
    }

    #[test]
    fn roundtrip_commit_preserves_all_fields() {
        let commit = CommitInfo {
            schema_version: crate::protocol::SCHEMA_VERSION,
            commit_id: "0b6f3e2a-2222-4c2e-9f01-000000000002".to_owned(),
            game_id: "0b6f3e2a-1111-4c2e-9f01-000000000001".to_owned(),
            device_id: "0b6f3e2a-3333-4c2e-9f01-000000000003".to_owned(),
            parent_ids: vec!["p1".to_owned(), "p2".to_owned()],
            manifest_hash: "c".repeat(64),
            created_at_utc: "2026-01-02T03:04:05Z".to_owned(),
            message: Some("手动备份".to_owned()),
        };
        let bytes = to_pretty_vec(&commit).unwrap();
        let restored: CommitInfo = from_slice_or_schema_error(&bytes, "test").unwrap();
        assert_eq!(restored, commit);
    }

    #[test]
    fn manifest_hash_is_independent_of_entry_order() {
        let m1 = sample_manifest();
        let mut m2 = sample_manifest();
        m2.files.reverse();
        assert_eq!(manifest_hash(&m1).unwrap(), manifest_hash(&m2).unwrap());
    }

    #[test]
    fn manifest_hash_changes_when_content_changes() {
        let m1 = sample_manifest();
        let mut m2 = sample_manifest();
        m2.files[0].size = 57;
        assert_ne!(manifest_hash(&m1).unwrap(), manifest_hash(&m2).unwrap());
    }

    #[test]
    fn pretty_string_matches_utf8_decoding() {
        let manifest = sample_manifest();
        let text = to_pretty_string(&manifest).unwrap();
        assert_eq!(text.as_bytes(), to_pretty_vec(&manifest).unwrap().as_slice());
    }
}
