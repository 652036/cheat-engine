use ce_core::{StructureLayout, Table};
use std::fs;

const DECLARATION: &str = r#"<?xml version="1.0" encoding="UTF-8"?>"#;
const COMMENT: &str = "<!-- 编者备忘 -->";
const PI: &str = "<?notes 编者备忘?>";
const CSX: &str = r#"<Structures StructVersion="2">
    <Structure Name="S"><Elements>
        <Element Description="A" Offset="0" Vartype="Byte" Bytesize="1"></Element>
    </Elements></Structure>
</Structures>"#;

fn ct(data: &str) -> String {
    format!(r#"<CheatTable CheatEngineTableVersion="45"><CheatEntries/>{data}</CheatTable>"#)
}

#[test]
fn declarations_and_ce_comments_round_trip_without_source_protection() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("plain.ct");
    let field = "<Comments><![CDATA[文本 <!-- 备注 --> <?notes?>]]></Comments>";
    let table_xml = ct(&format!("{field}{CSX}"));
    fs::write(&path, format!("{DECLARATION}{table_xml}")).unwrap();
    let imported = Table::load(&path).unwrap();
    assert!(imported.warnings.is_empty());
    assert_eq!(imported.table.comments, "文本 <!-- 备注 --> <?notes?>");
    assert!(imported.table.protected_source().is_none());
    imported.table.save(&path, true).unwrap();
    assert_eq!(Table::load(&path).unwrap(), imported);

    let path = directory.path().join("plain.csx");
    fs::write(&path, format!("{DECLARATION}{CSX}")).unwrap();
    let layout = StructureLayout::load(&path).unwrap();
    assert!(layout.warnings.is_empty());
    assert!(layout.protected_source.is_none());
    layout.save(&path, true).unwrap();
    assert_eq!(StructureLayout::load(&path).unwrap(), layout);
}

#[test]
fn document_markup_warns_once_even_inside_embedded_layouts_and_split_ct_fields() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("original.ct");
    let copy = directory.path().join("copy.ct");
    for (markup, label) in [(COMMENT, "XML 注释"), (PI, "XML 处理指令")] {
        for contents in [
            format!("{markup}{}", ct("")),
            format!("{}{markup}", ct("")),
            ct(markup),
            ct(&CSX.replace("</Element>", &format!("{markup}</Element>"))),
        ] {
            let xml = format!("{DECLARATION}{contents}");
            fs::write(&original, &xml).unwrap();
            let parsed = Table::load(&original).unwrap();
            assert_eq!(parsed.warnings.len(), 1, "{xml}");
            assert!(parsed.warnings[0].contains(label));
            assert!(parsed.table.save(&original, true).is_err());
            assert_eq!(fs::read_to_string(&original).unwrap(), xml);
            parsed.table.save(&copy, true).unwrap();
            assert!(!fs::read_to_string(&copy).unwrap().contains("编者备忘"));
            assert!(Table::load(&copy).unwrap().warnings.is_empty());
        }
    }
    let xml = format!(
        r#"{DECLARATION}{COMMENT}<CheatTable CheatEngineTableVersion="45">
            <CheatEntries><CheatEntry><ID>1{COMMENT}2</ID>
            <Description>"A{PI}B"</Description><VariableType>By{COMMENT}te</VariableType>
            <Address>10{PI}00</Address></CheatEntry></CheatEntries>
            <Comments>前{COMMENT}中{PI}后</Comments>{CSX}</CheatTable>{PI}"#
    );
    let parsed = Table::parse(&xml).unwrap();
    assert_eq!(parsed.warnings.len(), 1);
    assert!(parsed.warnings[0].contains("XML 注释"));
    assert!(parsed.warnings[0].contains("XML 处理指令"));
    assert_eq!(parsed.table.comments, "前中后");
    let entry = parsed.table.entry(12).unwrap();
    assert_eq!(entry.description, "AB");
    assert_eq!(parsed.table.structures.len(), 1);
    assert_eq!(
        Table::parse(&parsed.table.to_xml().unwrap()).unwrap().table,
        parsed.table
    );
}

#[test]
fn csx_markup_and_unrepresented_text_protect_the_file_and_allow_a_clean_copy() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("original.csx");
    let copy = directory.path().join("copy.csx");
    for data in [
        format!("{COMMENT}{CSX}"),
        format!("{PI}{CSX}"),
        format!("{CSX}{COMMENT}"),
        format!("{CSX}{PI}"),
        CSX.replace("</Element>", &format!("{COMMENT}</Element>")),
        CSX.replace("</Element>", &format!("{PI}</Element>")),
        CSX.replace("</Element>", "编者备忘</Element>"),
        CSX.replace("</Elements>", "<![CDATA[编者备忘]]></Elements>"),
        CSX.replace("</Structure>", "编者备忘</Structure>"),
        CSX.replace("</Structures>", "编者备忘</Structures>"),
        format!("{PI}{COMMENT}{CSX}{COMMENT}{PI}"),
    ] {
        let xml = format!("{DECLARATION}{data}");
        fs::write(&original, &xml).unwrap();
        let mut parsed = StructureLayout::load(&original).unwrap();
        assert_eq!(parsed.warnings.len(), 1, "{xml}");
        assert_eq!(parsed.layouts[0].fields[0].name, "A");
        parsed.warnings.clear();
        assert!(parsed.save(&original, true).is_err());
        assert_eq!(fs::read_to_string(&original).unwrap(), xml);
        parsed.save(&copy, true).unwrap();
        let saved = StructureLayout::load(&copy).unwrap();
        assert_eq!(saved.layouts, parsed.layouts);
        assert!(saved.warnings.is_empty());
        assert!(!fs::read_to_string(&copy).unwrap().contains("编者备忘"));
        let table = Table::parse(&ct(&data)).unwrap();
        assert_eq!(table.warnings.len(), 1, "{data}");
        assert_eq!(table.table.structures, parsed.layouts);
    }
}

#[test]
fn csx_extracted_from_ct_protects_original_and_aliases_even_if_all_layouts_are_supported() {
    let directory = tempfile::tempdir().unwrap();
    let before = directory.path().join("before");
    fs::create_dir(&before).unwrap();
    let original = before.join("original.ct");
    let xml = ct(CSX);
    fs::write(&original, &xml).unwrap();
    let parsed = StructureLayout::load(&original).unwrap();
    assert_eq!(parsed.layouts.len(), 1);
    assert!(parsed.save(&original, true).is_err());
    #[cfg(unix)]
    {
        let alias = before.join("alias.csx");
        fs::hard_link(&original, &alias).unwrap();
        assert!(parsed.save(&alias, true).is_err());
        let link = before.join("link.csx");
        std::os::unix::fs::symlink(&original, &link).unwrap();
        assert!(parsed.save(&link, true).is_err());
    }
    assert_eq!(fs::read_to_string(&original).unwrap(), xml);
    fs::rename(&before, directory.path().join("after")).unwrap();
    let copy = directory.path().join("copy.csx");
    parsed.save(&copy, false).unwrap();
    assert_eq!(
        StructureLayout::load(&copy).unwrap().layouts,
        parsed.layouts
    );
    assert!(parsed.save(&copy, false).is_err());
}
