//! Rename by example on names as people have them: one typed name, and what
//! the first proposal makes of the other files.

use edict_engine::text::nfc;

use super::by_example::{Answer, Question, Wanted, answer};
use super::*;

struct Case {
    what: &'static str,
    files: &'static [&'static str],
    /// The name typed for the first file.
    wanted: &'static str,
    /// What the first proposal gives the others.
    others: &'static [&'static str],
}

const CASES: &[Case] = &[
    Case {
        what: "accents as macOS stores them",
        files: &["Cafe\u{301} Zu\u{308}rich 01.txt", "Mu\u{308}ller Ko\u{308}ln 02.txt"],
        wanted: "01 Café Zürich.txt",
        others: &["02 Müller Köln.txt"],
    },
    Case {
        what: "WhatsApp pictures",
        files: &["IMG-20240715-WA0003.jpg", "IMG-20240801-WA0011.jpg", "IMG-20250102-WA0120.jpg"],
        wanted: "2024-07-15 WhatsApp 0003.jpg",
        others: &["2024-08-01 WhatsApp 0011.jpg", "2025-01-02 WhatsApp 0120.jpg"],
    },
    Case {
        what: "WhatsApp exports",
        files: &["WhatsApp Image 2024-07-15 at 18.22.33.jpeg", "WhatsApp Image 2024-08-01 at 07.05.09.jpeg"],
        wanted: "2024-07-15 18-22-33.jpeg",
        others: &["2024-08-01 07-05-09.jpeg"],
    },
    Case {
        what: "phone photos",
        files: &["PXL_20240715_182233123.jpg", "PXL_20240801_070509004.jpg", "PXL_20241224_235959999.jpg"],
        wanted: "2024-07-15 18.22.33.jpg",
        others: &["2024-08-01 07.05.09.jpg", "2024-12-24 23.59.59.jpg"],
    },
    Case {
        what: "camera, date first year last",
        files: &["IMG_20240715_182233.jpg", "IMG_20240801_070509.jpg"],
        wanted: "Rome 15.07.2024.jpg",
        others: &["Rome 01.08.2024.jpg"],
    },
    Case {
        what: "screenshots",
        files: &["Screenshot_20240715-182233_Chrome.png", "Screenshot_20240801-070509_Maps.png"],
        wanted: "Chrome 2024-07-15.png",
        others: &["Maps 2024-08-01.png"],
    },
    Case {
        what: "day first",
        files: &["15.07.2024 Rechnung Telekom.pdf", "03.08.2024 Rechnung Stadtwerke Bonn.pdf"],
        wanted: "2024-07-15 Rechnung Telekom.pdf",
        others: &["2024-08-03 Rechnung Stadtwerke Bonn.pdf"],
    },
    Case {
        what: "day first, short year",
        files: &["15.07.24 Rechnung.pdf", "03.08.23 Mahnung.pdf"],
        wanted: "2024-07-15 Rechnung.pdf",
        others: &["2023-08-03 Mahnung.pdf"],
    },
    Case {
        what: "month first",
        files: &["scan 03-04-2024.pdf", "scan 07-15-2024.pdf", "scan 12-31-2023.pdf"],
        wanted: "2024-03-04 scan.pdf",
        others: &["2024-07-15 scan.pdf", "2023-12-31 scan.pdf"],
    },
    Case {
        what: "date to the end",
        files: &["2024-07-15 Beach day.jpg", "2024-08-01 Zoo.jpg"],
        wanted: "Beach day 2024-07-15.jpg",
        others: &["Zoo 2024-08-01.jpg"],
    },
    Case {
        what: "year and month only",
        files: &["report_2024-07-15_final.docx", "report_2024-08-01_final.docx"],
        wanted: "Report 2024-07.docx",
        others: &["Report 2024-08.docx"],
    },
    Case {
        what: "episodes",
        files: &[
            "Show.Name.S01E01.1080p.WEB.mkv",
            "Show.Name.S01E03.1080p.WEB.mkv",
            "Other.Long.Show.S02E11.720p.HDTV.mkv",
        ],
        wanted: "Show Name - S01E01.mkv",
        others: &["Show Name - S01E03.mkv", "Other Long Show - S02E11.mkv"],
    },
    Case {
        what: "episodes with titles",
        files: &[
            "Show.Name.S01E02.Pilot.1080p.WEB.mkv",
            "Show.Name.S01E03.The.Long.Night.1080p.WEB.mkv",
            "Show.Name.S02E01.Chapter.12.720p.mkv",
        ],
        wanted: "Show Name - S01E02 - Pilot.mkv",
        others: &["Show Name - S01E03 - The Long Night.mkv", "Show Name - S02E01 - Chapter 12.mkv"],
    },
    Case {
        what: "episodes, other notation",
        files: &["the show 1x02 pilot.avi", "the show 1x03 long night.avi", "the show 2x10 end.avi"],
        wanted: "The Show S01E02.avi",
        others: &["The Show S01E03.avi", "The Show S02E10.avi"],
    },
    Case {
        what: "anime",
        files: &[
            "[SubGroup] Show Name - 01 [1080p].mkv",
            "[SubGroup] Show Name - 02 [1080p].mkv",
            "[Other] Second Show - 13 [720p].mkv",
        ],
        wanted: "Show Name - 01.mkv",
        others: &["Show Name - 02.mkv", "Second Show - 13.mkv"],
    },
    Case {
        what: "films",
        files: &[
            "Amelie.2001.1080p.BluRay.x264.mkv",
            "The.Dark.Knight.2008.720p.BluRay.mkv",
            "Blade.Runner.2049.2017.2160p.mkv",
        ],
        wanted: "Amelie (2001).mkv",
        others: &["The Dark Knight (2008).mkv", "Blade Runner 2049 (2017).mkv"],
    },
    Case {
        what: "songs, title first",
        files: &[
            "01 - The Cure - Lullaby.mp3",
            "02 - Blink 182 - Adam's Song.mp3",
            "03 - Nena - 99 Luftballons - Live.mp3",
        ],
        wanted: "Lullaby - The Cure.mp3",
        others: &["Adam's Song - Blink 182.mp3", "99 Luftballons - Live - Nena.mp3"],
    },
    Case {
        what: "songs, number last",
        files: &["01 - The Cure - Lullaby.mp3", "02 - ABBA - Waterloo.mp3"],
        wanted: "The Cure - Lullaby (01).mp3",
        others: &["ABBA - Waterloo (02).mp3"],
    },
    Case {
        what: "songs without number",
        files: &["The Cure - Lullaby.mp3", "U2 - One.mp3", "Blink 182 - All the Small Things.mp3"],
        wanted: "Lullaby (The Cure).mp3",
        others: &["One (U2).mp3", "All the Small Things (Blink 182).mp3"],
    },
    Case {
        what: "songs, numbered titles",
        files: &["01. Lullaby.mp3", "02. 99 Luftballons.mp3", "03. One.mp3"],
        wanted: "Lullaby - 01.mp3",
        others: &["99 Luftballons - 02.mp3", "One - 03.mp3"],
    },
    Case {
        what: "songs, remark dropped",
        files: &["The Cure - Lullaby (Official Video).mp4", "Queen - One Vision (Live).mp4", "ABBA - SOS.mp4"],
        wanted: "Lullaby - The Cure.mp4",
        others: &["One Vision - Queen.mp4", "SOS - ABBA.mp4"],
    },
    Case {
        what: "last, first",
        files: &["jane_doe_cv.pdf", "john_smith_cv.pdf"],
        wanted: "Doe, Jane.pdf",
        others: &["Smith, John.pdf"],
    },
    Case {
        what: "last, first, several first names",
        files: &["Jane Doe.pdf", "John Ronald Tolkien.pdf"],
        wanted: "Doe, Jane.pdf",
        others: &["Tolkien, John Ronald.pdf"],
    },
    Case {
        what: "first last",
        files: &["Doe, Jane.pdf", "van Gogh, Vincent.pdf"],
        wanted: "Jane Doe.pdf",
        others: &["Vincent van Gogh.pdf"],
    },
    Case {
        what: "accents",
        files: &["Müller_Jörg.pdf", "Šimić_Ána.pdf"],
        wanted: "Jörg Müller.pdf",
        others: &["Ána Šimić.pdf"],
    },
    Case {
        what: "French",
        files: &["été_à_la_plage.jpg", "noël_en_forêt.jpg"],
        wanted: "Été À La Plage.jpg",
        others: &["Noël En Forêt.jpg"],
    },
    Case {
        what: "Cyrillic",
        files: &["Кино - Группа крови.mp3", "Сплин - Выхода нет.mp3"],
        wanted: "Группа крови - Кино.mp3",
        others: &["Выхода нет - Сплин.mp3"],
    },
    Case {
        what: "Cyrillic with a year",
        files: &["Сталкер.1979.1080p.mkv", "Иван.Васильевич.меняет.профессию.1973.720p.mkv"],
        wanted: "Сталкер (1979).mkv",
        others: &["Иван Васильевич меняет профессию (1973).mkv"],
    },
    Case {
        what: "Japanese",
        files: &["千と千尋の神隠し - 2001.mkv", "もののけ姫 - 1997.mkv"],
        wanted: "2001 千と千尋の神隠し.mkv",
        others: &["1997 もののけ姫.mkv"],
    },
    Case {
        what: "ids stay text",
        files: &["report_0a31cf50-6f01-421f-89ae-f491427766f3.pdf", "report_0acd8dd9-8a10-4b84-8423-a566b4661858.pdf"],
        wanted: "Rechnung report_0a31cf50-6f01-421f-89ae-f491427766f3.pdf",
        others: &["Rechnung report_0acd8dd9-8a10-4b84-8423-a566b4661858.pdf"],
    },
    Case {
        what: "id moved",
        files: &["0a31cf506f01421f - invoice.pdf", "20240715beef1234 - offer.pdf"],
        wanted: "invoice 0a31cf506f01421f.pdf",
        others: &["offer 20240715beef1234.pdf"],
    },
    Case {
        what: "long numbers",
        files: &["scan_4915112345678.pdf", "scan_0015112345678.pdf"],
        wanted: "4915112345678 scan.pdf",
        others: &["0015112345678 scan.pdf"],
    },
    Case {
        what: "document numbers",
        files: &["INV-2024-00123 Acme.pdf", "INV-2023-00007 Umbrella Corp.pdf"],
        wanted: "Acme INV-2024-00123.pdf",
        others: &["Umbrella Corp INV-2023-00007.pdf"],
    },
    Case {
        what: "camera numbers keep their zeros",
        files: &["IMG_1234.jpg", "IMG_0099.jpg", "IMG_1236.jpg"],
        wanted: "Rome 1234.jpg",
        others: &["Rome 0099.jpg", "Rome 1236.jpg"],
    },
    Case {
        what: "web names",
        files: &["my-holiday-photo.jpg", "sunset-in-rome.jpg"],
        wanted: "My Holiday Photo.jpg",
        others: &["Sunset In Rome.jpg"],
    },
    Case {
        what: "underscores, first letter large",
        files: &["my_holiday_photo.jpg", "sunset_in_rome.jpg"],
        wanted: "My holiday photo.jpg",
        others: &["Sunset in rome.jpg"],
    },
    Case {
        what: "new name and count",
        files: &["DSC_0042.jpg", "DSC_0043.jpg", "DSC_0051.jpg"],
        wanted: "Rome 001.jpg",
        others: &["Rome 002.jpg", "Rome 003.jpg"],
    },
    Case {
        what: "year typed, count after",
        files: &["a.jpg", "b.jpg"],
        wanted: "Rome 2024 - 01.jpg",
        others: &["Rome 2024 - 02.jpg"],
    },
    Case {
        what: "date nobody knows",
        files: &["a.jpg", "b.jpg"],
        wanted: "1987-03-04 a.jpg",
        others: &["1987-03-04 b.jpg"],
    },
    Case {
        what: "date and name change places",
        files: &["Mustermann_Max_2024-07-15.pdf", "Beispiel_Eva_2023-12-01.pdf"],
        wanted: "2024-07-15 Max Mustermann.pdf",
        others: &["2023-12-01 Eva Beispiel.pdf"],
    },
    Case {
        what: "name parts from dots",
        files: &["anna.schmidt.passfoto.jpg", "karl.otto.passfoto.jpg"],
        wanted: "Schmidt Anna.jpg",
        others: &["Otto Karl.jpg"],
    },
    Case {
        what: "season and episode in words",
        files: &["Show S01E01.mkv", "Show S01E02.mkv", "Show S02E01.mkv"],
        wanted: "Show - Season 1 Episode 1.mkv",
        others: &["Show - Season 1 Episode 2.mkv", "Show - Season 2 Episode 1.mkv"],
    },
    Case {
        what: "short episode codes",
        files: &["S1E1 - Pilot.mkv", "S1E2 - Next.mkv", "S1E10 - Last.mkv"],
        wanted: "S01E01 - Pilot.mkv",
        others: &["S01E02 - Next.mkv", "S01E10 - Last.mkv"],
    },
    Case {
        what: "books, long dash",
        files: &["Der Hobbit – J. R. R. Tolkien.epub", "Momo – Michael Ende.epub"],
        wanted: "J. R. R. Tolkien - Der Hobbit.epub",
        others: &["Michael Ende - Momo.epub"],
    },
    Case {
        what: "single letters",
        files: &["a_photo.jpg", "b_photo.jpg"],
        wanted: "Photo A.jpg",
        others: &["Photo B.jpg"],
    },
];

/// The answer for the files (paths in a folder of their own) and
/// the names typed for the first and the second one.
fn ask(files: &[impl AsRef<str>], first: &str, second: Option<&str>) -> Answer {
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<PathBuf> = files.iter().map(|f| dir.path().join(f.as_ref())).collect();
    for f in &files {
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, "x").unwrap();
    }
    let meta = Arc::new(edict_meta::MetaCache::new(Arc::new(edict_engine::fs::RealFs)));
    let wanted = |at: usize, name: &str| Wanted { at, name: name.to_owned() };
    let second = second.map(|name| wanted(1, name));
    answer(&Question { files, base: 0, first: wanted(0, first), second, meta }, &AtomicBool::new(false)).unwrap()
}

/// The new names a proposal gives, first file included, in composed form.
fn names(answer: &Answer, i: usize) -> Vec<String> {
    let shown = |n: &Option<String>| n.as_deref().map_or_else(|| "-".into(), |n| nfc(n).into_owned());
    answer.offers[i].names.iter().map(shown).collect()
}

#[test]
fn the_first_proposal_names_the_other_files_as_meant() {
    let mut wrong = Vec::new();
    for case in CASES {
        let answer = ask(case.files, case.wanted, None);
        let expected: Vec<&str> = std::iter::once(case.wanted).chain(case.others.iter().copied()).collect();
        let got = if answer.offers.is_empty() { Vec::new() } else { names(&answer, 0) };
        if got != expected {
            wrong.push(format!("{}: {got:#?}", case.what));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A corrected second file is read like the first one, dates included.
#[test]
fn a_second_example_agrees_with_dates_in_names() {
    let files = ["IMG-20240715-WA0003.jpg", "IMG-20240801-WA0011.jpg", "IMG-20250102-WA0120.jpg"];
    let answer = ask(&files, "2024-07-15 WhatsApp 0003.jpg", Some("2024-08-01 WhatsApp 0011.jpg"));
    assert_eq!(names(&answer, 0)[2], "2025-01-02 WhatsApp 0120.jpg");
    let answer =
        ask(&["01 - The Cure - Lullaby.mp3", "02 - ABBA - SOS.mp3"], "Lullaby (The Cure).mp3", Some("SOS (ABBA).mp3"));
    assert_eq!(names(&answer, 0), ["Lullaby (The Cure).mp3", "SOS (ABBA).mp3"]);
}

/// Names with more words than the example fit once a word may be several,
/// and both ways to share them out are offered.
#[test]
fn longer_names_are_offered_both_ways() {
    let answer = ask(&["jane_doe_cv.pdf", "mary_ann_smith_cv.pdf"], "Doe, Jane.pdf", None);
    assert_eq!(names(&answer, 0)[1], "Smith, Mary Ann.pdf");
    assert_eq!(names(&answer, 1)[1], "Ann Smith, Mary.pdf");
}

/// Proposals that give several files the same name come last. Only files of
/// one folder count, whatever the case of their names.
#[test]
fn clashing_names_rank_last() {
    let answer = ask(&["IMG_0041.jpg", "IMG_0042.jpg", "IMG_0043.jpg"], "Rome 41.jpg", None);
    let same: Vec<usize> = answer.offers.iter().map(|o| o.same).collect();
    assert_eq!((same[0], same.last()), (0, Some(&3)), "{same:?}");
    assert!(same.is_sorted(), "{same:?}");
    let answer = ask(&["a/one.jpg", "b/two.jpg"], "cover.jpg", None);
    assert_eq!(answer.offers[0].same, 0);
    let answer = ask(&["Lullaby - 1.mp3", "lullaby - 2.mp3"], "Lullaby.mp3", None);
    assert!(answer.offers.iter().all(|o| o.same == 2));
}
