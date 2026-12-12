//! Self-contained, data-only manifests. Registration validates syntax but
//! never runs code. The local store is locked across read-modify-write.
use super::{Access, Result, check_script, invalid, read_text};
use crate::save_bytes;
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
};

const MANIFEST_LIMIT: usize = 512 * 1024;
const STORE_LIMIT: usize = 8 * 1024 * 1024;
const MAX_PLUGINS: usize = 128;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: u8,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub access: Access,
    pub source: String,
}

impl Manifest {
    pub fn load(path: &Path) -> Result<Self> {
        Self::parse(&read_text(path, MANIFEST_LIMIT)?)
    }

    pub fn parse(source: &str) -> Result<Self> {
        if source.len() > MANIFEST_LIMIT {
            return Err(invalid("插件文件超过 512 KiB"));
        }
        let manifest: Self = parse_json(source)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_fields()?;
        check_script(&self.source)
    }

    fn validate_fields(&self) -> Result<()> {
        if self.format != 1 {
            return Err(invalid("仅支持格式版本 1 的插件"));
        }
        if !valid_id(&self.id) {
            return Err(invalid(
                "插件 ID 须以小写英文字母开头，最多 64 位，只接受 a-z、数字、点、下划线和连字符",
            ));
        }
        if self.version.len() > 32
            || self.version.split('.').count() != 3
            || !self.version.split('.').all(|part| {
                !part.is_empty()
                    && part.bytes().all(|v| v.is_ascii_digit())
                    && part.parse::<u32>().is_ok()
            })
        {
            return Err(invalid("版本号须由三组十进制数字组成，如 1.0.0"));
        }
        for (value, limit) in [(&self.name, 96), (&self.description, 1024)] {
            if value.trim().is_empty()
                || value.len() > limit
                || value
                    .chars()
                    .any(|c| c.is_control() || super::directional_control(c))
            {
                return Err(invalid("插件名称或说明为空、过长或包含控制字符"));
            }
        }
        if self.source.trim().is_empty() {
            return Err(invalid("插件必须内嵌 Lua 源码"));
        }
        super::check_source(&self.source)
    }

    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        self.validate()?;
        let body = serde_json::to_vec_pretty(self).map_err(|error| invalid(error.to_string()))?;
        if body.len() > MANIFEST_LIMIT {
            return Err(invalid("插件文件超过 512 KiB"));
        }
        save_bytes(path, &body, overwrite)
    }
}

fn valid_id(id: &str) -> bool {
    id.len() <= 64
        && id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && id.bytes().all(|v| {
            v.is_ascii_lowercase() || v.is_ascii_digit() || matches!(v, b'.' | b'_' | b'-')
        })
        && !id.ends_with('.')
        && !id.contains("..")
}

fn parse_json<T: serde::de::DeserializeOwned>(source: &str) -> Result<T> {
    serde_json::from_str(source).map_err(|error| invalid(format!("插件清单无效：{error}")))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledPlugin {
    pub enabled: bool,
    pub manifest: Manifest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallResult {
    Installed,
    Unchanged,
    Replaced,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Store {
    format: u8,
    plugins: Vec<InstalledPlugin>,
}

/// Shared by CLI and GUI. No installation or file is created by listing.
pub fn default_registry_dir() -> Option<PathBuf> {
    let absolute = |key| {
        env::var_os(key)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let base = if cfg!(windows) {
        absolute("APPDATA")
    } else if cfg!(target_os = "macos") {
        absolute("HOME").map(|home| home.join("Library/Application Support"))
    } else {
        absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|home| home.join(".config")))
    }?;
    Some(base.join("ce-rs").join("plugins"))
}

#[derive(Clone, Debug)]
pub struct Registry {
    directory: PathBuf,
}

impl Registry {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn path(&self) -> PathBuf {
        self.directory.join("installed-v1.json")
    }

    pub fn list(&self) -> Result<Vec<InstalledPlugin>> {
        let path = self.path();
        if !path.try_exists()? {
            return Ok(Vec::new());
        }
        if path.is_symlink() {
            return Err(invalid("拒绝读取链接到外部文件的插件库"));
        }
        let store: Store = parse_json(&read_text(&path, STORE_LIMIT)?)?;
        if store.format != 1 || store.plugins.len() > MAX_PLUGINS {
            return Err(invalid("不支持的插件库格式或超过 128 个插件上限"));
        }
        let mut ids = std::collections::BTreeSet::new();
        for item in &store.plugins {
            item.manifest.validate_fields()?;
            if !ids.insert(&item.manifest.id) {
                return Err(invalid("插件库内存在重复 ID"));
            }
        }
        Ok(store.plugins)
    }

    pub fn resolve(&self, id: &str) -> Result<InstalledPlugin> {
        self.list()?
            .into_iter()
            .find(|entry| entry.manifest.id == id)
            .ok_or_else(|| invalid(format!("插件 {id} 未安装")))
    }

    fn change<T>(&self, update: impl FnOnce(&mut Vec<InstalledPlugin>) -> Result<T>) -> Result<T> {
        fs::create_dir_all(&self.directory)?;
        let lock_path = self.directory.join(".registry.lock");
        if lock_path.is_symlink() {
            return Err(invalid("拒绝使用符号链接作为锁"));
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        if !lock.metadata()?.is_file() {
            return Err(invalid("插件锁须为常规文件"));
        }
        lock.try_lock()
            .map_err(|err| invalid(format!("插件库正忙或无法锁定：{err}")))?;
        let mut items = self.list()?;
        let result = update(&mut items)?;
        items.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
        let data = serde_json::to_vec_pretty(&Store {
            format: 1,
            plugins: items,
        })
        .map_err(|err| invalid(err.to_string()))?;
        if data.len() > STORE_LIMIT {
            return Err(invalid("插件库不能超过 8 MiB"));
        }
        save_bytes(&self.path(), &data, true)?;
        Ok(result)
    }

    pub fn install(&self, manifest: Manifest, replace: bool) -> Result<InstallResult> {
        manifest.validate()?;
        self.change(|items| {
            if let Some(item) = items
                .iter_mut()
                .find(|item| item.manifest.id == manifest.id)
            {
                if item.manifest == manifest {
                    return Ok(InstallResult::Unchanged);
                }
                if !replace {
                    return Err(invalid("此 ID 已安装其他内容，替换必须显式确认"));
                }
                *item = InstalledPlugin {
                    enabled: false,
                    manifest,
                };
                Ok(InstallResult::Replaced)
            } else {
                if items.len() >= MAX_PLUGINS {
                    return Err(invalid("插件数量达到 128 个上限"));
                }
                items.push(InstalledPlugin {
                    enabled: false,
                    manifest,
                });
                Ok(InstallResult::Installed)
            }
        })
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        self.change(|items| {
            let item = items
                .iter_mut()
                .find(|item| item.manifest.id == id)
                .ok_or_else(|| invalid(format!("插件 {id} 未安装")))?;
            if enabled {
                item.manifest.validate()?;
            }
            item.enabled = enabled;
            Ok(())
        })
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        self.change(|items| {
            let index = items
                .iter()
                .position(|item| item.manifest.id == id)
                .ok_or_else(|| invalid(format!("插件 {id} 未安装")))?;
            items.remove(index);
            Ok(())
        })
    }

    /// Atomically commit a GUI decision only if the reviewed record is current.
    /// New or changed source must start disabled, even at the same version.
    pub fn update_reviewed(
        &self,
        previous: Option<&InstalledPlugin>,
        next: Option<InstalledPlugin>,
    ) -> Result<()> {
        let id = previous
            .or(next.as_ref())
            .ok_or_else(|| invalid("缺少要更改的插件"))?
            .manifest
            .id
            .clone();
        if let Some(next) = &next {
            next.manifest.validate()?;
            if id != next.manifest.id
                || (next.enabled && previous.is_none_or(|old| old.manifest != next.manifest))
            {
                return Err(invalid("替换插件后必须重新审核并单独启用"));
            }
        }
        self.change(|items| {
            let position = items.iter().position(|item| item.manifest.id == id);
            if position.map(|index| &items[index]) != previous {
                return Err(invalid("插件库已变化，请刷新后再审核"));
            }
            match (position, next) {
                (Some(index), Some(item)) => items[index] = item,
                (Some(index), None) => {
                    items.remove(index);
                }
                (None, Some(item)) if items.len() < MAX_PLUGINS => items.push(item),
                (None, Some(_)) => return Err(invalid("插件数量达到 128 个上限")),
                (None, None) => return Err(invalid("插件尚未安装")),
            }
            Ok(())
        })
    }

    /// Resolve the exact manifest selected by the user, not just its ID.
    pub fn check_enabled(&self, selected: &Manifest) -> Result<()> {
        let item = self.resolve(&selected.id)?;
        if item.manifest != *selected {
            return Err(invalid("插件内容已更新，请先重新加载并检查源码"));
        }
        if !item.enabled {
            return Err(invalid("插件尚未启用"));
        }
        Ok(())
    }
}
