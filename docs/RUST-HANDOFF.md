# Everkeep（Rust + Slint）重构 — 进度总结与交接提示词

> 生成日期：2026-12-31
> 用途：换电脑继续开发时的完整上下文交接（进度、约束、踩坑记录、剩余任务、可直接复制的新提示词）。

---

## 1. 项目速览

- **仓库**：`d:\workspaces\trae\GameSaveSync`（Windows，PowerShell 5）
- **目标**：用 Rust + Slint 全栈重写 Everkeep（原 .NET / WPF 桌面版，位于旧 `src/`、`tests/`），保持协议与安全语义一致。
- **新代码位置**：`rust/`（workspace，版本 `3.0.0`，edition 2024，license MIT）
- **crates 结构**（依赖方向 `ui → sync → {snapshot, storage, data, fs} → core`）：
  - `ek-core` — 模型、协议、本地存储结构、时间/JSON 工具
  - `ek-storage` — 仓库文件存储（FolderRepositoryStore / RepoFileService）
  - `ek-fs` — 文件系统/路径安全工具
  - `ek-snapshot` — 快照/清单/哈希
  - `ek-data` — SQLite 数据库、仓储、档案存储（`ProfileStore`）
  - `ek-sync` — `AppService`、同步引擎、恢复、冲突解决、档案切换/挂载、会话记录、单实例
  - `ek-ui` — Slint 界面 + 视图模型 + 托盘/进程监控/对话框/主题/更新检查/开机自启/气泡
- **Slint 源码**：`rust/slint/`（`app.slint`、`main_window.slint`、`profile_selector.slint`、`theme.slint`）
- **UI 入口**：`rust/crates/ek-ui/src/main.rs`（可执行文件名 `everkeep`）
- **原始任务说明**：`docs/RUST-REFACTOR-PROMPT.md`（P0–P6 的完整需求与验收标准）

---

## 2. 开发环境（换电脑必读）

- **OS**：Windows；Shell：PowerShell 5（不支持 `&&`，用 `;` 或 `if ($LASTEXITCODE -eq 0) { ... }`）
- **Rust 工具链**：`stable-x86_64-pc-windows-gnu`（本机为 rustc 1.100.1；任意较新稳定版即可）
- **本机环境变量设置**（每次 Shell 调用都要带，新电脑按实际路径修改）：
  ```powershell
  $env:CARGO_HOME='D:\rustlang\cargo'
  $env:Path="D:\rustlang\cargo\bin;D:\rustlang\mingw64\bin;$env:Path"
  cd 'd:\workspaces\trae\GameSaveSync\rust'
  ```
- **网络**：crates.io 直连可用
- **关键依赖**：`slint 1.19.1`（features: std, backend-winit, renderer-femtovg, renderer-software, compat-1-18）、`windows 0.62.2`、`rusqlite 0.32.1 (bundled)`、`tray-icon 0.29.0`、`muda 0.22.3`、`ureq 3.6.1 (native-tls)`、`time 0.3.55`、`thiserror 2.0.27`
- **构建特性**：
  - debug 版 exe 约 300MB、冷启动约 35s（Slint 编译器 + 调试信息），**不要误判卡死**；性能数值以 release 为准
  - release profile 已配置 `opt-level="s"`、`lto="thin"`、`codegen-units=1`、`strip=true`、`panic="abort"`
- **⚠️ 换电脑注意**：`git status` 显示 `rust/` 与 `docs/RUST-REFACTOR-PROMPT.md` 均为 **未跟踪（untracked）**，且按约束**未主动 git commit**。换电脑前请二选一：
  1. 手动 `git add rust docs/RUST-REFACTOR-PROMPT.md docs/RUST-HANDOFF.md && git commit`（或由用户确认后提交）；
  2. 直接整体拷贝工作区（`rust/target` 可排除，体积大且可重建）。
- **测试日志约定**：本机多次出现 Shell 输出被清空的情况，建议命令输出重定向到 `rust/target/*.log` 再用 Read/Shell 读取，例如：
  ```powershell
  cargo test --workspace 2>&1 | Out-File -Encoding utf8 'target\ek_ws_test.log'
  ```

---

## 3. 硬约束（不得违反）

1. 旧 `src/`、`tests/` **只读严禁修改**；新代码只放 `rust/`；**不要主动 git commit**。
2. 不额外创建 Markdown 文档（本次因用户明确要求除外）；代码注释用中文。
3. 每个源码文件顶部必须有：`// Everkeep | By Jiale | Copyright (c) 2026 Jiale`
4. 错误处理用 `thiserror`；公共 API 返回 `Result`。
5. 测试/临时目录**不得污染真实 `%LOCALAPPDATA%`**：用环境变量 `EVERKEEP_LOCAL_APPDATA` 重定向（见 `ek-ui/src/app_paths.rs`）。
6. 安全原则不可弱化：
   - 覆盖前必先进版本历史/备份；
   - 先校验大小 + SHA256 后应用；
   - 拒绝绝对路径 / `..`；
   - 不跟随 ReparsePoint；
   - 临时文件 → 校验 → 原子改名；
   - 本机数据不入云；
   - 仓库 append-only，Head 由扫描全部 Commit 计算；
   - 单实例 Mutex（按仓库路径 + 档案区分）。
7. **必须停下来问用户**：
   - 影响协议/安全语义的未覆盖设计取舍；
   - 删除旧 .NET 项目 / `Everkeep.sln` / 更新根 `README.md` 之前；
   - 新增本机没有的构建/打包工具（Inno Setup、签名工具等）之前；
   - 任何会让现有测试/已迁移测试语义失败的变更。
8. 每阶段结束必须运行并 0 warning：
   - `cargo build --workspace --all-targets`
   - `cargo test --workspace`

---

## 4. 当前进展（截至 2026-12-31）

### 4.1 阶段状态

| 阶段 | 状态 | 说明 |
|---|---|---|
| P0 骨架 | ✅ 完成 | workspace、7 个 crate、Slint 基础 |
| P1 核心模型/协议 | ✅ 完成 | ek-core |
| P2 存储/快照/文件系统 | ✅ 完成 | ek-storage、ek-snapshot、ek-fs |
| P3 数据层 | ✅ 完成 | ek-data（SQLite、仓储、档案、会话） |
| P4 同步服务层 | ✅ 完成 | ek-sync（AppService、同步/恢复/冲突/档案切换/单实例） |
| P5 UI 层 | ✅ 代码完成并通过编译与测试；⏳ 窗口实际启动/手动验证未做 | 见下 |
| P6 交付 | ⏳ 未开始 | release 实测、打包、文档、最终总结 |

### 4.2 最新验证结果（P5 编译收口）

- `cargo build --workspace --all-targets`：**通过，0 error / 0 warning**
- `cargo test --workspace`：**147 passed / 0 failed**（22 个 test result 行全 ok）
  - ek-core：38
  - ek-data：11 + 6 + 7 = 24
  - ek-fs：12
  - ek-snapshot：0 + 10 = 10
  - ek-storage：16
  - ek-sync：0 + 6 + 7 + 6 + 5 + 3 + 6 = 33
  - ek-ui（bin everkeep）：14
- `cargo build --release --workspace`：**被用户中断，未完成**（`target/release` 下暂无 exe），需在新环境重跑并记录耗时/大小。

### 4.3 P5 已完成的文件（`rust/crates/ek-ui/`）

- `src/main.rs` — **已整体重写**：启动编排对照 .NET `App.xaml.cs`
  - `ProfileStore::new(everkeep_root())` → `load(None)` → 读主题
  - `run_profile_selector` → `Chosen(pid)` → `set_current(pid)`；`Exit` → 退出
  - 打开档案数据库 → `get_current_context()` → `SingleInstanceGuard::try_acquire(repo_path, pid)` → `AppService::new(...)` → `initialize(repo_path)` → `recover_pending_restores()` / `recover_pending_tasks()` → `initialize_profile_mounts()`（`needs_take_over` 非空时弹确认框 → `take_over_profile_mounts`）
  - `attach_play_session_recorder()` → `recorder.start()` → `set_session_finished`（回调线程内新建只含 db/context 的 AppService 调 `sync_play_sessions(game_id, true)`）
  - `GameProcessMonitor::new()` + `set_callbacks`（on_backup / on_session_tick / on_state_changed）+ `update_games` + `start()`
  - `MainWindow::new()` → 应用主题（`set_dark` + `Theme` global `set_dark`）→ 构造 `SharedApp = Arc<Mutex<AppInner>>` → `main_vm::bind(&window, shared)`
  - `TrayController::create`（左键唤主窗 / ShowMain / SyncNow / Exit，均经 `invoke_from_event_loop` 回 UI 线程）
  - `window.window().on_close_requested(...) → CloseRequestResponse::HideWindow`（关闭隐藏到托盘）；`on_window_hidden` 兜底
  - 后台线程 `update::check_for_update(&db, false)`，有新版 `show_balloon("发现新版本", ...)`，失败静默
  - `window.run()` → 退出收尾：`monitor.stop()`、`recorder.stop()`、释放 tray、drop guard；外层 loop 支持 `UiOutcome::SwitchProfile(pid)` 重建服务与窗口
- `src/view_models/main_vm.rs` — **已新建并修复到 0 warning**：
  - `UiOutcome { Exit, SwitchProfile(String) }`
  - `UiState { selected_game_id, show_hidden, version_game_id, sync_game_id, sync_report: Option<GameSyncReport>, status_message, outcome, migration_target, switch_target }`
  - `AppInner { service: AppService, monitor: GameProcessMonitor, recorder: Arc<PlaySessionRecorder>, guard: Option<SingleInstanceGuard>, ui: slint::Weak<MainWindow>, state: UiState }`
  - `SharedApp = Arc<Mutex<AppInner>>`
  - `bind(ui, shared)` 绑定全部 MainWindow 回调（游戏库 / 版本历史 / 同步 / 设置 / 档案 / 添加游戏对话框 / pick 确认对话框 / manifest 清单对话框 / 窗口隐藏与退出）
  - `apply_ui(ui, app)` 统一写回属性；`apply_sync_ui` 同步页局部刷新；`complete_switch` 档案切换
  - 确认类操作统一走 pick 对话框：prompt 前缀 `"删除游戏"` / `"迁移仓库"` / `"重新生成设备"` / `"切换档案"`，`index==1` 为确认
- `src/view_models/profile_selector_vm.rs` — 已修复（`recent` 借用、`on_gear_clicked` 借用冲突、补 `ComponentHandle` 导入）
- `src/format.rs` — 修复 `TIME_ZONE_ID_DAYLIGHT`（windows 0.62 未导出该常量，改用 `u32 == 2`）
- `src/app_paths.rs` — 已存在（`EVERKEEP_LOCAL_APPDATA` 优先 → `LOCALAPPDATA` → `temp_dir`）
- `src/services/balloon.rs` — **新增** `show_message_box(title, message)`、`confirm_message_box(title, message) -> bool`（Win32 `MessageBoxW`）
- `src/services/theme.rs`、`update.rs`、`process_monitor.rs`、`tray.rs` — 清理 dead_code（加 `#[allow(dead_code)]` / `#[cfg(test)]` / 删除未用常量）
- 其余 services 文件此前已存在：`dialogs.rs`、`icons.rs`、`autostart.rs`、`win_process.rs`、`mod.rs`

### 4.4 P5 本次会话对其它 crate 的改动（已通过全量测试）

- `rust/crates/ek-data/src/profiles.rs`：`ProfileStore` 增加 `#[derive(Clone)]`，内部 `state: Arc<Mutex<ProfileStoreState>>`（Clone 共享同一份内存状态，供 `main.rs` / `AppService` 共用）
- `rust/crates/ek-sync/src/single_instance.rs`：`SingleInstanceGuard.handle` 从 `Option<Arc<windows::Win32::Foundation::HANDLE>>` 改为 `Option<isize>`（裸句柄），避免 `windows::HANDLE`（`*mut c_void`）不满足 `Send/Sync` 导致 `AppInner` 无法放进 `Arc<Mutex<...>>` 跨线程；Drop 时 `CloseHandle(HANDLE(raw as *mut c_void))`

### 4.5 踩坑记录（Slint 1.19.1 / windows 0.62.2 / Rust）

**Slint 1.19.1**
- fluent `Button` 无 `accent-color`，用 `primary: true;`
- 模型不支持 `.map()`；`ComboBox` 的 model 传 `[string]` 标签数组；`selected` 回调参数是选中项 `string`；`selected-*-index` 只读，由 Rust 侧 `set_selected_*_index` 回写
- `HorizontalLayout` 不能设 background；`Rectangle`/`TouchArea` 无 `vertical-alignment`；`Text` 无 `padding`；`border-radius` 需常量
- `CheckBox toggled` 无参数
- `Image` 属性类型是 `slint::Image`（`Image::load_from_path(Path)`、无头像 `Image::default()`）
- Rust 侧：`ComponentHandle::{as_weak, upgrade, hide, show, run, global}`、`Weak::upgrade_in_event_loop`、`VecModel::from(vec)` → `ModelRc::new(...)`、`slint::Timer::{start(TimerMode, Duration, FnMut+'static), single_shot}`、`slint::invoke_from_event_loop` / `slint::quit_event_loop`
- `MainWindow` 没有 `on_close_requested` 回调方法（那是 `Window` 的），必须 `window.window().on_close_requested(|| CloseRequestResponse::HideWindow)`（`use slint::{CloseRequestResponse, ComponentHandle}`）
- 宏卫生坑：`macro_rules! app_lock { () => { shared.lock().unwrap() } }` 中的 `shared` 绑定到宏定义处而非闭包内 shadow 的 `shared`，导致 `Arc` 被 move；改为 `app_lock!(shared)` 传参
- 生成代码位置：`rust/target/debug/build/ek-ui/<hash>/out/app.rs`（校对生成方法名/回调签名）

**windows 0.62.2**
- `TIME_ZONE_ID_DAYLIGHT` 未导出，直接用数值 `2` 判断 `GetTimeZoneInformation` 返回值
- `HANDLE` 不实现 `Send/Sync`，跨线程共享需转 `isize`/裸指针（见 4.4）
- `MessageBoxW` 签名：`(Option<HWND>, PCWSTR, PCWSTR, MESSAGEBOX_STYLE)`，返回 `MESSAGEBOX_RESULT`，与 `IDYES` 比较

**其他**
- `cargo check` 输出含 ANSI 颜色码，用 `[regex]::Replace($c, '\x1b\[[0-9;]*m', '')` 清理后过滤
- 本会话多次出现 Shell 输出被环境清空，务必写文件再读

### 4.6 尚未验证 / 风险点（P5 收尾重点）

1. **exe 窗口实际启动未验证**（debug/release 均未跑起来看过界面）。
2. UI 回调逻辑未走真实点击验证，仅通过编译 + 底层 `AppService` 测试覆盖；可能存在运行时小问题（如 pick 对话框索引、下拉框文本匹配、主题切换后的 `Theme` global 刷新、托盘事件线程切换）。
3. `main.rs` 中 `window.on_window_hidden` 与 `on_close_requested` 同时存在，注意行为一致性。
4. `main.rs` 后台更新检查线程与 `tray` 生命周期、`AppInner.ui` 弱引用在重建窗口（切换档案）时需重新绑定——`bind()` 内部会 `guard.ui = weak.clone()`，确认重建路径下调用顺序正确。
5. `SingleInstanceGuard` 的 `name` 字段与 `Debug` 输出、`mutex_name` 格式（`Everkeep-{sha256(repo小写)前16}-{profile_id}`）与旧 .NET 一致性已在 P4 测试覆盖。
6. `sync_play_sessions` 在会话结束回调中新建临时 `AppService`（`profile_store: None`、`NoopProcessChecker`）——确认 `sync_play_sessions` 只依赖 db 与 repo 文件路径（已编译通过，逻辑上仅用 `self.db` / `require_repo_files` / `device()`，但 `repo_files` 为 None 时直接 return，**可能存在 bug：新建的临时 AppService 没有绑定仓库，`self.repo_files` 是 None，会直接返回而不发布会话！**）。⚠️ 这是交接时必须优先检查/修复的点：
   - 查看 `AppService::sync_play_sessions` 开头 `if self.repo_files.is_none() { return; }`
   - 正确做法：会话结束回调应通过共享的 `SharedApp` 调用 `app.service.sync_play_sessions(game_id, true)`（但该回调要求 `Send + Sync + 'static`，`SharedApp` 是 `Arc<Mutex<AppInner>>` 且 `AppInner` 现在已满足 `Send`——若 `AppInner` 确实 `Send`，可直接捕获 `shared.clone()`）。当时因为 `AppInner` 含 `slint::Weak<MainWindow>` 不满足 `Send`（未验证）才绕开；实际上 Slint 的 `Weak` 通常不是 `Send`。需在 `AppInner` 上确认或改为在回调里通过 `invoke_from_event_loop` 切回 UI 线程调用共享 service。

---

## 5. 剩余任务（按顺序）

### P5 收尾：手动验证（必须完成后再进 P6）

1. 用隔离目录启动 debug exe（避免污染真实 `%LOCALAPPDATA%`）：
   ```powershell
   $env:EVERKEEP_LOCAL_APPDATA = "d:\workspaces\trae\GameSaveSync\rust\target\_p5_verify"
   & 'd:\workspaces\trae\GameSaveSync\rust\target\debug\everkeep.exe'
   ```
   首次启动会进入档案选择窗口（空档案清单时会显示“新建档案”方块）→ 新建档案 → 进入主窗口。debug 版冷启动约 35s，耐心等待。
2. 走通：新建游戏 → 备份 → 恢复 → 同步 → 多档案切换（用临时仓库目录）。
3. 若 UI 自动化受限，至少保证：
   - 窗口能正常启动、不 panic、不崩溃；
   - 底层 `AppService` 调用链全绿（现有 ek-sync 集成测试已覆盖大部分；可补充 ek-ui 侧 `#[cfg(test)]` 或 `tests/` 集成测试）；
4. 修复 4.6 第 6 点的 `sync_play_sessions` 回调缺陷。

### P6 交付（P5 汇报后自动进入）

1. `cargo test --workspace` 全量通过（当前 147，加上新增）。
2. **release 构建实测**并把数值写进汇报：
   - 常驻 WorkingSet ≤ 60 MB（期望 25–45 MB）
   - 安装包 ≤ 30 MB
   - 冷启动到窗口 < 1.5 s
   - 用 PowerShell 取进程 `WorkingSet64`、计时启动；不达标给优化项（不砍功能不弱化安全）
3. **安装包**：本机若无 Inno Setup，先做 zip / 自解压 + 说明（或先问用户是否允许新增工具）；可新增打包脚本，**不动根 README 前先问**。
4. **文档**：更新 `docs/WIKI.md`、`docs/ROADMAP.md` 为新架构/命令/协议；版本号确认 `3.0.0`；根 `README.md` 更新前先问用户。
5. **删除旧 .NET 项目与 `Everkeep.sln`：动手前必须停下向用户确认。**
6. **最终总结**（5 项格式 + 实测数值 + 遗留项）。

---

## 6. 每阶段汇报格式

① 做了什么（修改/新增文件，带 `file:///` 链接）；② `cargo build` 结果（是否 0 warning）；③ `cargo test` 汇总（各 crate 通过数、总计、失败数）；④ 取舍/未覆盖点及处理方式；⑤ 下阶段计划。P5 汇报需额外含“P5 手动验证步骤”一节。P6 结束停下做最终总结。

---

## 7. 新开发提示词（换电脑后直接复制使用）

```text
你是 Everkeep 项目的资深 Rust 工程师，接续完成 Rust + Slint 重构的 P5 收尾与 P6 交付。

【仓库与任务书】
- 工作区：d:\workspaces\trae\GameSaveSync（Windows，PowerShell 5）
- 原始任务书：docs/RUST-REFACTOR-PROMPT.md（P0–P6 完整需求与验收标准）
- 交接文档：docs/RUST-HANDOFF.md（进度、踩坑、剩余任务，务必先读）
- 新代码全部在 rust/；旧 src/、tests/ 只读严禁修改；不要主动 git commit。

【环境（每次 Shell 都要设置，路径按新电脑调整）】
$env:CARGO_HOME='D:\rustlang\cargo'
$env:Path="D:\rustlang\cargo\bin;D:\rustlang\mingw64\bin;$env:Path"
cd 'd:\workspaces\trae\GameSaveSync\rust'
- 工具链：stable-x86_64-pc-windows-gnu（任意较新稳定版）；crates.io 直连。
- debug 版 exe 约 300MB、冷启动约 35s（Slint 编译器），不要误判卡死；性能以 release 为准。
- 重要：Shell 输出可能被环境清空，所有 cargo 命令输出重定向到 rust/target/*.log 再读取；输出含 ANSI 色码需用正则去除。

【硬约束（不得违反）】
1. 每个源码文件顶部必须有：// Everkeep | By Jiale | Copyright (c) 2026 Jiale
2. 注释中文；错误用 thiserror；公共 API 返回 Result；不额外创建 Markdown 文档。
3. 测试/临时目录不得污染真实 %LOCALAPPDATA%：用 EVERKEEP_LOCAL_APPDATA 环境变量重定向（见 ek-ui/src/app_paths.rs）。
4. 安全原则不可弱化：覆盖前必先进版本历史/备份；先校验大小+SHA256 后应用；拒绝绝对路径/..；不跟随 ReparsePoint；临时文件→校验→原子改名；本机数据不入云；仓库 append-only、Head 由扫描全部 Commit 计算；单实例 Mutex（仓库路径+档案）。
5. 必须停下来问用户：影响协议/安全语义的设计取舍；删除旧 .NET 项目/Everkeep.sln/更新根 README.md 之前；新增本机没有的打包/签名工具之前；任何会使现有测试语义失败的变更。
6. 每阶段结束运行：cargo build --workspace --all-targets（必须 0 warning/error）与 cargo test --workspace。

【当前进度（2026-12-31）】
- P0–P4 已完成。
- P5：ek-ui 全部代码已写完并通过编译与测试：
  - cargo build --workspace --all-targets：0 error / 0 warning
  - cargo test --workspace：147 passed / 0 failed（ek-core 38、ek-data 24、ek-fs 12、ek-snapshot 10、ek-storage 16、ek-sync 33、ek-ui 14）
  - cargo build --release --workspace：上次被中断，未产出 exe，需重跑
- 已重写 rust/crates/ek-ui/src/main.rs（启动编排）与 view_models/main_vm.rs（全部回调绑定）；修复 profile_selector_vm.rs、format.rs；balloon.rs 新增 show_message_box/confirm_message_box；ek-data ProfileStore 加 Clone（Arc<Mutex>）；ek-sync SingleInstanceGuard 改用裸句柄 isize 规避 HANDLE 不 Send/Sync。
- ⚠️ 已知待修缺陷：main.rs 中会话结束回调新建的临时 AppService 未绑定仓库（repo_files 为 None），调用 sync_play_sessions 会直接 return；应改为通过共享 AppInner 调用（注意 Send/Sync 约束，可用 invoke_from_event_loop 切回 UI 线程调用 shared.service.sync_play_sessions）或等价方案。

【接下来按顺序做】
A. P5 收尾：
   1) 修复上述 sync_play_sessions 回调缺陷；
   2) 设置 EVERKEEP_LOCAL_APPDATA 到 rust/target/_p5_verify 隔离目录，启动 debug（或先构建 release）exe 验证窗口能起、不 panic；
   3) 用临时仓库走通：新建游戏 → 备份 → 恢复 → 同步 → 多档案切换；若 UI 自动化受限，至少保证底层 AppService 调用链全绿（可加 ek-ui #[cfg(test)] 或 tests/ 集成测试）且窗口正常启动；
   4) 按 5 项格式汇报 P5（含“P5 手动验证步骤”一节）。
B. P6 交付（P5 汇报后自动进入）：
   1) cargo test --workspace 全量通过；
   2) cargo build --release --workspace，实测并汇报：常驻 WorkingSet ≤ 60 MB（期望 25–45 MB）、安装包 ≤ 30 MB、冷启动到窗口 < 1.5 s；不达标给优化项（不砍功能不弱化安全）；用 PowerShell 取 WorkingSet64 并计时启动；
   3) 安装包：无 Inno Setup 时先做 zip/自解压 + 说明；新增工具前先问用户；
   4) 更新 docs/WIKI.md、docs/ROADMAP.md 为新架构/命令/协议；确认版本号 3.0.0；根 README.md 更新前先问用户；
   5) 删除旧 .NET 项目与 Everkeep.sln 前必须停下向用户确认；
   6) 最终总结（5 项格式 + 实测数值 + 遗留项）。

【汇报格式（每阶段）】
① 做了什么（修改/新增文件，带 file:/// 链接）；② cargo build 结果（是否 0 warning）；③ cargo test 汇总（各 crate 通过数、总计、失败数）；④ 取舍/未覆盖点及处理方式；⑤ 下阶段计划。
```

---

## 8. 换电脑后快速检查清单

- [ ] 拷贝/提交工作区（注意 `rust/`、`docs/RUST-REFACTOR-PROMPT.md`、`docs/RUST-HANDOFF.md` 为未跟踪文件）
- [ ] 安装 Rust（stable-x86_64-pc-windows-gnu）与 MinGW 工具链，确认 `rustc -V` / `cargo -V`
- [ ] 设置 `CARGO_HOME` 与 `Path`（或使用默认 `~/.cargo`，无需强求 D 盘路径）
- [ ] `cd rust && cargo build --workspace --all-targets` → 期望 0 error / 0 warning
- [ ] `cargo test --workspace` → 期望 147 passed / 0 failed
- [ ] 阅读 `docs/RUST-HANDOFF.md` 第 4.6、5 节，从 P5 收尾开始
- [ ] 启动验证时务必设置 `EVERKEEP_LOCAL_APPDATA` 指向临时目录
