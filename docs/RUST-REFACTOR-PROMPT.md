# 任务：将 GameSaveSync 完整重写为 Rust + Slint（项目名：Everkeep）

你将在仓库 `d:\workspaces\trae\GameSaveSync` 中，把现有的 .NET 10 + WPF 桌面应用 **完整重写为 Rust + Slint**，新项目定名 **Everkeep**（通用本地备份工具）。这是一次架构级重构，目标是大幅降低常驻后台的内存占用与分发体积。

## 一、必读材料（先读再动手）

1. `docs/RUST-REFACTOR-PLAN.md` —— 重构方案（**主导文档**，架构/协议/分阶段/验收都在里面）
2. `docs/WIKI.md` —— 现有 .NET 实现的知识库（架构、协议、算法、同步决策、冲突处理、恢复机制、测试映射）
3. `docs/游戏存档同步.md` —— 原始技术方案（需求与设计）
4. `docs/多用户方案.md` —— 同机多档案隔离与 junction 挂载方案
5. `docs/ROADMAP.md` —— 现有能力清单与已知技术债
6. `tests/` 下的 134 个用例（111 单元 + 23 集成） —— 重写时要迁移其**语义**作为安全网

`src/` 下的 .NET 代码是**只读参考实现**，逐文件对照迁移，**不要修改或删除**。

## 二、已确认的决策（不要重新讨论）

| 决策项 | 选择 |
|---|---|
| 项目名称 | **Everkeep**（仓库协议目录 `EverkeepVault`，crate 前缀 `ek-`） |
| 范围 | 完整重写全栈（业务层 + UI + 托盘全部 Rust） |
| 仓库协议兼容 | **接受新协议版本**，不强制兼容旧 v1 仓库 |
| 目标平台 | **仅 Windows 10/11 x64**（junction / 托盘 / Mutex 直接用 Win32） |
| 与旧项目共存 | **并行重建**：新代码全部放 `rust/`，旧 `src/`/`tests/` 保留，P6 验收通过后再删 |
| 协议形态 | **全新协议版**：serde 友好格式，仓库根 `schemaVersion` 标记新版本 |

## 三、环境事实

- 工具链：`rustc 1.100.1`，默认 `stable-x86_64-pc-windows-gnu`（MinGW 链接器在 `D:\rustlang\mingw64\bin`）
- cargo：`D:\rustlang\cargo\bin\cargo.exe`
- 本机代理：可用 `127.0.0.1:31313`（拉 crate 慢/不通时用）
- 运行现有应用时可能遇到 `D:\BaiduSyncdisk\GameSaveVault` 的「云文件提供程序未运行」错误——这是百度网盘客户端未启动导致的环境问题，与代码无关，重构时不要试图修它

## 四、硬性安全原则（重写不得弱化）

1. 绝不静默覆盖用户存档：任何覆盖前，当前状态必须先进版本历史或备份目录
2. 先校验后应用：应用前对全部 Object 做大小 + SHA256 校验，缺失/损坏则拒绝
3. 路径安全：相对路径规范化，拒绝绝对路径、盘符、`..` 穿越；存储层二次校验
4. 不跟随 ReparsePoint：扫描跳过符号链接/junction
5. 写入原子性：临时文件 → 校验 → 原子改名
6. 本机数据不入云：设备 ID、本机路径、已应用基线、恢复 Journal 只存本地 SQLite
7. 仓库 append-only，无共享可变指针；Head 由扫描全部 Commit 计算
8. 单实例 Mutex（按仓库路径 + 档案区分）

## 五、目标结构

```
rust/
├── Cargo.toml            # workspace
├── crates/
│   ├── ek-core/          # 模型 / 确定性 JSON / CommitGraph / 路径规范化
│   ├── ek-storage/       # RepositoryStore trait + 文件夹适配器 + 元数据读写
│   ├── ek-fs/            # 扫描 / SHA256 / Watcher / junction(Win32)
│   ├── ek-snapshot/      # ObjectStore + SnapshotBuilder
│   ├── ek-data/          # rusqlite schema + 仓储 + profiles.json
│   ├── ek-sync/          # 核心引擎 + AppService 门面
│   └── ek-ui/            # Slint UI + 托盘 + 进程监控 + 自启 + 更新检查
└── slint/                # .slint 界面
```

依赖方向：`ui → sync → {snapshot, storage, data, fs} → core`。UI 永不感知存储细节。
选型见方案 §3.3（slint / tokio / rusqlite / serde / sha2 / notify / tray-icon / windows / tracing）。

## 六、分阶段实施（每阶段结束都要 `cargo build` + `cargo test` 通过）

- **P0 骨架**：建 `rust/` workspace 7 crate，空 Slint 窗口可 `cargo run`。**顺便验证 Slint + rusqlite 在 GNU 工具链下能否编译**（有风险，尽早暴露）
- **P1 协议 + 存储**：ek-core 模型/确定性 JSON/路径规范化；ek-storage 文件夹适配器 + `put_immutable`
- **P2 快照 + DAG**：ek-fs 扫描/SHA256/Watcher/junction；ek-snapshot；CommitGraph
- **P3 本地数据**：ek-data schema + 仓储 + profiles.json；接入 FileCache（按 Size+mtime 跳过哈希）
- **P4 同步 + 恢复**：CommitManager / SyncEngine / ConflictResolver / RestoreManager / ProfileSwitcher / MountManager / AppService；迁移集成测试（A/B 双目录模拟）
- **P5 UI**：Slint 全部页面（档案选择轮播 / 游戏库 / 版本历史 / 同步状态 / 设置 + 对话框）+ 托盘 + 进程监控 + 自启 + 主题 + 更新检查
- **P6 收敛**：端到端、性能实测、安装包、文档更新、删除旧 .NET

## 七、本次先做到哪

**先做 P0 + P1**，然后停下来汇报，方向确认后再继续 P2。
- P0 完：`cd rust && cargo run` 能起一个 Slint 窗口
- P1 完：单测覆盖 去重 / create-if-absent / 路径越界 / 冲突副本过滤 / 确定性 manifestHash

## 八、完成后的性能验收目标

- 常驻工作集 ≤ 60 MB（期望 25–45 MB）
- 安装包 ≤ 30 MB
- 启动到窗口 < 1.5 s

## 九、要求

- 每个阶段结束：报告做了什么、`cargo test` 结果、下一步计划
- 遇到方案里没覆盖的设计取舍，先问我，不要自行拍板
- 代码注释用中文，遵循现有项目的注释风格与版权头（`// Everkeep | By Jiale | Copyright (c) 2026 Jiale`）
- 不要修改 `src/`、`tests/` 下的旧 .NET 代码
