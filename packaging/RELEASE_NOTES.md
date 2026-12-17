# Hypixel SkyBlock API Tracker v3.0.1

## 中文

**这次更新做了什么**

- **只处理 SkyBlock 材质包**：Hypixel 的 packs 接口现在同时返回 SkyBlock 与 Ravengard。
  本项目已在选包阶段按 `id` 过滤，只使用 SkyBlock，避免两者 `packFormat` 相同时误选 Ravengard。
- **清理历史记录**：材质包变更记录在读取与写入时都只保留 SkyBlock，
  修复前误选 Ravengard 留下的条目已从数据与页面中移除。
- **发布数据同步**：Pages / FastAPI 便携包现在使用本次构建生成的最新 `data.json`，
  不再打包仓库里冻结的旧快照。
- **发布门禁更严格**：冒烟测试失败或核心二进制缺失时不再发布；
  Windows / Linux 安装器自带首次启动所需的种子数据。

**安装**

| 系统 | 推荐方式 |
|---|---|
| Windows | 下载 `HypixelTracker-Setup-v3.0.1.exe` 安装，或解压 zip 直接用 |
| macOS | 下载 `.pkg` 双击安装，或挂载 `.dmg` 用 `install.sh` |
| Linux | `sudo dpkg -i hypixel-tracker_3.0.1_amd64.deb` 或 `sudo rpm -i hypixel-tracker-3.0.1-*.rpm` |

FastAPI 版：`pip install hypixel_tracker_api-3.0.1-py3-none-any.whl`。
装好后运行 `tracker-server`，浏览器打开 <http://127.0.0.1:8000>。

## English

**Highlights**

- **SkyBlock-only resource packs**: Hypixel's packs endpoint now returns both SkyBlock and Ravengard.
  Selection now filters by pack `id`, so equal `packFormat` values can no longer select Ravengard by accident.
- **History cleanup**: resource-pack change records are filtered to SkyBlock on both read and write;
  leftover Ravengard entries have been removed from the data and dashboard.
- **Fresh release data**: Pages and the FastAPI portable package now use the `data.json` produced by the
  current build instead of the frozen snapshot stored in the repository.
- **Safer publishing**: releases are blocked when smoke tests fail or core binaries are missing;
  Windows / Linux installers now include seed data for first launch.

**Install**

| Platform | Recommended asset |
|---|---|
| Windows | `HypixelTracker-Setup-v3.0.1.exe`, or unzip the portable archive |
| macOS | `.pkg`, or mount `.dmg` and run `install.sh` |
| Linux | `sudo dpkg -i hypixel-tracker_3.0.1_amd64.deb` or `sudo rpm -i hypixel-tracker-3.0.1-*.rpm` |

FastAPI edition: `pip install hypixel_tracker_api-3.0.1-py3-none-any.whl`.
Run `tracker-server` and open <http://127.0.0.1:8000>.

---

SHA256 checksums for every asset are in `SHA256SUMS.txt`. Verify with
`sha256sum -c SHA256SUMS.txt` (Linux) or `shasum -a 256 -c SHA256SUMS.txt` (macOS).
