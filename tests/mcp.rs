#![cfg(feature = "cli")]
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
};

struct Client {
    process: Child,
    stdout: BufReader<ChildStdout>,
    id: u64,
}
impl Drop for Client {
    fn drop(&mut self) {
        self.process.stdin.take();
        let _ = self.process.wait();
    }
}
impl Client {
    fn start(root: &Path, write: bool) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rescue"));
        cmd.args(["mcp", "--source-root"])
            .arg(root.join("src"))
            .arg("--output-root")
            .arg(root.join("out"));
        if write {
            cmd.arg("--allow-writes");
        }
        let mut process = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(process.stdout.take().unwrap());
        let mut c = Self {
            process,
            stdout,
            id: 0,
        };
        let ret = c.request("initialize", json!({"protocolVersion":"2025-06-18"}));
        assert_eq!(ret["protocolVersion"], "2025-06-18");
        c.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        c
    }
    fn send(&mut self, msg: Value) {
        writeln!(self.process.stdin.as_mut().unwrap(), "{msg}").unwrap();
    }
    fn receive(&mut self) -> Value {
        let mut line = String::new();
        assert_ne!(self.stdout.read_line(&mut line).unwrap(), 0);
        serde_json::from_str(&line).unwrap()
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","method":method,"id":self.id,"params":params}));
        let ret = self.receive();
        assert_eq!(ret["id"], self.id);
        assert!(ret.get("error").is_none(), "{ret}");
        ret["result"].clone()
    }
    fn call(&mut self, op: &str, args: Value, error: bool) -> Value {
        let ret = self.request(
            "tools/call",
            json!({"name":format!("rescue_{op}"),"arguments":args}),
        );
        assert_eq!(ret["isError"], error, "{ret}");
        let data = ret["structuredContent"].clone();
        assert_eq!(
            data,
            serde_json::from_str::<Value>(ret["content"][0]["text"].as_str().unwrap()).unwrap()
        );
        data
    }
}
fn dirs() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for d in ["src", "out"] {
        fs::create_dir(root.join(d)).unwrap();
    }
    fs::write(root.join("src/input"), b"USB-example").unwrap();
    temp
}
#[test]
fn explicit_write_scope_and_no_shell_flags() {
    let tmp = dirs();
    let root = tmp.path();
    let mut c = Client::start(root, false);
    let list = c.request("tools/list", json!({}));
    for t in list["tools"].as_array().unwrap() {
        assert!(t["inputSchema"]["properties"].get("output").is_none());
        assert_ne!(t["name"], "rescue_mcp");
    }
    let export = json!({"image":"input","output":"copy","offset":"0","length":3});
    for params in [
        json!({"name":"rescue_export","arguments":export}),
        json!({"name":"rescue_scan","arguments":[]}),
    ] {
        c.send(json!({"jsonrpc":"2.0","method":"tools/call","id":"invalid","params":params}));
        assert_eq!(c.receive()["error"]["code"], -32602);
    }
    fs::create_dir(root.join("src/@output")).unwrap();
    assert_eq!(
        c.call("files", json!({"path":"@output"}), false)["entries"],
        json!([])
    );
    assert_eq!(
        c.call("files", json!({}), false)["entries"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(!root.join("out/copy").exists());
    let tree = c.call("identify_tree", json!({"dir":"@source"}), false);
    assert_eq!(tree["records"][0]["path"], "input");
    assert_eq!(tree["total_records"], 1);
    c.call("scan", json!({"image":"input","output":"sneaky"}), true);
    c.call("scan", json!({"image":"input","threads":"-1"}), true);
    c.call("scan", json!({"image":"input","formats":["--help"]}), true);
    assert_eq!(c.request("ping", json!({})), json!({}));
    let page = c.call("formats", json!({"extended":true}), false);
    assert_eq!(page["total_records"], 347);
    assert_eq!(page["next_offset"], 64);
    let second = c.call("status", json!({"offset":"64","limit":2}), false);
    assert_eq!(second["next_offset"], 66);
    let mut c = Client::start(root, true);
    for name in [
        "../copy",
        "/root",
        "a/../b",
        "a\\b",
        "d:stream",
        "COM1.txt",
        "..",
        "name.",
        "bad//name",
        "a\u{0}b",
    ] {
        let mut bad = export.clone();
        bad["output"] = json!(name);
        c.call("export", bad, true);
    }
    c.call("export", export.clone(), false);
    c.call("export", export, true);
    assert_eq!(fs::read(root.join("out/copy")).unwrap(), b"USB");
    c.call(
        "export",
        json!({"image":"@output/copy","output":"second","offset":1,"length":2}),
        false,
    );
    assert_eq!(fs::read(root.join("out/second")).unwrap(), b"SB");
    assert_eq!(fs::read(root.join("src/input")).unwrap(), b"USB-example");
    assert!(!root.join("copy").exists());
}
#[test]
fn refuses_overlapping_folders_and_unscoped_writes() {
    let tmp = dirs();
    let src = tmp.path().join("src");
    fs::create_dir(src.join("nested")).unwrap();
    for args in [
        vec!["--allow-writes"],
        vec!["--output-root", "."],
        vec!["--output-root", "nested", "--allow-writes"],
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_rescue"))
            .current_dir(&src)
            .args(["mcp", "--source-root", "."])
            .args(args)
            .output()
            .unwrap();
        assert!(!run.status.success());
    }
}
#[test]
#[cfg(unix)]
fn refuses_links_and_indirect_escapes() {
    use std::os::unix::fs::symlink;
    let tmp = dirs();
    let root = tmp.path();
    symlink(root, root.join("out/link")).unwrap();
    symlink(root.join("src/input"), root.join("src/link")).unwrap();
    let mut c = Client::start(root, true);
    c.call("scan", json!({"image":"link"}), true);
    c.call(
        "assemble",
        json!({"image":"input","map":"link","output":"file","raw":true}),
        true,
    );
    c.call(
        "export",
        json!({"image":"input","offset":0,"length":1,"output":"link/escaped"}),
        true,
    );
    assert!(!root.join("escaped").exists());
}
#[test]
fn bad_frames_are_drained_and_cancellation_keeps_server_responsive() {
    let tmp = dirs();
    let root = tmp.path();
    fs::File::create(root.join("src/large"))
        .unwrap()
        .set_len(512 << 20)
        .unwrap();
    let mut c = Client::start(root, false);
    c.send(json!({"data":"x".repeat(1<<20)}));
    assert_eq!(c.receive()["error"]["code"], -32600);
    let result = c.call(
        "scan",
        json!({"background":true,"image":"large","threads":1,"chunk_size":1024}),
        false,
    );
    let job = result["job_id"].clone();
    c.call("cancel", json!({"job_id":1000}), true);
    c.call("cancel", json!({"job_id":job}), false);
    for _ in 0..500 {
        let status = c.call("status", json!({"job_id":job}), false);
        if status["status"] == "cancelled" {
            assert_eq!(c.request("ping", json!({})), json!({}));
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("cancellation did not finish")
}

#[test]
fn cancelled_training_and_verification_do_not_publish() {
    let tmp = dirs();
    let root = tmp.path();
    let token = rescue::Cancel::default();
    token.cancel();
    let model = root.join("out/model.json");
    let err = rescue::ai::train_with_cancel(&root.join("src"), &model, &token).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
    assert!(!model.exists());
    let err = rescue::verify_with_cancel(&root.join("out"), &token)
        .err()
        .unwrap();
    assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
}

#[test]
fn mbr_and_partition_log_operations_remain_scoped_to_copies() -> std::io::Result<()> {
    let temp = dirs();
    let root = temp.path();
    let mut image = vec![0; 1024 * 1024];
    image[446] = 0x80;
    image[450] = 0x83;
    image[454..458].copy_from_slice(&16u32.to_le_bytes());
    image[458..462].copy_from_slice(&1000u32.to_le_bytes());
    image[510..512].copy_from_slice(&[0x55, 0xaa]);
    fs::write(root.join("src/disk.dd"), &image)?;
    let mut c = Client::start(root, true);
    for (op, output) in [
        ("save_backup", "backup.log"),
        ("save_headers", "header.log"),
        ("clear_mbr", "empty.dd"),
        ("restore_mbr_code", "boot.dd"),
    ] {
        let r = c.call(op, json!({"image":"disk.dd","output":output}), false);
        if op.starts_with("save_") {
            use sha2::{Digest, Sha256};
            let expected = Sha256::digest(fs::read(root.join("out").join(output))?);
            assert_eq!(r["records"][0]["sha256"], format!("{expected:x}"));
        } else {
            assert!(
                r["records"][0]["action"]
                    .as_str()
                    .unwrap()
                    .contains("new image copy")
            );
        }
        assert!(root.join("out").join(output).is_file());
    }
    let plan = json!({"scheme":"mbr","partitions":[{"offset":8192,"size":512000,"type":"83","active":true}]});
    fs::write(root.join("src/layout.json"), plan.to_string())?;
    let changed = c.call(
        "write_layout",
        json!({"image":"@output/empty.dd","map":"layout.json","output":"restored.dd"}),
        false,
    );
    assert_eq!(changed["records"][0]["size"], 512000);
    assert_eq!(changed["summary"]["scheme"], "MBR");
    c.call(
        "write_layout",
        json!({"image":"disk.dd","map":"../layout.json","output":"escaped.dd"}),
        true,
    );
    assert!(!root.join("out/escaped.dd").exists());
    let records = c.call(
        "backup_index",
        json!({"backup":"@output/backup.log"}),
        false,
    );
    assert_eq!(records["records"][0]["partitions"], 1);
    let ret = c.call(
        "load_backup",
        json!({"image":"@output/empty.dd","backup":"@output/backup.log","entry":1}),
        false,
    );
    assert_eq!(ret["records"][0]["offset"], 8192);
    assert_eq!(fs::read(root.join("out/empty.dd"))?[446..510], [0; 64]);
    assert_eq!(fs::read(root.join("out/boot.dd"))?[440..], image[440..]);
    assert_eq!(fs::read(root.join("src/disk.dd"))?, image);
    Ok(())
}

#[test]
fn ordinary_image_write_scope_does_not_grant_devices() {
    let root = dirs();
    for writes in [false, true] {
        let mut c = Client::start(root.path(), writes);
        let list = c.request("tools/list", json!({}));
        for op in ["rescue_devices", "rescue_acquire_disk"] {
            assert!(
                list["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["name"] != op)
            );
            c.send(json!({"jsonrpc":"2.0","method":"tools/call","id":"no-grant","params":{"name":op,"arguments":{"disk":"input","output":"new"}}}));
            assert_eq!(c.receive()["error"]["code"], -32602);
        }
        assert!(!root.path().join("out/new").exists());
    }
}

#[test]
fn forced_architecture_geometry_and_scoped_photorec_scripts() {
    let tmp = dirs();
    let src = tmp.path().join("src/table.dd");
    let mut disk = vec![0u8; 1024 * 1024];
    let slot = 446 + 16 * 2;
    disk[slot + 4] = 0x83;
    disk[slot + 8..slot + 12].copy_from_slice(&38u32.to_le_bytes());
    disk[slot + 12..slot + 16].copy_from_slice(&80u32.to_le_bytes());
    disk[510..512].copy_from_slice(&[85, 170]);
    fs::write(src, &disk).unwrap();
    let mut client = Client::start(tmp.path(), false);
    let layout = client.call(
        "inspect",
        json!({"image":"table.dd","architecture":"mbr","heads":8,"sectors_per_track":4}),
        false,
    );
    assert_eq!(layout["records"][0]["order"], 3);
    assert_eq!(layout["records"][0]["chs"]["start_lba"], 38);
    assert_eq!(layout["records"][0]["chs"]["end_lba"], 117);
    assert_eq!(layout["summary"]["geometry"]["heads"], 8);
    let scan=client.call("scan",json!({"image":"table.dd","photorec_cmd":"partition_i386,3,blocksize,512,fileopt,everything,disable,png,enable,search"}),false);
    assert_eq!(scan["summary"]["range_offset"], 38 * 512);
    assert_eq!(scan["summary"]["scanned"], 80 * 512);
    client.call(
        "scan",
        json!({"image":"table.dd","photorec_cmd":"partition_i386,1,search"}),
        true,
    );
    client.call(
        "scan",
        json!({"image":"table.dd","photorec_cmd":"partition_none,search,../../image"}),
        true,
    );
    client.call("inspect", json!({"image":"table.dd","heads":0}), true);
    assert_eq!(fs::read_dir(tmp.path().join("out")).unwrap().count(), 0);
}

#[test]
fn testdisk_script_scope_is_enforced_before_the_first_write() {
    let tmp = dirs();
    let mut table = vec![0; 2 << 20];
    table[510..512].copy_from_slice(&[85, 170]);
    table[450] = 0x83;
    table[454..458].copy_from_slice(&32u32.to_le_bytes());
    table[458..462].copy_from_slice(&500u32.to_le_bytes());
    let image = tmp.path().join("src/master.dd");
    fs::write(&image, &table).unwrap();
    let mut ro = Client::start(tmp.path(), false);
    let read = json!({"image":"master.dd","script":"partition_i386,geometry,H,16,S,63,analyse"});
    let result = ro.call("testdisk", read.clone(), false);
    assert_eq!(result["records"][0]["chs"]["start_lba"], 32);
    let backup = json!({"image":"master.dd","script":"partition_i386,analyse,backup"});
    ro.call("testdisk", backup.clone(), true);
    let mut clear = json!({"image":"master.dd","script":"partition_i386,delete"});
    ro.call("testdisk", clear.clone(), true);
    let copy = json!({"image":"master.dd","script":"partition_i386,advanced,1,copy"});
    ro.call("testdisk", copy.clone(), true);
    let search = json!({"image":"master.dd","script":"partition_i386,advanced,1,superblock"});
    assert_eq!(ro.call("testdisk", search, false)["summary"]["found"], 0);
    assert!(
        !ro.request("tools/list", json!({}))["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "rescue_testdisk_copy")
    );
    let mut rw = Client::start(tmp.path(), true);
    for script in [
        "partition_i386,analyse",
        "partition_i386,advanced,1,superblock",
        "analyse,backup,write",
        "advanced,1,list,filecopy,write",
        "partition_none,delete",
    ] {
        rw.call(
            "testdisk_copy",
            json!({"image":"master.dd","script":script,"output":"layout.log"}),
            true,
        );
    }
    assert!(!tmp.path().join("out/layout.log").exists());
    let mut copy = copy;
    copy["output"] = "part.dd".into();
    copy["max_output_bytes"] = 255999.into();
    rw.call("testdisk_copy", copy.clone(), true);
    assert!(!tmp.path().join("out/part.dd").exists());
    copy["max_output_bytes"] = 256000.into();
    let imaged = rw.call("testdisk_copy", copy, false);
    assert_eq!(imaged["summary"]["bytes"], 256000);
    assert_eq!(imaged["summary"]["offset"], 32 * 512);
    assert_eq!(imaged["progress"]["bytes"], 256000);
    assert_eq!(
        fs::read(tmp.path().join("out/part.dd")).unwrap(),
        table[32 * 512..532 * 512]
    );
    let mut args = backup;
    args["output"] = "layout.log".into();
    let saved = rw.call("testdisk_copy", args.clone(), false);
    assert_eq!(
        saved["summary"]["backup_sha256"].as_str().unwrap().len(),
        64
    );
    assert!(tmp.path().join("out/layout.log").is_file());
    rw.call("testdisk_copy", args, true);
    rw.call("testdisk", clear.clone(), true);
    clear["output"] = "clear.dd".into();
    clear["max_output_bytes"] = (table.len() - 1).into();
    rw.call("testdisk_copy", clear.clone(), true);
    let output = tmp.path().join("out/clear.dd");
    assert!(!output.exists());
    clear["max_output_bytes"] = table.len().into();
    let result = rw.call("testdisk_copy", clear, false);
    assert_eq!(result["summary"]["change"], "delete");
    assert_eq!(result["summary"]["bytes"], table.len());
    let mut expected = table.clone();
    expected[446..510].fill(0);
    assert!(fs::read(output).unwrap() == expected);
    assert_eq!(fs::read(image).unwrap(), table);
}

#[path = "common/ext_cmd.rs"]
mod ext_cmd;

#[test]
fn photorec_ext_selection_applies_to_scan_and_recovery() {
    let tmp = dirs();
    let root = tmp.path();
    let source = root.join("src/ext.img");
    let bytes = ext_cmd::volume();
    fs::write(&source, &bytes).unwrap();
    let mut client = Client::start(root, true);
    let scan = client.call(
        "scan",
        json!({"image":"ext.img","photorec_cmd":"partition_none,ext2_inode,16,fileopt,everything,disable,bmp,enable,search"}),
        false,
    );
    assert_eq!(scan["total_records"], 1);
    assert_eq!(scan["records"][0]["offset"], 5120);
    assert_eq!(
        scan["summary"]["skipped_unselected"],
        bytes.len() - ext_cmd::GROUP
    );
    let recover = client.call(
        "recover",
        json!({"image":"ext.img","output":"saved","photorec_cmd":"partition_none,ext2_group,1,fileopt,everything,disable,bmp,enable,search"}),
        false,
    );
    assert_eq!(recover["total_records"], 1);
    let pos = 5120 + ext_cmd::GROUP;
    let saved = root
        .join("out/saved")
        .join(recover["records"][0]["filename"].as_str().unwrap());
    assert_eq!(fs::read(saved).unwrap(), bytes[pos..pos + 198]);
    for selection in ["ext2_inode,49", "ext2_group,3", "ext2_group,1,ext2_inode,4"] {
        client.call(
            "recover",
            json!({"image":"ext.img","output":"bad","photorec_cmd":format!("partition_none,{selection},search")}),
            true,
        );
        assert!(!root.join("out/bad").exists());
    }
    assert_eq!(fs::read(source).unwrap(), bytes);
}

#[test]
fn fidentify_explicit_inputs_cannot_escape_or_inject_options() {
    let root = dirs();
    let dir = root.path().join("src/folder");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("+gif"), b"A:\\DCIM\\").unwrap();
    fs::write(root.path().join("src/--image"), b"unknown").unwrap();
    let mut client = Client::start(root.path(), false);
    let result = client.call(
        "fidentify",
        json!({"inputs":["--image","folder"],"check":true,"hints":["ctg"]}),
        false,
    );
    assert_eq!(result["total_records"], 2);
    assert!(result["records"][0]["identification"].is_null());
    assert_eq!(result["records"][1]["identification"]["family"], "ctg");
    assert_eq!(result["records"][1]["path"], "+gif");
    assert_eq!(result["records"][1]["input"], 1);
    for input in [
        json!(["folder", "../out"]),
        json!(["/etc"]),
        json!([]),
        json!("folder"),
    ] {
        client.call("fidentify", json!({"inputs":input}), true);
    }
}

#[allow(dead_code)]
#[path = "common/boot.rs"]
mod boot;

#[test]
fn compatibility_requires_an_explicit_request_and_survives_script_selection() {
    let tmp = dirs();
    let mut disk = vec![0; 4096];
    disk[512..516].copy_from_slice(b"FDS\x1a");
    fs::write(tmp.path().join("src/disk.img"), &disk).unwrap();
    let mut ro = Client::start(tmp.path(), false);
    let strict = ro.call(
        "scan",
        json!({"image":"disk.img","extended":true,"formats":["fds"]}),
        false,
    );
    assert_eq!(strict["total_records"], 0);
    let dry = ro.call(
        "scan",
        json!({"image":"disk.img","photorec_compat":true,"formats":["fds"]}),
        false,
    );
    assert_eq!(dry["records"][0]["integrity"], "estimated");
    assert_eq!(dry["records"][0]["size"], 16);
    let mut rw = Client::start(tmp.path(), true);
    let saved=rw.call("recover",json!({"image":"disk.img","output":"compat","photorec_compat":true,
        "photorec_cmd":"partition_none,options,lowmem,blocksize,512,fileopt,everything,disable,fds,enable,search"}),false);
    assert_eq!(saved["records"][0]["offset"], 512);
    let name = saved["records"][0]["filename"].as_str().unwrap();
    assert!(name.ends_with(".estimated.fds"));
    assert_eq!(
        fs::read(tmp.path().join("out/compat").join(name)).unwrap(),
        disk[512..528]
    );
}

#[test]
fn scripted_repairs_and_backup_records_require_explicit_copies() {
    let tmp = dirs();
    let src = tmp.path().join("src");
    let out = tmp.path().join("out");
    let healthy = boot::fat32(512, 6);
    let mut bad = healthy.clone();
    bad[..512].fill(0);
    fs::write(src.join("bad.dd"), &bad).unwrap();
    let mut ro = Client::start(tmp.path(), false);
    let script = "partition_none,advanced,boot,backupfat";
    ro.call("testdisk", json!({"image":"bad.dd","script":script}), true);
    let mut rw = Client::start(tmp.path(), true);
    let request = json!({"image":"bad.dd","script":script,"output":"fixed.dd","max_files":1,"max_output_bytes":65536});
    for (field, value) in [
        ("max_output_bytes", json!(65535)),
        ("script", json!("partition_none,advanced,boot,originalfat")),
        ("script", json!("partition_none,advanced,boot,backupntfs")),
        ("output", json!("../src/other.dd")),
    ] {
        let mut denied = request.clone();
        denied[field] = value;
        rw.call("testdisk_copy", denied, true);
        assert!(!out.join("fixed.dd").exists());
    }
    let result = rw.call("testdisk_copy", request.clone(), false);
    assert_eq!(result["summary"]["repair"], "backupfat");
    assert_eq!(result["summary"]["bytes"], 65536);
    rw.call("testdisk_copy", request, true);
    assert_eq!(fs::read(src.join("bad.dd")).unwrap(), bad);
    assert_eq!(fs::read(out.join("fixed.dd")).unwrap(), healthy);
    let mut disk = vec![0; 256 * 512];
    disk[32768..32768 + bad.len()].copy_from_slice(&bad);
    fs::write(src.join("whole.dd"), &disk).unwrap();
    let mut table = json!({"image":"whole.dd","scheme":"gpt","volumes":[32768],"backup_record":[36352],"output":"table.dd"});
    rw.call("rebuild", table.clone(), true);
    assert!(!out.join("table.dd").exists());
    table["backup_record"] = json!(["35840"]);
    let result = rw.call("rebuild", table, false);
    assert_eq!(result["records"][0]["backup_record"], json!([35840]));
    let inspected = ro.call(
        "inspect",
        json!({"image":"@output/table.dd","deep":true}),
        false,
    );
    assert_eq!(inspected["records"][0]["offset"], 32768);
    assert_eq!(inspected["records"][0]["filesystem"], "FAT32");
    assert_eq!(fs::read(src.join("whole.dd")).unwrap(), disk);
    assert_eq!(
        &fs::read(out.join("table.dd")).unwrap()[32768..32768 + bad.len()],
        bad
    );
}

#[test]
fn external_journal_is_scoped_as_a_file_before_replay() {
    let tmp = dirs();
    let root = tmp.path();
    fs::write(root.join("outside"), [0; 512]).unwrap();
    let mut rw = Client::start(root, true);
    for journal in [
        "../outside",
        "@output/../outside",
        "/outside",
        "./",
        "--help",
    ] {
        let result = rw.call(
            "replay_journal",
            json!({"image":"input","external_journal":journal,"output":"copy"}),
            true,
        );
        assert_ne!(result["status"], "completed");
    }
    assert_eq!(fs::read_dir(root.join("out")).unwrap().count(), 0);
}

#[test]
fn import_uses_only_authorized_source_and_remaining_session_intervals() {
    let tmp = dirs();
    let root = tmp.path();
    let mut disk = vec![0; 18 * 512];
    for sector in [1, 4, 7, 10] {
        disk[sector * 512..sector * 512 + 198].copy_from_slice(&ext_cmd::bmp());
    }
    fs::write(root.join("src/disk.img"), &disk).unwrap();
    let session = "#1\n../other disk.img partition_none,255,blocksize,512,fileopt,everything,disable,bmp,enable,options,paranoid,keep_corrupted_file_no,wholespace,search,status=ext2_off,3,inter\n0-5\n9-17\n";
    fs::write(root.join("src/selected.ses"), session).unwrap();
    fs::write(root.join("outside.ses"), session).unwrap();
    let mut ro = Client::start(root, false);
    let args = json!({"image":"disk.img","photorec_session":"selected.ses","sector_size":512});
    let selected = ro.call("scan", args.clone(), false);
    assert_eq!(selected["total_records"], 2);
    assert_eq!(selected["records"][0]["offset"], 4 * 512);
    assert_eq!(selected["records"][1]["offset"], 10 * 512);
    let mut rw = Client::start(root, true);
    for (field, value) in [
        ("photorec_session", json!("../outside.ses")),
        ("photorec_cmd", json!("partition_none,search")),
        ("continue_from", json!("@source")),
        ("offset", json!(1)),
        ("formats", json!(["bmp"])),
    ] {
        let mut bad = args.clone();
        bad[field] = value;
        bad["output"] = "rejected".into();
        rw.call("recover", bad, true);
        assert!(!root.join("out/rejected").exists());
    }
    let mut args = args;
    args["output"] = "saved-session".into();
    let saved = rw.call("recover", args, false);
    assert_eq!(saved["total_records"], 2);
    let checked = ro.call("verify", json!({"dir":"@output/saved-session"}), false);
    assert_eq!(checked["records"][0]["completed"], true);
    assert_eq!(fs::read(root.join("src/disk.img")).unwrap(), disk);
    assert_eq!(
        fs::read_to_string(root.join("src/selected.ses")).unwrap(),
        session
    );
}

#[path = "common/orphan.rs"]
mod orphan;

#[test]
fn fat_unformat_checks_quota_session_and_write_scope() {
    let temp = dirs();
    let root = temp.path();
    let volume = orphan::volume(512);
    fs::write(root.join("src/volume"), &volume).unwrap();
    fs::write(root.join("src/selected.ses"), orphan::SESSION).unwrap();
    let args = json!({"image":"volume","photorec_cmd":orphan::SCRIPT});
    let mut ro = Client::start(root, false);
    let scan = ro.call("scan", args.clone(), false);
    assert_eq!(scan["total_records"], 1);
    assert_eq!(scan["records"][0]["integrity"], "estimated");
    assert_eq!(scan["records"][0]["offset"], 10240);
    assert_eq!(scan["records"][0]["size"], 1029);
    let mut save = args;
    save["output"] = "denied".into();
    ro.send(
        json!({"jsonrpc":"2.0","id":"forbidden","method":"tools/call",
        "params":{"name":"rescue_recover","arguments":save}}),
    );
    assert_eq!(ro.receive()["error"]["code"], -32602);
    assert!(!root.join("out/denied").exists());
    let mut rw = Client::start(root, true);
    save["max_output_bytes"] = 1028.into();
    rw.call("recover", save, true);
    assert!(!root.join("out/denied").exists());
    let session = json!({"image":"volume","photorec_session":"selected.ses","output":"saved","max_output_bytes":1029});
    let exported = rw.call("recover", session.clone(), false);
    assert_eq!(exported["total_records"], 1);
    let checked = ro.call("verify", json!({"dir":"@output/saved"}), false);
    assert_eq!(checked["records"][0]["completed"], true);
    rw.call("recover", session, true);
    assert_eq!(fs::read(root.join("src/volume")).unwrap(), volume);
}
