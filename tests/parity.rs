use ati::{cue_repair, parity};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "ati-parity-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
    fn cue(&self, text: &[u8]) -> PathBuf {
        let p = self.0.join("Disc.cue");
        fs::write(&p, text).unwrap();
        p
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn text_encoding_details_reach_report_and_json() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join("legacy.cue"), [0xd6, 0xd0]).unwrap();
    fs::write(fixture.0.join("test.log"), b"\xff\xfeA\0\r\0\n\0").unwrap();
    fs::write(fixture.0.join("test.ass"), b"\xef\xbb\xbf[Script Info]\r\n").unwrap();
    let report = ati::inspect_path(&fixture.0, true).unwrap();
    for file in &report.files {
        assert!(
            file.details
                .iter()
                .any(|detail| detail.starts_with("编码：")),
            "{}",
            file.path
        );
    }
    assert!(
        report
            .files
            .iter()
            .find(|file| file.path == "legacy.cue")
            .unwrap()
            .details
            .iter()
            .any(|detail| detail.contains("非自动识别结论"))
    );
    assert!(report.to_json().contains("UTF-16 LE"));
    assert!(
        report
            .issues
            .iter()
            .any(|issue| issue.code == "cue-encoding")
    );
}
#[test]
fn cue_preview_apply_backup_and_repeat() {
    let f = Fixture::new();
    fs::write(f.0.join("Disc.flac"), b"fLaC").unwrap();
    let original = b"REM COMMENT Disc.wav\r\nFILE \"Disc.wav\" WAVE\r\n";
    let path = f.cue(original);
    let plan = cue_repair::plan(&path, None).unwrap();
    assert!(!plan.changes.is_empty());
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!f.0.join("Disc.cue.bak").exists());
    plan.apply().unwrap();
    assert_eq!(fs::read(f.0.join("Disc.cue.bak")).unwrap(), original);
    assert_eq!(
        fs::read(&path).unwrap(),
        b"\xef\xbb\xbfREM COMMENT Disc.wav\r\nFILE \"Disc.flac\" WAVE\r\n"
    );
    let again = cue_repair::plan(&path, None).unwrap();
    assert!(again.changes.is_empty());
    again.apply().unwrap();
}
#[test]
fn cue_refuses_ambiguity_traversal_and_existing_backup() {
    let f = Fixture::new();
    fs::write(f.0.join("Disc.flac"), b"fLaC").unwrap();
    fs::write(f.0.join("Disc.wv"), b"wvpk").unwrap();
    let p = f.cue(b"FILE \"Disc.wav\" WAVE\n");
    assert!(cue_repair::plan(&p, None).is_err());
    let p = f.cue(b"FILE \"../Disc.flac\" WAVE\n");
    assert!(cue_repair::plan(&p, None).is_err());
    let p = f.cue(b"FILE \"Disc.flac\" WAVE\n");
    fs::write(f.0.join("Disc.cue.bak"), b"previous backup").unwrap();
    assert!(cue_repair::plan(&p, None).unwrap().apply().is_err());
    assert_eq!(fs::read(&p).unwrap(), b"FILE \"Disc.flac\" WAVE\n");
    assert_eq!(
        fs::read(f.0.join("Disc.cue.bak")).unwrap(),
        b"previous backup"
    );
}
#[test]
fn cue_refuses_stale_preview_and_lossy_encoding() {
    let f = Fixture::new();
    let p = f.cue(b"TITLE \"test\"\n");
    let plan = cue_repair::plan(&p, None).unwrap();
    fs::write(&p, b"edited").unwrap();
    assert!(plan.apply().is_err());
    assert_eq!(fs::read(&p).unwrap(), b"edited");
    let p = f.cue(&[0x81]);
    assert!(cue_repair::plan(&p, None).is_err());
    assert!(cue_repair::plan(&p, Some("shift_jis")).is_err());
    assert!(cue_repair::plan(&p, Some("invented")).is_err());
}
#[test]
fn cue_explicit_legacy_encoding() {
    let f = Fixture::new();
    let (text, _, failed) = encoding_rs::SHIFT_JIS.encode("TITLE \"日本語\"\r\n");
    assert!(!failed);
    let p = f.cue(&text);
    let plan = cue_repair::plan(&p, Some("shift_jis")).unwrap();
    plan.apply().unwrap();
    assert_eq!(
        fs::read(p).unwrap(),
        "\u{feff}TITLE \"日本語\"\r\n".as_bytes()
    );
}
fn video(dir: &str, number: &str) -> String {
    format!("{dir}/[VCB-S] Show [{number}][1080p][x265_flac].mkv")
}
#[test]
fn numbering_groups_revisions_and_movie_dimensions() {
    assert!(
        parity::numbering_gaps(&[video("A", "01"), video("A", "02"), video("A", "02v2")])
            .is_empty()
    );
    assert_eq!(
        parity::numbering_gaps(&[video("A", "01"), video("A", "03")]).len(),
        1
    );
    assert_eq!(
        parity::numbering_gaps(&[video("A", "01"), video("B", "02")]).len(),
        1
    );
    assert_eq!(
        parity::numbering_gaps(&[video("A", "01"), video("A", "SP02")]).len(),
        1
    );
    assert!(parity::numbering_gaps(&["[VCB-S] Movie [1080p][x265_flac].mkv".into()]).is_empty());
    let huge = parity::numbering_gaps(&[video("A", "01"), video("A", "999999999")]);
    assert_eq!(huge.len(), 1);
    assert!(huge[0].1.len() < 2000);
}
fn png(width: u32, height: u32, depth: u8, color: u8) -> Vec<u8> {
    let mut h = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    h.extend(width.to_be_bytes());
    h.extend(height.to_be_bytes());
    h.extend([depth, color, 0, 0, 0, 0, 0, 0, 0]);
    h
}
#[test]
fn png_validation_and_ratio() {
    assert!(
        (parity::png_ratio(&png(10, 10, 8, 2), 150).unwrap().unwrap() - 0.4991).abs() < 0.00001
    );
    assert_eq!(parity::png_ratio(&png(10, 10, 8, 3), 150).unwrap(), None);
    assert!((parity::png_ratio(&png(1, 8, 1, 0), 8).unwrap().unwrap() - 0.9982).abs() < 0.00001);
    assert!(parity::png_ratio(&png(0, 1, 8, 2), 150).is_err());
    assert!(parity::png_ratio(&png(1, 1, 4, 2), 150).is_err());
    assert!(parity::png_ratio(b"bad", 150).is_err());
    if let Ok(Some(ratio)) = parity::png_ratio(&png(u32::MAX, u32::MAX, 16, 6), u64::MAX) {
        assert!(ratio.is_finite());
    }
}

#[test]
fn cue_mixed_newlines_and_invalid_existing_references() {
    let f = Fixture::new();
    let p = f.cue(b"TITLE x\r\nREM y\nREM z");
    cue_repair::plan(&p, None).unwrap().apply().unwrap();
    assert_eq!(
        fs::read(&p).unwrap(),
        b"\xef\xbb\xbfTITLE x\r\nREM y\nREM z"
    );
    let p = f.cue(b"FILE \"missing.flac\" WAVE\n");
    assert!(cue_repair::plan(&p, None).is_err());
    fs::create_dir(f.0.join("folder.flac")).unwrap();
    let p = f.cue(b"FILE \"folder.flac\" WAVE\n");
    assert!(cue_repair::plan(&p, None).is_err());
    let p = f.cue(b"FILE malformed\n");
    assert!(cue_repair::plan(&p, None).is_err());
}

#[test]
fn numbering_ignores_numeric_hash_and_accepts_mixed_video_extensions() {
    assert!(
        parity::numbering_gaps(&["[VCB-S] Movie [1080p][x265_flac][12345678].mkv".into()])
            .is_empty()
    );
    let paths = [video("A", "01"), video("A", "02").replace(".mkv", ".mp4")];
    assert!(parity::numbering_gaps(&paths).is_empty());
}

#[test]
fn inspection_reports_numbering_and_png_with_rule_overrides() {
    let f = Fixture::new();
    for number in ["01", "03"] {
        let name = format!("[VCB-S] Show [{number}][1080p][x265_flac].mkv");
        fs::write(f.0.join(name), b"").unwrap();
    }
    let mut image = png(10, 10, 8, 2);
    image.resize(400, 0);
    fs::write(f.0.join("image.png"), image).unwrap();
    let rules = ati::RuleSet::bundled().unwrap();
    let r = ati::inspect_path_with_rules(&f.0, true, &rules).unwrap();
    assert!(r.issues.iter().any(|i| i.code == "episode-numbering"));
    assert!(r.issues.iter().any(|i| i.code == "png-compression"));
    let rules = ati::RuleSet::from_toml(
        "[rules.episode-numbering]\nenabled=false\n[rules.png-compression]\nenabled=false",
    )
    .unwrap();
    let r = ati::inspect_path_with_rules(&f.0, true, &rules).unwrap();
    assert!(
        !r.issues
            .iter()
            .any(|i| i.code == "episode-numbering" || i.code == "png-compression")
    );
}

#[test]
fn cli_repair_defaults_to_preview() {
    let f = Fixture::new();
    let p = f.cue(b"TITLE x\n");
    let run = |extra: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_ati-cli"))
            .arg("fix-cue")
            .args(extra)
            .arg(&p)
            .output()
            .unwrap()
    };
    assert!(run(&[]).status.success());
    assert_eq!(fs::read(&p).unwrap(), b"TITLE x\n");
    assert!(run(&["--apply"]).status.success());
    assert_eq!(fs::read(&p).unwrap(), b"\xef\xbb\xbfTITLE x\n");
    assert!(run(&[]).status.success());
    assert_eq!(run(&["--invalid"]).status.code(), Some(2));
}

#[test]
fn torrent_diff_counts_paths_once_in_both_directions() {
    let fixture = Fixture::new();
    let write_torrent = |name: &str, files: &[(&str, u64)]| {
        let path = fixture.0.join(name);
        let mut data = String::from("d4:infod5:filesl");
        for &(file, size) in files {
            data.push_str(&format!("d6:lengthi{size}e4:pathl{}:{file}ee", file.len()));
        }
        data.push_str("e4:name4:demoee");
        fs::write(&path, data).unwrap();
        path
    };
    let old = write_torrent(
        "旧.torrent",
        &[("old", 1), ("改 大小", 1048576), ("same", 2)],
    );
    let new = write_torrent(
        "新.torrent",
        &[("z", 1), ("same", 2), ("改 大小", 1048577), ("a", 1)],
    );
    let forward = ati::compare_torrents(&old, &new).unwrap();
    assert!(forward.contains("新增 2 · 移除 1 · 大小变化 1 · 一致 1"));
    assert_eq!(
        forward.lines().skip(2).collect::<Vec<_>>(),
        [
            "[新增] a  (1 B)",
            "[新增] z  (1 B)",
            "[移除] old  (1 B)",
            "[大小变化] 改 大小  (1048576 B → 1048577 B)"
        ]
    );
    let reverse = ati::compare_torrents(&new, &old).unwrap();
    assert!(reverse.contains("新增 1 · 移除 2 · 大小变化 1 · 一致 1"));
    assert!(reverse.ends_with("[大小变化] 改 大小  (1048577 B → 1048576 B)\n"));
    let same = ati::compare_torrents(&old, &old).unwrap();
    assert!(same.contains("一致 3"));
    assert_eq!(
        same.lines().skip(2).collect::<Vec<_>>(),
        ["两个种子没有差异"]
    );
}
