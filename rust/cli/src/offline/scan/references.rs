use super::*;

pub(super) struct References<'a> {
    planned: BTreeMap<usize, &'a str>,
    pub(super) saved: Vec<ce_core::NamedSnapshot>,
    bytes: usize,
    pub(super) previous: Option<Snapshot>,
}

impl<'a> References<'a> {
    pub(super) fn new(entries: &'a [String], steps: usize) -> Result<Self> {
        ensure!(entries.len() <= 16, "最多保留 16 个命名参照");
        let mut planned = BTreeMap::new();
        for entry in entries {
            let (index, name) = entry
                .split_once('=')
                .context("--remember 应使用 编号=名称 格式")?;
            let index: usize = index.parse().context("参照编号无效")?;
            let name = name.trim();
            ensure!(index <= steps, "参照编号 {index} 超出轮次范围");
            ensure!(
                !name.is_empty()
                    && name.chars().count() <= 48
                    && !name.chars().any(char::is_control),
                "参照名应为 1 到 48 个可打印字符"
            );
            ensure!(
                !planned.values().any(|&v| v == name) && planned.insert(index, name).is_none(),
                "重复的参照编号或名称"
            );
        }
        Ok(Self {
            planned,
            saved: Vec::new(),
            bytes: 0,
            previous: None,
        })
    }

    pub(super) fn capture(&mut self, index: usize, image: &Snapshot) -> Result<()> {
        if let Some(name) = self.planned.get(&index) {
            self.bytes = self.bytes.saturating_add(image.len());
            ensure!(
                self.bytes <= 1024 * 1024 * 1024,
                "命名参照总大小不能超过 1 GiB"
            );
            ensure!(
                self.saved.len() < 16 && !self.saved.iter().any(|item| item.name == **name),
                "工作区已存在同名参照或参照数已满"
            );
            self.saved.push(ce_core::NamedSnapshot {
                name: name.to_string(),
                image: image.clone(),
            });
        }
        Ok(())
    }

    pub(super) fn resolve(&self, choice: &Path, search: &Search) -> Result<Snapshot> {
        let image = match choice.to_str() {
            Some("last") => search.image().clone(),
            Some("first") => search.first_image().clone(),
            Some("compared") => search.previous_image().clone(),
            Some("previous") => self
                .previous
                .as_ref()
                .unwrap_or_else(|| search.previous_image())
                .clone(),
            Some(name) if name.starts_with('@') => self
                .saved
                .iter()
                .find(|item| item.name == name[1..])
                .map(|item| &item.image)
                .with_context(|| format!("参照 {name} 未定义或尚未生成"))?
                .clone(),
            _ if choice
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("cescan")) =>
            {
                Search::load(choice)?.image().clone()
            }
            _ => load(choice, search.image().base())?,
        };
        ensure!(
            image.same_layout(search.image()),
            "参照与当前扫描的基址或长度不一致"
        );
        Ok(image)
    }
}
