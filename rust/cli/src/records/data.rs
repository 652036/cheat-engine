use super::*;
use ce_core::{Patch, Snapshot};

#[derive(Args)]
pub(crate) struct Source {
    #[command(flatten)]
    image: ImageArgs,
    /// CT 地址表
    table: PathBuf,
    /// 指针宽度，以字节计
    #[arg(long, default_value_t = 8)]
    pointer_width: usize,
    /// 模块名=十六进制基址，可重复
    #[arg(long)]
    module: Vec<String>,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Mode {
    Exact,
    Increase,
    Decrease,
}

#[derive(Args)]
pub(crate) struct Frames {
    #[command(flatten)]
    source: Source,
    /// 基准快照，默认与待更新快照使用同一基址
    #[arg(long)]
    baseline: PathBuf,
    #[arg(long,value_parser=parse_address)]
    baseline_base: Option<u64>,
    /// 条目编号，可以重复或用逗号分隔
    #[arg(long, required = true, value_delimiter = ',')]
    id: Vec<u64>,
    #[command(flatten)]
    output: Destination,
}

impl Source {
    fn load(&self) -> Result<(TableImport, Snapshot, ModuleMap)> {
        ensure!(
            matches!(self.pointer_width, 4 | 8),
            "指针宽度必须为 4 或 8 字节"
        );
        let mut modules = ModuleMap::new();
        for spec in &self.module {
            let (name, address) = spec
                .rsplit_once('=')
                .context("模块基址应使用 名称=十六进制地址")?;
            let name = name.trim();
            ensure!(
                !name.is_empty() && !modules.keys().any(|other| other.eq_ignore_ascii_case(name)),
                "模块名称为空或重复"
            );
            modules.insert(name.to_owned(), parse_address(address.trim())?);
        }
        Ok((Table::load(&self.table)?, self.image.load()?, modules))
    }

    pub(super) fn resolve(&self, expressions: &[String]) -> Result<Output> {
        let (import, image, modules) = self.load()?;
        let mut plain = String::new();
        let mut results = Vec::new();
        for expression in expressions {
            let address = import.table.resolve_expression(
                expression,
                &image,
                self.pointer_width,
                &modules,
            )?;
            let hex = hex_address(address);
            writeln!(plain, "{}  →  {hex}", terminal_field(expression))?;
            results.push(json!({"expression":expression,"address":hex,"in_image":image.read(address,1).is_ok()}));
        }
        append_warnings(&mut plain, &import.warnings)?;
        Ok(Output::new(
            plain,
            json!({"results":results,"warnings":import.warnings}),
        ))
    }

    pub(super) fn write(&self, assignments: &[String], output: &Destination) -> Result<Output> {
        let mut values = BTreeMap::new();
        for assignment in assignments {
            let (id, value) = assignment
                .split_once('=')
                .context("每个 --set 需要 ID=数值")?;
            let id = id.parse::<u64>().context("左侧不是有效条目编号")?;
            ensure!(
                values.insert(id, value.to_owned()).is_none(),
                "条目 #{id} 重复赋值"
            );
        }
        let (import, image, modules) = self.load()?;
        let patches = import
            .table
            .bind(&image, self.pointer_width, &modules)
            .edits(&values)?;
        self.save_image(image, patches, import.warnings, output)
    }

    fn save_image(
        &self,
        image: Snapshot,
        patches: Vec<Patch>,
        warnings: Vec<String>,
        output: &Destination,
    ) -> Result<Output> {
        ensure!(
            !ce_core::same_destination(&output.out, &self.table)?,
            "不能将快照写入源 CT 文件"
        );
        let bytes = patches.iter().map(|p| p.bytes.len()).sum::<usize>();
        let count = patches.len();
        let mut editor = Editor::new(image);
        if !patches.is_empty() {
            editor.apply(patches)?;
        }
        editor.image().save(&output.out, output.overwrite)?;
        let mut plain = format!(
            "已保存快照 {}，写入 {count} 处，共 {bytes} 字节\n",
            terminal_field(&output.out.to_string_lossy())
        );
        append_warnings(&mut plain, &warnings)?;
        Ok(Output::new(
            plain,
            json!({"path":output.out.to_string_lossy(),"patches":count,"bytes":bytes,"warnings":warnings}),
        ))
    }
}

impl Frames {
    pub(super) fn run(&self, mode: Option<Mode>) -> Result<Output> {
        let (import, image, modules) = self.source.load()?;
        let before = crate::load(
            &self.baseline,
            self.baseline_base.unwrap_or(self.source.image.base),
        )?;
        let baseline = import
            .table
            .bind(&before, self.source.pointer_width, &modules);
        let current = import
            .table
            .bind(&image, self.source.pointer_width, &modules);
        let ids = self.id.iter().copied().collect();
        let patches = if let Some(mode) = mode {
            let mut locks = FreezeBook::default();
            let mode = match mode {
                Mode::Exact => FreezeMode::Exact,
                Mode::Increase => FreezeMode::AllowIncrease,
                Mode::Decrease => FreezeMode::AllowDecrease,
            };
            locks.arm(baseline, &ids, mode, |_, _| true)?;
            let plan = locks.step(current, |_, _| true);
            if let Some((id, error)) = plan.errors.first_key_value() {
                bail!(
                    "冻结检查失败，未写入任何文件。条目 #{id}（{}）",
                    terminal_field(error)
                );
            }
            plan.patches
        } else {
            let values = baseline.capture(&ids)?;
            current.restore(&values)?
        };
        self.source
            .save_image(image, patches, import.warnings, &self.output)
    }
}
