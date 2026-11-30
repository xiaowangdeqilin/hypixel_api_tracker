//! 材质包查看器数据通道。
//!
//! 目标：把「最新一份」资源包的全部文件做成可在页面里浏览的数据——
//! - 图片（PNG）：原始字节落盘到 `data/packview/<hash>.png`，页面按 hash 引用，
//!   首屏用放大缩略图、点击看原图（避免 7×7 图标在页面上小到看不清）。
//! - 文本（JSON / mcmeta / lang / 着色器等）：复用 `data/pack_texts.json` 的缓存，
//!   清单只记路径与长度，查看时从随站点发布的 `texts.json` 读取。
//!
//! 「只放最新」：清单带 pack_hash，保存时清空上一版本的 PNG 目录，
//! 因此仓库与站点里始终只有当前最新资源包的文件，不会累积历史版本。
//!
//! 提示语「除版本文件外，其余文件均为一致」由渲染层展示：资源包每次更新
//! 绝大多数文件内容不变，只有版本相关的少数文件会变，这里只呈现最新一份。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::state::{load_json, write_json};

/// 清单文件名（仓库数据目录）。
pub fn manifest_path(data_dir: &Path) -> PathBuf {
    data_dir.join("packview.json")
}

/// PNG 落盘目录（仓库数据目录）。
pub fn assets_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("packview")
}

/// 读取清单，缺失时返回空对象。
pub fn load_pack_view(data_dir: &Path) -> Value {
    load_json(&manifest_path(data_dir)).unwrap_or_else(|| json!({}))
}

/// 清单是否对应指定的 pack_hash（用于判断是否需要补建）。
pub fn is_current(data_dir: &Path, pack_hash: &str) -> bool {
    load_pack_view(data_dir)
        .get("pack_hash")
        .and_then(|v| v.as_str())
        == Some(pack_hash)
}

/// 由一次资源包扫描结果生成清单并落盘所有 PNG。
///
/// - `files`：`scan_zip` 产出的 路径 → 内容 SHA256(前 16 位) 清单
/// - `texts`：`scan_zip` 产出的文本缓存（只用于判定 text 类型与长度）
/// - `png_bytes`：路径 → PNG 原始字节
///
/// 返回写入的文件条目数（图片 + 文本）。写盘失败不 panic，只跳过对应文件。
pub fn save_pack_view(
    data_dir: &Path,
    pack_hash: &str,
    files: &BTreeMap<String, String>,
    texts: &BTreeMap<String, String>,
    png_bytes: &BTreeMap<String, Vec<u8>>,
) -> usize {
    let dir = assets_dir(data_dir);
    // 只放最新：有旧目录就把里面的 PNG 全删掉，再写当前版本
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("png") {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    if std::fs::create_dir_all(&dir).is_err() {
        return 0;
    }

    let mut entries: Vec<Value> = Vec::new();
    for (path, hash) in files {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".png") {
            let Some(bytes) = png_bytes.get(path) else { continue };
            let (w, h) = crate::glyphs::png_size(bytes).unwrap_or((0, 0));
            let file = format!("{}.png", hash);
            let dest = dir.join(&file);
            if std::fs::write(&dest, bytes).is_err() {
                continue;
            }
            entries.push(json!({
                "path": path,
                "hash": hash,
                "type": "image",
                "file": file,
                "w": w,
                "h": h,
                "size": bytes.len(),
            }));
        } else if let Some(text) = texts.get(path) {
            entries.push(json!({
                "path": path,
                "hash": hash,
                "type": "text",
                "size": text.len(),
            }));
        } else {
            // 二进制（ogg / glsl 等）：只列文件名，标注不可预览
            let ext = lower.rsplit('.').next().unwrap_or("bin");
            entries.push(json!({
                "path": path,
                "hash": hash,
                "type": "binary",
                "ext": ext,
            }));
        }
    }

    let manifest = json!({
        "pack_hash": pack_hash,
        "generated_at": crate::timeutil::now_beijing(),
        "files": entries,
    });
    let _ = write_json(&manifest_path(data_dir), &manifest);
    entries_count(&manifest)
}

fn entries_count(manifest: &Value) -> usize {
    manifest
        .get("files")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0)
}

/// 生成给页面内联的清单：只保留 path/type/hash/file/w/h/size/ext，
/// 不含任何大字段；文本内容由 build.rs 单独写成站点静态文件。
pub fn site_manifest(data_dir: &Path) -> Value {
    let manifest = load_pack_view(data_dir);
    let Some(files) = manifest.get("files").and_then(|v| v.as_array()) else {
        return json!({ "pack_hash": "", "files": [] });
    };
    let mut out: Vec<Map<String, Value>> = Vec::new();
    for f in files {
        let Some(obj) = f.as_object() else { continue };
        let mut m = Map::new();
        for key in ["path", "hash", "type", "file", "w", "h", "size", "ext"] {
            if let Some(v) = obj.get(key) {
                m.insert(key.to_string(), v.clone());
            }
        }
        out.push(m);
    }
    json!({
        "pack_hash": manifest.get("pack_hash").cloned().unwrap_or(json!("")),
        "generated_at": manifest.get("generated_at").cloned().unwrap_or(json!("")),
        "files": out,
    })
}
