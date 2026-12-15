//! Regressions from checking the VCB-S_Collation examples and real release trees.
use ati::{Report, RuleSet, inspect_path_with_rules};
use std::{
    fs,
    path::PathBuf,
    sync::{
        LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
};

const ROOT: &str = "[VCB-Studio] Show [Ma10p_1080p]";
const STEM: &str = "[VCB-Studio] Show [01][Ma10p_1080p][x265_flac]";
static RULES: LazyLock<RuleSet> = LazyLock::new(|| RuleSet::bundled().unwrap());
struct Project(PathBuf);
impl Project {
    fn new(name: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let tmp = std::env::temp_dir().join(format!(
            "ati-collation-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&tmp).unwrap();
        let path = tmp.join(name);
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn add(&self, file: &str, data: impl AsRef<[u8]>) {
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    fn scan(&self, deep: bool) -> Report {
        inspect_path_with_rules(&self.0, deep, &RULES).unwrap()
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0.parent().unwrap());
    }
}
fn has(r: &Report, code: &str) -> bool {
    r.issues.iter().any(|issue| issue.code == code)
}
#[test]
fn valid_profile_examples_and_independent_consistency_check() {
    for (profile, format) in [
        ("Ma10p_1080p_HDR", "x265_12flac"),
        ("Pro10p_1080p", "svtav1_flac"),
    ] {
        let p = Project::new(&format!("[A&B&VCB-Studio] Test [{profile}]"));
        p.add(
            &format!("[A&B&VCB-Studio] Test [{profile}][{format}].mkv"),
            [1],
        );
        let report = p.scan(false);
        assert!(report.issues.is_empty(), "{report}");
    }
    let p = Project::new(ROOT);
    p.add("[VCB-Studio] Show [01][Ma444-10p_1080p][x265_bad].mkv", [1]);
    let r = p.scan(false);
    assert!(
        has(&r, "season-profile-mismatch") && has(&r, "invalid-name"),
        "{r}"
    );
}
#[test]
fn ass_must_match_full_local_video_basename() {
    let p = Project::new(ROOT);
    p.add(&format!("{STEM}.mkv"), [1]);
    p.add(&format!("{STEM}.Cht&Jap.ass"), [1]);
    p.add(&format!("SPs/{STEM}.tc.ass"), [1]);
    p.add(&format!("{}.ass", STEM.replace("flac", "aac")), [1]);
    let r = p.scan(false);
    assert_eq!(
        r.issues
            .iter()
            .filter(|i| i.code == "ass-without-video")
            .count(),
        2,
        "{r}"
    );
    assert!(has(&r, "font-package-missing"));
}
#[test]
fn scan_numbering_and_meaningful_cover_names_are_separate() {
    let p = Project::new(ROOT);
    p.add(&format!("{STEM}.mkv"), [1]);
    for file in ["01.webp", "03.webp"] {
        p.add(&format!("Scans/Vol.1/{file}"), [1]);
    }
    for file in ["01. Title.flac", "Scans/Cover.jpg", "Scans/Back Cover.jpg"] {
        p.add(&format!("CDs/[240101] OST (flac+jpg)/{file}"), [1]);
    }
    let r = p.scan(false);
    assert_eq!(
        r.issues.iter().map(|i| i.code).collect::<Vec<_>>(),
        ["scan-numbering"],
        "{r}"
    );
}
#[test]
fn episodes_with_qualifiers_count_towards_the_sequence() {
    let p = Project::new(ROOT);
    for tag in ["01", "02(OVA)", "03", "03.5"] {
        p.add(&format!("{}.mkv", STEM.replace("01", tag)), [1]);
    }
    for tag in ["NCOP01", "NCOP02_EP03", "NCOP03"] {
        p.add(&format!("SPs/{}.mkv", STEM.replace("01", tag)), [1]);
    }
    let r = p.scan(false);
    assert!(!has(&r, "episode-numbering"), "{r}");
    p.add(&format!("{}.mkv", STEM.replace("01", "05(29)")), [1]);
    assert!(has(&p.scan(false), "episode-numbering"));
}
#[test]
fn series_scope_survives_an_extra_root_file() {
    let p = Project::new("[VCB-Studio] Series");
    p.add("readme about WebP.txt", [1]);
    let second = ROOT.replace("Show", "Next");
    for season in [ROOT, &second] {
        p.add(&format!("{season}/{STEM}.mkv"), [1]);
        p.add(
            &format!("{season}/CDs/[240101] OST (flac+webp)/01. A.flac"),
            [1],
        );
    }
    p.add(
        &format!("{ROOT}/CDs/[240101] OST (flac+webp)/Scans/01.webp"),
        [1],
    );
    let r = p.scan(false);
    let bad = r
        .issues
        .iter()
        .filter(|i| i.code == "cd-format-mismatch")
        .collect::<Vec<_>>();
    assert_eq!(bad.len(), 1, "{r}");
    assert!(bad[0].path.starts_with(&second));
    assert!(!has(&r, "invalid-season-name"));
}
#[test]
fn independent_empty_and_character_checks() {
    let p = Project::new(ROOT);
    p.add("Scans/a\u{0300}.jpg", []);
    let r = p.scan(false);
    assert!(has(&r, "unexpected-character") && has(&r, "empty-file"));
}

#[test]
fn audio_order_within_the_lossy_group_is_flexible_but_count_tokens_must_be_unique() {
    let p = Project::new(ROOT);
    p.add(
        &format!("{}.mkv", STEM.replace("flac", "flac_ac3_2aac")),
        [1],
    );
    let r = p.scan(false);
    assert!(r.issues.is_empty(), "{r}");
    p.add(
        &format!(
            "{}.mkv",
            STEM.replace("[01]", "[02]").replace("flac", "flac_aac_aac")
        ),
        [1],
    );
    let r = p.scan(false);
    assert_eq!(r.issues.len(), 1, "{r}");
    assert!(has(&r, "filename-audio-format"));
}

#[test]
fn fonts_and_missing_episodes_are_evaluated_per_season() {
    let p = Project::new("[VCB-Studio] Series");
    for tag in ["First", "Second"] {
        let prefix = ROOT.replace("Show", tag);
        for ext in ["mkv", "tc.ass"] {
            p.add(
                &format!("{prefix}/{}.{ext}", STEM.replace("Show", tag)),
                [1],
            );
        }
        if tag == "First" {
            p.add(&format!("{prefix}/[VCB-Studio] First [Fonts].7z"), [1]);
        } else {
            p.add(
                &format!(
                    "{prefix}/SPs/{}.mkv",
                    STEM.replace("Show", tag)
                        .replace("[01]", "[Web Preview 02]")
                ),
                [1],
            );
        }
    }
    let r = p.scan(false);
    assert_eq!(r.issues.len(), 2, "{r}");
    assert!(r.issues.iter().all(|i| i.path.contains("Second")));
    assert!(
        r.issues
            .iter()
            .any(|i| i.code == "episode-numbering" && i.message.contains("缺少 01"))
    );
    assert!(has(&r, "font-package-missing"));
}

#[test]
fn cue_names_and_numbered_discs_are_checked_without_binary_content() {
    let p = Project::new(ROOT);
    p.add(&format!("{STEM}.mkv"), [1]);
    for f in ["Disc 1/D.cue", "Disc 2/01. D.flac", "Disc 2/Custom.log"] {
        p.add(&format!("CDs/[240101] OST (flac)/{f}"), [1]);
    }
    let r = p.scan(false);
    assert!(has(&r, "cue-audio-layout"), "{r}");
    assert!(!has(&r, "cd-cover-missing"), "{r}");
}

#[test]
fn bad_cue_reference_does_not_hide_structural_errors_or_invent_a_cover_error() {
    let p = Project::new(ROOT);
    p.add("CDs/[240101] OST (flac)/D.cue",b"\xef\xbb\xbfREM FILE \"Fake.flac\" WAVE\r\nFILE\t\"Sub/D.flac\" WAVE\r\nTRACK 01 AUDIO\r\nINDEX 01 00:00:75\r\n");
    let r = p.scan(true);
    for code in ["cue-audio-layout", "cue-index-format", "cue-structure"] {
        assert!(has(&r, code), "{r}");
    }
    assert!(!has(&r, "cd-cover-missing"));
}

#[test]
fn album_format_order_and_invalid_dates_are_independent() {
    let p = Project::new(ROOT);
    p.add(&format!("{STEM}.mkv"), [1]);
    for name in ["01. A.flac", "Scans/01.webp"] {
        p.add(
            &format!("CDs/Album CDs/[230229] OST (webp+flac)/{name}"),
            [1],
        );
        p.add(
            &format!("CDs/Album CDs/[240229] OST (flac+webp)/{name}"),
            [1],
        );
    }
    let r = p.scan(false);
    assert_eq!(r.issues.len(), 2, "{r}");
    assert!(r.issues.iter().all(|i| i.path.contains("230229")));
    assert!(has(&r, "cd-album-name") && has(&r, "cd-format-mismatch"));
}
