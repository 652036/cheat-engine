use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn flag(node: Node<'_, '_>, name: &str) -> Result<bool> {
    match node.attribute(name) {
        None | Some("0") => Ok(false),
        Some("1") => Ok(true),
        _ => Err(Error::Invalid(format!("{name} 应为 0 或 1"))),
    }
}

impl Importer {
    pub(super) fn read_reference(
        &mut self,
        node: Node<'_, '_>,
        context: &str,
        depth: usize,
        count: usize,
        inline_signed: bool,
    ) -> Result<StructureReference> {
        let child_start = node
            .attribute("ChildStructStart")
            .map(|_| read_integer(node, "ChildStructStart"))
            .transpose()?
            .unwrap_or(0);
        let nested = flag(node, "Nested")?;
        let expand_changes_address = flag(node, "ExpandChangesAddress")?;
        let target = match (node.attribute("ChildStruct"), child(node, "Structure")?) {
            (Some(_), Some(_)) => {
                return Err(invalid(
                    "同时指定了 ChildStruct 和内嵌定义，无法唯一确定目标",
                ));
            }
            (Some(name), None) if name.len() <= MAX_NAME_BYTES => {
                StructureTarget::Named(name.to_owned())
            }
            (Some(_), None) => return Err(invalid("ChildStruct 名称超出长度限制")),
            (None, Some(local)) => {
                if depth >= MAX_STRUCTURE_DEPTH {
                    return Err(invalid("内嵌结构定义超过 16 层"));
                }
                if count != 1 {
                    return Err(invalid("包含局部定义的指针不允许重复展开 RLECount"));
                }
                let layout = self.layout(local, context, depth + 1)?;
                StructureTarget::Local(layout.into())
            }
            (None, None) => StructureTarget::None,
        };
        if nested && child_start != 0 {
            self.warn(format!(
                "{context}保留 ChildStructStart，内嵌结构按字段地址展开，不应用指针位移"
            ));
        }
        Ok(StructureReference {
            target,
            nested,
            child_start,
            expand_changes_address,
            inline_signed,
        })
    }

    // Validate names without walking named edges. Self references and linked
    // lists are valid data. Cycle checks depend on the user's sample addresses.
    pub(super) fn check_targets(&mut self) {
        let mut names = BTreeMap::<String, usize>::new();
        let mut targets = BTreeSet::new();
        let mut pending = Vec::new();
        for layout in &self.result.layouts {
            *names.entry(layout.name.to_lowercase()).or_default() += 1;
            pending.push(layout);
        }
        while let Some(layout) = pending.pop() {
            for reference in layout
                .fields
                .iter()
                .filter_map(|field| field.reference.as_ref())
            {
                match &reference.target {
                    StructureTarget::Named(name) => {
                        targets.insert(name.to_lowercase());
                    }
                    StructureTarget::Local(local) => pending.push(local),
                    StructureTarget::None => (),
                }
            }
        }
        for (name, count) in &names {
            if *count > 1 {
                self.warn(format!(
                    "结构名称“{}”重复，无法按名称展开该结构",
                    truncate_name(name)
                ));
            }
        }
        for target in targets {
            if target.trim().is_empty() || !names.contains_key(&target) {
                self.warn(format!(
                    "未找到 ChildStruct 目标“{}”，保留引用且不加载外部定义",
                    truncate_name(&target)
                ));
            }
        }
    }
}
