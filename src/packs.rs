//! Hypixel 资源包的下载、解压与文件变更比对（原 scripts/pack_inspector.py 的移植）。
//!
//! 1. 从 packs 响应里**动态选出 packFormat 数值最大**的资源包（不写死任何数字）；
//! 2. 官方 sha1 与上次相同时复用清单，跳过下载；
//! 3. 否则下载 zip、校验 sha1、解压，计算每个文件的 sha256（前 16 位），
//!    并为文本文件缓存内容（下次比对做逐行 diff）；
//! 4. 与上次清单比对得到新增 / 修改 / 删除；
//! 5. 结果交给调用方统一落盘（失败安全：任何一步失败都不写盘）。

use std::collections::BTreeMap;
use std::io::Read;

use serde_json::{json, Map, Value};

use crate::retention::filter_recent;
use crate::sha1_hex;
use crate::sha2_digest;
use crate::state::{load_json, write_json};
use crate::timeutil::now_beijing;

const DOWNLOAD_TIMEOUT: u64 = 120;
const HASH_LENGTH: usize = 16;

const TEXT_EXTENSIONS: [&str; 14] = [
    ".json", ".mcmeta", ".txt", ".lang", ".fsh", ".vsh", ".glsl",
    ".properties", ".yml", ".yaml", ".cfg", ".md", ".toml", ".csv",
];
const MAX_TEXT_FILE_BYTES: usize = 128 * 1024;
const MAX_TOTAL_TEXT_BYTES: usize = 2 * 1024 * 1024;

// 字体提取：资源包若携带 .ttf/.otf/.woff，页面可以直接 @font-face 加载。
// 内容缓存进 data/fonts/<hash>.<ext>（自动清理旧版本），清单进 data/pack_fonts.json。
pub const FONT_EXTENSIONS: [&str; 4] = [".ttf", ".otf", ".woff", ".woff2"];
const MAX_FONT_FILE_BYTES: usize = 4 * 1024 * 1024;
const MAX_TOTAL_FONT_BYTES: usize = 12 * 1024 * 1024;
const MAX_FONT_COUNT: usize = 20;

pub fn is_font_file(filename: &str) -> bool {
    let lower = filename.to_ascii_lowercase();
    FONT_EXTENSIONS.iter().any(|ext| lower.ends_with(ext))
}

/// zip 里提取出的字体文件（内容 + 哈希），供落盘与页面部署。
#[derive(Debug, Clone)]
pub struct FontBlob {
    pub path: String,
    pub hash: String,
    pub bytes: Vec<u8>,
}

impl FontBlob {
    /// 扩展名（含点，小写），用于决定文件名与 CSS format()。
    pub fn ext(&self) -> String {
        let path = self.path.to_ascii_lowercase();
        FONT_EXTENSIONS
            .iter()
            .find(|ext| path.ends_with(*ext))
            .map(|ext| ext.to_string())
            .unwrap_or_default()
    }
}

pub fn parse_pack_format(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => {
            let text = s.trim();
            if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
                text.parse::<i64>().ok()
            } else {
                None
            }
        }
        _ => None,
    }
}

/// 只返回本项目关注的 SkyBlock 资源包。
///
/// Hypixel 的 packs 接口现在还会返回 Ravengard 等其它游戏模式的资源包；
/// 本项目的数据、字体、装饰符号和变更记录都只服务 SkyBlock，必须在选包前过滤，
/// 否则当两种资源包拥有相同（或更高）的 packFormat 时可能误选到 Ravengard。
pub fn skyblock_packs(packs_payload: &Value) -> Vec<&Map<String, Value>> {
    packs_payload
        .get("packs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .filter(|pack| {
            pack.get("id")
                .and_then(Value::as_str)
                .map(|id| id.eq_ignore_ascii_case("SkyBlock"))
                .unwrap_or(false)
        })
        .collect()
}

/// 摊平 SkyBlock 资源包中所有可用的版本（含所属 pack 信息）。
pub fn collect_pack_versions(packs_payload: &Value) -> Vec<Map<String, Value>> {
    let mut versions = Vec::new();
    for pobj in skyblock_packs(packs_payload) {
        for version in pobj
            .get("versions")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
        {
            let Some(vobj) = version.as_object() else {
                continue;
            };
            let Some(fmt) = parse_pack_format(vobj.get("packFormat")) else {
                continue;
            };
            let mut entry = Map::new();
            entry.insert(
                "id".into(),
                pobj.get("id").cloned().unwrap_or_else(|| Value::String("unknown".into())),
            );
            entry.insert(
                "deploy_id".into(),
                pobj.get("deployId").cloned().unwrap_or_else(|| Value::String(String::new())),
            );
            entry.insert("pack_format".into(), Value::from(fmt));
            entry.insert(
                "hash".into(),
                vobj.get("hash").cloned().unwrap_or_else(|| Value::String(String::new())),
            );
            entry.insert(
                "url".into(),
                vobj.get("url").cloned().unwrap_or_else(|| Value::String(String::new())),
            );
            versions.push(entry);
        }
    }
    versions
}

/// 在 SkyBlock 资源包中选出 packFormat 数值最大的版本（附带 candidates 供页面展示选取依据）。
pub fn select_pack(packs_payload: &Value) -> Option<Map<String, Value>> {
    let versions = collect_pack_versions(packs_payload);
    let usable: Vec<&Map<String, Value>> = versions
        .iter()
        .filter(|v| {
            !v.get("url").and_then(|u| u.as_str()).unwrap_or("").is_empty()
                && !v.get("hash").and_then(|h| h.as_str()).unwrap_or("").is_empty()
        })
        .collect();
    let best_ref = usable
        .iter()
        .copied()
        .max_by_key(|v| v.get("pack_format").and_then(|f| f.as_i64()).unwrap_or(i64::MIN))?;
    let mut best = best_ref.clone();
    let mut candidates: Vec<i64> = versions
        .iter()
        .filter_map(|v| v.get("pack_format").and_then(|f| f.as_i64()))
        .collect();
    candidates.sort_unstable();
    candidates.dedup();
    candidates.reverse();
    best.insert(
        "candidates".into(),
        Value::Array(candidates.into_iter().map(Value::from).collect()),
    );
    let pack_count = skyblock_packs(packs_payload).len();
    best.insert("pack_count".into(), Value::from(pack_count));
    Some(best)
}

fn is_text_file(filename: &str) -> bool {
    let lower = filename.to_ascii_lowercase();
    TEXT_EXTENSIONS.iter().any(|ext| lower.ends_with(ext))
}

/// 解压 zip，返回 (文件哈希清单, 文本文件内容缓存, 字体文件内容, bitmap 装饰符号 sprite)。
pub fn scan_zip(
    zip_bytes: &[u8],
) -> Result<
    (
        BTreeMap<String, String>,
        BTreeMap<String, String>,
        Vec<FontBlob>,
        Vec<crate::glyphs::Sprite>,
        BTreeMap<String, Vec<u8>>,
    ),
    String,
> {
    let mut files = BTreeMap::new();
    let mut texts = BTreeMap::new();
    let mut font_blobs: Vec<FontBlob> = Vec::new();
    let mut png_bytes: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut total_text_bytes = 0usize;
    let mut total_font_bytes = 0usize;
    let reader = std::io::Cursor::new(zip_bytes);
    let mut archive =
        zip::ZipArchive::new(reader).map_err(|e| format!("资源包 zip 解析失败：{}", e))?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        // 防 zip-slip：统一用正斜杠路径名做键，不落盘所以无路径穿越风险
        let name = name.replace('\\', "/");
        let mut content = Vec::new();
        entry
            .read_to_end(&mut content)
            .map_err(|e| format!("读取 zip 内文件失败 {}: {}", name, e))?;
        let hash = sha2_digest(&content)[..HASH_LENGTH].to_string();
        files.insert(name.clone(), hash.clone());
        // PNG：缓存字节供 bitmap 字体切分用（资源包全部 PNG 约 1.7MB，可接受）
        if name.to_ascii_lowercase().ends_with(".png") && content.len() <= 4 * 1024 * 1024 {
            png_bytes.insert(name.clone(), content.clone());
        }
        if is_font_file(&name) {
            // 字体：单文件 4MB / 总量 12MB / 最多 20 个，超限的直接跳过（不阻塞比对）
            if content.is_empty()
                || content.len() > MAX_FONT_FILE_BYTES
                || font_blobs.len() >= MAX_FONT_COUNT
                || total_font_bytes + content.len() > MAX_TOTAL_FONT_BYTES
            {
                continue;
            }
            total_font_bytes += content.len();
            font_blobs.push(FontBlob { path: name, hash, bytes: content });
            continue;
        }
        if !is_text_file(&name) || content.len() > MAX_TEXT_FILE_BYTES {
            continue;
        }
        if total_text_bytes + content.len() > MAX_TOTAL_TEXT_BYTES {
            continue;
        }
        if let Ok(text) = String::from_utf8(content) {
            total_text_bytes += text.len();
            texts.insert(name, text);
        }
    }
    // 扫完后再解析 font JSON（PNG 与 JSON 在 zip 里顺序不定，必须两遍）
    let mut sprites: Vec<crate::glyphs::Sprite> = Vec::new();
    for (locator, height, chars) in crate::glyphs::providers_from_texts(&texts) {
        if let Some(sprite) = crate::glyphs::build_sprite(&locator, height, &chars, &png_bytes) {
            sprites.push(sprite);
        }
    }
    Ok((files, texts, font_blobs, sprites, png_bytes))
}

pub use crate::textdiff::diff_text_lines;

/// 为被修改的文件生成展示条目。
///
/// 文本文件只携带变化片段（hunks）；二进制文件只说明哈希变化。
fn build_modified_entries(
    paths: &[String],
    previous_files: &BTreeMap<String, String>,
    current_files: &BTreeMap<String, String>,
    previous_texts: &BTreeMap<String, String>,
    current_texts: &BTreeMap<String, String>,
) -> Vec<Value> {
    let mut entries = Vec::new();
    for path in paths {
        let old_hash = previous_files.get(path).cloned().unwrap_or_default();
        let new_hash = current_files.get(path).cloned().unwrap_or_default();
        let (old_text, new_text) = (previous_texts.get(path), current_texts.get(path));
        if let (Some(old_text), Some(new_text)) = (old_text, new_text) {
            let hunks = diff_text_lines(old_text, new_text);
            if !hunks.is_empty() {
                entries.push(json!({
                    "path": path,
                    "kind": "text",
                    "old_hash": old_hash,
                    "new_hash": new_hash,
                    "hunks": hunks,
                }));
                continue;
            }
        }
        let kind = if is_font_file(path) {
            "font"
        } else if is_text_file(path) {
            "text"
        } else {
            "binary"
        };
        entries.push(json!({
            "path": path,
            "kind": kind,
            "old_hash": old_hash,
            "new_hash": new_hash,
        }));
    }
    entries
}

fn manifest_path(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("pack_files.json")
}
fn texts_path(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("pack_texts.json")
}
fn pack_changes_path(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("pack_changes.json")
}

fn pack_fonts_path(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("pack_fonts.json")
}

fn fonts_dir(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("fonts")
}

/// 把字体内容缓存到 data/fonts/<hash><ext>，清单写入 data/pack_fonts.json，
/// 并删除不再被当前包引用的旧字体（避免仓库随包更新无限膨胀）。
fn commit_fonts(
    fonts_manifest: &Value,
    blobs: &[FontBlob],
    data_dir: &std::path::Path,
) -> std::io::Result<()> {
    let dir = fonts_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    // 清单里的 hash 集合（保留的字体）
    let mut kept: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for blob in blobs {
        let file = dir.join(format!("{}{}", blob.hash, blob.ext()));
        std::fs::write(&file, &blob.bytes)?;
        kept.insert(blob.hash.clone());
    }
    if let Some(fonts) = fonts_manifest.get("fonts").and_then(|f| f.as_object()) {
        for hash in fonts.values().filter_map(|v| v.as_str()) {
            kept.insert(hash.to_string());
        }
    }
    // 清理孤儿：文件名去掉扩展名后不在保留集合里的都删掉
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let stem = name
                .rsplit_once('.')
                .map(|(s, _)| s.to_string())
                .unwrap_or_else(|| name.clone());
            if !kept.contains(&stem) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let _ = write_json(&pack_fonts_path(data_dir), fonts_manifest);
    Ok(())
}

pub fn load_manifest(data_dir: &std::path::Path) -> Value {
    load_json(&manifest_path(data_dir)).unwrap_or_else(|| json!({}))
}

pub fn load_texts_cache(data_dir: &std::path::Path) -> Value {
    load_json(&texts_path(data_dir)).unwrap_or_else(|| json!({}))
}

fn is_skyblock_change(change: &Map<String, Value>) -> bool {
    change
        .get("pack_id")
        .and_then(Value::as_str)
        .map(|id| id.eq_ignore_ascii_case("SkyBlock"))
        .unwrap_or(false)
}

/// 读取变更记录时只保留 SkyBlock，清理修复前误选 Ravengard 留下的历史条目。
pub fn load_pack_changes(data_dir: &std::path::Path) -> Vec<Map<String, Value>> {
    match load_json(&pack_changes_path(data_dir)) {
        Some(Value::Array(items)) => items
            .into_iter()
            .filter_map(|v| v.as_object().cloned())
            .filter(is_skyblock_change)
            .collect(),
        _ => Vec::new(),
    }
}

/// 保存时同样过滤，避免非 SkyBlock 记录再次落盘。
pub fn save_pack_changes(data_dir: &std::path::Path, changes: &[Map<String, Value>]) {
    let filtered: Vec<Map<String, Value>> = changes
        .iter()
        .filter(|change| is_skyblock_change(change))
        .cloned()
        .collect();
    let _ = write_json(
        &pack_changes_path(data_dir),
        &Value::Array(filtered.into_iter().map(Value::Object).collect()),
    );
}

/// inspect_pack 的返回结果（不落盘，由调用方决定是否 commit）。
pub struct PackResult {
    pub status: String, // baseline | updated | unchanged | error | unavailable | texts_backfilled
    pub pack: Option<Map<String, Value>>,
    pub total_files: usize,
    pub changes: Vec<Map<String, Value>>,
    pub error: Option<String>,
    pub candidates: Vec<Value>,
    /// 需要写入的数据（manifest / texts / changes / fonts），None 表示无需写入。
    pub pending: Option<Map<String, Value>>,
    /// 本次 zip 里提取出的字体文件（仅 status = baseline/updated 时有值）。
    pub font_blobs: Vec<FontBlob>,
    /// 本次 zip 里提取出的 bitmap 字体 sprite（仅 status = baseline/updated 时有值）。
    pub sprite_blobs: Vec<crate::glyphs::Sprite>,
    /// 本次 zip 里提取出的全部 PNG 字节（路径 → 内容），供材质包查看器落盘。
    pub png_blobs: BTreeMap<String, Vec<u8>>,
}

/// 检查资源包，返回本次检查结果，**但不写入任何文件**。
pub fn inspect_pack(
    packs_payload: &Value,
    data_dir: &std::path::Path,
    force_download: bool,
) -> PackResult {
    let mut result = PackResult {
        status: "unavailable".into(),
        pack: None,
        total_files: 0,
        changes: load_pack_changes(data_dir),
        error: None,
        candidates: Vec::new(),
        pending: None,
        font_blobs: Vec::new(),
        sprite_blobs: Vec::new(),
        png_blobs: BTreeMap::new(),
    };

    let target = match select_pack(packs_payload) {
        Some(t) => t,
        None => {
            result.error = Some("packs 响应中没有可用的资源包下载地址".into());
            return result;
        }
    };
    let target_hash = target.get("hash").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let target_url = target.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let target_id = target.get("id").cloned().unwrap_or(Value::Null);
    let target_deploy = target.get("deploy_id").cloned().unwrap_or(Value::Null);
    let target_format = target.get("pack_format").cloned().unwrap_or(Value::Null);
    result.pack = Some(target.clone());
    result.candidates = target
        .get("candidates")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();

    let manifest = load_manifest(data_dir);
    let previous_files: BTreeMap<String, String> = manifest
        .get("files")
        .and_then(|f| f.as_object())
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let texts_cache = load_texts_cache(data_dir);
    let previous_texts: BTreeMap<String, String> = texts_cache
        .get("texts")
        .and_then(|t| t.as_object())
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();
    result.total_files = previous_files.len();

    let hash_matches = manifest.get("pack_hash").and_then(|v| v.as_str()) == Some(target_hash.as_str());
    let texts_missing = previous_texts.is_empty()
        || texts_cache.get("pack_hash").and_then(|v| v.as_str()) != Some(target_hash.as_str());
    // glyph 缓存缺失（功能首次上线 / 缓存被清）时也要重下 zip 补建，
    // 否则 hash 未变的包会一直短路，装饰符号永远出不来。
    let glyphs_cache = crate::glyphs::load_pack_glyphs(data_dir);
    let glyphs_missing = glyphs_cache.get("pack_hash").and_then(|v| v.as_str())
        != Some(target_hash.as_str());
    let fonts_cache = load_pack_fonts(data_dir);
    let fonts_missing = fonts_cache.get("pack_hash").and_then(|v| v.as_str())
        != Some(target_hash.as_str());
    let packview_missing = !crate::packview::is_current(data_dir, &target_hash);
    let content_only_refresh = hash_matches && !previous_files.is_empty() && !force_download;

    if content_only_refresh && !texts_missing && !glyphs_missing && !fonts_missing && !packview_missing {
        result.status = "unchanged".into();
        return result;
    }

    let (current_files, current_texts) = match crate::fetch::fetch_bytes(&target_url, DOWNLOAD_TIMEOUT) {
        Ok(bytes) => {
            let actual_sha1 = sha1_hex(&bytes);
            if actual_sha1 != target_hash {
                result.status = "error".into();
                result.error = Some(format!(
                    "资源包 sha1 校验失败（官方 {}，实际 {}）",
                    target_hash, actual_sha1
                ));
                return result;
            }
            match scan_zip(&bytes) {
                Ok((files, texts, fonts, sprites, pngs)) if !files.is_empty() => {
                    result.font_blobs = fonts;
                    result.sprite_blobs = sprites;
                    result.png_blobs = pngs;
                    (files, texts)
                }
                Ok(_) => {
                    result.status = "error".into();
                    result.error = Some("资源包解压后没有可比对的文件".into());
                    return result;
                }
                Err(e) => {
                    result.status = "error".into();
                    result.error = Some(e);
                    return result;
                }
            }
        }
        Err(e) => {
            result.status = "error".into();
            result.error = Some(format!("资源包下载失败：{}", e));
            return result;
        }
    };

    if content_only_refresh {
        // 旧基线缺少文本/glyph 缓存：只补齐缓存，不改动文件清单、不产生变更记录。
        result.status = "texts_backfilled".into();
        result.total_files = current_files.len();
        let mut pending = Map::new();
        pending.insert(
            "texts".into(),
            json!({
                "pack_id": target_id,
                "pack_hash": target_hash,
                "generated_at": now_beijing(),
                "texts": current_texts,
            }),
        );
        // 字体缓存也在 hash 匹配时缺失（字体功能首次上线），顺带补建
        if fonts_missing {
            let mut fonts_map = Map::new();
            for blob in &result.font_blobs {
                fonts_map.insert(blob.path.clone(), Value::String(blob.hash.clone()));
            }
            pending.insert(
                "fonts".into(),
                json!({
                    "pack_hash": target_hash,
                    "generated_at": now_beijing(),
                    "fonts": fonts_map,
                }),
            );
        }
        // glyph 缓存缺失时补建：清单与 PNG 由 commit_glyph_sprites 落盘
        if glyphs_missing {
            pending.insert("glyphs".into(), json!({ "pack_hash": target_hash }));
        }
        // 材质包查看器缓存缺失时补建：由 commit_pack_view 落盘
        if packview_missing {
            pending.insert("packview".into(), json!({ "pack_hash": target_hash }));
        }
        result.pending = Some(pending);
        return result;
    }

    let is_baseline = previous_files.is_empty();
    let added: Vec<String> = current_files
        .keys()
        .filter(|k| !previous_files.contains_key(*k))
        .cloned()
        .collect();
    let removed: Vec<String> = previous_files
        .keys()
        .filter(|k| !current_files.contains_key(*k))
        .cloned()
        .collect();
    let modified_paths: Vec<String> = current_files
        .iter()
        .filter(|(k, v)| previous_files.get(*k).map(|ov| ov != *v).unwrap_or(false))
        .map(|(k, _)| k.clone())
        .collect();
    let modified = build_modified_entries(
        &modified_paths,
        &previous_files,
        &current_files,
        &previous_texts,
        &current_texts,
    );

    let record = json!({
        "time": now_beijing(),
        "pack_id": target_id,
        "deploy_id": target_deploy,
        "pack_format": target_format,
        "pack_hash": target_hash,
        "total_files": current_files.len(),
        "added": if is_baseline { json!([]) } else { json!(added) },
        "modified": if is_baseline { json!([]) } else { json!(modified) },
        "removed": if is_baseline { json!([]) } else { json!(removed) },
        "note": if is_baseline { json!("首次建立基线") } else { Value::Null },
    });

    let mut changes = vec![record.as_object().cloned().unwrap_or_default()];
    changes.extend(result.changes.drain(..));
    // 只按时间过滤（30 天），不再限制条数：资源包一次更新动辄上千个文件，
    // 截断会让用户误以为只改了 50 个。
    let kept = filter_recent(changes, "time");
    result.changes = kept;
    result.total_files = current_files.len();
    result.status = if is_baseline { "baseline".into() } else { "updated".into() };

    let mut pending = Map::new();
    pending.insert(
        "manifest".into(),
        json!({
            "pack_id": target_id,
            "deploy_id": target_deploy,
            "pack_format": target_format,
            "pack_hash": target_hash,
            "generated_at": now_beijing(),
            "files": current_files,
        }),
    );
    pending.insert(
        "texts".into(),
        json!({
            "pack_id": target_id.clone(),
            "pack_hash": target_hash,
            "generated_at": now_beijing(),
            "texts": current_texts,
        }),
    );
    pending.insert(
        "changes".into(),
        Value::Array(result.changes.iter().cloned().map(Value::Object).collect()),
    );
    // 字体清单：页面部署与变更展示都用它。无字体也要写，用于清理旧版本缓存。
    let mut fonts_map = Map::new();
    for blob in &result.font_blobs {
        fonts_map.insert(blob.path.clone(), Value::String(blob.hash.clone()));
    }
    pending.insert(
        "fonts".into(),
        json!({
            "pack_id": target_id,
            "pack_hash": target_hash,
            "generated_at": now_beijing(),
            "fonts": fonts_map,
        }),
    );
    // glyph sprite：清单与 PNG 在 commit 阶段由 glyphs 模块落盘（含旧版本清理）
    pending.insert(
        "glyphs".into(),
        json!({ "pack_hash": target_hash }),
    );
    // 材质包查看器：PNG 与清单在 commit 阶段落盘（只保留最新版本）
    pending.insert(
        "packview".into(),
        json!({ "pack_hash": target_hash }),
    );
    result.pending = Some(pending);
    result
}

/// 把 inspect_pack 的结果落盘（按需写，补缓存时只写 texts）。
pub fn commit_pack_result(result: &PackResult, data_dir: &std::path::Path) -> bool {
    let Some(pending) = &result.pending else { return false };
    let mut written = false;
    if let Some(manifest) = pending.get("manifest") {
        let _ = write_json(&manifest_path(data_dir), manifest);
        written = true;
    }
    if let Some(texts) = pending.get("texts") {
        let _ = write_json(&texts_path(data_dir), texts);
        written = true;
    }
    if let Some(changes) = pending.get("changes") {
        let _ = write_json(&pack_changes_path(data_dir), changes);
        written = true;
    }
    if let Some(fonts) = pending.get("fonts") {
        // 字体写盘失败不影响整次构建（比对数据已落盘），只打日志
        if let Err(e) = commit_fonts(fonts, &result.font_blobs, data_dir) {
            eprintln!("[资源包] 字体缓存写入失败：{}", e);
        }
        written = true;
    }
    if let Some(glyph_meta) = pending.get("glyphs") {
        let pack_hash = glyph_meta.get("pack_hash").and_then(|v| v.as_str()).unwrap_or("");
        if let Err(e) = commit_glyph_sprites(data_dir, &result.sprite_blobs, pack_hash) {
            eprintln!("[资源包] 装饰符号缓存写入失败：{}", e);
        }
        written = true;
    }
    if let Some(pv_meta) = pending.get("packview") {
        let pack_hash = pv_meta.get("pack_hash").and_then(|v| v.as_str()).unwrap_or("");
        // 从刚写好的 manifest / texts 读回文件清单与文本缓存
        let manifest = load_manifest(data_dir);
        let files: BTreeMap<String, String> = manifest
            .get("files")
            .and_then(|f| f.as_object())
            .map(|obj| {
                obj.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let texts_cache = load_texts_cache(data_dir);
        let texts: BTreeMap<String, String> = texts_cache
            .get("texts")
            .and_then(|t| t.as_object())
            .map(|obj| {
                obj.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let n = crate::packview::save_pack_view(
            data_dir,
            pack_hash,
            &files,
            &texts,
            &result.png_blobs,
        );
        if n == 0 {
            eprintln!("[资源包] 材质包查看器缓存写入失败或为空");
        }
        written = true;
    }
    written
}

/// 落盘 bitmap sprite：PNG 内容写 data/glyphs/<hash>.png，清单写 pack_glyphs.json，
/// 并删除不再被引用的旧 PNG（防止随包更新无限膨胀）。
fn commit_glyph_sprites(
    data_dir: &std::path::Path,
    sprites: &[crate::glyphs::Sprite],
    pack_hash: &str,
) -> std::io::Result<()> {
    let dir = crate::glyphs::glyphs_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    // 写 PNG 内容（Sprite 自带原始字节）
    let mut kept: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for sprite in sprites {
        std::fs::write(dir.join(&sprite.file), &sprite.bytes)?;
        kept.insert(sprite.file.clone());
    }
    // 清理孤儿 PNG
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !kept.contains(&name) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    crate::glyphs::save_pack_glyphs(data_dir, sprites, pack_hash);
    Ok(())
}

/// 读取字体清单（data/pack_fonts.json）。页面渲染与构建部署共用。
pub fn load_pack_fonts(data_dir: &std::path::Path) -> Value {
    load_json(&pack_fonts_path(data_dir)).unwrap_or_else(|| json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixed_payload() -> Value {
        json!({
            "packs": [
                {
                    "id": "Ravengard",
                    "deployId": "rv-deploy",
                    "versions": [
                        {"packFormat": 999, "hash": "rv-hash", "url": "https://example.invalid/rv.zip"}
                    ]
                },
                {
                    "id": "SkyBlock",
                    "deployId": "sb-deploy",
                    "versions": [
                        {"packFormat": 104, "hash": "sb-104", "url": "https://example.invalid/sb104.zip"},
                        {"packFormat": 84, "hash": "sb-84", "url": "https://example.invalid/sb84.zip"}
                    ]
                }
            ]
        })
    }

    #[test]
    fn ignores_ravengard_even_when_it_has_a_higher_format() {
        let selected = select_pack(&mixed_payload()).expect("SkyBlock 应可选取");
        assert_eq!(selected.get("id").and_then(Value::as_str), Some("SkyBlock"));
        assert_eq!(
            selected.get("deploy_id").and_then(Value::as_str),
            Some("sb-deploy")
        );
        assert_eq!(
            selected.get("pack_format").and_then(Value::as_i64),
            Some(104)
        );
        assert_eq!(selected.get("pack_count").and_then(Value::as_i64), Some(1));
        assert_eq!(
            selected
                .get("candidates")
                .and_then(Value::as_array)
                .map(|a| a.len()),
            Some(2)
        );
    }

    #[test]
    fn skyblock_id_is_case_insensitive() {
        let payload = json!({
            "packs": [{
                "id": "skyblock",
                "versions": [{"packFormat": "97", "hash": "h", "url": "u"}]
            }]
        });
        assert_eq!(collect_pack_versions(&payload).len(), 1);
        assert_eq!(skyblock_packs(&payload).len(), 1);
    }

    #[test]
    fn no_skyblock_means_no_pack_selected() {
        let payload = json!({
            "packs": [{
                "id": "Ravengard",
                "versions": [{"packFormat": 999, "hash": "h", "url": "u"}]
            }]
        });
        assert!(collect_pack_versions(&payload).is_empty());
        assert!(select_pack(&payload).is_none());
    }

    #[test]
    fn pack_changes_drop_non_skyblock_history_on_load_and_save() {
        let dir = std::env::temp_dir().join(format!(
            "hypixel-pack-changes-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mixed = json!([
            {"pack_id": "SkyBlock", "pack_hash": "sb", "time": "2026-12-01 00:00:00"},
            {"pack_id": "Ravengard", "pack_hash": "rv", "time": "2026-12-18 00:00:00"}
        ]);
        write_json(
            &pack_changes_path(&dir),
            &Value::Array(mixed.as_array().unwrap().clone()),
        )
        .unwrap();

        let loaded = load_pack_changes(&dir);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].get("pack_id").and_then(Value::as_str), Some("SkyBlock"));

        // 直接保存混合列表也只能留下 SkyBlock
        let mixed_vec: Vec<Map<String, Value>> = mixed
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_object().unwrap().clone())
            .collect();
        save_pack_changes(&dir, &mixed_vec);
        let saved = load_json(&pack_changes_path(&dir)).unwrap();
        assert_eq!(saved.as_array().unwrap().len(), 1);
        assert_eq!(saved[0].get("pack_id").and_then(Value::as_str), Some("SkyBlock"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
