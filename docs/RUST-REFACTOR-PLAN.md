# GameSaveSync Rust + Slint 重构方案

> 目标：用 Rust + Slint 完整重写全栈，把常驻后台的内存与分发体积降下来。
> 适用范围：Windows 10/11 x64（无跨平台需求）。
> 日期：2026-12-30 · 状态：方案待评审

---

## 1. 背景与动机

现版本 2.0.0 使用 .NET 10 + WPF，常驻后台实测占用偏高：

| 指标 | 当前 .NET 2.0（实测） | Rust + Slint 预期 |
|---|---|---|
| 工作集内存 | ~165 MB | ~25–45 MB |
| 私有内存 | ~89 MB | ~15–30 MB |
| 安装包 | ~51 MB（自包含，含运行时） | ~10–25 MB |
| 启动到窗口 | ~7.8 s | < 1 s |

GameSaveSync 是**常驻托盘的后台工具**，内存与体积是长期成本，因此决定完整重写。
开发效率不再是瓶颈（AI 辅助），真正的风险在**功能语义完整性**与**协议正确性**，方案围绕这两点设计。

### 1.1 已确认的关键决策

| 决策项 | 选择 |
|---|---|
| 重构范围 | **完整重写全栈**（业务层 + UI + 托盘等全部 Rust） |
| 仓库协议兼容 | **可接受新协议版本**，不强制字节兼容旧仓库 |
| 目标平台 | **仅 Windows**（junction / 托盘 / Mutex 等直接用 Win32） |
| 与旧项目共存 | **并行重建**：新建 `rust/` workspace，旧 .NET 保留，验证通过后再删 |
| 协议形态 | **全新协议版**：Rust/serde 友好格式，仓库根 schemaVersion 标记新版本 |

### 1.2 非目标

- 不做跨平台抽象（macOS/Linux 不在此次范围）。
- 不引入跨设备旧仓库迁移工具（旧仓库视为历史，不兼容）。
- 不新增业务功能（游戏库辅助路径、GC、加密等仍属后续 roadmap）。

---

## 2. 约束与设计原则

沿用现有项目的核心承诺与安全边界，重写不得弱化：

1. **绝不静默覆盖用户存档**：任何覆盖前当前状态先进版本历史或备份目录。
2. **先校验后应用**：应用前对全部 Object 做大小 + SHA256 校验，任何缺失/损坏拒绝应用。
3. **路径安全**：相对路径规范化，拒绝绝对路径、盘符、`..` 穿越；存储层二次校验。
4. **不跟随 ReparsePoint**：扫描跳过符号链接/junction，防越界与循环。
5. **写入原子性**：临时文件 → 校验 → 原子改名，绝不直接写目标路径。
6. **本机数据不入云**：设备 ID、本机存档路径、可执行文件路径、已应用基线、恢复 Journal 只存本地 SQLite。
7. **无共享可变指针**：仓库只能追加（append-only），Head 由扫描全部 Commit 计算，避免网盘冲突副本。
8. **单实例互斥**：按仓库路径 + 档案区分的 Mutex。

---

## 3. 总体架构

### 3.1 Cargo workspace 结构

```
rust/
├── Cargo.toml                    # workspace
├── rust-toolchain.toml           # 固定 stable
├── crates/
│   ├── gss-core/                 # 协议模型 / 确定性 JSON / CommitGraph / 路径规范化 / 错误类型
│   ├── gss-storage/              # RepositoryStore trait + 文件夹适配器 + 元数据读写
│   ├── gss-fs/                   # 扫描 / SHA256 / 目录监听 / junction (Win32)
│   ├── gss-snapshot/             # ObjectStore（内容寻址去重）+ SnapshotBuilder（稳定性检查）
│   ├── gss-data/                 # SQLite (rusqlite) schema + 各仓储 + profiles.json
│   ├── gss-sync/                 # CommitManager / SyncEngine / ConflictResolver / RestoreManager
│   │                             # ProfileSwitcher / MountManager / PlaySessionRecorder / 门面 AppService
│   └── gss-ui/                   # Slint UI + 托盘 + 进程监控 + 自启 + 更新检查
└── slint/                        # .slint 界面定义
```

依赖方向严格自上而下：`ui → sync → {snapshot, storage, data, fs} → core`，UI 永不感知存储细节。

### 3.2 异步与并发模型

| 项 | .NET 现实现 | Rust 方案 |
|---|---|---|
| 异步运行时 | `async/await` + `Task` | `tokio`（单线程 runtime + 阻塞 I/O 用 `spawn_blocking`，或 `#[tokio::main]` 多线程） |
| 文件 I/O | 内置异步 | `tokio::fs` + 大文件哈希/复制用 `spawn_blocking` |
| 数据库 | `Microsoft.Data.Sqlite` 单写者全局串行 | `rusqlite` + `Mutex<Connection>`（WAL 模式，单写者串行，与现语义一致） |
| 错误处理 | 异常体系 | `thiserror`（业务错误枚举）+ `anyhow`（UI/边界） |
| 日志 | Serilog 滚动文件 | `tracing` + `tracing-subscriber` + `tracing-appender`（滚动） |
| 序列化 | System.Text.Json | `serde` + `serde_json` |

### 3.3 关键 crate 依赖选型

| 用途 | crate |
|---|---|
| GUI | `slint`（1.x，`renderer-winit-skia` 或 software 兜底） |
| 托盘 | `tray-icon` + `muda`（菜单） |
| Win32 | `windows` crate（junction/进程/注册表/Mutex） |
| 哈希 | `sha2` |
| 目录监听 | `notify` |
| 数据库 | `rusqlite`（bundled sqlite，免系统依赖） |
| UUID | `uuid`（v4） |
| 时间 | `time` 或 `chrono`（统一 UTC `RFC3339` 文本） |
| 命令行/自启 | `windows` registry API 或 `winreg` |
| HTTP（更新检查） | `ureq`（轻量同步 TLS）或 `reqwest`（blocking） |
| 日志 | `tracing` + `tracing-appender` |

---

## 4. 仓库协议 v2（全新版本）

### 4.1 与 v1 的差异

- 仓库根 `repo.json` 中 `schemaVersion = 20`（新协议版号；v1 为 1）。
- 序列化格式由 serde 生成，不再追求与 .NET `RepoJson` 逐字节一致；`manifestHash` 定义为
  **本仓库协议下的确定性字节序列**的 SHA256 —— 同设备/同内容必须稳定，跨设备一致。
  - 确定性要求：字段顺序固定（struct 声明顺序）、`serde_json::to_vec`（紧凑或 2 空格缩进）、UTF-8 无 BOM、时间统一 UTC `RFC3339` 字符串、浮点避免使用、排序规则显式。
  - Manifest 文件条目按 `path` 的 Ordinal 排序后哈希。
- 仍保持内容寻址与 append-only 语义。

### 4.2 目录树

```
GameSaveVault/
├── repo.json                                   # { schemaVersion, repositoryId, createdAtUtc, application }
├── devices/<device-uuid>.json                   # 设备注册（非敏感）
├── games/<game-uuid>/
│   ├── game.json                                # 共享游戏元数据（create-if-absent）
│   ├── settings.json                            # 共享设置（进程名等，可覆盖更新）
│   ├── manifests/<manifest-sha256>.json         # 版本文件清单（内容寻址）
│   ├── commits/<device8>/<commit-uuid>.json     # 提交记录
│   └── sessions/<device8>/<session-uuid>.json   # 游戏运行会话（跨设备累加时长）
├── players/<player-id>.json                     # 玩家作用域登记（多档案隔离）
└── objects/sha256/<hash前2位>/<完整hash>         # 存档文件内容
```

> 注：players / 多档案命名空间映射保留（对应现 `多用户方案.md §5.1` 语义），字段以 v2 结构重新定义。

### 4.3 核心模型（gss-core）

- `RepoInfo { schema_version, repository_id, created_at_utc, application }`
- `DeviceRegistration { schema_version, device_id, device_name, created_at_utc }`
- `SharedGameInfo { schema_version, game_id, name, created_at_utc, description }`
- `SharedGameSettings { schema_version, game_id, process_names, ... }`
- `Manifest { schema_version, game_id, files: Vec<ManifestFileEntry> }`
- `ManifestFileEntry { path, sha256, size, last_write_utc }`
- `CommitInfo { schema_version, commit_id, game_id, device_id, parent_ids, manifest_hash, created_at_utc, message }`
- `PlaySession { session_id, game_id, device_id, started_at_utc, ended_at_utc, duration_seconds, ... }`

确定性序列化统一走 `gss_core::json` 模块：`to_canonical_vec` / `manifest_hash`；所有写仓库入口必须经此。

### 4.4 写入语义

- `RepositoryStore` trait：`exists / get_size / open_read / put_immutable / list / open_write_temp` 等。
- `put_immutable`：临时文件 → SHA256 校验 → 原子改名；已存在则校验内容一致后复用（create-if-absent）。
- 列举时忽略网盘冲突副本（`xxx (1)` 等非规范命名）。

---

## 5. 核心引擎设计（gss-sync 门面）

与现有 `GameSaveSyncAppService` 对应，对外暴露 `AppService`，方法覆盖：

### 5.1 游戏管理
`create_new_game` / `bind_existing_game` / `list_games_with_save_path` / `update_game` / `remove_game` / `set_game_hidden`

### 5.2 备份与版本
- `backup_now(game_id, message)`：不构建快照外的改动，流程 = 稳定快照 → 写缺失 Object → 写 Manifest → 复核 Object → 发布 Commit → 更新 AppliedVersions → 缓存 Commit。
- `list_versions` / `get_manifest`

### 5.3 同步决策（SyncEngine）
| 条件 | 决策 |
|---|---|
| 单一 Head 且是本地基线后代，本地 Clean/空，游戏未运行 | `AutoApplyCandidate` |
| 多 Head（依赖齐备） | `ConflictDetected` |
| 远端与本地基线并行提交 | `ConflictDetected` |
| 本地 Dirty | 先备份本地，再进冲突 |
| 本地无基线 | 需用户确认 |
| Object/Manifest 未到齐 | `WaitingForFiles` |
| 游戏运行中 | 禁止覆盖，延迟 |

`CommitGraph`：Head = 依赖齐备且未被任何已知 Commit 引用为父；`is_descendant_of` 判断祖先关系；父缺失进 `PendingNodes`。

### 5.4 冲突处理（ConflictResolver）
三选项：保留本机（多父收敛）/ 使用云端（先备份再应用再收敛）/ 分别导出到 `%LOCALAPPDATA%\GameSaveSync\conflict-export\`。

### 5.5 恢复（RestoreManager）
```
完整性校验 → 恢复前备份 Commit → staging 构建到临时目录 →
Journal 落盘（备份现有→逐文件替换/删除多余→每步写 journal）→ 应用 staging →
重新扫描逐文件哈希验证 → 发布恢复 Commit（父=备份+目标）→ 更新 Applied
失败 → 自动回滚（备份目录恢复现场）；启动扫描 InProgress 一律保守回滚
```

### 5.6 同机多档案与挂载
- `profiles.json` 机器级（`currentProfileId`、档案列表、仓库路径）。
- 每档案独立 `profiles/<profileId>/state.db` 与 `profiles/<profileId>/saves/`。
- 游戏存档目录用 junction 指向档案物理根；切换 = 卸载旧 junction → 换 DB → 重挂新 junction。
- `MountManager`：归属标记（`OwnerToken`）、首次接管需显式确认、跨卷用复制+校验。
- `ProfileSwitcher`：游戏运行中或有未完成 swap journal 时拒绝切换；启动自检重映射 junction。

### 5.7 游戏时长
`PlaySessionRecorder`：进程状态转换开/结会话、心跳；短会话（<60s）统计过滤；会话发布到 `sessions/` 跨设备按 `SessionId` 去重累加。

---

## 6. 本地数据层（gss-data）

- `rusqlite`（bundled），WAL 模式；`Mutex<Connection>` 单写者串行（对应现 `SemaphoreSlim(1,1)`）。
- Schema 沿用现有 14 表语义（v3 到 v4 迁移可对齐字段）：
  `Meta / Devices / Games / GamePaths / Commits / AppliedVersions / Conflicts / SyncTasks / RestoreJournals / Snapshots / FileCache / PlaySessions / Mounts (+ 关联)`。
- `profiles.json` 读写：原子改名；启动迁移逻辑保留（可简化，新版本从零初始化，但保留多档案结构）。
- **FileCache 本次可直接接入**：按 `(Size, LastWriteUtc)` 命中则跳过哈希与稳定性等待，解决现版技术债与扫描慢问题（可选在 P2/P4 接入）。

---

## 7. Windows 专属实现（gss-fs / gss-ui）

| 能力 | Rust 实现 |
|---|---|
| 目录 junction 创建/查询/删除 | `windows` crate `CreateFileW` + `DeviceIoControl`（平移现 `JunctionLink.cs` 逻辑） |
| 单实例 Mutex | `CreateMutexW`（名称 = SHA256(仓库路径)前16 + 档案ID） |
| 托盘图标 + 菜单 | `tray-icon`（左键唤主窗、右键菜单：显示/立即同步/退出） |
| 开机自启 | 注册表 `HKCU\...\Run` 写入/删除 |
| 进程监控 | 每 5s 轮询进程列表（按可执行路径区分同名进程），退出后延迟 15s 自动备份 |
| 主题 | Slint 浅色/深色 palette + 读取系统主题（`RegGetValue` AppsUseLightTheme） |
| 更新检查 | 启动静默请求 GitHub Releases API（`ureq`），有新版弹托盘气泡 |
| 窗口/对话框 | Slint 主窗 + 档案选择轮播 + 添加游戏/编辑/清单等对话框 |

---

## 8. UI 设计（gss-ui + slint/）

### 8.1 窗口与页面
- **档案选择轮播窗口**（启动）：横向轮播档案方块、最近使用居中、齿轮改名/头像、3s 自动进入倒计时（浮层展开暂停）。
- **主窗口**四页签：
  1. 游戏库（列表 + 详情双栏；启动/停止游戏、运行状态、时长统计）
  2. 版本历史（立即备份、版本列表、文件清单、恢复）
  3. 同步状态（扫描远端、应用、冲突三选项处理）
  4. 设置（仓库绑定/迁移、档案管理、主题、开机自启、设备 ID 重置、仓库统计）
- 对话框：添加游戏 / 编辑游戏 / 挑选项 / Manifest 文件清单。

### 8.2 Slint 注意事项
- 数据绑定：Rust 侧用 `VecModel` + 属性观察；ViewModel 逻辑放 Rust（对应现 MVVM，不把业务写进 .slint）。
- 主题：两套 palette 通过全局属性切换；深浅跟随系统变化事件。
- 大列表（版本、文件清单）：`ListView` 虚拟化。
- 图标：复用 `GameSaveSync.ico`，Slint 资源/内嵌。

---

## 9. 测试策略

将现有 134 个用例的**语义**迁移到 Rust，作为重写的安全网：

### 9.1 单元测试（每 crate 内 `#[cfg(test)]` / tests/）
- 确定性序列化与 manifestHash 稳定性
- 路径规范化与越界防护
- CommitGraph（Head、后代判定、父缺失）
- RepositoryStore：create-if-absent 幂等 / 冲突副本过滤 / 越界 key / schema 校验
- 档案清单/隔离、会话统计与去重、进程名规范化

### 9.2 集成测试（tests/）
- 双临时目录模拟 A/B 设备共享同一仓库：
  T01 首同步、T02 增量去重、T03 删除+恢复、T04 依赖缺失、T05 对象损坏、
  T06 并行冲突、T07 本地脏不覆盖、T10 恢复两 Commit、T11 半成品 Commit、
  T17 复用 gameId 绑定、T21 仓库迁移、进程名跨设备、档案切换往返、junction 挂载、时长跨设备。
- Windows 专属用例（junction/mount/Mutex）单独标 `#[cfg(windows)]`。

### 9.3 性能验收
- 常驻工作集目标 ≤ 60 MB（期望 25–45 MB）
- 安装包 ≤ 30 MB
- 启动到窗口 < 1.5 s

---

## 10. 分阶段实施计划

| 阶段 | 交付 | 验收 |
|---|---|---|
| **P0 骨架** | `rust/` workspace 7 crate；空 Slint 窗口可 `cargo run` | 窗口可启动、`cargo test` 空通过 |
| **P1 协议 + 存储** | gss-core 模型/确定性 JSON/路径规范化；gss-storage 文件夹适配器 + put_immutable | 单测：去重、create-if-absent、越界、冲突副本 |
| **P2 快照 + DAG** | gss-fs 扫描/SHA256/Watcher/junction；gss-snapshot；CommitGraph | 单测：DAG、稳定快照、增量对象 |
| **P3 本地数据** | gss-data schema + 仓储 + profiles.json；FileCache 接入 | 单测：档案隔离、会话、FileCache 命中 |
| **P4 同步 + 恢复** | CommitManager/SyncEngine/ConflictResolver/RestoreManager/ProfileSwitcher/MountManager/AppService | 集成测试：A/B 设备全套场景 |
| **P5 UI** | Slint 全部页面 + 托盘 + 进程监控 + 自启 + 主题 + 更新检查 | 手动跑通：新建游戏→备份→恢复→同步→多档案切换 |
| **P6 收敛** | 端到端、性能实测、安装包（Inno Setup 或自压缩）、文档更新、删除旧 .NET 项目 | 目标指标达成、旧项目移除 |

> P1–P4 是纯 Rust 可测核心，AI 加速主要在这一段；Slint UI 在 P5 接入。

---

## 11. 风险与应对

| 风险 | 说明 | 应对 |
|---|---|---|
| 功能语义回归 | 重写易漏掉边界（如冲突三选项、回滚 journal、跨卷接管） | 先迁移测试语义，逐 crate 验证；标准用例全绿再进 UI |
| 协议确定性错误 | Manifest 字节不稳定导致同内容哈希不同 | 单独固定确定性序列化测试；排序/字段顺序/时间格式统一集中实现 |
| Slint 能力限制 | 复杂控件（轮播、虚拟列表、自定义主题）需摸索 | P5 前先做小原型验证关键交互（轮播、ListView、对话框） |
| Win32 细节 | junction 缓冲区布局易错（现 JS 已有踩坑注释） | 直接平移现校验逻辑，并用挂载/切换集成用例覆盖 |
| 构建环境 | 当前为 `windows-gnu` 工具链 | 确定 MSVC 或 GNU 目标并固定；Slint/rusqlite 依赖编译验证尽早做（P0） |
| 并行期维护 | .NET 与 Rust 并行，仓库可能分叉 | 明确冻结旧 .NET 功能（只修紧急 bug），Rust 为唯一演进线 |

---

## 12. 目录与迁移

- 新代码全部在 `rust/`；旧 `src/`、`tests/` 在各阶段验证通过前保留。
- P6 完成并验收后删除旧 .NET 项目与 `GameSaveSync.sln`，更新根 `README.md`、`docs/WIKI.md`、`docs/ROADMAP.md`、`installer/`。
- 新版本号建议 **3.0.0**（协议不兼容旧仓库，属大版本）。

---

## 13. 待确认项（评审时定）

1. Rust 工具链最终选 **MSVC** 还是沿用当前 **GNU**（影响部分 crate 构建，建议实测后定）。
2. Slint 渲染后端（Skia / software / winit）与最终包体大小实测。
3. 是否在本次一并保留多档案/挂载的复杂逻辑，还是先单档案跑通再补多档案（建议：保留，但按现测试语义逐步补）。
4. 仓库 stats / 迁移 / 更新检查是否都纳入 P5 或稍后补。
