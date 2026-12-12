//! Check all explicit inputs and outputs together before publishing any one
//! result. A same-format replacement still requires its own overwrite flag.
use super::*;
use ce_core::same_destination;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Image,
    Dump,
    Csv,
    Session,
    Workspace,
}

/// Keep this in sync with references::resolve. A bare token names an in-memory
/// baseline. Prefix a file with ./ to use a literal reserved name.
fn reference_input(choice: &Path) -> Option<(&Path, Format)> {
    match choice.to_str() {
        Some("last" | "first" | "previous" | "compared") => None,
        Some(name) if name.starts_with('@') => None,
        _ if choice
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("cescan")) =>
        {
            Some((choice, Format::Session))
        }
        _ => Some((choice, Format::Image)),
    }
}

pub(super) fn validate(args: &ScanArgs) -> Result<()> {
    let advanced = &args.advanced;
    let docs = &advanced.documents;
    let selection = &advanced.selection;
    let outputs = [
        (&selection.out, selection.overwrite, Format::Image),
        (&selection.export_csv, selection.overwrite_csv, Format::Csv),
        (&args.save_session, args.overwrite_session, Format::Session),
        (
            &docs.save_workspace,
            docs.overwrite_workspace,
            Format::Workspace,
        ),
        (&docs.save_reference, false, Format::Image),
    ];
    let source = if advanced.dump_region.is_some() {
        Format::Dump
    } else {
        Format::Image
    };
    let mut inputs = Vec::new();
    for (file, format) in [
        (&args.input, source),
        (&selection.apply_to, Format::Image),
        (&docs.workspace, Format::Workspace),
        (&args.resume, Format::Session),
    ] {
        if let Some(path) = file {
            inputs.push((path.as_path(), format));
        }
    }
    for name in args.next.iter().step_by(2) {
        let path = Path::new(name);
        if path != Path::new("@current") {
            inputs.push((path, source));
        }
    }
    let choices = [&args.reference, &selection.restore, &docs.export_reference]
        .into_iter()
        .flatten()
        .map(PathBuf::as_path)
        .chain(
            advanced
                .reference_at
                .iter()
                .filter_map(|entry| entry.split_once('=').map(|(_, value)| Path::new(value))),
        );
    inputs.extend(choices.filter_map(reference_input));
    let mut checked: Vec<&Path> = Vec::new();
    for (path, overwrite, format) in outputs {
        let Some(path) = path else { continue };
        ensure!(
            overwrite || !path.try_exists()?,
            "输出文件已存在：{}",
            path.display()
        );
        ensure!(!path.is_dir(), "输出路径不能是目录：{}", path.display());
        for &other in &checked {
            ensure!(!same_destination(path, other)?, "不同输出不能指向同一路径");
        }
        for &(input, role) in &inputs {
            ensure!(
                role == format || !same_destination(path, input)?,
                "不能用其他格式覆盖输入文件 {}",
                terminal_field(&input.to_string_lossy())
            );
        }
        checked.push(path);
    }
    Ok(())
}
