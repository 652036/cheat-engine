use super::{InstalledPlugin, Manifest, Page, Prompt, Result, Studio, invalid};
use ce_core::extensions::{Access, Registry};

pub(super) struct Library {
    pub registry: Option<Registry>,
    pub plugins: Vec<InstalledPlugin>,
    pub selection: Option<String>,
    pub loaded: bool,
}

impl Default for Library {
    fn default() -> Self {
        Self {
            registry: crate::settings::config_dir().map(|dir| Registry::new(dir.join("plugins"))),
            plugins: Vec::new(),
            selection: None,
            loaded: false,
        }
    }
}

impl Library {
    pub fn storage(&self) -> Result<&Registry> {
        self.registry
            .as_ref()
            .ok_or_else(|| invalid("找不到用户配置目录，插件库暂不可用"))
    }
    pub fn selected(&self) -> Option<&InstalledPlugin> {
        self.plugins
            .iter()
            .find(|entry| Some(&entry.manifest.id) == self.selection.as_ref())
    }
    fn refresh(&mut self, id: Option<String>) -> Result<()> {
        self.loaded = true;
        self.plugins.clear();
        self.plugins = self.storage()?.list()?;
        if let Some(id) = id {
            self.selection = Some(id);
        }
        if self.selected().is_none() {
            self.selection = self.plugins.first().map(|entry| entry.manifest.id.clone());
        }
        Ok(())
    }
}

impl Studio {
    pub(super) fn refresh_library(&mut self) {
        self.extensions.invalidate();
        if let Err(err) = self.extensions.library.refresh(None) {
            self.script_problem(err);
        }
    }

    pub(super) fn review_install(&mut self, manifest: Manifest) -> Result<()> {
        self.extensions.invalidate();
        self.extensions.page = Page::Library;
        self.extensions.library.refresh(Some(manifest.id.clone()))?;
        let previous = self
            .extensions
            .library
            .plugins
            .iter()
            .find(|entry| entry.manifest.id == manifest.id)
            .cloned();
        if previous
            .as_ref()
            .is_some_and(|entry| entry.manifest == manifest)
        {
            self.notice("插件已安装且内容相同，启用状态未变");
        } else {
            self.extensions.prompt = Some(Prompt::Install { previous, manifest });
        }
        Ok(())
    }

    pub(super) fn review_sample(&mut self, text: &str) {
        if let Err(err) = Manifest::parse(text).and_then(|manifest| self.review_install(manifest)) {
            self.script_problem(err);
        }
    }

    fn update_library(
        &mut self,
        original: Option<InstalledPlugin>,
        next: Option<InstalledPlugin>,
        message: &str,
    ) -> Result<()> {
        let select = next.as_ref().map(|entry| entry.manifest.id.clone());
        self.extensions
            .library
            .storage()?
            .update_reviewed(original.as_ref(), next)?;
        self.extensions.invalidate();
        self.extensions.library.refresh(select)?;
        self.notice(message);
        Ok(())
    }

    pub(super) fn disable_plugin(&mut self, item: InstalledPlugin) {
        let next = InstalledPlugin {
            enabled: false,
            manifest: item.manifest.clone(),
        };
        if let Err(err) = self.update_library(Some(item), Some(next), "插件已禁用") {
            self.script_problem(err);
        }
    }

    pub(super) fn confirm_extension(&mut self, prompt: Prompt) -> Result<()> {
        match prompt {
            Prompt::Apply => self.apply_script(),
            Prompt::Discard(draft) => {
                self.replace_draft(draft);
                Ok(())
            }
            Prompt::Reference => Ok(()),
            Prompt::Install { previous, manifest } => self.update_library(
                previous,
                Some(InstalledPlugin {
                    enabled: false,
                    manifest,
                }),
                "已安装，默认为禁用，请检查源码后启用",
            ),
            Prompt::Enable {
                item: previous,
                allow_preview,
            } => {
                if previous.manifest.access == Access::Preview && !allow_preview {
                    return Err(invalid("请先确认此插件可提出离线修改建议"));
                }
                let next = InstalledPlugin {
                    enabled: true,
                    manifest: previous.manifest.clone(),
                };
                self.update_library(Some(previous), Some(next), "插件已启用，尚未执行")
            }
            Prompt::Remove(previous) => {
                self.update_library(Some(previous), None, "已移除插件注册，原始文件保留")
            }
        }
    }
}
