use ce_core::{
    Editor, Error, Snapshot, Table,
    extensions::{
        Access, InstallResult, Manifest, Registry, ScriptContext, ScriptControl, check_script,
        load_script, run_script, save_script,
    },
};
use std::{
    fs,
    time::{Duration, Instant},
};

fn data() -> Snapshot {
    Snapshot::new(
        0x1000,
        vec![100, 0, 0, 0, 1, 2, 3, 4, 100, 0, 0, 0, 0, 0, 0, 0],
    )
    .unwrap()
}

fn script(source: &str) -> ce_core::Result<ce_core::extensions::Preview> {
    run_script(
        ScriptContext::new(data()),
        source,
        Access::Preview,
        &ScriptControl::default(),
    )
}

#[test]
fn true_lua_with_mutable_local_data_and_bounded_standard_library() {
    let report = script(
        r#"
        local a = {}
        for i = 1, 4 do table.insert(a, (i << 1) + 1) end
        assert(table.remove(a) == 9)
        print(_VERSION, table.concat(a, ","))
        local x, y = string.find("ab.cb", ".")
        assert(x==3 and y==3)
        assert(("abc"):upper()=="ABC")
        emit("hex",string.format("%08X", readInteger(snapshotBase())),snapshotBase())
        return 11 // 3, string.rep("ab",2), math.sqrt(9)
    "#,
    )
    .unwrap();
    assert_eq!(report.rows()[0].value, "Lua 5.4\t3,5,7");
    assert_eq!(report.rows()[1].value, "00000064");
    assert_eq!(report.rows()[1].address, Some(0x1000));
    assert_eq!(report.rows()[2].value, "3");
    assert_eq!(report.rows()[3].value, "abab");
    assert_eq!(report.rows()[4].value, "3");
}

#[test]
fn preview_reads_an_immutable_baseline_and_applies_as_one_undoable_change() {
    let mut editor = Editor::new(data());
    let preview = run_script(
        ScriptContext::new(editor.image().clone()),
        r#"
        local hits = AOBScan("6? 00 ?? 00")
        assert(hits.Count == 2 and not hits.Truncated)
        assert(AOBScan("FF") == nil)
        local one = AOBScan("64",nil,nil,1)
        assert(one.Count == 1 and one.Truncated)
        for i=0,hits.Count-1 do
            local addr=getAddress(hits[i])
            writeInteger(addr,1000+i)
            assert(readInteger(addr)==100)
        end
    "#,
        Access::Preview,
        &ScriptControl::default(),
    )
    .unwrap();
    assert_eq!(preview.changes().len(), 2);
    assert_eq!(editor.image().bytes(), data().bytes());
    assert_eq!(preview.original().bytes(), editor.image().bytes());
    assert!(preview.apply(&mut editor).unwrap());
    assert_eq!(
        editor.image().read(0x1000, 4).unwrap(),
        1000u32.to_le_bytes()
    );
    assert_eq!(
        editor.image().read(0x1008, 4).unwrap(),
        1001u32.to_le_bytes()
    );
    assert!(editor.undo());
    assert_eq!(editor.image().bytes(), data().bytes());
    assert!(!editor.undo());
    assert!(editor.redo());
}

#[test]
fn same_bytes_in_another_document_and_later_edits_invalidate_previews() {
    let mut current = Editor::new(data());
    let produce = || {
        run_script(
            ScriptContext::new(current.image().clone()),
            "writeBytes(0x1000,1)",
            Access::Preview,
            &ScriptControl::default(),
        )
        .unwrap()
    };
    let first = produce();
    let second = produce();
    assert!(produce().apply(&mut Editor::new(data())).is_err());
    assert!(first.apply(&mut current).unwrap());
    assert!(second.apply(&mut current).is_err());
}

#[test]
fn no_permission_or_failed_scripts_return_no_transaction() {
    for source in [
        "writeBytes(0x1000,255)",
        "writeValue(0x1000,'u16',420)",
        "writeString(0x1000,'x')",
        "writeInteger(0x1000,-1)",
    ] {
        let error = run_script(
            ScriptContext::new(data()),
            source,
            Access::Inspect,
            &ScriptControl::default(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("只读脚本"), "{error}");
    }
    for source in [
        "writeBytes(0x1000,1); error('reject partial batch')",
        "writeInteger(0x1000,4); writeBytes(0x1001,0)",
        "writeInteger(0x100f,4)",
        "readBytes(0x1000,4097,true)",
        "writeBytes(0x1000,{[1]=0,[3]=12})",
        "writeBytes(0x1000,256)",
        "return readInteger(0x100e)",
        "return readBytes(0x1000, 10, true)",
        "emit('bad', 1, 0x2000)",
        "return AOBScan('AA', 0x100e, 0x1001)",
    ] {
        assert!(script(source).is_err(), "unexpectedly accepted {source}");
    }
}

#[test]
fn wide_strings_bits_qwords_and_bytes_are_type_checked() {
    let image = Snapshot::new(u64::MAX - 31, [0xffu8; 32].to_vec()).unwrap();
    let context = ScriptContext::new(image.clone());
    let mut editor = Editor::new(image);
    let preview = run_script(
        context,
        r#"
        local address = snapshotBase()
        assert(addressHex(address) == "FFFFFFFFFFFFFFE0")
        assert(readValue(address,'u64')=='18446744073709551615')
        assert(readQword(address)==-1 and readInteger(address,true)==-1)
        assert(readSmallInteger(address)==65535)
        local a,b=readBytes(address,2)
        assert(a == 255 and b == 255)
        assert(readBytes(address,1,true)[1] == 255)
        writeValue(address,'bits','000',3,false,2)
        writeString(address+1,'河🌱',true)
        writeBytes(address+7,{1,2,3})
        writeQword(address+10,'18446744073709551614')
        writeSmallInteger(address+18,-1)
        writeFloat(address+20,1.5)
        writeDouble(address+24,-2.75)
        assert(getAddress("FFFFFFFFFFFFFFFF")==-1)
    "#,
        Access::Preview,
        &ScriptControl::default(),
    )
    .unwrap();
    preview.apply(&mut editor).unwrap();
    assert_eq!(editor.image().bytes()[0], 0xe3);
    let result = run_script(
        ScriptContext::new(editor.image().clone()),
        r#"
        local a = snapshotBase()
        assert(readFloat(a+20) == 1.5 and readDouble(a+24) == -2.75)
        assert(readQword(a+10)==-2)
        return readString(a+1,3,true)
    "#,
        Access::Inspect,
        &ScriptControl::default(),
    )
    .unwrap();
    assert_eq!(result.rows()[0].value, "河🌱");
}

#[test]
fn inert_address_list_provides_real_values_not_execution() {
    let imported=Table::parse(r#"<CheatTable><LuaScript>error("must not run")</LuaScript><CheatEntries>
        <CheatEntry><ID>7</ID><Description>"生命"</Description><Address>1000</Address><VariableType>4 Bytes</VariableType></CheatEntry>
        <CheatEntry><ID>8</ID><Description>"missing"</Description><Address>FFFF</Address><VariableType>4 Bytes</VariableType></CheatEntry>
    </CheatEntries></CheatTable>"#).unwrap();
    let mut ctx = ScriptContext::new(data());
    ctx.table = imported.table.into();
    let preview = run_script(
        ctx,
        r#"
        local list = getAddressList()
        assert(list.Count == 2 and list[0].ID == 7 and list[1].Error)
        assert(list[2] == nil)
        assert(list.getMemoryRecord(0).Type == "u32")
        assert(list:getMemoryRecordByID(7).CurrentAddress == 0x1000)
        local row=list.getMemoryRecordByDescription("生命")
        assert(row.Value == "100")
        row.Value = "22"
        assert(list[0].Value=="100")
        stageRecord(7,999)
    "#,
        Access::Preview,
        &ScriptControl::default(),
    )
    .unwrap();
    assert_eq!(preview.changes()[0].bytes, 999u32.to_le_bytes());
}

#[test]
fn only_text_in_a_fresh_whitelisted_environment() {
    script(r#"
        for _,key in ipairs({"os","io","debug","load","require","loadfile","dofile","package",
                "coroutine","pcall","xpcall","getmetatable","setmetatable","getfenv","collectgarbage","rawset","ffi",
                "openProcess","shellExecute","createThread","registerAutoAssemblerCommand"}) do
            assert(_G[key]==nil,key)
        end
        assert(string.dump==nil and ("").dump==nil and ("").gsub==nil and ("").match==nil)
        custom=42
    "#).unwrap();
    script("assert(custom==nil)").unwrap();
    assert!(check_script("local =1").is_err());
    assert!(check_script("error('not executed')").is_ok());
    assert!(check_script("\x1bLua").is_err());
    assert!(check_script(&" ".repeat(65537)).is_err());
    assert!(script("return string.rep('xx', 999999999)").is_err());
    assert!(script("return string.find('abc', 'a*', 1, false)").is_err());
    assert!(script("return string.byte(('a'):rep(2000))").is_err());
}

#[test]
fn malicious_resource_use_fails_without_poisoning_next_vm() {
    let now = Instant::now();
    for source in [
        "while true do end",
        "local function spin() return spin() end spin()",
        "local function recurse() return 1 + recurse() end recurse()",
        "local s = 'x' while true do s = s..s end",
        "for i=1,1025 do print(i) end",
        "for i=1,5 do print(string.rep('x',16384)) end",
        "for i=1,32769 do readInteger(0x1000) end",
    ] {
        assert!(
            script(source).is_err(),
            "expected resource error for {source}"
        );
    }
    let control = ScriptControl::default();
    control.cancel();
    assert!(matches!(
        run_script(
            ScriptContext::new(data()),
            "return 2",
            Access::Inspect,
            &control
        ),
        Err(Error::Cancelled)
    ));
    assert!(now.elapsed() < Duration::from_secs(20));
    assert_eq!(script("return 42").unwrap().rows()[0].value, "42");
}

fn plugin() -> Manifest {
    Manifest {
        format: 1,
        id: "demo.counter".to_owned(),
        name: "演示".to_owned(),
        version: "1.0.0".to_owned(),
        description: "演示离线数据检查".to_owned(),
        access: Access::Inspect,
        source: "return 42".to_owned(),
    }
}

#[test]
fn registration_is_inert_idempotent_and_does_not_retain_permissions_on_replace() {
    let dir = tempfile::tempdir().unwrap();
    let registry = Registry::new(dir.path().join("仓库"));
    assert!(registry.list().unwrap().is_empty());
    assert!(!registry.directory().exists());
    let mut manifest = plugin();
    manifest.source = "error('never on install')".to_owned();
    assert_eq!(
        registry.install(manifest.clone(), false).unwrap(),
        InstallResult::Installed
    );
    assert!(registry.check_enabled(&manifest).is_err());
    registry.set_enabled(&manifest.id, true).unwrap();
    assert_eq!(
        registry.install(manifest.clone(), false).unwrap(),
        InstallResult::Unchanged
    );
    registry.check_enabled(&manifest).unwrap();
    assert!(registry.install(plugin(), false).is_err());
    assert_eq!(
        registry.install(plugin(), true).unwrap(),
        InstallResult::Replaced
    );
    registry.set_enabled(&manifest.id, true).unwrap();
    assert!(registry.check_enabled(&manifest).is_err());
    registry.check_enabled(&plugin()).unwrap();
    registry.remove(&manifest.id).unwrap();
    assert!(registry.list().unwrap().is_empty());
    assert!(registry.remove(&manifest.id).is_err());
}

#[test]
fn invalid_manifests_and_transactional_files() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("插件.json");
    let script_file = dir.path().join("文件.lua");
    plugin().save(&file, false).unwrap();
    assert!(plugin().save(&file, false).is_err());
    assert_eq!(Manifest::load(&file).unwrap(), plugin());
    save_script(&script_file, "return 1", false).unwrap();
    assert!(save_script(&script_file, "return 2", false).is_err());
    assert_eq!(load_script(&script_file).unwrap(), "return 1");
    fs::write(&script_file, b"\xEF\xBB\xBFreturn 3").unwrap();
    assert_eq!(load_script(&script_file).unwrap(), "return 3");
    fs::write(&script_file, b"\x1bLua").unwrap();
    assert!(load_script(&script_file).is_err());
    let body = fs::read_to_string(&file).unwrap();
    for bad in [
        body.replace("demo.counter", "../outside"),
        body.replace("demo.counter", "evil:evil"),
        body.replacen('{', "{\"auto\":true,", 1),
        body.replacen('{', "{\"format\":1,", 1),
        body.replace("return 42", "function("),
        body.replace("1.0.0", "1.x.0"),
        body.replace("inspect", "dll"),
    ] {
        assert!(
            Manifest::parse(&bad).is_err(),
            "unexpectedly accepted {bad}"
        );
    }
    let dir = dir.path().join("registry");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("installed-v1.json"), "malformed").unwrap();
    assert!(Registry::new(&dir).install(plugin(), false).is_err());
    assert_eq!(
        fs::read_to_string(dir.join("installed-v1.json")).unwrap(),
        "malformed"
    );
}

#[test]
fn replacement_and_permission_escalation_require_a_new_review() {
    use ce_core::extensions::InstalledPlugin;
    let temp = tempfile::tempdir().unwrap();
    let registry = Registry::new(temp.path());
    let initial = InstalledPlugin {
        enabled: false,
        manifest: plugin(),
    };
    registry
        .update_reviewed(None, Some(initial.clone()))
        .unwrap();
    let mut enabled = initial.clone();
    enabled.enabled = true;
    registry
        .update_reviewed(Some(&initial), Some(enabled.clone()))
        .unwrap();
    let mut changed = enabled.clone();
    changed.manifest.access = Access::Preview;
    assert!(
        registry
            .update_reviewed(Some(&enabled), Some(changed.clone()))
            .is_err()
    );
    changed.enabled = false;
    registry
        .update_reviewed(Some(&enabled), Some(changed.clone()))
        .unwrap();
    assert!(registry.check_enabled(&plugin()).is_err());
    assert!(registry.update_reviewed(Some(&enabled), None).is_err());
    assert!(
        registry
            .update_reviewed(None, Some(enabled.clone()))
            .is_err()
    );
    assert!(
        registry
            .update_reviewed(Some(&initial), Some(enabled))
            .is_err()
    );
    assert_eq!(registry.resolve("demo.counter").unwrap(), changed);
    let mut other = changed.clone();
    other.manifest.id = "other".to_owned();
    assert!(
        registry
            .update_reviewed(Some(&changed), Some(other))
            .is_err()
    );
    registry.update_reviewed(Some(&changed), None).unwrap();
    assert!(registry.list().unwrap().is_empty());
}

#[test]
fn manifests_are_self_contained_unambiguous_and_versioned() {
    let temp = tempfile::tempdir().unwrap();
    let json = serde_json::to_string(&plugin()).unwrap();
    for field in ["path", "script", "dll", "network", "autoRun", "permissions"] {
        let with_path = json.replacen('{', &format!("{{\"{field}\":\"../outside.lua\","), 1);
        assert!(Manifest::parse(&with_path).is_err(), "{with_path}");
    }
    for id in [
        "",
        "1bad",
        ".here",
        "bad.",
        "two..dots",
        "Bad",
        "Demo.counter",
        "bad name",
        "demo/counter",
        "相同",
        "demo\u{2067}x",
    ] {
        assert!(
            Manifest::parse(&json.replace("demo.counter", id)).is_err(),
            "{id}"
        );
    }
    for json in [
        json.replace("\"format\":1", "\"format\":2"),
        json.replace("演示离线数据检查", "演示\u{202e}离线数据检查"),
        json.replace("return 42", ""),
        json.replace("return 42", &"x".repeat(65537)),
    ] {
        assert!(Manifest::parse(&json).is_err());
    }
    let installed = serde_json::json!({"enabled":false, "manifest":plugin()});
    let path = temp.path().join("installed-v1.json");
    let registry = Registry::new(temp.path());
    for bad in [
        serde_json::json!({"format":2,"plugins":[installed]}),
        serde_json::json!({"format":1,"plugins":[installed,installed]}),
    ] {
        fs::write(&path, bad.to_string()).unwrap();
        assert!(registry.list().is_err());
        assert!(registry.install(plugin(), true).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), bad.to_string());
    }
}

#[test]
fn registry_copies_reviewed_source_and_respects_another_writer() {
    let temp = tempfile::tempdir().unwrap();
    let manifest_path = temp.path().join("import.json");
    let registry = Registry::new(temp.path().join("library"));
    plugin().save(&manifest_path, false).unwrap();
    let reviewed = Manifest::load(&manifest_path).unwrap();
    let mut altered = plugin();
    altered.source = "error('changed')".into();
    altered.access = Access::Preview;
    altered.save(&manifest_path, true).unwrap();
    registry.install(reviewed.clone(), false).unwrap();
    assert_eq!(registry.resolve(&reviewed.id).unwrap().manifest, reviewed);
    let lock = fs::File::open(registry.directory().join(".registry.lock")).unwrap();
    lock.try_lock().unwrap();
    assert!(registry.set_enabled(&reviewed.id, true).is_err());
    assert!(registry.check_enabled(&reviewed).is_err());
    drop(lock);
    registry.set_enabled(&reviewed.id, true).unwrap();
    registry.check_enabled(&reviewed).unwrap();
    assert!(registry.check_enabled(&altered).is_err());
}

#[test]
fn restricted_features_report_localized_reasons() {
    for (source, hint) in [
        ("pcall(print, 1)", "捕获"),
        ("xpcall(print, print)", "捕获"),
        ("coroutine.create(print)", "线程"),
        ("return io.open('anything')", "文件"),
        ("return os.time()", "系统"),
        ("require('socket')", "动态加载"),
        ("debug.getregistry()", "反射"),
        ("return ('str'):match('.')", "受限标准库"),
    ] {
        let message = script(source).unwrap_err().to_string();
        assert!(message.contains(hint), "{source} gave {message}");
    }
}

#[test]
fn review_limits_reject_whole_batches_and_invalid_scan_budgets() {
    let image = Snapshot::new(0, vec![0; 1024 * 1024 + 1]).unwrap();
    let run = |code: &str| {
        run_script(
            ScriptContext::new(image.clone()),
            code,
            Access::Preview,
            &ScriptControl::default(),
        )
    };
    for (code, hint) in [
        ("for i=0,4096 do writeBytes(i,42) end", "一批修改"),
        (
            "local text=string.rep('1',4096) for i=0,16 do writeString(i*4096,text) end",
            "一批修改",
        ),
        ("AOBScan(string.rep('FF ',256))", "扫描范围"),
        (
            "for i=1,513 do local r=getAddressList()[0] end",
            "地址表读取",
        ),
    ] {
        let err = run(code).unwrap_err();
        assert!(err.to_string().contains(hint), "{err}");
        assert!(image.bytes().iter().all(|b| *b == 0));
    }
}

#[test]
fn formatting_and_errors_do_not_reveal_vm_object_addresses() {
    for code in [
        "return string.format('%p','s')",
        "return ('%-18p'):format('x')",
        "return string.format('%%%p','q')",
        "error({})",
        "assert(false,function()end)",
        "error(_G)",
    ] {
        let message = script(code).unwrap_err().to_string();
        assert!(!message.contains("0x"), "{code} produced {message}");
    }
    let report =
        script("assert(tonumber('ff',16)==255) return string.format('%%p: %04X',31)").unwrap();
    assert_eq!(report.rows()[0].value, "%p: 001F");
    assert!(check_script("-- \u{202e}hidden\nreturn 1").is_err());
    assert!(check_script("-- visible\\u{202e}\nreturn 1").is_ok());
    assert!(script("return tonumber(('7'):rep(16384)..'1')").is_err());
}

#[test]
fn fixed_width_code_pages_round_trip_and_reject_lossy_strings() {
    let mut editor = Editor::new(Snapshot::new(0, vec![0; 32]).unwrap());
    let code = r#"
        writeValue(0,"gbk","中文",4)
        writeValue(4,"gb18030","🌱",4)
        writeValue(8,"windows-1252","€",1)
        writeValue(9,"big5","測試",4)
        writeValue(13,"shift_jis","日本",4)
    "#;
    let report = run_script(
        ScriptContext::new(editor.image().clone()),
        code,
        Access::Preview,
        &ScriptControl::default(),
    )
    .unwrap();
    report.apply(&mut editor).unwrap();
    assert_eq!(editor.image().read(0, 4).unwrap(), [0xd6, 0xd0, 0xce, 0xc4]);
    assert_eq!(editor.image().read(8, 1).unwrap(), [0x80]);
    let code = r#"
        assert(readValue(0,"gbk",4)=="中文")
        assert(readValue(4,"gb18030",4)=="🌱")
        assert(readValue(8,"windows-1252",1)=="€")
        assert(readValue(9,"big5",4)=="測試")
        assert(readValue(13,"shift_jis",4)=="日本")
    "#;
    let run = |code: &str| {
        run_script(
            ScriptContext::new(editor.image().clone()),
            code,
            Access::Preview,
            &ScriptControl::default(),
        )
    };
    run(code).unwrap();
    for source in [
        "writeValue(0,'gbk','🌱',4)",
        "writeValue(0,'windows-1252','汉',4)",
        "writeValue(0,'utf8',string.char(255),4)",
        "writeString(0,string.char(255))",
        "readValue(0,'gbk',1)",
        "readValue(4,'gbk',4)",
    ] {
        assert!(run(source).is_err(), "{source}");
    }
}

#[test]
fn typed_queries_use_code_pages_table_symbols_and_the_same_inclusive_ranges() {
    use ce_core::Address;
    let image = Snapshot::new(
        0x8000,
        vec![0xd6, 0xd0, 0xce, 0xc4, 0x64, 0, 0, 0, 0x64, 0, 0, 0],
    )
    .unwrap();
    let mut context = ScriptContext::new(image);
    let mut table = Table::default();
    table
        .symbols
        .insert("payload".to_owned(), Address::absolute(0x8000));
    context.table = table.into();
    let script = r#"
        assert(not canProposeChanges())
        local a=findValue("gbk","中文")
        assert(a.Count==1 and a[0]=="8000")
        assert(readValue("payload","gbk",4)=="中文")
        assert(readByte("payload",true)==-42)
        assert(findValue("u32",100,"payload+4","8006")==nil)
        local b=findValue("u32",100,"payload+4","800B",1)
        assert(b.Count==1 and b[0]=="8004" and b.Truncated)
        assert(getAddress("payload+4")==getAddress(b[0]))
        assert(findValue("bits","0110????").Count==2)
    "#;
    run_script(context, script, Access::Inspect, &ScriptControl::default()).unwrap();
}
