// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 本地文件夹仓库适配器（方案 §4.4）：把仓库 key 映射为
//! 用户配置的同步目录下的物理路径。负责安全读写、哈希校验、
//! 目录列举、路径规范化和冲突副本容忍（T16 / T18）。

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use ek_core::json;
use ek_core::path as ek_path;
use ek_core::paths;
use ek_core::protocol::is_valid_sha256_hex;
use sha2::{Digest, Sha256};

use crate::store::{RepositoryStore, StoreError};

/// 本地文件夹仓库适配器。
pub struct FolderRepositoryStore {
    root_path: PathBuf,
}

impl FolderRepositoryStore {
    /// 创建适配器；根目录不存在时自动创建。
    pub fn new(root_path: impl AsRef<Path>) -> io::Result<Self> {
        let root = root_path.as_ref();
        if root.as_os_str().is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "仓库根目录不能为空。"));
        }
        fs::create_dir_all(root)?;
        let canonical = fs::canonicalize(root)?;
        Ok(Self { root_path: canonical })
    }

    /// 仓库根目录（规范化绝对路径）。
    pub fn root_path(&self) -> &Path {
        &self.root_path
    }

    /// key → 物理路径；校验不越界（T16）。
    pub fn resolve_key_path(&self, key: &str) -> Result<PathBuf, StoreError> {
        let normalized = ek_path::normalize(key).map_err(|_| StoreError::InvalidKey(key.to_owned()))?;
        let candidate = self.root_path.join(normalized.replace('/', std::path::MAIN_SEPARATOR_STR));
        if !ek_path::is_under_root(&candidate.to_string_lossy(), &self.root_path.to_string_lossy()) {
            return Err(StoreError::InvalidKey(key.to_owned()));
        }
        Ok(candidate)
    }

    fn temp_path_for(target: &Path) -> PathBuf {
        let dir = target.parent().unwrap_or_else(|| Path::new("."));
        let name = format!(".{}.tmp", uuid::Uuid::new_v4().simple());
        dir.join(name)
    }

    fn verify_file_sha256(target: &Path, expected: &str) -> Result<(), StoreError> {
        let bytes = fs::read(target)?;
        let actual = json::sha256_hex(&bytes);
        if actual != expected {
            return Err(StoreError::HashMismatch {
                target: target.to_string_lossy().into_owned(),
                expected: expected.to_owned(),
                actual,
            });
        }
        Ok(())
    }

    fn try_delete_file(path: &Path) {
        let _ = fs::remove_file(path);
    }
}

impl RepositoryStore for FolderRepositoryStore {
    fn exists(&self, key: &str) -> Result<bool, StoreError> {
        let path = self.resolve_key_path(key)?;
        Ok(path.is_file())
    }

    fn get_size(&self, key: &str) -> Result<Option<u64>, StoreError> {
        let path = self.resolve_key_path(key)?;
        if !path.is_file() {
            return Ok(None);
        }
        Ok(Some(fs::metadata(path)?.len()))
    }

    fn open_read(&self, key: &str) -> Result<Box<dyn Read + Send>, StoreError> {
        let path = self.resolve_key_path(key)?;
        let file = File::open(path)?;
        Ok(Box::new(file))
    }

    fn put_immutable(&self, key: &str, content: &[u8], sha256: &str) -> Result<(), StoreError> {
        if !is_valid_sha256_hex(sha256) {
            return Err(StoreError::InvalidSha256(sha256.to_owned()));
        }

        let target = self.resolve_key_path(key)?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }

        if target.is_file() {
            // create-if-absent：已存在则校验哈希一致即可复用，不覆盖。
            return Self::verify_file_sha256(&target, sha256);
        }

        // 先写临时文件，写完校验哈希，再原子改名发布（方案 §2.5）。
        let temp = Self::temp_path_for(&target);
        let result = (|| -> Result<(), StoreError> {
            {
                let mut file = File::create(&temp)?;
                file.write_all(content)?;
                file.flush()?;
            }
            let actual = json::sha256_hex(&fs::read(&temp)?);
            if actual != sha256 {
                return Err(StoreError::HashMismatch {
                    target: key.to_owned(),
                    expected: sha256.to_owned(),
                    actual,
                });
            }

            match atomic_move_no_overwrite(&temp, &target) {
                Ok(()) => Ok(()),
                Err(err) => {
                    // 目标在此期间已被其他写入者创建（create-if-absent 竞态）：
                    // 校验其内容一致则复用，不一致才视为仓库损坏。
                    if target.is_file() {
                        Self::verify_file_sha256(&target, sha256)
                    } else {
                        Err(StoreError::Io(err))
                    }
                }
            }
        })();

        Self::try_delete_file(&temp);
        result
    }

    fn put_mutable(&self, key: &str, content: &[u8]) -> Result<(), StoreError> {
        let target = self.resolve_key_path(key)?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        // 先写临时文件再替换，避免网盘客户端读到写了一半的 JSON。
        let temp = Self::temp_path_for(&target);
        let result = (|| -> Result<(), StoreError> {
            {
                let mut file = File::create(&temp)?;
                file.write_all(content)?;
                file.flush()?;
            }
            atomic_replace(&temp, &target).map_err(StoreError::Io)
        })();
        Self::try_delete_file(&temp);
        result
    }

    fn list(&self, prefix: &str) -> Result<Vec<String>, StoreError> {
        let normalized_prefix = prefix.trim_end_matches('/');
        let prefix_dir = self.resolve_key_path(normalized_prefix)?;
        if !prefix_dir.is_dir() {
            return Ok(Vec::new());
        }
        let prefix_with_slash = format!("{normalized_prefix}/");
        let mut result = Vec::new();
        collect_files(&prefix_dir, &prefix_with_slash, &mut result)?;
        result.retain(|key| {
            let file_name = key.rsplit('/').next().unwrap_or("");
            is_canonical_name(key, file_name)
        });
        result.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        Ok(result)
    }

    fn try_delete(&self, key: &str) -> Result<bool, StoreError> {
        let path = self.resolve_key_path(key)?;
        if !path.is_file() {
            return Ok(false);
        }
        fs::remove_file(path)?;
        Ok(true)
    }
}

fn collect_files(dir: &Path, prefix: &str, out: &mut Vec<String>) -> Result<(), StoreError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            let sub_prefix = format!("{prefix}{}/", entry.file_name().to_string_lossy());
            collect_files(&path, &sub_prefix, out)?;
        } else if file_type.is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            out.push(format!("{prefix}{name}"));
        }
    }
    Ok(())
}

/// 按 key 所在目录判断文件命名是否规范；网盘冲突副本（如 "xxx (1)"）忽略（T18）。
fn is_canonical_name(relative_key: &str, file_name: &str) -> bool {
    if relative_key.starts_with(paths::DEVICES_PREFIX) {
        let stem = file_name.strip_suffix(".json");
        return stem
            .and_then(|s| paths::normalize_guid(s).ok())
            .is_some();
    }
    if relative_key.contains("/manifests/") {
        return file_name
            .strip_suffix(".json")
            .map(is_valid_sha256_hex)
            .unwrap_or(false);
    }
    if relative_key.contains("/commits/") || relative_key.contains("/sessions/") {
        let segments: Vec<&str> = relative_key.split('/').collect();
        return segments.len() == 5
            && paths::is_valid_device_short_id(segments[3])
            && paths::try_get_guid_from_file_name(file_name).is_some();
    }
    if relative_key.starts_with(paths::OBJECTS_PREFIX) {
        return paths::try_get_object_sha256_from_file_name(file_name).is_some();
    }
    if relative_key.ends_with("/game.json") {
        return file_name.eq_ignore_ascii_case("game.json");
    }
    if relative_key.ends_with("/settings.json") {
        return file_name.eq_ignore_ascii_case("settings.json");
    }
    file_name.eq_ignore_ascii_case("repo.json")
}

/// 原子改名（不覆盖目标）：目标已存在时返回 AlreadyExists 类错误。
fn atomic_move_no_overwrite(from: &Path, to: &Path) -> io::Result<()> {
    move_file_impl(from, to, false)
}

/// 原子改名（覆盖目标）。
fn atomic_replace(from: &Path, to: &Path) -> io::Result<()> {
    move_file_impl(from, to, true)
}

#[cfg(windows)]
fn move_file_impl(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MoveFileExW};
    use windows::core::PCWSTR;

    let from_w: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to_w: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    let flags = if replace {
        MOVEFILE_REPLACE_EXISTING
    } else {
        windows::Win32::Storage::FileSystem::MOVE_FILE_FLAGS(0)
    };
    unsafe {
        MoveFileExW(PCWSTR(from_w.as_ptr()), PCWSTR(to_w.as_ptr()), flags)
            .map_err(|err| io::Error::other(err.to_string()))
    }
}

#[cfg(not(windows))]
fn move_file_impl(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    if replace {
        fs::rename(from, to)
    } else {
        // 非 Windows 测试环境仅用于编译检查；实际目标平台仅 Windows。
        if to.exists() {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "目标已存在"));
        }
        fs::rename(from, to)
    }
}

/// 对字节计算小写 SHA256 十六进制。
pub fn compute_sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ek_core::paths;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("ek-store-tests")
            .join(format!("{tag}-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn put_immutable_then_read_back_same_content() {
        let root = temp_root("readback");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let content = b"hello world";
        let sha = json::sha256_hex(content);
        let key = paths::object_key(&sha).unwrap();

        store.put_immutable(&key, content, &sha).unwrap();

        assert!(store.exists(&key).unwrap());
        let mut buf = Vec::new();
        store.open_read(&key).unwrap().read_to_end(&mut buf).unwrap();
        assert_eq!(buf, content);
        assert_eq!(store.get_size(&key).unwrap(), Some(content.len() as u64));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn put_immutable_is_idempotent_for_same_content() {
        let root = temp_root("idempotent");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let content = b"deterministic content";
        let sha = json::sha256_hex(content);
        let key = paths::object_key(&sha).unwrap();

        store.put_immutable(&key, content, &sha).unwrap();
        store.put_immutable(&key, content, &sha).unwrap();

        assert!(store.exists(&key).unwrap());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn put_immutable_rejects_different_existing_content() {
        let root = temp_root("diff");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let content1 = b"content-one";
        let content2 = b"content-two-different";
        let sha1 = json::sha256_hex(content1);
        let key = paths::object_key(&sha1).unwrap();

        store.put_immutable(&key, content1, &sha1).unwrap();
        let err = store.put_immutable(&key, content2, &json::sha256_hex(content2)).unwrap_err();
        assert!(matches!(err, StoreError::HashMismatch { .. }));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn put_immutable_rejects_declared_hash_mismatch_and_does_not_publish() {
        let root = temp_root("declared");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let content = b"actual bytes";
        let declared = json::sha256_hex(b"not the actual content");
        let key = paths::object_key(&json::sha256_hex(content)).unwrap();

        let err = store.put_immutable(&key, content, &declared).unwrap_err();
        assert!(matches!(err, StoreError::HashMismatch { .. }));
        assert!(!store.exists(&key).unwrap());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn put_immutable_rejects_invalid_sha256() {
        let root = temp_root("badsha");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let bad = ["not-a-hash", &"A".repeat(64), ""];
        for sha in bad {
            let err = store
                .put_immutable("objects/sha256/xx/whatever", b"x", sha)
                .unwrap_err();
            assert!(matches!(err, StoreError::InvalidSha256(_)));
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_key_path_rejects_escaping_keys() {
        let root = temp_root("escape");
        let store = FolderRepositoryStore::new(&root).unwrap();
        for key in ["../../outside-repo", "objects/../../outside", "C:/windows/evil", "C:\\windows\\evil"] {
            assert!(matches!(store.resolve_key_path(key), Err(StoreError::InvalidKey(_))));
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn list_objects_ignores_conflict_copies() {
        let root = temp_root("conflict-objects");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let sha = "f".repeat(64);
        let dir = root.join("objects").join("sha256").join("ab");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(&sha), "object").unwrap();
        fs::write(dir.join(format!("{sha} (1)")), "conflict copy").unwrap();
        fs::write(dir.join("not-a-sha.txt"), "garbage").unwrap();
        fs::write(dir.join(&sha[..8]), "truncated name").unwrap();

        let keys = store.list(paths::OBJECTS_PREFIX).unwrap();
        assert_eq!(keys, vec![format!("objects/sha256/ab/{sha}")]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn list_devices_ignores_non_guid_names() {
        let root = temp_root("conflict-devices");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let dir = root.join("devices");
        fs::create_dir_all(&dir).unwrap();
        let guid = "0b6f3e2a-9a9a-4c2e-9f01-000000000001";
        fs::write(dir.join(format!("{guid}.json")), "{}").unwrap();
        fs::write(dir.join(format!("{guid} (1).json")), "{}").unwrap();
        fs::write(dir.join("laptop.json"), "{}").unwrap();

        let keys = store.list(paths::DEVICES_PREFIX).unwrap();
        assert_eq!(keys, vec![format!("devices/{guid}.json")]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn list_commits_ignores_non_canonical_names() {
        let root = temp_root("conflict-commits");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let game_id = "0b6f3e2a-9a9a-4c2e-9f01-0000000000aa";
        let commit_id = "0b6f3e2a-9a9a-4c2e-9f01-0000000000bb";
        let dir = root.join("games").join(game_id).join("commits").join("0b6f3e2a");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{commit_id}.json")), "{}").unwrap();
        fs::write(dir.join(format!("{commit_id} (1).json")), "{}").unwrap();
        fs::write(dir.join("random-name.json"), "{}").unwrap();

        let keys = store.list(&paths::commits_prefix(game_id).unwrap()).unwrap();
        assert_eq!(
            keys,
            vec![format!("games/{game_id}/commits/0b6f3e2a/{commit_id}.json")]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn try_delete_returns_true_then_false() {
        let root = temp_root("delete");
        let store = FolderRepositoryStore::new(&root).unwrap();
        let content = b"to-be-deleted";
        let sha = json::sha256_hex(content);
        let key = paths::object_key(&sha).unwrap();
        store.put_immutable(&key, content, &sha).unwrap();

        assert!(store.try_delete(&key).unwrap());
        assert!(!store.try_delete(&key).unwrap());
        assert!(!store.exists(&key).unwrap());

        let _ = fs::remove_dir_all(&root);
    }
}
