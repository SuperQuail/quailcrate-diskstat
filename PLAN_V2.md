# QuailCrate 空间清理插件（v2）工程改造与实施计划

> **文档定位**：本计划替代旧版 `rust_diskstat_plugin_spec.md` 的 UI 与业务形态，直接面向工程实现 AI，指导在现有 `F:\Projects\quailcrate-diskstat` 仓库基础上完成 **「盘符智能清理引擎升级 + React 现代原生前端重构」**。  
> **视觉基准**：随附已确认的交互原型 `docs/ui-prototype.html`（所有排版比例、配色层次、组件形态、命名与克制文案均以该原型为准，严禁私自恢复复古三栏密集表格或添加营销废话）。  
> **宿主红线**：严格遵守 QuailCrate「只做壳、不改宿主」原则，**不对 `F:\Projects\QuailCrate` 做任何代码修改**；所有协议继续遵守 `pageState <= 512 KiB`、`pageReply / args <= 64 KiB`、只读请求禁带 `actions`/`state`、WebView2 严格 CSP 与 2 秒同步调用上限。

---

## 1. 产品重构与代码复用边界

现有仓库 `F:\Projects\quailcrate-diskstat` 已具备完整的 Rust 高速扫描与 C ABI 底座，**严禁推倒重写已验证的底层代码**，按以下边界增量演进：

| 现有模块 | 处置方式 | 说明 |
| --- | --- | --- |
| `src/lib.rs`、`src/protocol.rs` | **直接保留** | C ABI v2、`HeapAlloc/HeapFree`、`catch_unwind`、`quailcrate_bind_host` |
| `src/vfs/{arena,ext_table}.rs` | **保留 + 小扩充** | 继续复用 56B `FileNode` 与 `Snapshot`；补充节点级路径匹配辅助与原地多节点摘除方法 |
| `src/scanner/{mod,media_probe,nt_enum,filter}.rs` | **直接保留** | 保留 `NtQueryDirectoryFile` 64KB 缓冲、介质自适应并发、重解析点防环、OneDrive 免唤醒、硬链接去重与 `<Unknown>` 核算 |
| `src/cleaner/*`（**全新核心模块**） | **新增** | 智能清理规则引擎、跨盘配置/注册表寻址、活跃进程检测、Top-200 大文件索引、系统保护锁判定 |
| `src/layout/sunburst.rs` & `treemap.rs` | **新增 + 精简** | 新增前 2 层轻量环形图切片；精简方块图为当前下钻目录的简洁扁平分层切片（`< 30 KiB`） |
| `src/ops/recycle.rs` & `shell.rs` | **升级** | 升级为单次 `IFileOperation` 事务批量回收站清理（`items.trashBatch`），支持 `EmptyChildren`（清空目录内容但保留外层壳）与局部容错 |
| `src/state/{mod,view,actions,jobs}.rs` | **升级** | 扫描归约结束自动在内存跑一遍 `cleaner::analyze()`（`< 15ms`），按 v2 `pageState` 投影四个清理视角 |
| `web/`（原手写 HTML/JS/CSS） | **彻底重构为 React** | 1:1 对齐同级 `F:\Projects\quailcrate-music\web` 的 **React 19 + TypeScript + Vite 6 + `lucide-react`** 架构，完整接入宿主 12 个主题变量 |
| `build.ps1` | **升级** | 串联 `pnpm --dir web build` $\rightarrow$ `cargo build --release` $\rightarrow$ 仅打包 `dist` 静态产物（不含 `node_modules` / `web/src`） |

---

## 2. 完整目标目录结构

```text
quailcrate-diskstat/
├── PLAN_V2.md                      # 本文档
├── docs/
│   └── ui-prototype.html           # 视觉与文案验收基准原型（已确认）
├── plugin.json                     # 更新中文名为「空间清理」，英文名为「Storage Cleaner」
├── build.ps1                       # 自动构建 React 前端 + Rust Release DLL 并打包
├── Cargo.toml                      # 增量开启 windows-sys 的 Win32_System_Diagnostics_ToolHelp / Win32_System_Registry
├── locales/
│   ├── zh-CN.json
│   └── en-US.json
├── src/
│   ├── lib.rs                      # [保留]
│   ├── protocol.rs                 # [保留]
│   ├── vfs/                        # [保留 + 批量摘除]
│   ├── scanner/                    # [保留]
│   ├── cleaner/                    # [新增] 智能清理规则与安全护栏引擎
│   │   ├── mod.rs                  # CleanReport / CleanGroup / CleanItem / DevItem / LargeFile / SystemReserved
│   │   ├── process.rs              # CreateToolhelp32Snapshot 活跃进程名集合（O(1) 查询）
│   │   ├── anchors.rs              # 跨盘配置解析（Steam libraryfolders.vdf、微信 ini、工具链环境变量）
│   │   ├── rules.rs                # 完整规则匹配器（4 层识别机制 + 子树防重计费 + 冷却窗）
│   │   ├── large_files.rs          # Top-200 大文件最小堆 + 虚拟磁盘 .vhdx 标注 + 系统核心剥离
│   │   └── protect.rs              # 系统高危目录锁定表（Windows / Program Files / 聊天数据库等）
│   ├── layout/
│   │   ├── mod.rs
│   │   ├── sunburst.rs             # [新增] 前 2 层环形图轻量扇区切片
│   │   └── treemap.rs              # [精简] 当前目录清晰方块图切片
│   ├── ops/
│   │   ├── shell.rs                # [保留]
│   │   └── recycle.rs              # [升级] 批量 IFileOperation + EmptyChildren / RemoveDir / RemoveFile
│   └── state/
│       ├── mod.rs
│       ├── view.rs                 # [升级] v2 四视角 pageState 组装（恒定 40~150 KiB）
│       ├── actions.rs              # [升级] 新增 items.trashBatch 等操作
│       └── jobs.rs                 # [升级] 扫描后自动跑 cleaner::analyze + 批量清理后原地冒泡重算
└── web/                            # [重构] React 19 + TypeScript + Vite 6
    ├── package.json
    ├── tsconfig.json
    ├── vite.config.ts              # 复用 quailcrate-music 的 stripCrossOrigin() + base: './'
    ├── index.html
    └── src/
        ├── main.tsx
        ├── App.tsx                 # App Shell（左栏 + 顶栏 + 四视图路由 + 底部清理坞 + 弹窗/Toast）
        ├── bridge.ts               # 完整 applyHostTheme() 映射宿主 12 变量 + DEV_SAMPLE_STATE
        ├── types.ts                # 与 Rust v2 pageState / pageReply 严格一致的 TS 类型
        ├── styles.css              # 对齐 quailcrate-music 主题变量与原型视觉规范
        ├── utils/format.ts         # 容量格式化与天数计算
        └── components/
            ├── Sidebar.tsx         # 磁盘列表（剩余预警条）+ 选择文件夹 + 4 分类导航
            ├── StoragePanorama.tsx # 顶部彩色五段式存储全景条 + 一键勾选推荐项
            ├── SmartCleanView.tsx  # 智能清理（推荐清理 / 需确认 / 系统保留空间折叠条）
            ├── LargeFilesView.tsx  # 大文件（类型胶囊 / 体积门槛 / 搜索 / 行内占比条）
            ├── DevCacheView.tsx    # 开发缓存（target / node_modules / 包缓存 / 60天未改 + 勾选闲置项）
            ├── DirectoryView.tsx   # 目录占用（面包屑 + 环形图/方块图切换 + 右侧目录列表 + 系统锁）
            ├── SunburstChart.tsx   # 纯 SVG 60fps 零闪烁悬停交互环形图
            ├── FlatTreemap.tsx     # 简洁现代圆角方块图
            ├── CleanupDock.tsx     # 跨视图统一底部结算条 + 清单 Popover
            └── ConfirmModal.tsx    # 回收站清理确认弹窗
```

---

## 3. Rust 智能清理规则引擎详细设计（`src/cleaner/`）

扫描归约完成后，直接在已构建的内存 `Snapshot`（`Arena VFS`）上执行**单遍纯内存分析**（百万节点耗时 `< 15 ms`，零额外磁盘遍历）。

### 3.1 四层识别机制架构

1. **机制 A：环境变量与跨盘配置文件寻址（`anchors.rs`）**
   - 读取系统路径变量：`TEMP` / `TMP`、`WINDIR`、`ProgramData`、`LOCALAPPDATA`、`APPDATA`、`USERPROFILE`，以及开发者自定义缓存变量：`CARGO_HOME`、`NPM_CONFIG_CACHE`、`PIP_CACHE_DIR`、`PNPM_HOME`、`GRADLE_USER_HOME`、`GOCACHE`、`GOMODCACHE`、`NUGET_PACKAGES`、`OLLAMA_MODELS`、`HF_HOME`（优先取环境变量，未设置回退标准默认目录）。
   - **跨盘重定向解析**（解决用户把游戏/聊天数据移到 `D:`、`E:` 盘后扫不到的问题）：
     - **Steam**：查询注册表 `HKCU\Software\Valve\Steam` 的 `SteamPath`，读取 `<SteamPath>\steamapps\libraryfolders.vdf`，正则/文本提取全部 `"path"` 字段，得到分布在全机所有盘符的 Steam 库根路径。
     - **微信（3.x & 4.0 xwechat）**：读取 `%APPDATA%\Tencent\WeChat\All Users\config\3ebffe94.ini`（内容为 `MyDocument:` 时指向 `%USERPROFILE%\Documents\WeChat Files`，否则即为自定义跨盘路径）；同时检查 `%USERPROFILE%\Documents\xwechat_files` 及 `%APPDATA%\Tencent\xwechat` 配置。
     - **QQ / QQ NT**：检查 `%USERPROFILE%\Documents\Tencent Files`、`%LOCALAPPDATA%\Tencent\QQ` 以及 `UserDataInfo.ini` 中的 `UserDataSavePath`。

2. **机制 B：任意盘符结构指纹匹配（`rules.rs`）**
   - 即使没有注册表（例如扫描外置盘或旧数据盘），遍历 `Arena` 目录节点时通过**父/子/兄弟节点共现指纹**零误判识别：
     - **Steam 库指纹**：目录名 `steamapps`（大小写无关）且其直接子项包含 `libraryfolder.vdf` 或任意 `appmanifest_*.acf` 或 `common`。
     - **Rust 构建目录指纹**：目录名 `target` 且父目录直接子项含 `Cargo.toml` 且该 `target` 内含 `CACHEDIR.TAG` 或 `debug` / `release` / `.rustc_info.json`。
     - **Node 依赖指纹**：目录名 `node_modules` 且父目录含 `package.json`，**且祖先链中无其他 `node_modules`**（防止嵌套依赖重复统计）。
     - **Python 虚拟环境指纹**：目录名 `.venv` / `venv` 且直接子项含 `pyvenv.cfg`。
     - **Next.js / 前端构建指纹**：目录名 `.next`（父目录含 `next.config.*`）、`.nuxt`（父目录含 `nuxt.config.*`）、`__pycache__`、`.pytest_cache`。
     - **跨盘微信数据指纹**：某目录直接子项同时含 `FileStorage` 与 `Msg`（或 `ChatMsg`），或其父级含 `All Users` + `Applet`。
     - **跨盘剪映缓存指纹**：父路径含 `JianyingPro` 且存在 `Cache`（内含 `Preview` / `MediaCache` / `combination`）。

3. **机制 C：Chromium / Electron / WebView2 通用内核缓存通杀识别**
   - 扫描 `%LOCALAPPDATA%` 与 `%APPDATA%` 下所有深度 `<= 4` 的应用目录：若某目录的直接子项中包含 `Preferences` 或 `Local Storage` 或 `Network`（典型 Chromium Profile 特征），仅精准匹配以下**白名单纯缓存子目录**：
     - `Cache\Cache_Data`（或老版本 `Cache`）
     - `Code Cache`（`js` / `wasm`）
     - `GPUCache`、`DawnWebGPUCache`、`DawnGraphiteCache`
     - `Service Worker\CacheStorage`
     - `CachedData`、`CachedExtensionVSIXs`（VS Code / Cursor 系）
     - `Crashpad\reports`
   - **绝对红线**：白名单之外的 `Cookies`、`Local Storage`、`IndexedDB`、`Login Data`、`Session Storage`、`Preferences`、`Extensions` **一律不可匹配**。

4. **机制 D：`CACHEDIR.TAG` 标准缓存目录识别**
   - 若目录下存在名为 `CACHEDIR.TAG` 的小文件（大小 `<= 4 KiB`），按需读取前 43 字节，若严格匹配 `Signature: 8a477f597d28d172789f06886806bc55`（Cargo、uv、ruff 等现代工具标准），且该目录未被更精细的专有规则接管，则归入可安全清理的缓存项。

---

### 3.2 完整规则矩阵（直接翻译为 `src/cleaner/rules.rs` 规则表）

每条规则包含字段：`group_id`, `tier (Safe | Review)`, `target_tab (Smart | Dev)`, `clean_mode (EmptyChildren | RemoveDir | RemoveFile)`, `guard_process (Option<&str>)`, `cooldown_secs (u64)`, `min_bytes (u64)`。

#### A. 游戏平台与显卡驱动缓存

| 规则 ID | 归属分组 | 识别路径 / 指纹 | 分级 | 清理模式 | 进程/安全护栏 |
| --- | --- | --- | --- | --- | --- |
| `steam.shader.orphan` | Steam 游戏缓存 | Steam 库 `steamapps\shadercache\<AppID>`，且上层**不存在** `appmanifest_<AppID>.acf`（已卸载游戏残留） | `Safe` | `RemoveDir` | 无 |
| `steam.shader.active` | Steam 游戏缓存 | Steam 库 `steamapps\shadercache\<AppID>`（已安装游戏的预编译着色器） | `Safe` | `RemoveDir` | 提示下次启动游戏会重新编译 |
| `steam.downloading` | Steam 下载残留 | Steam 库 `steamapps\downloading`、`steamapps\temp` | `Review` | `EmptyChildren` | **检测 `steam.exe`**：若运行中且 24h 内有修改则**强制跳过不展示**；否则展示为中断下载残留 |
| `steam.misc` | Steam 游戏缓存 | Steam 根下 `depotcache`（仅 `steam.exe` 未运行时）、`appcache\httpcache`、`dumps`、`logs` | `Safe` | `EmptyChildren` | 校验 `steam.exe` |
| `epic.cache` | 游戏平台缓存 | `%LOCALAPPDATA%\EpicGamesLauncher\Saved\webcache*`、`Logs`、`Crashes` | `Safe` | `EmptyChildren` | 校验 `EpicGamesLauncher.exe` |
| `gpu.nvidia` | 图形与着色器缓存 | `%LOCALAPPDATA%\NVIDIA\DXCache` & `GLCache` & `ComputeCache`；`%USERPROFILE%\AppData\LocalLow\NVIDIA\PerDriverVersion\DXCache` & `GLCache`；`C:\ProgramData\NVIDIA Corporation\Downloader` | `Safe` | `EmptyChildren` | 允许跳过被桌面占用锁定的单个文件 |
| `gpu.amd_d3d` | 图形与着色器缓存 | `%LOCALAPPDATA%\AMD\DxCache`、`DxcCache`、`GLCache`；`%LOCALAPPDATA%\D3DSCache` | `Safe` | `EmptyChildren` | 允许跳过锁定文件 |

#### B. 高频社交、办公与创作软件

| 规则 ID | 归属分组 | 识别路径 / 指纹 | 分级 | 清理模式 | 进程/防误删护栏 |
| --- | --- | --- | --- | --- | --- |
| `wechat.cache` | 应用缓存 | 微信（3.x `WeChat Files` / 4.0 `xwechat_files` / 跨盘重定向路径）下的 `*\FileStorage\Cache`、`*\FileStorage\Temp`、`Applet` | `Safe` | `EmptyChildren` | 校验 `WeChat.exe` / `Weixin.exe`；🚫 **严禁碰 `Msg` / `ChatMsg` / `config`** |
| `wechat.media` | 聊天媒体与附件 | 微信目录下的 `*\FileStorage\Video`、`*\FileStorage\File`（仅统计 `> 50 MB`） | `Review` | `EmptyChildren` | 绝不默认勾选 |
| `qq.cache` | 应用缓存 | QQ / QQ NT（`Tencent Files` / `AppData\Local\Tencent\QQ`）下的 `*\Video`、`*\Thumb`、日志与崩溃目录 | `Safe` | `EmptyChildren` | 校验 `QQ.exe`；🚫 **严禁碰 `*.db` / `nt_msg`** |
| `qq.recv` | 聊天媒体与附件 | `Tencent Files\*\FileRecv`、`*\Image\Group2` | `Review` | `EmptyChildren` | 绝不默认勾选 |
| `im.work` | 应用缓存 | 飞书 `%APPDATA%\LarkShell\aha\cache` & `logs`；钉钉 `%APPDATA%\DingTalk\*\Cache` & `logs`；企业微信 `Documents\WXWork\*\Cache` | `Safe` | `EmptyChildren` | 仅限纯缓存与日志 |
| `jianying.cache` | 创作与媒体缓存 | `%LOCALAPPDATA%\JianyingPro\User Data\Cache`（或跨盘剪映 `Cache\Preview`、`MediaCache`） | `Safe` | `EmptyChildren` | 校验 `JianyingPro.exe` 未运行；🚫 **严禁碰 `Projects` / `Drafts` 草稿目录！** |
| `adobe.cache` | 创作与媒体缓存 | `%APPDATA%\Adobe\Common\Media Cache Files`、`Media Cache`、`Peak Files` | `Safe` | `EmptyChildren` | 仅清空子文件 |
| `media.clients` | 影音客户端缓存 | B站 `%LOCALAPPDATA%\bilibili\cache`；网易云 `%LOCALAPPDATA%\NetEase\CloudMusic\Cache` & `Temp`；QQ音乐 `%APPDATA%\Tencent\QQMusic\Cache` | `Safe` | `EmptyChildren` | 校验对应客户端进程；离线下载视频目录归入 `Review` |

#### C. Windows 系统自身冗余

| 规则 ID | 归属分组 | 识别路径 | 分级 | 清理模式 | 安全护栏 |
| --- | --- | --- | --- | --- | --- |
| `win.temp` | 临时文件 | `%TEMP%`、`%WINDIR%\Temp` | `Safe` | `EmptyChildren` | **1 小时冷却窗**：跳过 `now - mtime < 3600s` 的活跃临时文件 |
| `win.update` | 系统更新残留 | `%WINDIR%\SoftwareDistribution\Download`、`C:\ProgramData\Microsoft\Windows\DeliveryOptimization\Cache` | `Safe` | `EmptyChildren` | 保留外层空壳 |
| `win.old` | 旧版系统残留 | `C:\Windows.old`、`C:\$Windows.~BT` | `Review` | `RemoveDir` | 提示清理后无法回退上一系统版本 |
| `win.wer_dump` | 崩溃转储与日志 | `C:\ProgramData\Microsoft\Windows\WER\ReportQueue` & `ReportArchive`；`%LOCALAPPDATA%\CrashDumps`；`%WINDIR%\MEMORY.DMP`；`%WINDIR%\Minidump` | `Safe`（WER）/ `Review`（DMP） | `EmptyChildren` / `RemoveFile` | 无 |
| `win.thumbs` | 临时文件 | `%LOCALAPPDATA%\Microsoft\Windows\Explorer\thumbcache_*.db` | `Safe` | `RemoveFile` | 跳过被 Explorer 锁定的活动槽位 |
| `user.old_installers` | 旧安装包 | `%USERPROFILE%\Downloads` 下扩展名为 `.exe` / `.msi` / `.iso` / `.msix` 且 `mtime > 60天`、体积 `>= 50 MB` 的文件 | `Review` | `RemoveFile` | 严格白名单扩展名，绝不扫个人文档/图片 |

#### D. 浏览器、开发缓存与 AI 模型（分流至「智能清理」与「开发缓存」两个视图）

| 规则 ID | 归属视图 | 识别路径 / 指纹 | 分级 | 清理模式 | 说明 |
| --- | --- | --- | --- | --- | --- |
| `browser.chromium` | 智能清理（浏览器缓存） | Edge / Chrome / Brave / Electron 应用的 Chromium 缓存白名单子目录 + Firefox `Profiles\*\cache2` | `Safe` | `EmptyChildren` | 绝不碰 Cookie、密码、历史记录与扩展配置 |
| `dev.pkg_caches` | 智能清理（包管理器缓存） + 开发缓存 | `$CARGO_HOME\registry\cache`、`%LOCALAPPDATA%\npm-cache`、`Yarn\Cache`、`pip\Cache`、`uv\cache`、`%LOCALAPPDATA%\go-build` | `Safe` | `EmptyChildren` | 纯下载/编译缓存，随时可再生 |
| `dev.pkg_stores` | 开发缓存 | `~/.gradle/caches`、`~/.m2/repository`、`~/.nuget/packages`、`miniconda3\pkgs`、`pnpm-store` | `Review` | `EmptyChildren` | 标注所属工具标签（`Gradle` / `Python` / `Node`）与距今未修改天数 |
| `dev.project_builds` | 开发缓存 | 任意盘结构指纹识别：`target`（`Rust`）、`node_modules`（`Node`）、`.venv`/`venv`（`Python`）、`.next`（`Next`）、`__pycache__` | `Review` | `RemoveDir` | 计算目录内最新修改时间作为项目闲置天数，支持前端「勾选闲置项（≥60 天）」 |
| `dev.jetbrains_old` | 开发缓存 | `%LOCALAPPDATA%\JetBrains\*\caches` & `log` | `Safe` | `EmptyChildren` | 跳过正在运行的 IDE 实例 |
| `ai.models` | 大文件 / 需确认提示 | `$OLLAMA_MODELS`（`~/.ollama/models`）、`$HF_HOME`（`~/.cache/huggingface/hub`） | `Review` | — | 归入大文件列表并打标 `Ollama` / `HF`，由用户自主选择 |

### 3.3 五条不可逾越的安全护栏（`protect.rs` & `recycle.rs`）

1. **系统核心目录自动加锁（`is_protected_path`）**：
   - 以下路径在「目录占用」视图中强制标记 `protected: true`（前端显示锁图标，**禁止勾选加入清理坞**，仅允许打开所在位置）：
     - 盘符根目录本身（`C:\`、`D:\` 等）
     - `C:\Windows` 及其一级系统目录（`System32`、`SysWOW64`、`WinSxS`、`Boot`、`Installer`、`Fonts`；仅允许放行前述明确的 `Temp` / `SoftwareDistribution\Download` / `Minidump` / `MEMORY.DMP`）
     - `C:\Program Files`、`C:\Program Files (x86)`、`C:\ProgramData` 根目录、`C:\Users` 根目录、当前用户目录根目录 `%USERPROFILE%` 及 `%APPDATA%` / `%LOCALAPPDATA%` 根目录
     - 微信 `Msg`/`ChatMsg`、QQ `*.db`、剪映 `Drafts`/`Projects`、Docker/WSL 虚拟磁盘 `*.vhdx`（`.vhdx` 在大文件视图中可展示并打标 `WSL` / `Docker` 提醒，防止误删整个 Linux 发行版！）。
2. **进程活跃保护（`process.rs`）**：
   - 使用 `CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)` 在 `< 2 ms` 内枚举运行中进程小写名集合 `FxHashSet<String>`；
   - 当规则绑定了 `guard_process` 且进程正在运行时：高冲突项（如正在下载的 `steamapps\downloading`、`depotcache`）自动跳过；普通缓存项打标 `appRunning: true` 并容忍个别被占用文件跳过。
3. **1 小时修改冷却窗**：
   - 所有临时目录规则自动跳过 `now - node.mtime_unix < 3600` 的文件，防止误删正在解压的安装包或编译中间产物。
4. **父子防重复计费（Subtree Ownership）**：
   - 规则按“专有规则优先 $\rightarrow$ 通杀规则其次”的顺序遍历 `Arena`；一旦某目录节点已被一条规则认领，给其子树打标已归属，后续规则不再重复累加该子树容量，确保「智能清理」与「顶部全景条」的每一字节严格守恒不重复！
5. **`EmptyChildren` 语义与双模式批量删除事务（`ops/recycle.rs`）**：
   - `items.trashBatch` 接收前端传入的 `{"permanent": false | true, "items": [{path, nodeId, mode, expectBytes}]}`：
     - **先做全量安全复检**：无论 `permanent` 为真或假，均严格校验路径未被 `is_protected_path` 拦截，且核对节点路径一致；
     - **展开 `EmptyChildren`**：仅枚举该目录的直接子项（并套用冷却窗过滤）加入删除清单，保留外层空文件夹本身；
     - **双模式 `IFileOperation` 事务**：
       - **`permanent == false`（默认移入回收站）**：标志 `FOFX_ADDUNDORECORD | FOF_ALLOWUNDO | FOF_NOERRORUI | FOF_NOCONFIRMATION | FOF_SILENT`；
       - **`permanent == true`（彻底删除）**：**不传** `FOF_ALLOWUNDO` / `FOFX_ADDUNDORECORD`（或对超大目录使用并发 `DeleteFileW` / `RemoveDirectoryW` 绕过回收站配额限制，特别适合 20 GB+ 的 `target` / `node_modules` / `.iso` 直接释放磁盘空间）；
     - **事后真实核验 + 原地冒泡更新**：事务返回后检查每个目标路径是否已不存在（`GetFileAttributesW == INVALID_FILE_ATTRIBUTES`），仅把真正删除成功的节点从内存 `Snapshot` 摘除并沿 `parent` 链扣减大小、增加 `freeBytes`，再以 `< 15ms` 重跑 `cleaner::analyze()` 更新全部四个视图！

---

## 4. 现代 React 前端架构与视觉/文案规范（`web/`）

### 4.1 工程栈（1:1 复刻 `quailcrate-music/web` 已验证脚手架）

- **依赖**（`web/package.json`）：
  - `react: ^19.1.0`、`react-dom: ^19.1.0`、`lucide-react: ^0.511.0`
  - `vite: ^6.3.5`、`@vitejs/plugin-react: ^4.4.1`、`typescript: ^5.8.3`
- **Vite 构建配置**（`web/vite.config.ts` —— 关键 CSP 兼容不可省略）：
  - 必须包含 `stripCrossOrigin()` 插件移除 HTML 中的 `crossorigin` 属性（避免 WebView2 虚拟域触发 CORS 校验拦截）；
  - `base: './'`、`cssCodeSplit: false`、`assetsInlineLimit: 0`、`sourcemap: false`；
  - 固定输出：`index.html`、`assets/app.js`、`assets/app.css`，输出目录指向 `../target/stage/web`（或通过环境变量覆盖）。
- **宿主主题桥接（`web/src/bridge.ts`）**：
  - 完整复刻 `quailcrate-music/web/src/bridge.ts` 的 `applyHostTheme(window.quailcrate.getTheme())` 和 `window.quailcrate.onTheme(...)`，精确映射宿主传入的 12 个变量：`--bg`、`--surface`、`--sidebar`、`--border`、`--text`、`--secondary`、`--accent`、`--accent-rgb`、`--on-accent`、`--warning`、`--warning-bg`、`--selected`、`--hover` 及 `data-theme="dark|light"`。
  - **独立浏览器开发预览（`pnpm dev`）**：当 `window.quailcrate` 不存在时自动载入 `DEV_SAMPLE_STATE` 并支持模拟扫描、勾选与清理，实现浏览器 HMR 秒级调优 UI！

### 4.2 UI 布局与文案克制准则（严格对齐 `docs/ui-prototype.html`）

> [!CAUTION]
> **工程实现必须严格遵守以下视觉与文案规范，禁止回退到旧版设计**：
> 1. **App Shell 三区极简骨架**：左侧无边框侧栏（`224px`，`--sidebar`）+ 右侧主区（`--bg`，顶部 `48px` 精简单行顶栏）+ 底部条件浮现的统一清理坞（`58px`，有勾选项时显示）。**严禁做套娃多层大圆角外框和顶部双层工具栏**。
> 2. **标准中文命名（禁止中二词/杀毒软件腔/英文装饰前缀）**：
>    - 应用名称：**`空间清理`**（英文：`Storage Cleaner`）
>    - 侧栏磁盘区标题：**`磁盘`**，底部虚线按钮：**`选择文件夹…`**
>    - 侧栏四大分类标题：**`智能清理`** / **`大文件`** / **`开发缓存`** / **`目录占用`**
>    - 目录占用图表切换：**`环形图`** / **`方块图`**
>    - 智能清理分组标题：**`推荐清理`** / **`需确认`** / **`系统保留空间`**
>    - 严禁出现：“猎手”、“专清”、“全景诊断”、“零心理负担”、“核能加速”、“QUAILCRATE CLEANER //” 或每行重复贴满“放心清理/已验证”角标！
> 3. **顶部存储全景条（`StoragePanorama.tsx`）**：
>    - 位于「智能清理」首屏顶部，单行大号等宽字 **`可清理 XX.X GB`** + 简短副标 `含 XX.X GB 推荐清理缓存` + 右侧主按钮 **`勾选推荐项`**；
>    - 下方为一条 `10px` 高的圆角五段式占比条（`常规文件` / `推荐清理` / `待确认` / `系统` / `可用`），简洁图例不重复赘述。
> 4. **跨视图统一清理队列（`selectedMap: Map<string, SelectedTarget>`）**：
>    - 前端统一以规范化路径 `path` 作为选中键（Key），无论用户在「智能清理」「大文件」「开发缓存」还是「目录占用」勾选，全部同步反映到**底部唯一清理坞**（左：`已选 X 项 · XX.X GB` + `清单` + `清空`；右：**单一分体下拉主按钮（Split Button）`[ 移入回收站 | ▾ ]`**，**严禁在主按钮旁并排摆第二个突兀的红色描边按钮**）。
>    - 点击右侧 `▾` 弹出双项上浮菜单可切换模式（`移入回收站` / `彻底删除`），且确认弹窗左下角同步提供 `彻底删除` 复选框实时切换状态；确认后携带 `permanent: false / true` 调用 `items.trashBatch`。
> 5. **环形图 60fps 零闪烁实现（`SunburstChart.tsx`）**：
>    - 使用 React 受控纯 SVG `<path>` 绘制前 2 层扇区（过滤 `< 0.8%` 细碎项），悬停状态仅更新中心圆文本与各 `<path>` 的 `opacity` 样式属性，绝不销毁重建 DOM 节点；点击扇区向后端发送 `explore.navigate` 下钻，点击中心圆返回上级；与右侧子目录列表双向悬停联动。

---

## 5. v2 前后端 JSON 协议契约（严守 `<= 512 KiB`）

### 5.1 `data.pageState` 结构定义（实测体量 40 ～ 140 KiB）

```json
{
  "phase": "ready",
  "locale": "zh-CN",
  "drives": [
    {
      "id": "C", "root": "C:\\", "label": "系统盘", "bus": "NVMe",
      "total": 549755813888, "used": 502296428544, "free": 47459385344,
      "scanned": true
    }
  ],
  "scan": {
    "targetPath": "C:\\",
    "isVolumeRoot": true,
    "scannedFiles": 642190,
    "scannedDirs": 81402,
    "scannedAlloc": 447890000000,
    "unknownBytes": 12240656793,
    "freeBytes": 47459385344,
    "elapsedMs": 1680,
    "busyCleaning": false
  },
  "panorama": {
    "normalBytes": 357800000000,
    "safeCleanBytes": 27187000000,
    "reviewCleanBytes": 49120000000,
    "systemReservedBytes": 58411555225,
    "freeBytes": 47459385344
  },
  "smartClean": {
    "safeGroups": [
      {
        "id": "win.temp", "title": "临时文件", "desc": "AppData\\Local\\Temp、Windows\\Temp",
        "tier": "safe", "totalBytes": 5175435264,
        "items": [
          {
            "id": "win.temp:0", "nodeId": 1024, "name": "用户临时目录",
            "path": "C:\\Users\\admin\\AppData\\Local\\Temp",
            "bytes": 3886945075, "ageDays": 0, "mode": "emptyChildren", "appRunning": false
          }
        ]
      }
    ],
    "reviewGroups": [],
    "systemReserved": [
      { "name": "pagefile.sys / hiberfil.sys", "desc": "虚拟内存与休眠镜像", "bytes": 30923764531 }
    ]
  },
  "largeFiles": [
    {
      "nodeId": 98210, "name": "ext4.vhdx", "path": "C:\\Users\\admin\\AppData\\Local\\Docker\\wsl\\disk\\ext4.vhdx",
      "category": "image", "bytes": 45741400064, "ageDays": 0,
      "tag": "Docker", "protected": true
    }
  ],
  "devCaches": [
    {
      "id": "dev:4192", "nodeId": 4192, "kind": "target", "tag": "Rust",
      "project": "rust-media-engine", "path": "C:\\Dev\\rust-media-engine\\target",
      "bytes": 12240656793, "ageDays": 89, "mode": "removeDir"
    }
  ],
  "explorer": {
    "zoomNodeId": 0,
    "breadcrumbs": [{ "nodeId": 0, "name": "C:\\" }],
    "totalBytes": 502296428544,
    "children": [
      {
        "nodeId": 12, "name": "Users", "path": "C:\\Users",
        "bytes": 230424998707, "pct": 0.459, "isDir": true, "hasChildren": true,
        "protected": false, "color": "#cba6f7"
      }
    ],
    "sunburst": [
      { "nodeId": 12, "parentId": 0, "depth": 0, "name": "Users", "bytes": 230424998707, "color": "#cba6f7" }
    ],
    "treemap": [
      { "nodeId": 12, "name": "Users", "x": 0, "y": 0, "w": 45.9, "h": 100, "bytes": 230424998707, "color": "#cba6f7", "protected": false }
    ]
  },
  "lastNotice": null
}
```
> **体积预算控制**：
> - `largeFiles` 固定 Top 150 条（~24 KiB）；
> - `devCaches` 固定 Top 150 条（~22 KiB）；
> - `explorer.children` 返回当前目录下前 200 条（超长单层目录支持 `explorer.loadMore`）；
> - `explorer.sunburst` 仅返回前 2 层、占比 `>= 0.8%` 的扇区（最多 80 项，~8 KiB）；
> - `explorer.treemap` 仅返回当前目录直接子项的归一化百分比坐标 `[0..100]`（最多 40 块，其余合并为“其他”，~5 KiB）——彻底省去之前前端上报画布像素来回重算的复杂度，前端窗口任意缩放丝滑自适应！

### 5.2 `pageActions` 动作清单

| `operation` | `args` 入参 | Rust 行为与返回 |
| --- | --- | --- |
| `drive.refresh` | `{}` | 刷新全机盘符容量与桌面小组件 |
| `scan.start` | `{"path": "C:\\"}` | 取消旧扫描，启动多线程扫描；每 250ms 推送 `page.notify`，完成后自动运行 `cleaner::analyze()` 并推送最终快照 |
| `scan.pickFolder` | `{}` | 后台 STA 线程拉起原生 `IFileOpenDialog(FOS_PICKFOLDERS)`，选定后启动扫描 |
| `scan.cancel` | `{}` | 触发 `CancelToken` 中断扫描 |
| `explore.navigate` | `{"nodeId": 12}` | 切换「目录占用」当前下钻目录，同步更新 `breadcrumbs`、`children`、`sunburst`、`treemap` |
| `explore.loadMore` | `{"nodeId": 12, "limit": 200}` | 展开超大单层目录更多子项 |
| `item.reveal` | `{"path": "C:\\..."}` | 后台 STA 线程调 `SHOpenFolderAndSelectItems` 在资源管理器定位并高亮 |
| `items.trashBatch` | `{"permanent": false, "items": [{"path": "...", "nodeId": 1024, "mode": "emptyChildren", "expectBytes": 3886945075}]}` | **批量清理事务（支持移入回收站与彻底删除）**：立即返回 `{"accepted": true}` 并置 `busyCleaning = true` $\rightarrow$ STA 线程逐项复核保护锁与路径一致性，按 `permanent` 标志移入回收站或直接永久删除 $\rightarrow$ 核验已删除项从 `Arena` 原地摘除并冒泡更新容量 $\rightarrow$ `< 15ms` 重跑 `cleaner::analyze()` $\rightarrow$ 写入 `lastNotice: {"freedBytes": ..., "deletedCount": ..., "skippedCount": ..., "permanent": false}` 并推送 `page.notify`！ |

---

## 6. 分阶段实施路线与验收清单

### Phase 1：Rust 智能清理引擎与保护锁（`src/cleaner/`）
- **任务**：
  1. 在 `Cargo.toml` 启用 `windows-sys` 的 `Win32_System_Diagnostics_ToolHelp` 与 `Win32_System_Registry`。
  2. 实现 `process.rs`、`protect.rs`、`anchors.rs`（含 `libraryfolders.vdf` 解析与微信 `3ebffe94.ini` 解析）。
  3. 实现 `rules.rs`（覆盖第 3.2 节全部 4 大类规则 + Chromium 通杀 + `CACHEDIR.TAG` + 1 小时冷却窗 + 子树防重复计费）与 `large_files.rs`（Top-150 最小堆 + `.vhdx` 保护打标）。
- **验收**：编写 `cargo test` 覆盖：
  - 构造模拟 `steamapps` + `appmanifest_100.acf` + `shadercache/100` & `shadercache/999`，验证 `999` 精准命中已卸载残留、`100` 命中普通着色器；
  - 构造带 `Cargo.toml` 的 `target` 与不带 `Cargo.toml` 的普通业务目录 `target`，验证只命中前者；
  - 构造含 `WeChat Files\wxid_1\FileStorage\Cache` 与 `Msg\ChatMsg.db`，验证仅命中 `Cache` 且 `Msg` 命中保护锁；
  - 构造刚创建 5 秒的临时文件与修改时间设为 3 小时前的临时文件，验证冷却窗精准跳过前者；
  - 验证同一子树绝不被两条规则重复计入容量。

### Phase 2：批量回收站事务与轻量空间切片（`src/ops/recycle.rs`、`src/layout/`、`src/state/`）
- **任务**：
  1. 实现 `items.trashBatch` 单次 `IFileOperation` 事务与 `EmptyChildren`（保留外层目录壳、仅删子项）逻辑及部分占用容错。
  2. 实现 `src/layout/sunburst.rs`（前 2 层扇区）与精简版 `src/layout/treemap.rs`（百分比归一化坐标）。
  3. 改造 `src/state/{view,actions,jobs}.rs` 输出第 5.1 节 v2 `pageState`，并验证序列化体量严格 `< 480 KiB`。
- **验收**：
  - 单元测试验证对临时目录执行 `EmptyChildren` 清理后，内部子文件进入回收站、外层目录本身仍存在，且 `Snapshot` 父目录容量即时准确扣减；
  - 尝试向 `items.trashBatch` 传入 `C:\Windows\System32` 被安全护栏直接拒绝。

### Phase 3：React 19 + Vite 6 前端重构与 `build.ps1` 集成（`web/`）
- **任务**：
  1. 参照 `F:\Projects\quailcrate-music\web` 初始化 React 19 + TS + Vite 6 + `lucide-react` 工程与 `stripCrossOrigin()` 配置。
  2. 完整接入 `applyHostTheme()` 与 `DEV_SAMPLE_STATE`（确保 `pnpm --dir web dev` 浏览器直接可交互预览）。
  3. 严格对照 `docs/ui-prototype.html` 实现 4 大视图、顶部五段式全景条、60fps 纯 SVG 环形图 / 扁平方块图切换、跨视图底部清理坞与回收站确认弹窗。
  4. 更新 `plugin.json`、`locales/{zh-CN,en-US}.json` 与 `build.ps1`（先编译 React 前端到 `target/stage/web`，再编 Rust Release DLL，最后打包干净产物至 `target/package/superquail.diskstat`）。
- **验收**：
  - `pnpm --dir web run build` 零 TS 报错、生成的 `index.html` 不含 `crossorigin` 与内联 `<script>`/`style=`；
  - `.\build.ps1` 一键产出可直接安装到 QuailCrate 的完整插件包；
  - 在 QuailCrate 真实深色/浅色主题切换下无视觉割裂，扫描、跨视图勾选、批量移入回收站及盘符余量实时刷新全链路闭环通过。
