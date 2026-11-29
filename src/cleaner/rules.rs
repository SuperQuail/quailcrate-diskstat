use super::anchors::{Anchors, tail};
use super::protect::component;
use super::{CleanMode, Policy, Tier};
use crate::vfs::Snapshot;
use rustc_hash::FxHashSet;
use std::fs::OpenOptions;
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

pub(super) const MIB: u64 = 1 << 20;
const DAY: i64 = 86_400;
const STEAM: &[&str] = &["steam.exe"];
const WECHAT: &[&str] = &["wechat.exe", "weixin.exe"];
const IDE: &[&str] = &[
    "idea64.exe",
    "pycharm64.exe",
    "webstorm64.exe",
    "goland64.exe",
    "clion64.exe",
    "rider64.exe",
    "rubymine64.exe",
    "phpstorm64.exe",
    "rustrover64.exe",
    "datagrip64.exe",
    "dataspell64.exe",
    "studio64.exe",
];

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum Conflict {
    #[default]
    Mark,
    Skip,
    RecentDownload,
}

#[derive(Clone, Copy)]
pub(super) struct Dev {
    pub kind: &'static str,
    pub tag: &'static str,
    pub label: Option<&'static str>,
}

#[derive(Clone, Copy)]
pub(super) struct Rule {
    pub id: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub tier: Tier,
    pub mode: CleanMode,
    pub dev: Option<Dev>,
    pub smart: bool,
    pub min_bytes: u64,
    pub guards: &'static [&'static str],
    pub conflict: Conflict,
    pub cooldown: i64,
}

impl Rule {
    fn safe(id: &'static str, title: &'static str, desc: &'static str) -> Self {
        Self {
            id,
            title,
            desc,
            tier: Tier::Safe,
            mode: CleanMode::EmptyChildren,
            dev: None,
            smart: true,
            min_bytes: 1,
            guards: &[],
            conflict: Conflict::Mark,
            cooldown: 0,
        }
    }
    fn review(mut self) -> Self {
        self.tier = Tier::Review;
        self
    }
    fn directory(mut self) -> Self {
        self.mode = CleanMode::RemoveDir;
        self
    }
    fn file(mut self) -> Self {
        self.mode = CleanMode::RemoveFile;
        self
    }
    fn guard(mut self, guards: &'static [&'static str], conflict: Conflict) -> Self {
        self.guards = guards;
        self.conflict = conflict;
        self
    }
    fn dev(
        mut self,
        kind: &'static str,
        tag: &'static str,
        label: Option<&'static str>,
        smart: bool,
    ) -> Self {
        self.dev = Some(Dev { kind, tag, label });
        self.smart = smart;
        self
    }
    fn temporary(mut self) -> Self {
        self.cooldown = 3600;
        self
    }
    pub fn policy(self, bytes: u64, latest: i64) -> Policy {
        Policy {
            mode: self.mode,
            bytes,
            cooldown_secs: self.cooldown as u64,
            guards: self.guards,
            conflict: self.conflict,
            latest,
        }
    }
}

// Only inspect the contents of directories that can take part in a fingerprint.
pub(super) fn has(tree: &Snapshot, dir: u32, name: &str, is_dir: bool) -> bool {
    let index = tree.dir_index(dir);
    let entries = if is_dir { &index.dirs } else { &index.files };
    entries
        .iter()
        .any(|&c| tree.name(c).eq_ignore_ascii_case(name))
}
fn config(tree: &Snapshot, dir: u32, prefix: &str) -> bool {
    tree.dir_index(dir).files.iter().any(|&c| {
        tree.name(c)
            .get(..prefix.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
    })
}
pub(super) fn steam_info(tree: &Snapshot, id: u32, registered: bool) -> Option<FxHashSet<String>> {
    let mut valid = registered;
    let mut apps = FxHashSet::default();
    for c in tree.children(id) {
        let name = tree.name(c).to_ascii_lowercase();
        if name == "common" && tree.get(c)?.is_dir() {
            valid = true;
        }
        if tree.get(c)?.is_dir() {
            continue;
        }
        if matches!(name.as_str(), "libraryfolder.vdf" | "libraryfolders.vdf") {
            valid = true;
        }
        if let Some(app) = name
            .strip_prefix("appmanifest_")
            .and_then(|s| s.strip_suffix(".acf"))
            && numeric(app)
        {
            valid = true;
            apps.insert(app.to_owned());
        }
    }
    valid.then_some(apps)
}
fn numeric(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}
fn under_any(path: &str, roots: &FxHashSet<String>) -> bool {
    roots.iter().any(|r| tail(path, r).is_some())
}
fn chat_relative<'a>(
    path: &'a str,
    roots: &FxHashSet<String>,
    markers: &[&str],
) -> Option<&'a str> {
    let registered = roots
        .iter()
        .filter_map(|r| tail(path, r))
        .min_by_key(|s| s.len());
    let mut rest = path;
    let mut marker = None;
    while let Some((part, remaining)) = rest.split_once('\\') {
        if markers.contains(&part) {
            marker = Some(remaining);
        }
        rest = remaining;
    }
    if markers.contains(&rest) {
        marker = Some("");
    }
    registered.into_iter().chain(marker).min_by_key(|s| s.len())
}

#[derive(Default, Clone, Copy)]
pub(super) struct Context {
    pub wechat: bool,
    pub wechat_account: Option<u32>,
    pub qq: bool,
    pub profile: Option<u32>,
    pub steamapps: Option<u32>,
    pub blocked: bool,
}

pub(super) fn context(
    tree: &Snapshot,
    id: u32,
    path: &str,
    a: &Anchors,
    mut ctx: Context,
) -> Context {
    let name = path.rsplit('\\').next().unwrap_or(path);
    let account = has(tree, id, "FileStorage", true)
        && (has(tree, id, "Msg", true) || has(tree, id, "ChatMsg", true));
    if account {
        ctx.wechat_account = Some(id);
    }
    ctx.wechat |= component(path, "wechat files")
        || component(path, "xwechat_files")
        || under_any(path, &a.wechat)
        || account
        || has(tree, id, "All Users", true) && has(tree, id, "Applet", true);
    ctx.qq |= under_any(path, &a.qq) || component(path, "tencent files");
    let app_rel = tail(path, &a.local).or_else(|| tail(path, &a.roaming));
    if app_rel.is_some_and(|s| !s.is_empty() && s.split('\\').count() <= 4)
        && (has(tree, id, "Preferences", false)
            || has(tree, id, "Local Storage", true)
            || has(tree, id, "Network", true))
    {
        ctx.profile = Some(id);
    }
    ctx.blocked |= ctx.wechat && matches!(name, "msg" | "chatmsg" | "config" | "db_storage")
        || ctx.qq && name == "nt_msg"
        || ctx.profile.is_some()
            && matches!(
                name,
                "local storage"
                    | "indexeddb"
                    | "session storage"
                    | "extensions"
                    | "network"
                    | "databases"
            );
    if id == 0 {
        ctx.blocked |=
            chat_relative(path, &a.wechat, &["wechat files", "xwechat_files"]).is_some_and(|r| {
                r.split('\\')
                    .any(|s| matches!(s, "msg" | "chatmsg" | "config" | "db_storage"))
            }) || chat_relative(path, &a.qq, &["tencent files"])
                .is_some_and(|r| component(r, "nt_msg"));
    }
    ctx
}

fn suffix<'a>(p: &'a str, base: &str, prefix: &str) -> Option<&'a str> {
    tail(p, base).and_then(|s| tail(s, prefix))
}
fn direct_any(rel: Option<&str>, choices: &[&str]) -> bool {
    rel.is_some_and(|r| choices.contains(&r))
}

pub(super) struct Matcher<'a> {
    pub tree: &'a Snapshot,
    pub anchors: &'a Anchors,
    pub now: i64,
    pub steam: &'a rustc_hash::FxHashMap<u32, FxHashSet<String>>,
    pub steam_roots: &'a FxHashSet<String>,
}
impl Matcher<'_> {
    pub fn dir(&self, id: u32, path: &str, ctx: Context) -> Option<Rule> {
        let a = self.anchors;
        let t = self.tree;
        let name = path.rsplit('\\').next().unwrap_or(path);
        let parent = t.get(id)?.parent;
        let parent_name = path
            .rsplit_once('\\')
            .and_then(|(p, _)| p.rsplit('\\').next())
            .unwrap_or("");
        let local = tail(path, &a.local);
        let roam = tail(path, &a.roaming);
        let windows = tail(path, &a.windows);
        let pd = tail(path, &a.program_data);
        let user = tail(path, &a.profile);
        let game = Rule::safe("steam.misc", "Steam 游戏缓存", "游戏平台生成的缓存与日志");
        if let Some(steam) = ctx.steamapps {
            if parent_name == "shadercache"
                && numeric(name)
                && t.get(parent).is_some_and(|n| n.parent == steam)
            {
                return Some(
                    if self.steam.get(&steam)?.contains(name) {
                        Rule::safe(
                            "steam.shader.active",
                            "已安装游戏着色器",
                            "游戏下次启动时会重新编译着色器",
                        )
                    } else {
                        Rule::safe(
                            "steam.shader.orphan",
                            "已卸载游戏着色器",
                            "未找到对应游戏的安装清单",
                        )
                    }
                    .directory(),
                );
            }
            if parent == steam && matches!(name, "downloading" | "temp") {
                let rule = Rule::safe(
                    "steam.downloading",
                    "Steam 下载残留",
                    "检查未完成的游戏下载",
                )
                .review()
                .guard(STEAM, Conflict::RecentDownload);
                return Some(if name == "temp" {
                    rule.temporary()
                } else {
                    rule
                });
            }
        }
        for base in self.steam_roots {
            match tail(path, base) {
                Some("depotcache") => return Some(game.guard(STEAM, Conflict::Skip)),
                Some(r"appcache\httpcache" | "dumps" | "logs") => {
                    return Some(game.guard(STEAM, Conflict::Mark));
                }
                _ => {}
            }
        }
        if suffix(path, &a.local, r"epicgameslauncher\saved").is_some_and(|s| {
            !s.contains('\\') && (s.starts_with("webcache") || matches!(s, "logs" | "crashes"))
        }) {
            return Some(
                Rule::safe(
                    "epic.cache",
                    "游戏平台缓存",
                    "Epic Games Launcher 的网页缓存与日志",
                )
                .guard(&["epicgameslauncher.exe"], Conflict::Mark),
            );
        }
        if direct_any(
            local,
            &[r"nvidia\dxcache", r"nvidia\glcache", r"nvidia\computecache"],
        ) || direct_any(
            user,
            &[
                r"appdata\locallow\nvidia\perdriverversion\dxcache",
                r"appdata\locallow\nvidia\perdriverversion\glcache",
            ],
        ) || pd == Some(r"nvidia corporation\downloader")
        {
            return Some(Rule::safe(
                "gpu.nvidia",
                "图形与着色器缓存",
                "NVIDIA 着色器与驱动下载缓存",
            ));
        }
        if direct_any(
            local,
            &[r"amd\dxcache", r"amd\dxccache", r"amd\glcache", "d3dscache"],
        ) {
            return Some(Rule::safe(
                "gpu.amd_d3d",
                "图形与着色器缓存",
                "Direct3D 与 AMD 着色器缓存",
            ));
        }
        if ctx.wechat {
            let rel = chat_relative(path, &a.wechat, &["wechat files", "xwechat_files"]);
            let parts = rel.map(|s| s.split('\\').count()).unwrap_or(0);
            let storage = parent_name == "filestorage"
                && (parts == 3
                    || ctx
                        .wechat_account
                        .is_some_and(|acct| t.get(parent).is_some_and(|p| p.parent == acct)));
            let direct_account = ctx.wechat_account == Some(parent)
                || parts == 2 && parent_name.starts_with("wxid_");
            let applet = name == "applet"
                && (parts == 1
                    || parts == 2
                    || direct_account
                    || has(t, parent, "All Users", true));
            if matches!(name, "cache" | "temp")
                && (storage || direct_account && component(path, "xwechat_files"))
                || applet
            {
                let rule = Rule::safe("wechat.cache", "微信缓存", "小程序与临时缓存")
                    .guard(WECHAT, Conflict::Mark);
                return Some(if name == "temp" {
                    rule.temporary()
                } else {
                    rule
                });
            }
            if storage && matches!(name, "video" | "file") {
                let mut rule = Rule::safe(
                    "wechat.media",
                    "聊天媒体与附件",
                    "微信收到的文件与视频，请确认后选择",
                )
                .review()
                .guard(WECHAT, Conflict::Mark);
                rule.min_bytes = 50 * MIB + 1;
                return Some(rule);
            }
        }
        if ctx.qq {
            let rel = chat_relative(path, &a.qq, &["tencent files"]).unwrap_or("");
            let depth = rel.split('\\').count();
            let account = component(path, "tencent files")
                || tail(path, &a.local).is_some()
                || rel.split('\\').next().is_some_and(numeric);
            let direct = depth == 2 && account;
            let client_log = matches!(name, "logs" | "log" | "crash" | "crashes" | "crashpad")
                && (depth == 1 || component(rel, "nt_qq"));
            if (direct || client_log)
                && matches!(
                    name,
                    "video" | "thumb" | "logs" | "log" | "crash" | "crashes" | "crashpad"
                )
            {
                return Some(
                    Rule::safe("qq.cache", "QQ 缓存", "缩略图、视频缓存与日志")
                        .guard(&["qq.exe"], Conflict::Mark),
                );
            }
            if direct && name == "filerecv"
                || (depth == 3 && parent_name == "image" && name == "group2" && account)
            {
                return Some(
                    Rule::safe("qq.recv", "聊天媒体与附件", "QQ 接收的文件与群聊图片")
                        .review()
                        .guard(&["qq.exe"], Conflict::Mark),
                );
            }
        }
        if direct_any(
            roam,
            &[
                r"larkshell\aha\cache",
                r"larkshell\logs",
                r"larkshell\aha\logs",
            ],
        ) || suffix(path, &a.roaming, "dingtalk")
            .is_some_and(|r| r.split('\\').count() <= 2 && matches!(name, "cache" | "logs"))
            || suffix(path, &a.profile, r"documents\wxwork")
                .is_some_and(|r| r.split('\\').count() == 2 && name == "cache")
        {
            return Some(Rule::safe(
                "im.work",
                "办公应用缓存",
                "飞书、钉钉与企业微信缓存",
            ));
        }
        if local == Some(r"jianyingpro\user data\cache")
            || name == "cache"
                && component(path, "jianyingpro")
                && ["Preview", "MediaCache", "combination"]
                    .iter()
                    .any(|n| has(t, id, n, true))
        {
            return Some(
                Rule::safe("jianying.cache", "创作与媒体缓存", "剪映预览与媒体缓存")
                    .guard(&["jianyingpro.exe"], Conflict::Skip),
            );
        }
        if direct_any(
            roam,
            &[
                r"adobe\common\media cache",
                r"adobe\common\media cache files",
                r"adobe\common\peak files",
            ],
        ) {
            return Some(Rule::safe(
                "adobe.cache",
                "创作与媒体缓存",
                "Adobe 媒体缓存与音频波形",
            ));
        }
        for (base, app, guards) in [
            (&a.local, "bilibili", &["bilibili.exe"][..]),
            (&a.local, r"netease\cloudmusic", &["cloudmusic.exe"][..]),
            (&a.roaming, r"tencent\qqmusic", &["qqmusic.exe"][..]),
        ] {
            match suffix(path, base, app) {
                Some("cache" | "temp") => {
                    let rule = Rule::safe("media.clients", "影音客户端缓存", "播放产生的缓存")
                        .guard(guards, Conflict::Mark);
                    return Some(if name == "temp" {
                        rule.temporary()
                    } else {
                        rule
                    });
                }
                Some("download" | "downloads" | "offline") => {
                    return Some(
                        Rule::safe("media.offline", "离线媒体", "下载的离线内容，请确认后选择")
                            .review()
                            .guard(guards, Conflict::Mark),
                    );
                }
                _ => {}
            }
        }
        if a.temp.contains(path) || id == 0 && under_any(path, &a.temp) {
            return Some(
                Rule::safe("win.temp", "临时文件", "仅清理一小时前最后修改的内容").temporary(),
            );
        }
        if windows == Some(r"softwaredistribution\download")
            || pd == Some(r"microsoft\windows\deliveryoptimization\cache")
        {
            return Some(Rule::safe(
                "win.update",
                "系统更新残留",
                "Windows 更新与传递优化下载缓存",
            ));
        }
        if windows == Some("minidump") {
            return Some(Rule::safe("win.dumps", "崩溃转储", "Windows 小型内存转储").review());
        }
        if local == Some("crashdumps") {
            return Some(Rule::safe("win.dumps", "崩溃转储", "应用程序崩溃转储").review());
        }
        if direct_any(
            pd,
            &[
                r"microsoft\windows\wer\reportqueue",
                r"microsoft\windows\wer\reportarchive",
            ],
        ) {
            return Some(Rule::safe(
                "win.wer_dump",
                "崩溃转储与日志",
                "Windows 错误报告",
            ));
        }
        if path
            .rsplit_once('\\')
            .is_some_and(|(p, _)| a.windows.rsplit_once('\\').is_some_and(|(w, _)| p == w))
            && matches!(name, "windows.old" | "$windows.~bt")
        {
            return Some(
                Rule::safe("win.old", "旧版系统残留", "清理后无法回退到上一系统版本")
                    .review()
                    .directory(),
            );
        }
        if let Some(pkg) = a.packages.get(path) {
            let rule = if pkg.review {
                Rule::safe("dev.pkg_stores", "依赖存储", "工具链保存的包与依赖").review()
            } else {
                Rule::safe(
                    "dev.pkg_caches",
                    "包管理器缓存",
                    "可重新下载的依赖与构建缓存",
                )
            };
            return Some(rule.dev("cache", pkg.tag, Some(pkg.title), !pkg.review));
        }
        if matches!(name, "pnpm-store" | ".pnpm-store")
            && t.dir_index(id).dirs.iter().any(|&c| {
                t.name(c).strip_prefix('v').is_some_and(numeric) && has(t, c, "files", true)
            })
        {
            return Some(
                Rule::safe("dev.pkg_stores", "依赖存储", "工具链保存的包与依赖")
                    .review()
                    .dev("cache", "Node", Some("pnpm 包缓存"), false),
            );
        }
        if suffix(path, &a.local, "jetbrains")
            .is_some_and(|s| s.split('\\').count() == 2 && matches!(name, "caches" | "log"))
        {
            return Some(
                Rule::safe(
                    "dev.jetbrains_old",
                    "IDE 缓存",
                    "JetBrains IDE 索引缓存与日志",
                )
                .guard(IDE, Conflict::Skip)
                .dev("cache", "JetBrains", Some("JetBrains 缓存"), false),
            );
        }
        let project = match name {
            "target"
                if has(t, parent, "Cargo.toml", false)
                    && (has(t, id, "CACHEDIR.TAG", false)
                        || has(t, id, "debug", true)
                        || has(t, id, "release", true)
                        || has(t, id, ".rustc_info.json", false)) =>
            {
                Some(("target", "Rust"))
            }
            "node_modules"
                if has(t, parent, "package.json", false)
                    && !component(
                        path.rsplit_once('\\').map_or("", |(p, _)| p),
                        "node_modules",
                    ) =>
            {
                Some(("node_modules", "Node"))
            }
            ".venv" | "venv" if has(t, id, "pyvenv.cfg", false) => Some(("venv", "Python")),
            ".next" if config(t, parent, "next.config.") => Some((".next", "Next")),
            ".nuxt" if config(t, parent, "nuxt.config.") => Some((".nuxt", "Nuxt")),
            "__pycache__" | ".pytest_cache" => Some(("cache", "Python")),
            _ => None,
        };
        if let Some((kind, tag)) = project {
            return Some(
                Rule::safe("dev.project_builds", "项目构建缓存", "项目依赖与构建输出")
                    .review()
                    .directory()
                    .dev(kind, tag, None, false),
            );
        }
        let browser = Rule::safe(
            "browser.chromium",
            "浏览器缓存",
            "浏览器与内嵌网页的可重建缓存",
        );
        if let Some(profile) = ctx.profile {
            if parent == profile
                && profile != id
                && (matches!(
                    name,
                    "code cache"
                        | "gpucache"
                        | "dawnwebgpucache"
                        | "dawngraphitecache"
                        | "cacheddata"
                        | "cachedextensionvsixs"
                ) || name == "cache" && !has(t, id, "Cache_Data", true))
            {
                return Some(browser);
            }
            if t.get(parent).is_some_and(|n| n.parent == profile)
                && matches!(
                    (parent_name, name),
                    ("cache", "cache_data")
                        | ("service worker", "cachestorage")
                        | ("crashpad", "reports")
                )
            {
                return Some(browser);
            }
        }
        if [roam, local].into_iter().flatten().any(|rel| {
            rel.strip_prefix("mozilla\\firefox\\profiles\\")
                .is_some_and(|r| r.split('\\').count() == 2 && name == "cache2")
                || matches!(
                    rel,
                    r"code\cacheddata"
                        | r"code\cachedextensionvsixs"
                        | r"cursor\cacheddata"
                        | r"cursor\cachedextensionvsixs"
                )
        }) {
            return Some(browser);
        }
        None
    }
    pub fn file(&self, name: &str, where_: FileContext, mtime: i64, bytes: u64) -> Option<Rule> {
        if where_.explorer
            && name
                .get(..11)
                .is_some_and(|s| s.eq_ignore_ascii_case("thumbcache_"))
            && name
                .rsplit_once('.')
                .is_some_and(|(_, s)| s.eq_ignore_ascii_case("db"))
        {
            return Some(Rule::safe("win.thumbs", "缩略图缓存", "资源管理器生成的缩略图").file());
        }
        if where_.windows && name.eq_ignore_ascii_case("memory.dmp") {
            return Some(
                Rule::safe("win.dumps", "崩溃转储", "Windows 内存转储")
                    .review()
                    .file(),
            );
        }
        if where_.downloads
            && bytes >= 50 * MIB
            && mtime > 0
            && self.now.saturating_sub(mtime) > 60 * DAY
            && name.rsplit_once('.').is_some_and(|(_, s)| {
                ["exe", "msi", "iso", "msix"]
                    .iter()
                    .any(|ext| s.eq_ignore_ascii_case(ext))
            })
        {
            return Some(
                Rule::safe(
                    "user.old_installers",
                    "旧安装包",
                    "下载目录中超过 60 天的安装文件",
                )
                .review()
                .file(),
            );
        }
        None
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct FileContext {
    pub windows: bool,
    pub explorer: bool,
    pub downloads: bool,
}
impl FileContext {
    pub fn new(path: &str, a: &Anchors) -> Self {
        Self {
            windows: path == a.windows,
            explorer: tail(path, &a.local) == Some(r"microsoft\windows\explorer"),
            downloads: suffix(path, &a.profile, "downloads").is_some(),
        }
    }
}

pub(super) fn tag(tree: &Snapshot, tag_id: u32) -> Option<Rule> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let n = tree.get(tag_id)?;
    if n.logical_size < 43
        || n.logical_size > 4096
        || n.flags.intersects(
            crate::vfs::NodeFlags::IS_REPARSE
                | crate::vfs::NodeFlags::IS_CLOUD_ONLY
                | crate::vfs::NodeFlags::ACCESS_DENIED,
        )
    {
        return None;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(tree.path(tag_id)?)
        .ok()?;
    let mut buf = [0u8; 43];
    let metadata = file.metadata().ok()?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || metadata.len() > 4096 {
        return None;
    }
    file.read_exact(&mut buf).ok()?;
    (buf == *b"Signature: 8a477f597d28d172789f06886806bc55").then(|| {
        Rule::safe(
            "cache.tag",
            "应用缓存",
            "应用通过 CACHEDIR.TAG 声明的缓存目录",
        )
    })
}
