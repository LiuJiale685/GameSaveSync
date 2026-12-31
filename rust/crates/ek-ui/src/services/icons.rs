// Everkeep | By Jiale | Copyright (c) 2026 Jiale

//! 图标加载：从多尺寸 ICO（`assets/Everkeep.ico`）挑选合适尺寸解码为 RGBA，
//! 供托盘图标、窗口图标与 Slint Image 使用。

use std::io::Cursor;
use std::path::{Path, PathBuf};

/// 读取并解码 ICO 中指定目标像素尺寸（优先精确匹配，其次不小于目标的最小者，再其次最大者）。
/// 返回 `(rgba_bytes, width, height)`。
pub fn load_ico_rgba(ico_path: &Path, target_size: u32) -> Result<(Vec<u8>, u32, u32), String> {
    let bytes = std::fs::read(ico_path).map_err(|e| format!("读取图标失败：{e}"))?;
    let dir = ico::IconDir::read(Cursor::new(bytes)).map_err(|e| format!("解析 ICO 失败：{e}"))?;
    let entries = dir.entries();
    if entries.is_empty() {
        return Err("ICO 中没有图像条目。".to_owned());
    }
    // 选尺寸：精确匹配 > 大于目标的最小 > 最大。
    let mut chosen = entries
        .iter()
        .find(|e| e.width() == target_size && e.height() == target_size);
    if chosen.is_none() {
        let mut larger: Vec<_> = entries
            .iter()
            .filter(|e| e.width() >= target_size)
            .collect();
        larger.sort_by_key(|e| e.width());
        chosen = larger.first().copied();
    }
    if chosen.is_none() {
        let mut all: Vec<_> = entries.iter().collect();
        all.sort_by_key(|e| e.width());
        chosen = all.last().copied();
    }
    let entry = chosen.ok_or_else(|| "未找到可用图标尺寸。".to_owned())?;
    let image = entry.decode().map_err(|e| format!("解码图标失败：{e}"))?;
    Ok((image.rgba_data().to_vec(), image.width(), image.height()))
}

/// 找到随程序分发的 ICO 路径（优先 exe 同目录/Win32 资源，其次编译期资源路径）。
pub fn default_icon_path() -> PathBuf {
    // 运行期按 exe 所在目录向上找 assets/Everkeep.ico；找不到则退回编译期源码路径。
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(PathBuf::from);
        while let Some(d) = dir {
            let candidate = d.join("assets").join("Everkeep.ico");
            if candidate.is_file() {
                return candidate;
            }
            let candidate2 = d.join("rust").join("assets").join("Everkeep.ico");
            if candidate2.is_file() {
                return candidate2;
            }
            dir = d.parent().map(PathBuf::from);
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets")
        .join("Everkeep.ico")
}

/// 构造 tray-icon 的 `Icon`（32×32）。
pub fn tray_icon() -> Option<tray_icon::Icon> {
    let path = default_icon_path();
    let (rgba, w, h) = load_ico_rgba(&path, 32).ok()?;
    tray_icon::Icon::from_rgba(rgba, w, h).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_ico_decodes_to_rgba() {
        let path = default_icon_path();
        assert!(path.is_file(), "缺少图标文件: {}", path.display());
        let (rgba, w, h) = load_ico_rgba(&path, 32).expect("解码失败");
        assert!(w > 0 && h > 0);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
    }

    #[test]
    fn tray_icon_builds_from_bundled_ico() {
        assert!(tray_icon().is_some());
    }
}
