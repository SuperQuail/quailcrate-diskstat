# QuailCrate 磁盘空间可视化分析插件（Rust 版）工程设计规范

> **文档用途**：本规范面向工程实现 AI / 研发工程师，提供可直接落地编码的完整架构、数据结构、Windows 内核/NTFS 扫描优化、C ABI 内存安全契约、现代工作台 UI 规范、前后端 JSON 协议与验收标准。  
> **架构前提**：严格遵守 QuailCrate「只做壳、不扩充宿主 OS 代理」原则，**对 Go 宿主保持零代码修改**，以独立全权限原生插件（`runtime: "dll"`, `abiVersion: 2`）+ 包内 WebView2 应用页（`PAGES`）形态交付。

---

## 1. 宿主硬性边界与协议红线（编码前必读）

宿主在 Go 侧（`internal/plugins/validate.go`、`pluginapi/v2/pages.go`、`internal/pluginapps/pages.go`）实施了严格的协议校验，违反任意一条都会导致请求被宿主直接拒绝或插件停用：

> [!IMPORTANT]
> 1. **消息与快照体积硬限**：
>    - 管道单帧总上限：`MaxMessageSize = 4 MiB`。
>    - 应用页状态快照上限：**`data.pageState <= 512 KiB`**（`524,288` 字节，且顶层必须是合法 UTF-8 JSON Object `{...}`）。**严禁将全量文件树序列化进 `pageState`**，必须在 Rust 侧裁剪为当前视口切片。
>    - 应用页交互参数与回执上限：**`args <= 64 KiB`**、**`data.pageReply <= 64 KiB`**、**`page.notify.detail <= 64 KiB`**（顶层均须为 JSON Object `{...}`）。
> 2. **只读操作禁止附带副作用**：
>    - 当 `op` 为 `"tab_state"`、`"widget_state"`、`"search"`、`"stop"` 时，响应中的 `data.actions` 和 `data.state` **必须为空/省略**（否则宿主报 `read-only operation cannot return effects`）。
>    - 带 `page` 字段的 HTML 应用页在响应 `op: "tab_state"` 时，**必须返回非空 `data.pageState`，且 `data.view` 必须省略（`None`）**。
> 3. **单次同步调用 2 秒死线（`invocationTimeout = 2s`）**：
>    - 宿主对每次 `quailcrate_invoke` 施加 2 秒超时。所有磁盘枚举、目录重扫、Shell 删除操作**严禁阻塞 `quailcrate_invoke`**（小操作或弹窗放后台线程，磁盘扫描放工作线程池，通过 `quailcrate_bind_host` 异步回调通知宿主刷新）。
> 4. **标识符（ID）合法性正则**：
>    - 所有 `tabId`、`widgetId`、`commandId`、`pageActions` 操作名、前端 `requestId`、v2 控件 `id` 均须匹配：`^[a-zA-Z0-9][a-zA-Z0-9_-]*(\.[a-zA-Z0-9][a-zA-Z0-9_-]*)*$`，长度 `1..=128`。
> 5. **WebView2 严格 CSP 安全策略**：
>    - 宿主强制注入响应头：`default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'none'; worker-src 'none'`。
>    - **前端四禁**：禁止 `<script>...</script>` 内联脚本；禁止 HTML 标签上的 `style="..."` 或 `onclick="..."` 内联属性（注意 JS 中也不能写 `el.setAttribute('style', ...)`，动态定位/分栏宽度请改用 CSS Custom Properties `el.style.setProperty` 验证或直接用 `<canvas>` 绘制区域）；禁止 `new Worker()`；禁止 `fetch()` 外部或本地 URL（通信唯一通道为宿主预注入的 `window.quailcrate`）。

---

## 2. 工程目录结构与编译配置

第三方/独立仓库命名空间采用 `superquail.diskstat`（若作为官方内置随包插件则改为 `quailcrate.diskstat`）。

```text
quailcrate-diskstat/
├── plugin.json                     # 插件清单 (schemaVersion: 2, runtime: "dll", abiVersion: 2)
├── Cargo.toml                      # Rust cdylib 工程配置
├── .cargo/
│   └── config.toml                 # MSVC x64 + 静态 CRT 配置（零外部运行库依赖）
├── locales/
│   ├── zh-CN.json                  # 简体中文词条
│   └── en-US.json                  # 英文词条
├── assets/
│   └── icon.png                    # 插件图标
├── src/
│   ├── lib.rs                      # C ABI 导出符号、HeapAlloc/HeapFree 内存管理、catch_unwind
│   ├── protocol.rs                 # 对齐 QuailCrate v1/v2 的请求/响应/通知 Serde 模型
│   ├── state.rs                    # 全局会话状态机、代次锁、250ms 通知节流器、视图投影组装
│   ├── vfs/
│   │   ├── mod.rs
│   │   ├── arena.rs                # 56B 定长 FileNode 连续池 + 4MB 分页 PagedStringArena
│   │   └── ext_table.rs            # 大小写无关扩展名驻留字典 + Top-N 聚合 + 现代语义分类色板
│   ├── scanner/
│   │   ├── mod.rs                  # 扫描协调器、CancelToken、分片线性归并与自底向上归约
│   │   ├── media_probe.rs          # IOCTL 磁盘介质探测（NVMe / SATA SSD / HDD / USB 并发自适应）
│   │   ├── nt_enum.rs              # NtQueryDirectoryFile 64KB 大缓冲直读 + FindFirstFileExW 回退
│   │   └── filter.rs               # 重解析点防环、OneDrive 云文件免唤醒识别、FileId 硬链接去重
│   ├── layout/
│   │   └── treemap.rs              # Squarified 正方化矩形分割、自适应亚像素剪枝、微立体光影参数递推
│   └── ops/
│       └── shell.rs                # STA 线程执行器、盘符枚举、IFileOpenDialog、IFileOperation 回收站、Explorer 定位、子树局部重扫
└── web/
    ├── index.html                  # 现代工作台 HTML 骨架（引用同目录 styles.css 与 app.js）
    ├── styles.css                  # Windows 11 / Fluent 风格深浅色主题与圆角卡片布局样式
    ├── app.js                      # window.quailcrate 桥接、路径面包屑、虚拟目录导航栏、类型胶囊筛选、悬浮动作坞
    └── treemap_canvas.js           # 双层 Canvas（底图微立体柔和着色 + 顶层 60fps 交互高亮层 + O(1) 命中拾取）
```

### 2.1 `Cargo.toml` 标准配置

```toml
[package]
name = "quailcrate-diskstat"
version = "0.1.0"
edition = "2024"

[lib]
name = "diskstat"
crate-type = ["cdylib"]

[dependencies]
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
parking_lot = "0.12"
crossbeam-deque = "0.8"
rustc-hash = "2.0"
bitflags = "2.6"

[dependencies.windows-sys]
version = "0.59"
features = [
    "Win32_Foundation",
    "Win32_Security",
    "Win32_Storage_FileSystem",
    "Win32_System_Com",
    "Win32_System_IO",
    "Win32_System_Ioctl",
    "Win32_System_Memory",
    "Win32_System_Threading",
    "Win32_System_WindowsProgramming",
    "Win32_UI_Shell",
    "Win32_UI_Shell_Common",
]

[profile.release]
opt-level = 3
lto = "thin"
codegen-units = 1
strip = "symbols"
panic = "unwind" # 必须保持 unwind 以便在 extern "C" 入口用 catch_unwind 拦截异常
```

### 2.2 `.cargo/config.toml`（静态链接 VC 运行时）

```toml
[build]
target = "x86_64-pc-windows-msvc"

[target.x86_64-pc-windows-msvc]
rustflags = ["-C", "target-feature=+crt-static"]
```

### 2.3 `plugin.json` 清单定义

```json
{
  "schemaVersion": 2,
  "hostApiVersion": 2,
  "uiVersion": 2,
  "id": "superquail.diskstat",
  "name": "Disk Space Analyzer",
  "description": "Fast visual disk space analyzer and storage cleanup workspace.",
  "version": "0.1.0",
  "runtime": "dll",
  "entry": "diskstat.dll",
  "platform": "windows-amd64",
  "abiVersion": 2,
  "icon": "assets/icon.png",
  "contributes": [
    "appTabs",
    "widgets",
    "commands",
    "tray",
    "quailcrate.search.provider"
  ],
  "permissions": [],
  "localizations": {
    "zh-CN": {
      "name": "磁盘空间分析",
      "description": "高速磁盘占用可视化分析与大文件空间清理工具"
    },
    "en-US": {
      "name": "Disk Space Analyzer",
      "description": "Fast visual disk space analyzer and storage cleanup workspace."
    }
  }
}
```

---

## 3. C ABI 边界与线程安全设计（`src/lib.rs`）

### 3.1 消除 `quailcrate_free` 未定义行为（UB）的精确方案
宿主头文件 `quailcrate_plugin.h` 中 `quailcrate_free(uint8_t *response)` **不传递缓冲区长度与容量**。严禁将 Rust `Vec<u8>` 或 `Box<[u8]>` 裸指针直接泄漏给宿主后尝试用 `Vec::from_raw_parts` 释放。必须统一使用 **Win32 进程默认堆（`GetProcessHeap` + `HeapAlloc` / `HeapFree`）**：

```rust
use std::panic::{self, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapAlloc, HeapFree};

pub type HostNotifyFn = unsafe extern "C" fn(notification: *const u8, length: u32) -> i32;
static HOST_NOTIFY: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());

#[unsafe(no_mangle)]
pub extern "C" fn quailcrate_abi_version() -> u32 {
    2
}

#[unsafe(no_mangle)]
pub extern "C" fn quailcrate_bind_host(notify: Option<HostNotifyFn>) {
    let ptr = notify.map(|f| f as *mut ()).unwrap_or(ptr::null_mut());
    HOST_NOTIFY.store(ptr, Ordering::Release);
}

pub fn notify_host_raw(json_bytes: &[u8]) -> bool {
    if json_bytes.is_empty() || json_bytes.len() > (4 << 20) {
        return false;
    }
    let raw = HOST_NOTIFY.load(Ordering::Acquire);
    if raw.is_null() {
        return false;
    }
    let func: HostNotifyFn = unsafe { std::mem::transmute(raw) };
    unsafe { func(json_bytes.as_ptr(), json_bytes.len() as u32) == 0 }
}

unsafe fn alloc_host_buffer(bytes: &[u8], out_ptr: *mut *mut u8, out_len: *mut u32) -> i32 {
    let len = bytes.len();
    let alloc_size = len.max(1);
    let heap = unsafe { GetProcessHeap() };
    let buf = unsafe { HeapAlloc(heap, 0, alloc_size) } as *mut u8;
    if buf.is_null() {
        return -1;
    }
    if len > 0 {
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), buf, len) };
    }
    unsafe {
        *out_ptr = buf;
        *out_len = len as u32;
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn quailcrate_invoke(
    request: *const u8,
    request_length: u32,
    response: *mut *mut u8,
    response_length: *mut u32,
) -> i32 {
    if request.is_null() || response.is_null() || response_length.is_null() {
        return -1;
    }
    let req_slice = unsafe { std::slice::from_raw_parts(request, request_length as usize) };
    let result = panic::catch_unwind(AssertUnwindSafe(|| crate::state::dispatch(req_slice)));
    let payload = match result {
        Ok(bytes) => bytes,
        Err(_) => br#"{"requestId":"","ok":false,"error":{"code":"internal_panic","message":"native plugin panicked"}}"#.to_vec(),
    };
    unsafe { alloc_host_buffer(&payload, response, response_length) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn quailcrate_free(response: *mut u8) {
    if !response.is_null() {
        unsafe {
            let heap = GetProcessHeap();
            let _ = HeapFree(heap, 0, response as *const _);
        }
    }
}
```

### 3.2 Shell COM STA 专用辅助线程模型（`src/ops/shell.rs`）
`QuailCrateNative.exe` 的主分发循环位于普通管道工作线程上，未初始化 STA 消息泵。凡涉及 Windows Shell 接口（`IFileOpenDialog` 选文件夹、`IFileOperation` 移入回收站、`SHOpenFolderAndSelectItems` 资源管理器选中文件），必须投递至专用单线程 STA Worker（或按需拉起短生命周期线程，内调 `CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32)` 并在退出时 `CoUninitialize()`）。
- 注意：原生目录选择框和回收站确认耗时可能超过 2 秒！因此前端发送 `scan.pickFolder` 或 `item.trash` 时，`quailcrate_invoke` 应**立即返回 `pageReply: {"accepted": true}`**，由后台 STA 线程弹出系统对话框或执行回收站移动，完成后通过 `notify_host({"type": "page.notify", "tabId": "analyzer"})` 推送最新状态快照。

---

## 4. 紧凑文件系统内存池设计（`Arena VFS`：`src/vfs/`）

### 4.1 56 字节定长节点结构（Cache-Line 友好）

```rust
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[repr(transparent)]
pub struct NodeId(pub u32);

impl NodeId {
    pub const NONE: Self = Self(u32::MAX);
    #[inline]
    pub fn index(self) -> Option<usize> {
        (self != Self::NONE).then_some(self.0 as usize)
    }
}

bitflags::bitflags! {
    #[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
    #[repr(transparent)]
    pub struct NodeFlags: u16 {
        const IS_DIR          = 1 << 0;
        const IS_REPARSE      = 1 << 1; // 符号链接 / 目录联接 / 卷挂载点（禁止递归）
        const IS_CLOUD_ONLY   = 1 << 2; // OneDrive / 云端未落盘或按需召回文件
        const IS_COMPRESSED   = 1 << 3; // NTFS 透明压缩或稀疏文件
        const IS_HARDLINK_DUP = 1 << 4; // 同一卷内重复硬链接（alloc_size 不重复计入父级）
        const ACCESS_DENIED   = 1 << 5; // 权限受限无法枚举的子目录
        const IS_PSEUDO_FREE  = 1 << 6; // <Free Space> 伪节点
        const IS_PSEUDO_UNK   = 1 << 7; // <Unknown> 伪节点
        const IS_DELETED      = 1 << 8; // 已被局部清理摘除的墓碑标记
    }
}

#[derive(Clone, Debug)]
#[repr(C)]
pub struct FileNode {
    pub parent: NodeId,         // 4B
    pub first_child: NodeId,    // 4B: 按 alloc_size 降序排列的子链表头
    pub next_sibling: NodeId,   // 4B: 下一兄弟节点
    pub name_ref: u32,          // 4B: PagedStringArena 句柄（高 10 位块号 + 低 22 位块内偏移）
    pub logical_size: u64,      // 8B: 文件逻辑字节数（目录则为子树汇总）
    pub alloc_size: u64,        // 8B: 磁盘真实物理占用字节数（布局与排序唯一依据）
    pub mtime_unix: i64,        // 8B: 最后修改时间（Unix 秒）
    pub subtree_files: u32,     // 4B: 子树包含文件总数
    pub subtree_dirs: u32,      // 4B: 子树包含子目录总数
    pub name_len: u16,          // 2B: UTF-8 名称字节数
    pub ext_id: u16,            // 2B: 扩展名字典下标
    pub flags: NodeFlags,       // 2B: 属性位掩码
    pub _reserved: u16,         // 2B
}

const _: () = assert!(std::mem::size_of::<FileNode>() == 56);
```

### 4.2 分页字符串池（`PagedStringArena`）—— 杜绝大内存翻倍重分配
若使用单个连续 `Vec<u8>` 存储 200 万个文件名（约 40 MB），`Vec` 扩容时会出现瞬时双倍内存峰值并伴随长耗时拷贝。
- **设计**：采用固定 **4 MiB Slab 分页** `Vec<Box<[u8; 4 * 1024 * 1024]>>`。
- `name_ref: u32` 编码：高 10 位表示页号（最多 1024 页 = 4 GiB 字符串池），低 22 位表示 4 MiB 页内字节偏移，搭配 `name_len: u16` 即可 $O(1)$ 无分支切出 `&str`。
- **路径按需回溯拼接**：节点自身只存本级 `FileName`（不存完整路径！节省 80% 内存）。需要完整路径（如悬停详情、Explorer 定位、删除校验）时，从当前 `NodeId` 沿 `parent` 链回溯到根收集片段逆序拼接即可（深度通常 `< 32`，耗时 `< 1 μs`）。

---

## 5. 工业级 Windows/NTFS 扫描引擎与 8 项核心优化（`src/scanner/`）

```mermaid
flowchart TB
    Start["scan.start(root_path)"] --> Probe["1. 介质探测 (IOCTL_STORAGE_QUERY_PROPERTY)<br/>判定 NVMe(8T) / SATA SSD(4T) / HDD或USB(2T)"]
    Probe --> Pool["2. 启动 Worker 线程组 (BELOW_NORMAL 优先级)<br/>Crossbeam 本地 LIFO + 跨线程 FIFO Steal"]
    Pool --> Enum["3. NtQueryDirectoryFile (64KB 对齐缓冲)<br/>一次内核调用直取 FileName + AllocationSize + ReparseTag + FileId"]
    Enum --> Filter["4. 零副作用过滤矩阵<br/>防环(Mount/Symlink) · 免唤醒(OneDrive Cloud) · 硬链接标记"]
    Filter --> Shard["5. 线程私有 WorkerShard 无锁写入<br/>每 256 项原子更新全局扫描进度计数器"]
    Shard --> Merge["6. 线性偏移重定位归并 + FileId 硬链接去重<br/>+ 自底向上拓扑归约与兄弟链表归并排序"]
    Merge --> Pseudo["7. GetDiskFreeSpaceExW 差值核算<br/>挂载 <Unknown> 与 <Free Space> 伪节点"]
    Pseudo --> Ready["8. 原子替换 Arc<VfsSnapshot> + 立即触发 page.notify"]
```

### 优化 1：存储介质硬件感知自适应并发（`media_probe.rs`）
机械硬盘（HDD）和低速 USB 盘在 8 线程并发随机读目录时磁头剧烈寻道，性能反而比单/双线程慢 5～10 倍；而 NVMe SSD 需要 6～8 线程才能吃满队列深度（QD）。
- **免管理员权限探测方法**：
  1. 从目标根路径提取卷设备名（如 `\\.\C:`），以 **`dwDesiredAccess = 0`**（零读写权限，普通用户 100% 成功！）调用 `CreateFileW` 获取卷句柄。
  2. 调用 `DeviceIoControl` 查询 `IOCTL_STORAGE_QUERY_PROPERTY`：
     - 查 `StorageAdapterProperty` 获取 `BusType`（识别 `BusTypeNvme = 17`、`BusTypeUsb = 7`、`BusTypeSata = 11`）；
     - 查 `StorageDeviceSeekPenaltyProperty` 获取 `IncursSeekPenalty: bool`。
  3. **并发度决策表**：
     - `IncursSeekPenalty == true`（HDD）：**`2` 线程**；
     - `BusType == BusTypeUsb` 且无寻道惩罚（外置 USB SSD/U盘）：**`4` 线程**；
     - `BusType == BusTypeNvme`：**`min(available_parallelism, 8)` 线程**；
     - 其他本地 SSD / 虚拟磁盘：**`min(available_parallelism, 6)` 线程**；
     - 网络映射盘 / UNC 路径（`GetDriveTypeW == DRIVE_REMOTE`）：**`4` 线程**（掩盖 SMB 往返延迟但避免打死 NAS）。

### 优化 2：`NtQueryDirectoryFile` 64 KiB 大缓冲内核批量直读（`nt_enum.rs`）
标准库 `std::fs::read_dir` 无法直接拿到磁盘物理簇分配大小（若对 150 万个文件逐一补调 `GetCompressedFileSizeW`，仅额外打开/查询路径就要多花 8～15 秒！）。
- **主路径（NT 原生批量枚举）**：
  1. 运行时通过 `GetModuleHandleW(w!("ntdll.dll"))` + `GetProcAddress` 动态绑定 `NtQueryDirectoryFile`。
  2. 使用 `CreateFileW` 打开目录句柄：
     - `dwDesiredAccess = FILE_LIST_DIRECTORY | SYNCHRONIZE`
     - `dwShareMode = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`
     - `dwFlagsAndAttributes = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT`
  3. 每个 Worker 线程复用一块预分配的 **64 KiB 16 字节对齐缓冲区**（`#[repr(align(16))] struct AlignedBuf([u8; 65536])`），循环调用 `NtQueryDirectoryFile` 请求 `FileIdBothDirectoryInformation`（信息类 `37`）：
     - **`EndOfFile` (`i64`)**：直接为逻辑文件大小 `logical_size`；
     - **`AllocationSize` (`i64`)**：直接为 NTFS 磁盘物理分配大小 `alloc_size`（天然准确反映稀疏文件、NTFS 压缩文件、空洞文件与未落盘云文件的真实磁盘占用！）；
     - **`FileAttributes` (`u32`)**：文件属性掩码；
     - **`EaSize` (`u32`)**：当 `FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0` 时，Windows 内核直接在该字段返回 **`ReparseTag`**，**无需再次打开文件调 `FSCTL_GET_REPARSE_POINT`**；
     - **`FileId` (`i64`)**：卷内唯一 64 位文件引用号，直接用于硬链接去重！
- **自动兼容回退路径**：
  若极少数非标准文件系统驱动对 `FileIdBothDirectoryInformation` 返回 `STATUS_INVALID_INFO_CLASS` 或 `STATUS_NOT_SUPPORTED`，当前卷自动无缝降级为 `FindFirstFileExW(pattern, FindExInfoBasic, ..., FindExSearchNameMatch, null, FIND_FIRST_EX_LARGE_FETCH)`。

### 优化 3：超长路径前缀（`\\?\`）与 UTF-16 原地缓冲栈复用
- Windows 深层构建缓存（如 Rust `target`、前端 `node_modules`、Docker 层目录）极易突破 `260` 字符 `MAX_PATH`。所有传给 Win32 API 的路径统一规范化为宽字符扩展前缀：
  - 本地盘符：`C:\foo` → `\\?\C:\foo`
  - UNC 共享：`\\server\share\foo` → `\\?\UNC\server\share\foo`
- Worker 线程内维护一个可复用的 `Vec<u16>` 路径栈：进入子目录时 `push` 子目录名，枚举完 `truncate` 回父目录长度，遍历百万文件**零 `PathBuf` 堆分配**，文件名仅在写入 `PagedStringArena` 时用 `String::from_utf16_lossy` 转一次 UTF-8。

### 优化 4：重解析点防环与云盘免唤醒过滤矩阵（`filter.rs`）

枚举目录项时必须严格按以下顺序判定（**零副作用铁律：绝不挂死、绝不环路、绝不触发云盘下载**）：

| 检测条件 | 分类语义 | 处理动作 |
| --- | --- | --- |
| 文件名为 `"."` 或 `".."` | 伪目录项 | 直接跳过 |
| 含 `FILE_ATTRIBUTE_REPARSE_POINT` 且目录，且 `ReparseTag` 为 `IO_REPARSE_TAG_MOUNT_POINT (0xA0000003)` 或 `IO_REPARSE_TAG_SYMLINK (0xA000000C)` | 目录联接（Junction）、跨卷挂载点、符号链接 | 记录节点并打标 `IS_DIR \| IS_REPARSE`，`alloc_size = 0`，**严禁入队递归遍历**（防止 `C:\Users\All Users` 等兼容联接死循环或把挂载到空目录的 D 盘算进 C 盘） |
| `ReparseTag & 0xFFFF0000 == 0x90000000` (`IO_REPARSE_TAG_CLOUD*`) 或属性含 `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS (0x00400000)` / `FILE_ATTRIBUTE_RECALL_ON_OPEN (0x00040000)` / `FILE_ATTRIBUTE_OFFLINE` | OneDrive / iCloud / 企业网盘占位文件或目录 | 打标 `IS_CLOUD_ONLY`。若为文件：直接采用目录项中的 `AllocationSize`（纯云端文件为 `0`，部分缓存文件为实际落盘大小），**绝不打开文件本身**；若为云同步目录（如 OneDrive 文件夹）：允许正常 `FILE_LIST_DIRECTORY \| FILE_FLAG_OPEN_REPARSE_POINT` 列目录（列目录不会触发文件内容下载） |
| `ReparseTag == IO_REPARSE_TAG_DEDUP (0x80000013)` | Windows Server 数据去重文件 | 按常规文件采用 `AllocationSize` 统计 |
| `ReparseTag == IO_REPARSE_TAG_APPEXECLINK (0x8000001B)` 或 `IO_REPARSE_TAG_WCI*` | Windows Store 应用执行别名 / 容器重解析点 | 记录叶节点，`alloc_size = 0`，不递归 |
| 目录打开返回 `ERROR_ACCESS_DENIED` / `STATUS_ACCESS_DENIED` | 系统保护目录（如 `System Volume Information`） | 在该目录节点打标 `ACCESS_DENIED`（UI 显示小锁图标提示权限受限），不中断扫描，其隐藏容量将自动归入盘符根下的 `<Unknown>` 伪节点 |

### 优化 5：无锁线程分片收集（Lock-Free Sharding）+ LIFO/FIFO 混合工作窃取
1. **队列拓扑**：
   - 每个扫描线程拥有一个 `crossbeam_deque::Worker::new_lifo()` 本地双端队列，共享一个全局 `Injector<DirJob>` 和其他线程的 `Stealer<DirJob>`。
   - **本地 LIFO**：线程自己刚扫出来的子目录压入本地栈顶并优先弹出处理——保证目录访问局部性与 NTFS `$MFT` 缓存命中率最高。
   - **跨线程 FIFO 窃取**：当某线程耗尽本地队列时，从其他繁忙线程队列底部（最早入队的**浅层大目录**，如 `C:\Windows`、`C:\Users`、`C:\Program Files`）窃取一整个大子树，窃取次数极少却能完美负载均衡！
   - **在途任务计数（Termination Detection）**：维护全局 `in_flight_dirs: AtomicUsize`。根目录入队时置 `1`；每当发现一个待递归子目录先 `fetch_add(1, Relaxed)` 再入队；每处理完一个目录最后 `fetch_sub(1, AcqRel)`——归零瞬间唤醒协调器结束扫描，无需复杂屏障。
2. **零锁分片写入（`WorkerShard`）**：
   - 每个线程把生成的节点写入私有的 `Vec<ShardNode>` 与私有 `PagedStringArena`，由于父目录可能是从别的线程偷来的，子目录 `DirJob` 携带全局逻辑目录令牌 `DirToken { shard_id: u16, local_idx: u32 }`。
   - 所有线程退出后，主协调线程按分片前缀和（Prefix Sum）一次性计算各分片的全局 `NodeId` 起始偏移，在内存中并行修正 `parent` 下标并重建父子链表——**百万节点归并耗时 `< 35 ms`**。

### 优化 6：零额外系统调用的 NTFS 硬链接去重
`C:\Windows\WinSxS` 与 `pnpm store` 大量使用硬链接，若重复累加，统计出的占用可能比物理硬盘还大几十 GB。
- 在归并阶段维护一个预分配容量的 `FxHashSet<u64>`（Key 为非零 `FileId`；仅对 `FileId != 0` 且非目录项生效）：
  - 首次插入成功：正常保留其 `alloc_size`；
  - 插入返回 `false`（已存在同一物理文件）：给当前节点打上 `NodeFlags::IS_HARDLINK_DUP`，保留其 `logical_size` 供属性查看，但**将其 `alloc_size` 置为 `0`**，从而不向祖先目录重复虚增物理占用，也不在 Treemap 中画出虚假的重复大色块。

### 优化 7：后台线程 QoS 优先级与 `< 15ms` 极速中断
- 扫描 Worker 启动时调用 `SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL)`（注意：**不要**调用 `PROCESS_MODE_BACKGROUND_BEGIN`，后者会把 Windows I/O 优先级压到 `IoPriorityVeryLow` 导致扫描慢十倍；仅调低 CPU 线程调度优先级即可让前台 UI 丝滑无感且吃满磁盘空闲带宽）。
- 维护 `CancelToken(Arc<AtomicBool>)`：在每个 `DirJob` 出队前、以及每次 `NtQueryDirectoryFile` 64 KiB 批次循环末尾检查 `cancel.load(Ordering::Relaxed)`。一旦用户点「取消」、切换盘符或宿主触发 `op: "stop"`，置位 `true` 并 `join` 线程组，保证 15 ms 内干净停机释放句柄。

### 优化 8：自底向上单遍归约排序与 `<Unknown>` / `<Free Space>` 核算
1. **后序汇总与兄弟链表排序**：
   - 从根节点生成 BFS 层序数组，**逆序（从最深层向根）** 遍历所有目录节点：
     - 累加直接子节点的 `alloc_size`、`logical_size`、`subtree_files`、`subtree_dirs`；
     - 将该目录的所有子节点按 `(alloc_size DESC, logical_size DESC, name ASC)` 排序后串接为 `first_child -> next_sibling` 单向链表。
   - 同时统计全局扩展名表 `ExtTable`（跳过目录、伪节点及 `IS_HARDLINK_DUP` 节点的物理重复计费）。
2. **盘符级容量闭环核算（仅当扫描目标为盘符根目录如 `C:\` 时生效；子文件夹扫描不挂伪节点）**：
   - 调用 `GetDiskFreeSpaceExW(w!("C:\\"), &mut free_avail, &mut total_bytes, &mut total_free)`。
   - 计算已用物理空间 `used_bytes = total_bytes.saturating_sub(total_free)`。
   - 计算未明空间 `unknown_bytes = used_bytes.saturating_sub(scanned_root_alloc_size)`（涵盖 `$MFT` 元数据保留区、卷影副本 System Restore、`System Volume Information` 等当前用户令牌不可读的系统空间）。
   - 创建 `<Free Space>`（`IS_PSEUDO_FREE`, `alloc_size = total_free`）与 `<Unknown>`（`IS_PSEUDO_UNK`, `alloc_size = unknown_bytes`）两个节点存入 `Snapshot`，根据视图开关 `show_free` / `show_unknown` 动态决定是否纳入目录树与 Treemap 总分母。

---

## 6. 现代工作台 UI/UX 视觉规范与空间矩阵（Treemap）算法

### 6.1 现代界面布局与美学准则（严禁做成传统复古多栏密集表格风）

前端界面必须契合 **QuailCrate / Windows 11 现代桌面效率工具视觉语言**（圆角分层卡片、充足呼吸感留白、微边框、克制的低饱和语义色板），**严禁采用早期桌面工具那种“上下硬分割条 + 密集灰底网格线表格 + 高饱和纯红纯绿刺眼色块”的陈旧布局**：

1. **整体骨架（现代左右主从工作台 + 顶部一体化导航栏）**：
   - **顶部指挥栏（Top Command Header）**：
     - 左侧：圆角盘符切换胶囊（显示卷标、总线徽标如 `NVMe` 和迷你占用环）+「选择文件夹」图标按钮 + **可交互层级面包屑导航（Interactive Breadcrumb Pills）**（点击任意父级胶囊即可平滑回退视图）。
     - 右侧：**三段式容量胶囊条（Segmented Storage Bar）**（直观区分「已扫描文件」「系统保留/未明空间」「可用空间」比例）+ 过滤开关菜单（显隐可用空间、硬链接去重）。
   - **左侧：现代目录导航侧栏（Directory Explorer Sidebar，占宽约 34%～38%，支持拖拽调宽）**：
     - 摒弃传统多列生硬网格表！每个目录/文件行采用**单行/双行富信息卡片项**：左侧类型圆角图标 + 名称 + 右对齐紧凑容量字样（如 `84.2 GB`），行底内嵌一条 **2px～4px 柔和圆角占比进度条**，悬停柔和底色过渡。
   - **右侧主舞台：空间矩阵视图卡片（Interactive Treemap Stage，占宽约 62%～66%）**：
     - 舞台顶部内嵌一排**水平文件类型胶囊筛选条（Semantic Category / Extension Chips）**：显示前 6～8 大占用后缀或语义分类（如 `虚拟机/镜像 .vhdx`、`视频媒体 .mp4`、`开发依赖/缓存`、`压缩归档`、`其他`）及彩色圆点，点击某胶囊即在画布中聚光灯高亮同类文件；右侧带「全部类型排行」弹出抽屉入口。
     - 舞台中央为圆角包裹的双层 `<canvas>` 空间矩阵画布。
     - 舞台底部内嵌**悬浮选中项操作坞（Floating Inspector & Action Dock）**：选中任意目录或色块时优雅浮现，展示完整路径、物理占用 vs 逻辑大小、属性徽章（如 `云端占位` / `压缩` / `硬链接`），并提供一键按钮：**「在资源管理器中显示」「复制路径」「重扫此目录」「移入回收站」**。
2. **现代低饱和语义调色板（Semantic Harmonious Palette）**：
   - 严禁使用刺眼的 `#FF0000` / `#00FF00` / `#0000FF` 原色！
   - 在 `ext_table.rs` 中按文件语义分组映射和谐色相（深浅色主题自适应明度）：
     - 虚拟磁盘/容器镜像（`.vhdx`, `.vmdk`, `.iso`, `.wsl`）：琥珀珊瑚 `#E06C53`
     - 视频与音频媒体（`.mp4`, `.mkv`, `.mov`, `.flac`, `.wav`）：紫罗兰 `#8B6CEF`
     - 压缩包与安装包（`.zip`, `.7z`, `.rar`, `.msi`, `.exe`）：靛青蓝 `#4B8BF4`
     - 开发构建与二进制库（`.dll`, `.pdb`, `.lib`, `.rlib`, `.pak`, `.asar`）：青碧色 `#2AB3A6`
     - 图片与设计素材（`.png`, `.psd`, `.raw`, `.webp`, `.blend`）：玫瑰粉 `#DE639A`
     - 数据库与日志数据（`.db`, `.sqlite`, `.log`, `.parquet`, `.bak`）：暖金黄 `#D99B26`
     - 其他常规文件 / 未知空间 / 空闲空间：采用不同阶梯的中性蓝灰 `#64748B` / 斜纹微暗灰 `#334155` / 极浅半透明底色。

### 6.2 Rust 侧 Squarified 正方化布局与自适应剪枝（`src/layout/treemap.rs`）

为严守宿主 `data.pageState <= 512 KiB` 上限，Treemap 布局在 Rust 侧直接按前端画布的像素尺寸 `(width: f32, height: f32)` 计算并剪枝：

1. **长宽比优化分割（Squarified Layout）**：
   - 给定当前目录矩形 `Rect { x, y, w, h }` 与待排布的降序子节点序列（过滤掉 `alloc_size == 0` 的节点）：
   - 沿较短边方向逐个尝试把子节点加入当前行（Row Strip），计算行内最差长宽比 $\max(r / s, s / r)$；当加入下一个节点使最差长宽比恶化时，锁定当前行并切出剩余子矩形继续排布。
2. **柔和微立体光影参数递推（Soft Micro-Cushion Shading）**：
   - 采用克制的抛物面光影参数以呈现**现代微立体扁平卡片质感**（避免传统软件夸张的凸起塑料泡感）：根节点初始参数 `Ridge { ax: 0.0, bx: 0.0, ay: 0.0, by: 0.0 }`，**柔和高度系数取 $H_0 = 0.26$，层衰减因子 $f = 0.72$**。
   - 每进入深度为 $d$ 的非空节点矩形 $[x_1, x_2] \times [y_1, y_2]$，令 $h_d = H_0 \cdot f^d$，沿 $x, y$ 两轴叠加微拱斜率（注意判断 `x2 > x1` 且 `y2 > y1`）：
     $$a'_x = a_x - \frac{4 h_d}{x_2 - x_1}, \qquad b'_x = b_x + \frac{4 h_d (x_2 + x_1)}{x_2 - x_1}$$
     $$a'_y = a_y - \frac{4 h_d}{y_2 - y_1}, \qquad b'_y = b_y + \frac{4 h_d (y_2 + y_1)}{y_2 - y_1}$$
3. **两级自适应像素剪枝（铁保 `<= 512 KiB`）**：
   - **剪枝条件**：若当前节点是文件，**或者**其分配到的像素矩形 `w < min_side || h < min_side || (w * h) < min_area`，则不再展开其子节点，直接输出一个聚合矩形块（若是由子目录剪枝合并而成的块，`ext_id` 取其最大子项的主导扩展名或统一聚合色，前端点击仍能精确选中该子目录）。
   - **容量自检回路**：先以 `min_side = 2.0, min_area = 6.0` 生成矩形列表；若矩形总数 `> 2800`，立即以 `min_side = 3.0, min_area = 12.0` 重跑一次（若仍超则 `4.5`），确保矩形条数始终 `<= 2800` 条，序列化后的整个 `pageState` 恒在 **90 ～ 240 KiB** 安全区间内！

### 6.3 前端双层 Canvas 微立体着色与 $O(1)$ 拾取（`web/treemap_canvas.js`）

前端在 Treemap 舞台容器内叠放两张等尺寸 `<canvas>`：
1. **底层 `baseCanvas`（仅在 `rects` 切片变化或窗口 resize 时重绘一次）**：
   - 创建 `const img = ctx.createImageData(W, H); const buf32 = new Uint32Array(img.data.buffer);`
   - 同时创建一张等大索引表 **`const hitBuffer = new Int32Array(W * H).fill(-1);`**（存储每个像素对应的矩形下标 `rectIdx`！）。
   - 采用高环境光、低对比漫反射比例（使色块整体清透现代，无沉重黑边）：光源单位向量 $\mathbf{L} = [-0.57735, -0.57735, 0.57735]$，**环境光提高至 $I_a = 0.58$，漫反射强度控制在 $I_d = 0.44$**，并在较大矩形（宽高 `>= 6px`）的右/下边缘留 `1px` 背景间隙色以形成清晰的现代网格分割感。
   - 对每个矩形 `[nodeId, x, y, w, h, extId, flags, ax, bx, ay, by, shortName]`：
     遍历整数像素 `py in [y .. y+h)`, `px in [x .. x+w)`：
     - $n_x = -(2 a_x (px + 0.5) + b_x)$
     - $n_y = -(2 a_y (py + 0.5) + b_y)$
     - $\cos\theta = \frac{n_x L_x + n_y L_y + L_z}{\sqrt{n_x^2 + n_y^2 + 1}}$
     - $I = \min(1.06, I_a + I_d \cdot \max(0, \cos\theta))$
     - 将基础色 `(R, G, B)` 乘以 $I$ 打包为小端序 `0xFF000000 | (b << 16) | (g << 8) | r` 写入 `buf32[py * W + px]`，同时令 `hitBuffer[py * W + px] = rectIdx`。
   - 调用 `ctx.putImageData(img, 0, 0)` 一次性上屏（`1600×600` 耗时约 **6 ms**）。
2. **顶层 `overlayCanvas`（处理 60fps 聚光灯交互，零重算底图）**：
   - **鼠标移动拾取（`mousemove`）**：直接查 `const idx = hitBuffer[mouseY * W + mouseX]` —— **$O(1)$ 零遍历命中**！绘制柔和圆角高亮描边与跟随式磨砂信息气泡（Tooltip 显示 `shortName` 与格式化大小）。
   - **选中目录/文件聚光灯效果**：选中某节点时，在 `overlayCanvas` 对非选中区域铺一层 `rgba(0,0,0,0.28)` 柔暗遮罩，将选中矩形区域挖空提亮并描 `2px` 主题强调色圆角边框。
   - **类型胶囊联动高亮**：当点击顶部某文件类型胶囊（`extId = k`）时，`overlayCanvas` 直接过滤本地 `rects` 数组中 `r[5] === k` 的所有矩形批量提亮描边，**无需往返后端，0.3 ms 即时响应**！

---

## 7. 前后端状态机与精确 JSON 协议契约

### 7.1 通知节流与 `revision` 防冲突策略（极其关键）
宿主 `SendPageMessage` 要求前端携带的 `revision` 必须等于宿主当前最新快照修订号，否则消息会被判为过期而拒绝。
- **规则 1（扫描态节流）**：`phase == "scanning"` 期间，后台线程最多每 **250 ms** 发送一次 `{"type": "page.notify", "tabId": "analyzer"}`。扫描态前端界面仅开放 `scan.cancel` 按钮（若 `scan.cancel` 偶遇 `revision` 竞争被拒，前端在 `onState` 拿到新 `revision` 后自动重试一次 `scan.cancel`，幂等安全）。
- **规则 2（就绪态静默）**：扫描进入 `phase == "ready"` 后，后台线程**完全停止主动推送 `page.notify`**。所有 `revision` 演进完全由用户自己的点击操作驱动，彻底杜绝并发修订冲突。

### 7.2 `data.pageState` 标准快照结构（`<= 512 KiB`）

```json
{
  "phase": "ready",
  "locale": "zh-CN",
  "drives": [
    { "root": "C:\\", "label": "OS", "fs": "NTFS", "bus": "NVMe", "total": 1024209543168, "free": 312459083776 }
  ],
  "scan": {
    "targetPath": "C:\\",
    "zoomNodeId": 0,
    "zoomPath": "C:\\",
    "canZoomOut": false,
    "scannedFiles": 842190,
    "scannedDirs": 94120,
    "scannedAlloc": 698120458240,
    "unknownBytes": 13630001152,
    "freeBytes": 312459083776,
    "elapsedMs": 2840,
    "currentHint": ""
  },
  "options": {
    "showFree": false,
    "showUnknown": true,
    "dedupHardlinks": true,
    "canvasW": 1280,
    "canvasH": 460
  },
  "selection": {
    "nodeId": 42,
    "extId": null,
    "path": "C:\\Users\\admin\\AppData\\Local",
    "alloc": 84210941952,
    "logical": 85100231012,
    "bounds": [0, 0, 312, 460]
  },
  "treeRows": [
    {
      "id": 0, "depth": 0, "name": "C:\\", "isDir": true, "expanded": true, "hasChildren": true,
      "alloc": 698120458240, "logical": 704912003100, "pct": 1.0,
      "files": 842190, "dirs": 94120, "mtime": 1732860000, "flags": 1, "extId": 0
    }
  ],
  "extensions": [
    { "extId": 2, "ext": ".vhdx", "color": "#E05D44", "alloc": 128849018880, "count": 4, "pct": 0.184 }
  ],
  "treemap": {
    "w": 1280,
    "h": 460,
    "rects": [
      [1092, 0, 0, 180, 220, 2, 0, -0.0082, 0.74, -0.0068, 0.75, "ext4.vhdx"]
    ]
  }
}
```
> **容量控制细节**：
> - `treeRows`：若用户展开了包含 5 万个文件的超大单层目录（如 `System32`），`pageState.treeRows` 最多返回前 **400 行** + 一条聚合折叠尾行 `{"isMoreRow": true, "parentId": ..., "remaining": 49600}`，点击可按页加载或过滤，防止撑爆 `512 KiB`。
> - `extensions`：返回按 `alloc` 降序的前 **64 个扩展名** + 聚合项 `Other`。
> - `treemap.rects`：定长 12 元组 `[nodeId, x, y, w, h, extId, flags, ax, bx, ay, by, shortName]`，浮点数保留 5 位有效数字，`shortName` 截断至 24 字符供零延迟悬停气泡展示。

### 7.3 `pageActions` 全部动作契约表

所有动作必须在 `init` 返回的 `appTabs[0].pageActions` 数组中显式注册：

| `operation` 名称 | `args` 入参示例 | 行为与 `pageReply` / 状态更新逻辑 |
| --- | --- | --- |
| `drive.refresh` | `{}` | 重新调用 `GetLogicalDriveStringsW` + `GetDiskFreeSpaceExW` 刷新盘符列表与桌面小组件 |
| `scan.start` | `{"path": "C:\\"}` | 取消旧扫描，启动后台多线程扫描任务，切换 `phase = "scanning"` |
| `scan.pickFolder` | `{}` | 立即返回 `{"accepted": true}`；后台 STA 线程弹出原生 `IFileOpenDialog(FOS_PICKFOLDERS)`，选定后自动启动扫描并推送 `page.notify` |
| `scan.cancel` | `{}` | 置位 `CancelToken`，等待扫描线程退出并置 `phase = "idle"` |
| `scan.rescanNode` | `{"nodeId": 42}` | **单目录局部重扫**：仅重新扫描该 `nodeId` 对应的物理子目录，替换其子树并向祖先链传播大小差值 $\Delta$ |
| `view.configure` | `{"canvasW":1400,"canvasH":500,"showFree":true,"showUnknown":true,"dedupHardlinks":true}` | 更新画布尺寸与显示开关（若改了 `dedupHardlinks` 则提示下次扫描生效或基于缓存重归约），重算 Treemap 切片 |
| `tree.toggle` | `{"nodeId": 42, "expand": true}` | 展开或折叠目录节点，更新 `treeRows` |
| `tree.loadMore` | `{"parentId": 42, "limit": 400}` | 对超大单层目录追加展开配额 |
| `node.select` | `{"nodeId": 1092, "revealInTree": true}` | 选中某节点；当 `revealInTree == true`（如用户在 Treemap 点击了一个深层色块）时，Rust 自动将该节点的所有祖先插入 `expanded_set`，并在 `pageReply` 返回 `{"scrollToNodeId": 1092, "fullPath": "..."}` 供前端目录树自动平滑滚动居中！ |
| `ext.select` | `{"extId": 2}` | 切换高亮扩展名（传 `null` 清除） |
| `zoom.in` | `{"nodeId": 42}` | 将 `zoomNodeId` 设为目标目录节点，重算充满全画布的子树 Treemap |
| `zoom.out` | `{"toRoot": false}` | 退回上一级父目录（`toRoot: true` 则直接回到扫描根） |
| `item.reveal` | `{"nodeId": 1092}` | 后台 STA 线程调 `ILCreateFromPathW` + `SHOpenFolderAndSelectItems` 在 Explorer 打开并高亮目标文件/目录 |
| `item.copyPath` | `{"nodeId": 1092}` | 将完整路径写入系统剪贴板（Win32 `OpenClipboard` + `SetClipboardData(CF_UNICODETEXT)`） |
| `item.trash` | `{"nodeId": 1092, "expectPath": "C:\\...", "expectAlloc": 1048576}` | **安全回收站删除**：核对 `nodeId` 当前回溯路径与 `expectPath` 完全一致（防误删）→ 立即返回 `{"accepted": true}` → 后台 STA 线程通过 `IFileOperation`（带 `FOFX_ADDUNDORECORD \| FOF_ALLOWUNDO`）移入回收站 → 若用户确认且成功删除（检查 `GetAnyOperationsAborted` 为假且路径确实已不存在），在 `Arena` 中摘除该节点、沿 `parent` 链向上扣减 `alloc_size / logical_size / subtree_files`，同步扣减 `ExtTable` 统计并补充等额 `freeBytes`，最后发送 `page.notify` 秒级刷新全界面！ |

---

## 8. 壳层集成：桌面小组件、快速启动与托盘（`src/state.rs`）

除了主 WebView2 分析工作台，插件同步注册三个轻量壳层触点：

1. **桌面容量监控小组件（`widgets`: `id = "drives"`，默认 `width = 320, height = 220`）**：
   - 响应 `op: "widget_state"` 时返回声明式 `uiVersion: 2` 控件树（`column` 内含各盘符名称、已用/总容量文本、`progress` 进度条，以及顶部 `placement: "header"` 刷新按钮）。
   - 注意遵守 [ui.go](file:///f:/Projects/QuailCrate/pluginapi/v2/ui.go#L86-L120) 校验规则：`view.UIVersion = 2` 时，`view.Controls` 必须为空、`view.Progress` 必须为 `0`，所有节点 `id` 全局唯一且合法，`progress.props.value` 严格 clamp 在 `[0.0, 1.0]` 且非 `NaN/Inf`。
2. **快速启动搜索（`quailcrate.search.provider`）**：
   - 当用户输入关键字匹配 `"disk"`、`"storage"`、`"clean"`、`"空间"`、`"磁盘"`、`"清理"` 或盘符如 `"c:"`、`"d:"` 时，返回对应盘符的快捷扫描结果项，绑定命令 `command: { id: "scan.drive", args: { path: "C:\\" } }`。
3. **系统托盘菜单（`tray`）**：
   - 注册一项 `{ id: "quick-scan", title: "扫描系统盘占用", icon: "hard-drive", intent: "command", command: "scan.system", order: 60 }`。

---

## 9. 分阶段实施计划与工程验收清单

工程实现 AI 应严格按以下 **4 个里程碑（Milestone 1 → 4）** 递进开发，每完成一个里程碑必须通过对应的编译与测试门禁：

### Milestone 1：Rust C-ABI 底座、壳层注册与盘符监控闭环
- **交付内容**：
  1. 初始化 `Cargo.toml`、`.cargo/config.toml`、`plugin.json`、`locales/{zh-CN,en-US}.json`。
  2. 实现 `src/lib.rs`（`HeapAlloc`/`HeapFree` + `catch_unwind` + `quailcrate_bind_host`）与 `src/protocol.rs`。
  3. 实现盘符容量枚举、`init` 注册、`widget_state`（v2 桌面容量组件）、`search` 及空白可通信的 `web/index.html`（展示盘符卡片）。
- **验收标准**：
  - `cargo test` 通过协议序列化/反序列化测试（特别是验证只读请求不输出 `actions`/`state`）。
  - 放入 `QuailCrate` 用户插件目录启用后，风险确认弹窗正常通过，桌面小组件正确渲染各盘容量条，点击应用页无 CSP 报错，停用插件后 `diskstat.dll` 文件句柄立即释放可覆盖重编译。

### Milestone 2：Arena VFS 与工业级并发扫描引擎
- **交付内容**：
  1. 实现 `FileNode`（56B 静态断言）、`PagedStringArena`、`ExtTable`。
  2. 实现 `media_probe.rs`（SSD/HDD 探测）、`nt_enum.rs`（`NtQueryDirectoryFile` 64KB 缓冲 + `FindFirstFileExW` 回退）、`filter.rs`（重解析点防环 + OneDrive 免唤醒 + 硬链接去重）。
  3. 实现 `crossbeam-deque` 无锁分片扫描、自底向上归约排序、`<Unknown>` / `<Free Space>` 计算与 250ms 节流 `page.notify`。
- **验收标准（必须编写 Rust 集成测试覆盖）**：
  - **防死循环测试**：在临时目录用 `CreateSymbolicLinkW` / 目录 Junction 构造指向父目录的环路，扫描必须在毫秒级正常结束且不重复计费。
  - **硬链接去重测试**：用 `CreateHardLinkW` 对同一 10 MB 文件创建 5 个硬链接，开启 `dedupHardlinks` 时父目录总 `alloc_size` 严格等于 `10 MB` 而非 `50 MB`。
  - **极速取消测试**：对 `C:\` 启动扫描后 100ms 触发 `CancelToken`，工作线程组在 `<= 50ms` 内全部退出无泄漏。
  - **性能基准**：NVMe SSD 上扫描 50 万文件耗时 `< 2.5s`，峰值内存 `< 80 MB`。

### Milestone 3：Squarified 视口切片器与现代空间矩阵前端工作台
- **交付内容**：
  1. 实现 `src/layout/treemap.rs`（Squarified 布局 + 微立体斜率参数递推 + 动态像素阈值自适应剪枝）。
  2. 实现 `web/` 现代左右主从工作台界面：顶部面包屑与三段式容量条、左侧富信息目录导航栏、右侧空间矩阵舞台（含顶部文件类型胶囊筛选条、双层 `<canvas>` 聚光灯交互画布、底部悬浮操作坞）。
  3. 打通联动体验（点目录聚光灯高亮色块、点色块自动展开并滚动定位目录行、点类型胶囊全图提亮同类色块、双击色块下钻 / 点击面包屑回退）。
- **验收标准**：
  - **极端碎文件快照压测**：构造含 50,000 个等大碎文件的扁平目录，验证 `tab_state` 生成的 `data.pageState` 字节长度严格 `< 500,000` 字节，绝不触发宿主的 `512 KiB` 拦截。
  - **CSP 零违规检查**：WebView2 全程无任何内联脚本、内联事件或外部请求拦截报错，深色/浅色主题随宿主实时切换。

### Milestone 4：Shell 安全清理、增量局部重扫与打磨发布
- **交付内容**：
  1. 实现 STA 辅助线程封装：`IFileOpenDialog` 选任意文件夹扫描、`SHOpenFolderAndSelectItems` 资源管理器选中文件、剪贴板复制路径。
  2. 实现 `IFileOperation` 回收站删除 + `expectPath` 二次校验 + `Arena` 原地摘除与祖先大小差值冒泡更新。
  3. 实现 `scan.rescanNode` 单目录增量重扫，补齐双语本地化与异常空状态提示。
- **验收标准**：
  - 在插件内删除一个测试目录到回收站后，Windows 回收站中可正常还原该目录，且插件界面无需全盘重扫即在 `< 20ms` 内刷新父目录大小与 Treemap 面积占比。
