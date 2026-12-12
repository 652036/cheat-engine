#[path = "managed/fixtures.rs"]
mod fixtures;

use ce_core::{ManagedFormat, inspect_managed};

#[test]
fn fields_and_methods_follow_jvm_declaration_indices() {
    let file = inspect_managed(&fixtures::java()).unwrap();
    assert_eq!(file.format, ManagedFormat::Java);
    assert_eq!(file.version, "65.0");
    assert_eq!(file.types.len(), 1);
    assert_eq!(file.member_count(), 2);
    let ty = &file.types[0];
    assert_eq!(ty.name, "demo.记录");
    assert_eq!(ty.fields[0].name, "count");
    assert_eq!(ty.fields[0].signature, "int");
    assert!(ty.fields[0].is_static(file.format));
    assert_eq!(ty.methods[0].name, "values");
    assert_eq!(ty.methods[0].signature, "(long) -> double[]");
    assert!(!ty.methods[0].is_static(file.format));
}

#[test]
fn pe32_and_pe32_plus_preserve_nested_ownership_and_signatures() {
    for wide in [false, true] {
        let file = inspect_managed(&fixtures::pe(wide)).unwrap();
        assert_eq!(file.format, ManagedFormat::DotNet);
        assert_eq!(file.version, "v4.0.30319");
        assert_eq!(file.types.len(), 3);
        assert_eq!(file.member_count(), 3);
        assert_eq!(file.types[0].name, "<Module>");
        assert!(file.types[0].fields.is_empty());
        assert!(file.types[0].methods.is_empty());
        let ty = &file.types[1];
        assert_eq!(ty.name, "Demo.Scene");
        assert_eq!(ty.fields[0].name, "Count");
        assert_eq!(ty.fields[0].signature, "int");
        assert!(ty.fields[0].is_static(file.format));
        assert_eq!(ty.methods[0].name, "Reset");
        assert_eq!(ty.methods[0].signature, "() -> void");
        let nested = &file.types[2];
        assert_eq!(nested.name, "Demo.Scene+Inner");
        assert_eq!(nested.methods[0].name, "Get");
        assert_eq!(nested.methods[0].signature, "(int) -> string");
    }
}

#[test]
fn truncated_headers_tables_and_invalid_jvm_slots_are_rejected() {
    let java = fixtures::java();
    for n in 0..java.len() {
        assert!(inspect_managed(&java[..n]).is_err(), "{n}");
    }
    let pe = fixtures::pe(false);
    for n in 0..0x400 {
        assert!(inspect_managed(&pe[..n]).is_err(), "{n}");
    }
    for (at, byte) in [
        (10, 2),
        (11, 255),
        (java.len() - 25, 0),
        (java.len() - 11, 99),
        (java.len() - 1, 2),
    ] {
        let mut tampered = java.clone();
        tampered[at] = byte;
        assert!(inspect_managed(&tampered).is_err(), "Java byte {at}");
    }
    let mut extra = java.clone();
    extra.push(0);
    assert!(inspect_managed(&extra).is_err());
    let mut wide = java.clone();
    wide[9] = 2; // pool ends before the reserved second long slot
    wide[10] = 5;
    assert!(inspect_managed(&wide).is_err());
}

#[test]
fn rejects_bad_cli_ranges_list_heads_names_signatures_and_cycles() {
    const MD: usize = 0x280;
    const T: usize = MD + 96;
    let pe = fixtures::pe(false);
    for (at, byte) in [
        (0x200, 71),                   // CLI header too short
        (0x20f, 0xff),                 // metadata size beyond available bytes
        (MD + 32, 0),                  // table overlaps stream directory
        (MD + 44, 100),                // string heap overlaps tables
        (T + 27, 0xff),                // absurd module table count
        (T + 54 + 10, 0),              // invalid first field ID
        (T + 54 + 14 + 4, 0xff),       // type name offset
        (T + 54 + 14 + 8, 3),          // invalid base type tag
        (T + 54 + 28 + 12, 4),         // past last method plus one
        (T + 54 + 42 + 4, 100),        // field blob outside heap
        (T + 54 + 42 + 6 + 28 + 2, 3), // nested type is its own parent
        (MD + 256 + 21, 0x1b),         // control character in a visible name
        (MD + 352 + 1, 0xff),          // invalid compressed integer
    ] {
        let mut tampered = pe.clone();
        tampered[at] = byte;
        assert!(inspect_managed(&tampered).is_err(), "PE byte {at:X}");
    }
}
