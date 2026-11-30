//! 便携包生成器（Rust 版，取代原 scripts/make_portable_api.py）。
//!
//! 把 FastAPI 面板源码 + 当前数据快照打成一个「下载即用」的 zip，
//! 挂到滚动 release（tag: data-latest）。数据每小时更新，代码很少变，
//! 所以不重新构建 wheel，只把源码 + 本次 site/data.json 打进去。
//!
//! 目录结构：
//!   hypixel-tracker-api-portable/
//!     fastapi_app/          源码（pip install -e 即可）
//!     data/data.json        本次更新的数据快照
//!     run.sh / run.ps1      一键启动（建虚拟环境 + 安装 + 启动）
//!     README.txt            8 种语言的启动说明
//!
//! 构建链路因此不再依赖 Python 解释器本身（仅便携包「运行时」仍需 Python
//! 来跑 FastAPI，这是用户要保留的可选面板，与构建工具链是两回事）。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;

const NAME: &str = "hypixel-tracker-api-portable";

const RUN_SH: &str = r#"#!/usr/bin/env bash
# 首次运行会建虚拟环境并安装依赖（约 1 分钟），之后秒开
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
cd "$HERE"
if [ ! -d .venv ]; then
  python3 -m venv .venv
  ./.venv/bin/pip install --upgrade pip >/dev/null
  ./.venv/bin/pip install ./fastapi_app
fi
export HYPIXEL_DATA_FILE="$HERE/data/data.json"
exec ./.venv/bin/hypixel-tracker-api --host 127.0.0.1 --port "${PORT:-8000}"
"#;

const RUN_PS1: &str = "# 首次运行会建虚拟环境并安装依赖（约 1 分钟），之后秒开\r\n$ErrorActionPreference = \"Stop\"\r\nSet-Location $PSScriptRoot\r\nif (-not (Test-Path \".venv\")) {\r\n  python -m venv .venv\r\n  .\\.venv\\Scripts\\python.exe -m pip install --upgrade pip\r\n  .\\.venv\\Scripts\\python.exe -m pip install .\\fastapi_app\r\n}\r\n$env:HYPIXEL_DATA_FILE = Join-Path $PSScriptRoot \"data\\data.json\"\r\n& .\\.venv\\Scripts\\hypixel-tracker-api.exe --host 127.0.0.1 --port 8000\r\n";

const README: &str = "Hypixel SkyBlock API Tracker —— FastAPI 便携版 / FastAPI portable build\n\
=====================================================================\n\
\n\
中文：解压后运行 run.sh（Windows 双击 run.ps1），浏览器打开 http://127.0.0.1:8000\n\
English: unzip, run ./run.sh (Windows: run.ps1), open http://127.0.0.1:8000\n\
日本語: 解凍して run.sh を実行（Windows は run.ps1）、http://127.0.0.1:8000 を開く\n\
Deutsch: entpacken, run.sh starten (Windows: run.ps1), http://127.0.0.1:8000 öffnen\n\
Español: descomprime, ejecuta run.sh (Windows: run.ps1) y abre http://127.0.0.1:8000\n\
Français: décompressez, lancez run.sh (Windows : run.ps1), ouvrez http://127.0.0.1:8000\n\
Русский: распакуйте, запустите run.sh (Windows: run.ps1), откройте http://127.0.0.1:8000\n\
Português: extraia, rode run.sh (Windows: run.ps1) e abra http://127.0.0.1:8000\n\
\n\
数据是本包内置的快照（data/data.json）；想始终跟随线上最新数据，\n\
删掉环境变量 HYPIXEL_DATA_FILE 直接运行即可，程序会从 GitHub 拉取。\n\
The bundled snapshot is used by default; unset HYPIXEL_DATA_FILE to follow the live data on GitHub.\n";

const SKIP_DIRS: [&str; 7] = [".venv", "__pycache__", ".pytest_cache", ".ruff_cache", "build", "dist", ".mypy_cache"];

fn should_skip(rel: &Path) -> bool {
    rel.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        SKIP_DIRS.contains(&s.as_ref()) || s.ends_with(".pyc") || s.ends_with(".pyo")
    })
}

/// 递归复制目录（跳过缓存/虚拟环境）。
fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<usize> {
    let mut count = 0;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let rel = path.strip_prefix(src).unwrap_or(&path).to_path_buf();
        if should_skip(&rel) {
            continue;
        }
        let target = dst.join(&rel);
        if path.is_dir() {
            fs::create_dir_all(&target)?;
            count += copy_tree(&path, &target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&path, &target)?;
            count += 1;
        }
    }
    Ok(count)
}

fn collect_files(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_files(&path, base, out)?;
        } else {
            out.push(path.strip_prefix(base).unwrap_or(&path).to_path_buf());
        }
    }
    Ok(())
}

fn main() {
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let app_dir = root.join("fastapi_app");
    let data_file = root.join("site").join("data.json");
    if !app_dir.is_dir() {
        eprintln!("fastapi_app/ 不存在，跳过便携包");
        std::process::exit(1);
    }
    if !data_file.is_file() {
        eprintln!("site/data.json 不存在，跳过便携包");
        std::process::exit(1);
    }

    let out_dir = root.join("dist-portable");
    let stage = out_dir.join(NAME);
    if stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    if fs::create_dir_all(stage.join("data")).is_err() {
        eprintln!("创建暂存目录失败");
        std::process::exit(1);
    }

    let copied = match copy_tree(&app_dir, &stage.join("fastapi_app")) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("复制 fastapi_app 失败：{}", e);
            std::process::exit(1);
        }
    };
    if fs::copy(&data_file, stage.join("data").join("data.json")).is_err() {
        eprintln!("复制 data.json 失败");
        std::process::exit(1);
    }

    // 写启动脚本与说明
    let scripts: [(&str, &str); 3] = [("run.sh", RUN_SH), ("run.ps1", RUN_PS1), ("README.txt", README)];
    for (name, content) in scripts {
        let path = stage.join(name);
        if let Err(e) = fs::write(&path, content.as_bytes()) {
            eprintln!("写 {} 失败：{}", name, e);
            std::process::exit(1);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(stage.join("run.sh"), fs::Permissions::from_mode(0o755));
    }

    // build-info.json
    let generated_at = fs::read_to_string(&data_file)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("generated_at").and_then(|x| x.as_str()).map(|s| s.to_string()))
        .unwrap_or_default();
    let built_from = std::env::var("GITHUB_SHA").unwrap_or_default();
    let build_info = serde_json::json!({
        "built_from": built_from,
        "data_generated_at": generated_at,
    });
    let _ = fs::write(
        stage.join("build-info.json"),
        serde_json::to_string_pretty(&build_info).unwrap_or_default(),
    );

    // 打 zip（deflate 压缩）
    let _ = fs::create_dir_all(&out_dir);
    let archive_path = out_dir.join(format!("{}.zip", NAME));
    let archive_file = match fs::File::create(&archive_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("创建 zip 失败：{}", e);
            std::process::exit(1);
        }
    };
    let mut zip = zip::ZipWriter::new(archive_file);
    let options = zip::write::FileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(9));
    let mut files: Vec<PathBuf> = Vec::new();
    if collect_files(&stage, &out_dir, &mut files).is_err() {
        eprintln!("收集文件失败");
        std::process::exit(1);
    }
    files.sort();
    for rel in files {
        let full = out_dir.join(&rel);
        let data = match fs::read(&full) {
            Ok(d) => d,
            Err(_) => continue,
        };
        let name = rel.to_string_lossy().replace('\\', "/");
        if zip.start_file(name, options).is_err() {
            continue;
        }
        let _ = zip.write_all(&data);
    }
    if let Err(e) = zip.finish() {
        eprintln!("完成 zip 失败：{}", e);
        std::process::exit(1);
    }
    // 删除暂存目录
    let _ = fs::remove_dir_all(&stage);

    let size_mb = fs::metadata(&archive_path).map(|m| m.len() as f64 / 1024.0 / 1024.0).unwrap_or(0.0);
    println!("已生成 {}（{:.1} MB，{} 个源文件）", archive_path.display(), size_mb, copied);
}
