use rustc_hash::{FxHashMap, FxHashSet};
use std::env;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};

pub(crate) fn norm(path: &Path) -> String {
    let mut text = path.to_string_lossy().into_owned();
    if text.contains('/') {
        text = text.replace('/', "\\");
    }
    text.make_ascii_lowercase();
    if let Some(rest) = text.strip_prefix(r"\\?\unc\") {
        return format!(r"\\{}", rest.trim_end_matches('\\'));
    }
    if text.starts_with(r"\\?\") {
        let prefix_len = text.len() - text.trim_start_matches(r"\\?\").len();
        text.drain(..prefix_len);
    }
    text.truncate(text.trim_end_matches('\\').len());
    text
}

pub(super) fn tail<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    if root.is_empty() {
        return None;
    }
    path.strip_prefix(root).and_then(|s| {
        if s.is_empty() {
            Some(s)
        } else {
            s.strip_prefix('\\')
        }
    })
}

fn var(name: &str, fallback: &str) -> String {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| norm(&p))
        .unwrap_or_else(|| fallback.into())
}

fn text_file(path: &Path) -> Option<String> {
    const MAX: u64 = 512 * 1024;
    let file = File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > MAX {
        return None;
    }
    if buf.starts_with(&[0xff, 0xfe]) || buf.get(1) == Some(&0) {
        let bytes = buf.strip_prefix(&[0xff, 0xfe]).unwrap_or(&buf);
        return Some(String::from_utf16_lossy(
            &bytes
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect::<Vec<_>>(),
        ));
    }
    String::from_utf8(buf)
        .ok()
        .map(|t| t.trim_start_matches('\u{feff}').to_owned())
}

fn registry_steam() -> Option<String> {
    let mut buf = vec![0u16; 32768];
    let mut size = (buf.len() * 2) as u32;
    if unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows_sys::w!(r"Software\Valve\Steam"),
            windows_sys::w!("SteamPath"),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    } != 0
    {
        return None;
    }
    Some(
        String::from_utf16_lossy(&buf[..(size as usize / 2).min(buf.len())])
            .trim_end_matches('\0')
            .to_owned(),
    )
}

fn steam_libraries(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines().filter_map(|line| {
        let mut fields = line.trim().split('"');
        fields.next()?;
        if !fields.next()?.eq_ignore_ascii_case("path") {
            return None;
        }
        fields.next()?;
        let path = fields.next()?.replace("\\\\", "\\");
        Path::new(&path)
            .is_absolute()
            .then(|| norm(Path::new(&path)))
    })
}

fn redirected(text: &str, key: Option<&str>) -> Option<String> {
    text.lines().find_map(|line| {
        let value = match key {
            Some(expected) => {
                let (name, value) = line.split_once('=')?;
                if !name.trim().eq_ignore_ascii_case(expected) {
                    return None;
                }
                value
            }
            None => line,
        }
        .trim_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\0'));
        Path::new(value)
            .is_absolute()
            .then(|| norm(Path::new(value)))
    })
}

#[derive(Clone, Copy)]
pub(super) struct Package {
    pub tag: &'static str,
    pub title: &'static str,
    pub review: bool,
}

pub(super) struct Anchors {
    pub windows: String,
    pub program_data: String,
    pub profile: String,
    pub local: String,
    pub roaming: String,
    pub temp: FxHashSet<String>,
    pub steam: FxHashSet<String>,
    pub wechat: FxHashSet<String>,
    pub qq: FxHashSet<String>,
    pub packages: FxHashMap<String, Package>,
    pub ollama: String,
    pub hf: String,
}

impl Anchors {
    pub fn capture() -> Self {
        let profile = var("USERPROFILE", r"c:\users\default");
        let local = var("LOCALAPPDATA", &format!(r"{profile}\appdata\local"));
        let roaming = var("APPDATA", &format!(r"{profile}\appdata\roaming"));
        let windows = var("WINDIR", r"c:\windows");
        let program_data = var("ProgramData", r"c:\programdata");
        let mut packages = FxHashMap::default();
        let mut package = |path: String, tag, title, review| {
            packages.insert(path, Package { tag, title, review });
        };
        let cargo_home = var("CARGO_HOME", &format!(r"{profile}\.cargo"));
        let gradle = var("GRADLE_USER_HOME", &format!(r"{profile}\.gradle"));
        let pnpm = var("PNPM_HOME", &format!(r"{local}\pnpm"));
        package(
            format!(r"{cargo_home}\registry\cache"),
            "Rust",
            "Cargo 下载缓存",
            false,
        );
        package(
            var("NPM_CONFIG_CACHE", &format!(r"{local}\npm-cache")),
            "Node",
            "npm 下载缓存",
            false,
        );
        package(format!(r"{local}\yarn\cache"), "Node", "Yarn 缓存", false);
        package(
            var("PIP_CACHE_DIR", &format!(r"{local}\pip\cache")),
            "Python",
            "pip 缓存",
            false,
        );
        package(
            var("UV_CACHE_DIR", &format!(r"{local}\uv\cache")),
            "Python",
            "uv 缓存",
            false,
        );
        package(
            var("GOCACHE", &format!(r"{local}\go-build")),
            "Go",
            "Go 构建缓存",
            false,
        );
        package(
            var("GOMODCACHE", &format!(r"{profile}\go\pkg\mod")),
            "Go",
            "Go 模块缓存",
            true,
        );
        package(
            format!(r"{gradle}\caches"),
            "Gradle",
            "Gradle 构建缓存",
            true,
        );
        package(
            format!(r"{profile}\.m2\repository"),
            "Maven",
            "Maven 依赖缓存",
            true,
        );
        package(
            var("NUGET_PACKAGES", &format!(r"{profile}\.nuget\packages")),
            "NuGet",
            "NuGet 包缓存",
            true,
        );
        for root in [&profile, &local, &program_data] {
            package(
                format!(r"{root}\miniconda3\pkgs"),
                "Python",
                "Conda 包缓存",
                true,
            );
        }
        for path in [
            format!(r"{pnpm}\store"),
            format!(r"{local}\pnpm-store"),
            format!(r"{profile}\.pnpm-store"),
        ] {
            package(path, "Node", "pnpm 包缓存", true);
        }
        let documents = format!(r"{profile}\documents");
        let mut wechat: FxHashSet<_> = [
            format!(r"{documents}\wechat files"),
            format!(r"{documents}\xwechat_files"),
        ]
        .into_iter()
        .collect();
        for config in [
            r"tencent\wechat\all users\config\3ebffe94.ini",
            r"tencent\xwechat\all users\config\3ebffe94.ini",
            r"tencent\xwechat\all_users\config\3ebffe94.ini",
            r"tencent\xwechat\config\3ebffe94.ini",
        ] {
            if let Some(root) =
                text_file(&Path::new(&roaming).join(config)).and_then(|s| redirected(&s, None))
            {
                wechat.extend([
                    format!(r"{root}\wechat files"),
                    format!(r"{root}\xwechat_files"),
                    root,
                ]);
            }
        }
        for config in [
            r"tencent\xwechat\config.ini",
            r"tencent\xwechat\config\config.ini",
            r"tencent\xwechat\all_users\config\config.ini",
        ] {
            if let Some(root) = text_file(&Path::new(&roaming).join(config)).and_then(|s| {
                [
                    "FileSavePath",
                    "FileStoragePath",
                    "UserDataSavePath",
                    "data_path",
                ]
                .iter()
                .find_map(|key| redirected(&s, Some(key)))
            }) {
                wechat.extend([format!(r"{root}\xwechat_files"), root]);
            }
        }
        let mut qq: FxHashSet<_> = [
            format!(r"{documents}\tencent files"),
            format!(r"{local}\tencent\qq"),
        ]
        .into_iter()
        .collect();
        for config in [
            format!(r"{roaming}\tencent\qq\userdataInfo.ini"),
            format!(r"{local}\tencent\qq\userdataInfo.ini"),
            format!(r"{documents}\tencent files\userdataInfo.ini"),
            format!(
                r"{}\tencent\qq\bin\userdataInfo.ini",
                var("ProgramFiles(x86)", r"c:\program files (x86)")
            ),
        ] {
            if let Some(root) =
                text_file(Path::new(&config)).and_then(|s| redirected(&s, Some("UserDataSavePath")))
            {
                qq.extend([format!(r"{root}\tencent files"), root]);
            }
        }
        let mut steam = FxHashSet::default();
        if let Some(root) = registry_steam().filter(|s| Path::new(s).is_absolute()) {
            steam.insert(norm(Path::new(&root)));
            if let Some(vdf) = text_file(&Path::new(&root).join(r"steamapps\libraryfolders.vdf")) {
                steam.extend(steam_libraries(&vdf));
            }
        }
        let temp = [
            var("TEMP", &format!(r"{local}\temp")),
            var("TMP", &format!(r"{local}\temp")),
            format!(r"{windows}\temp"),
        ]
        .into_iter()
        .collect();
        let ollama = var("OLLAMA_MODELS", &format!(r"{profile}\.ollama\models"));
        let hf = var("HF_HOME", &format!(r"{profile}\.cache\huggingface"));
        Self {
            windows,
            program_data,
            profile,
            local,
            roaming,
            temp,
            steam,
            wechat,
            qq,
            packages,
            ollama,
            hf,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_redirected_paths() {
        assert_eq!(
            steam_libraries("\"path\" \"D:\\\\Games\"\n\"label\" \"Ignore\"").collect::<Vec<_>>(),
            [r"d:\games"]
        );
        assert_eq!(
            redirected(
                "  UserDataSavePath=E:\\QQ Data\r\n",
                Some("userdatasavepath")
            )
            .as_deref(),
            Some(r"e:\qq data")
        );
        assert_eq!(redirected("MyDocument:", None), None);
    }
}
