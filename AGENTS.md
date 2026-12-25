# Arke 二次开发与发版规范 (`AGENTS.md`)

本文件仅用于本 Fork（`dyjx20004/Arke`）的 `custom/main` 分支，说明二开约束、定制功能架构以及云端自动更新与发版流程。

## 1. 仓库与分支约定

- **仓库性质**：`origin`（`https://github.com/dyjx20004/Arke.git`）保持 **Public**（GitHub 不允许将 Public Fork 改为 Private，且 Arke 原生自动更新为无鉴权请求）。
- **远程边界**：
  - `origin`：唯一允许推送的远程仓库。
  - `upstream`（`https://github.com/Koimsurai/Arke.git`）：仅用于拉取上游更新，push URL 必须保持 `DISABLED`，严禁向上游推送。
- **分支策略**：
  - 日常二开与发版统一在 `custom/main` 进行。
  - 尽量将定制逻辑收口到独立 crate / `custom/` 模块中，对上游文件只保留最小 hook，方便后续 merge/rebase 上游版本。
- **同步上游参考流程**：
  ```powershell
  git fetch upstream
  git checkout custom/main
  git rebase upstream/main # 或 git merge upstream/main
  ```
  合并后注意保留 `release.toml`、`crates/app/build.rs`、`crates/app/src/build_info.rs`、`crates/app/src/update_sig.rs`、`crates/app/src/update.rs` 及 `.github/workflows/` 中的二开定制。

## 2. 项目硬性代码规范

提交前需满足 `crates/app/src/tests/source_checks.rs` 与 workspace clippy 规则：

- 禁止使用 `mod.rs`，统一采用 `foo.rs` + `foo/` 目录结构。
- 禁止使用 `std::sync::{Mutex, RwLock}`，统一使用 `parking_lot`。
- 禁止使用 `#[allow(...)]`，统一使用 `#[expect(..., reason = "...")]`。
- 每个 `unsafe` 块只执行单一操作，并附带 `// SAFETY:` 说明。
- UI 代码必须使用 `crates/ui/src/theme.rs` 中的主题 token，禁止硬编码颜色/间距。
- `crates/{app,core,formats,platform,ui}/src/` 中禁止硬编码中文等 CJK 文案，文案走 `locales`。
- 保持分层边界：`crates/app/src/` 共享代码中禁止直接引入 `windows` crate 或 `platform::windows::`。
- `arke_core::fs::mark_ui_thread()` 会拦截 UI 线程上的文件系统 IO；配置文件读写等 IO 必须放在后台线程。
- 新增全局可变状态须满足 `shared_state_is_listed` / `drawn_globals_are_observed` 检查。
- 不要随意改动 `gpui` 补丁；检查命令：`cargo xtask gpui-patches check`。

## 3. 定制功能：`custom-vcs`（TortoiseOverlays 角标）

- **模块位置**：
  - 独立 crate：`crates/custom-vcs/`（`config.rs`、`client.rs`、`host.rs`）。
  - App 集成：`crates/app/src/custom.rs`、`crates/app/src/custom/vcs.rs`、`crates/app/src/custom/vcs_badge.rs`。
  - 图标与色板：`crates/ui/assets/icons/vcs-*.svg`、`crates/ui/src/assets.rs`、`crates/ui/src/theme.rs`。
- **架构要点**：
  - 通过独立子进程 `arke.exe --vcs-host`（`child_hosts::run_vcs_host`）调用 Windows `TortoiseOverlays` COM 处理器（`IShellIconOverlayIdentifier`），与主 UI 进程隔离。
  - **关键坑点**：调用 `IsMemberOf()` 之前**必须**先调用 `GetOverlayInfo()`，否则 `TortoiseOverlays.dll` 不会延迟初始化子处理器，会始终返回 `S_FALSE`。优先级按 `GetPriority()` 动态排序。
  - 可见项调度：在 `VcsStates::queue_or_take_fresh` 中，只有实际派发请求时才写入 `asked`，`inflight` 期间入队到 `queued` 去重，避免快速滚动时漏角标。
- **可选配置**：
  - `%APPDATA%\Arke\arke_custom.json`（便携模式下为 `data\arke_custom.json`）。
  - 仅在后台线程按文件修改时间缓存读取；默认 `enabled: true`，跳过 `off_disk` 路径，支持 `include_paths` / `exclude_paths`。

## 4. 自动更新与云端发版

### 4.1 指向与密钥

- **更新源仓库**：`dyjx20004/Arke`
  - `release.toml`：`repo = "dyjx20004/Arke"`
  - `crates/app/build.rs`：`ARKE_RELEASES_REPO` 默认值 `"dyjx20004/Arke"`
  - `crates/app/src/build_info.rs`：`SOURCE_URL = "https://github.com/dyjx20004/Arke"`
- **签名公钥**（`crates/app/src/update_sig.rs` 中的 `KEYS`）：
  `RWTF1r3jhrJSuaLldOkjGewiHwl/DZmabC28D85CXePkvX/Qeu+MQRDz`
- **签名私钥管理（红线）**：
  - **严禁**将私钥文件或明文提交到 Git 仓库、写入文档或粘贴到聊天记录。
  - 私钥仅存放在 GitHub 仓库的 **Settings → Secrets and variables → Actions → `MINISIGN_SECRET_KEY`** 中。
  - GitHub Actions Secret 写入后不可再明文读取；如需防止误删后无法续签，请自行离线或在密码管理器中保留一份加密备份。
  - Rust `minisign` crate 生成的无密码私钥会留空校验和字段，签名与校验统一使用 `cargo xtask sign-check` / `cargo xtask sign-file <file> <asset> <version>`，不要改用 C 版 `minisign` CLI。

### 4.2 版本号与通道规则

- 二开版本 tag 格式：`v<major>.<minor>.<patch>-custom.<N>`（例如 `v0.14.1-custom.1`）。
- `crates/app/src/update.rs` 中：
  - `Version::channel()` 将 `custom` 归类为 `Channel::Stable`。
  - `Version::cmp()` 排序为：`非 custom 预发布 < 正式版 < custom.<N>`，确保二开版本能覆盖同基准号的官方版，且后续 `custom.2` 能正确识别为比 `custom.1` 更新。
- Workflow 分流：
  - `.github/workflows/release.yml`：`tags: ["v*", "!v*-custom.*"]`（忽略二开发版）。
  - `.github/workflows/custom-release.yml`：`tags: ["v*-custom.*"]` 或手动 `workflow_dispatch`。

### 4.3 发版步骤（全云端构建 + 签名 + 发布）

1. 确认 GitHub Secret `MINISIGN_SECRET_KEY` 已配置且与 `crates/app/src/update_sig.rs` 中的公钥匹配。
2. 推送二开代码到 `origin`：
   ```powershell
   git push -u origin custom/main
   ```
3. 打 tag 并推送以触发云端 `custom-release` workflow：
   ```powershell
   git tag v0.14.1-custom.1
   git push origin v0.14.1-custom.1
   ```
4. `custom-release.yml` 会在 `windows-latest` 上自动执行：
   - 校验 tag 格式与 `cargo xtask sign-check`
   - 编译 `cargo build --release --locked --bin arke`（已启用 `+crt-static`，单文件可独立运行）
   - 使用 Inno Setup 打包 `arke-<ver>-setup.exe`，并产出便携单文件 `arke-<ver>.exe` 与 `arke-<ver>-notes.md`
   - 生成 `.sha256` 与 `.minisig` 签名（`cargo xtask sign-file`）
   - 通过 `gh release create --latest` 发布到 GitHub Releases
5. **首次分发**：旧的官方版或早期本地编译版尚未内置本 Fork 地址与公钥，需从 Release 下载新版手动覆盖安装（或分发给其他电脑）一次；此后即可直接在「设置 → 关于」里检查更新并自动升级。

> 提示：在 `arke.exe` 同级目录放置 `portable` 空文件或 `data/` 目录即可启用便携模式。

### 4.4 云端自动同步上游正式版

- **工作流**：`.github/workflows/sync-upstream.yml`（每天 UTC 02:17 / 北京时间 10:17 自动运行，避开整点高峰，也支持 `workflow_dispatch` 手动触发）。
- **只跟进正式版**：仅筛选 `^v\d+\.\d+\.\d+$` 标签（忽略 `rc` / `nightly` 等预发布版）。
- **安全合并与发版链路**：
  1. 在临时分支 `auto-sync/<upstream-tag>` 上尝试 `git merge --no-edit <upstream-tag>`；若遇 Git 冲突，不碰 `custom/main`，将冲突文件写入运行摘要（`$GITHUB_STEP_SUMMARY`）并发出 warning，同时容错尝试开（去重）Issue 提醒（即使 Fork 未开启 Issues 也不会报错中止）。
  2. 合并无冲突后，通过 `workflow_call` 复用 `_custom-release-build.yml` 在 `windows-latest` 上编译、校验 `MINISIGN_SECRET_KEY` 签名并发布 `<upstream-tag>-custom.1`（`--latest`）。
  3. 只有构建发布成功后才快进合入 `custom/main` 并清理临时分支；若构建失败则保持 `custom/main` 不变，保留临时分支，写入运行摘要并容错尝试开（去重）Issue 提醒。
- **Fork 定时任务约定**：上游自带的 `ci.yml`、`close-stale.yml`、`release-cache.yml`、`top-requests.yml` 均已注释 `schedule`（仅保留手动 `workflow_dispatch`），避免在默认分支为 `custom/main` 的 Fork 上刷屏失败通知并浪费额度。
- **注意**：上游合并成功后，你本机下次继续二开前先执行 `git pull origin custom/main`。

## 5. 常用检查命令（Windows PowerShell 5.1）

PowerShell 5.1 不支持 `&&`，串联命令请使用 `;` 并检查 `$LASTEXITCODE`：

```powershell
cargo fmt --all --check
cargo xtask gpui-patches check
cargo test -p arke-custom-vcs
cargo test -p arke-app --lib source_checks
cargo test -p arke-app --lib custom::vcs::tests
cargo test -p arke-app --lib update::tests
cargo test -p arke-app --lib update_sig::tests
cargo clippy --workspace --all-targets -- -D warnings
```

本地验证签名密钥（不打印私钥内容）：

```powershell
$env:MINISIGN_SECRET_KEY = Get-Content -Raw "C:\Users\admin\.arke-signing\arke-custom.key"
cargo xtask sign-check
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Remove-Item Env:MINISIGN_SECRET_KEY
```

## 6. 协作偏好

- 改动完成后先给出预览或改动摘要，等用户验收确认后再执行全量 / release 编译。
- 若有长时间后台构建任务，每 3 分钟主动汇报一次进度。
