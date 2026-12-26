//! UI tests: rename by example.

use slint::Model;

use super::tests::*;
use super::*;

/// Rename by example: typing the wanted name for one file gives checked
/// proposals; using one makes it the recipe, and the other files follow.
#[test]
fn rename_by_example_builds_a_recipe_that_gives_the_typed_name() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("Lisbon");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["IMG_0041.jpg", "IMG_0042.jpg", "IMG_0043.jpg"] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    preview_now(&app);
    ui.global::<Selection>().invoke_press(1, false, false);
    let panel = ui.global::<Example>();
    panel.invoke_changed("".into());
    assert_eq!(panel.get_original(), "IMG_0042.jpg");
    assert!(!panel.get_tried());

    // Folder name, a number that makes this second file "02", the old name.
    panel.invoke_changed("Lisbon 02 - IMG_0042.jpg".into());
    let shapes: Vec<String> = panel.get_proposals().iter().map(|p| p.shape.to_string()).collect();
    // (The same as one template gives the same names: not shown again.)
    assert_eq!(shapes, ["steps", "fixed"]);
    let first = panel.get_proposals().row_data(0).unwrap();
    let samples: Vec<String> = first.samples.iter().map(|s| format!("{} → {}", s.original, s.target)).collect();
    assert_eq!(samples, ["IMG_0041.jpg → Lisbon 01 - IMG_0041.jpg", "IMG_0043.jpg → Lisbon 03 - IMG_0043.jpg"]);
    // Keeping the number as typed gives every file "02": shown as it is.
    let fixed = panel.get_proposals().row_data(1).unwrap();
    assert_eq!(fixed.samples.row_data(0).unwrap().target, "Lisbon 02 - IMG_0041.jpg");

    panel.invoke_use(0);
    assert!(!panel.get_open());
    let kinds: Vec<String> = ui.global::<CurrentRecipe>().get_steps().iter().map(|s| s.kind.to_string()).collect();
    assert_eq!(kinds, ["number", "info"]);
    preview_now(&app);
    let names: Vec<String> = ui.global::<Files>().get_rows().iter().map(|r| r.target.to_string()).collect();
    assert_eq!(names, ["Lisbon 01 - IMG_0041.jpg", "Lisbon 02 - IMG_0042.jpg", "Lisbon 03 - IMG_0043.jpg"]);
    // One undo brings the old (empty) recipe back.
    ui.invoke_undo_edit();
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 0);

    // A name nothing of the file explains still works, as fixed text; an
    // impossible one (a path) gives no proposal and says so.
    panel.invoke_changed("holiday.jpg".into());
    assert_eq!(panel.get_proposals().row_count(), 1);
    panel.invoke_changed("a/b.jpg".into());
    assert!(panel.get_tried() && panel.get_proposals().row_count() == 0);
}

/// Rename by example reads the numbers of the old name: one typed name
/// gives the likeliest recipe first, and a second example settles what
/// one example leaves open.
#[test]
fn rename_by_example_reuses_numbers_and_learns_from_a_second_example() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["oldname-01.jpg", "oldname-02.jpg", "oldname-05.jpg"] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    preview_now(&app);
    ui.global::<Selection>().invoke_press(0, false, false);
    let panel = ui.global::<Example>();
    panel.invoke_changed("".into());
    assert_eq!(panel.get_second_original(), "oldname-02.jpg");
    let samples = |i: usize| {
        panel
            .get_proposals()
            .row_data(i)
            .unwrap()
            .samples
            .iter()
            .map(|s| format!("{} → {}", s.original, s.target))
            .collect::<Vec<_>>()
    };

    panel.invoke_changed("oldname-0001_S01E01.jpg".into());
    // First: the name's own number, written with four digits and again as
    // the episode; the season stays.
    assert_eq!(samples(0), ["oldname-02.jpg → oldname-0002_S01E02.jpg", "oldname-05.jpg → oldname-0005_S01E05.jpg"]);
    let lines: Vec<String> = panel.get_proposals().row_data(0).unwrap().lines.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        lines[..3],
        ["0001: the number in the current name", "01: the same for every file", "01: the number in the current name"]
    );
    // Other readings follow, each with different names for the other files.
    let n = panel.get_proposals().row_count();
    assert!((3..=6).contains(&n), "{n}");
    let all: Vec<Vec<String>> = (0..n).map(samples).collect();
    // The episode counting instead (the third file is 05, but third in the list).
    assert_eq!(all[1][1], "oldname-05.jpg → oldname-0005_S01E03.jpg", "{all:#?}");
    let mut distinct = all.clone();
    distinct.dedup();
    assert_eq!(distinct.len(), n, "every proposal differs: {all:#?}");
    // The second file shows what the first proposal gives it.
    assert_eq!(panel.get_second_wanted(), "oldname-0002_S01E02.jpg");

    // Corrected: the season counts, the episode stays. Only that is left.
    panel.set_second_wanted("oldname-0002_S02E01.jpg".into());
    panel.set_second_edited(true);
    panel.invoke_second_changed();
    let n = panel.get_proposals().row_count();
    assert!(n >= 1);
    assert!((0..n).all(|i| samples(i)[0] == "oldname-02.jpg → oldname-0002_S02E01.jpg"));
    // Nothing explains a second name: said so; forgetting it brings the first answer back.
    panel.set_second_wanted("zzz.jpg".into());
    panel.invoke_second_changed();
    assert!(panel.get_tried() && panel.get_proposals().row_count() == 0);
    panel.set_second_edited(false);
    panel.invoke_second_changed();
    assert_eq!(panel.get_second_wanted(), "oldname-0002_S01E02.jpg");

    panel.invoke_use(0);
    preview_now(&app);
    let names: Vec<String> = ui.global::<Files>().get_rows().iter().map(|r| r.target.to_string()).collect();
    assert_eq!(names, ["oldname-0001_S01E01.jpg", "oldname-0002_S01E02.jpg", "oldname-0005_S01E05.jpg"]);
    let kinds: Vec<String> = ui.global::<CurrentRecipe>().get_steps().iter().map(|s| s.kind.to_string()).collect();
    assert_eq!(kinds, ["extract", "template"]);
}

/// Names that are ids (hashes): their digits are never taken for "the
/// number in the name", numbers typed after the name count, and what
/// gives every file a name is offered first.
#[test]
fn rename_by_example_leaves_ids_alone_and_counts() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    let files = [
        "0a31cf50-6f01-421f-89ae-f491427766f3-0.jpg",
        "0acd8dd9-8a10-4b84-8423-a566b4661858.png",
        "0b57fa8f-4bda-4129-8922-8c58df233fda.jpeg",
    ];
    for n in files {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    preview_now(&app);
    ui.global::<Selection>().invoke_press(0, false, false);
    let panel = ui.global::<Example>();
    panel.invoke_changed("".into());
    panel.invoke_changed("0a31cf50-6f01-421f-89ae-f491427766f3-0001_E01S01.jpg".into());
    let first = panel.get_proposals().row_data(0).expect("a proposal");
    let lines: Vec<String> = first.lines.iter().map(|s| s.to_string()).collect();
    // All three numbers count; no step list, no warning.
    assert_eq!(
        lines,
        ["001: counts up, starting at 1", "01: counts up, starting at 1", "01: counts up, starting at 1"]
    );
    assert_eq!(first.warnings.row_count(), 0);
    let targets: Vec<String> = first.samples.iter().map(|s| s.target.to_string()).collect();
    assert_eq!(
        targets,
        ["0acd8dd9-8a10-4b84-8423-a566b4661858002_E02S02.png", "0b57fa8f-4bda-4129-8922-8c58df233fda003_E03S03.jpeg"]
    );
    // The new part is what is marked in a sample.
    let marked: Vec<String> =
        first.samples.row_data(0).unwrap().parts.iter().filter(|p| p.kind == 3).map(|p| p.text.to_string()).collect();
    assert_eq!(marked, ["002_E02S02"]);
    // No proposal reads digits of the id as a number of the name.
    for p in panel.get_proposals().iter() {
        assert!(
            p.lines.iter().all(|l| !l.contains("the number in the current name")),
            "{:?}",
            p.lines.iter().collect::<Vec<_>>()
        );
    }
    // Readings that only fit names ending in a number come last, and say so.
    let n = panel.get_proposals().row_count();
    let unfit: Vec<bool> = panel.get_proposals().iter().map(|p| p.warnings.row_count() > 0).collect();
    assert!(unfit.windows(2).all(|w| !w[0] || w[1]), "fitting first: {unfit:?} of {n}");
}

/// The second example can say what the first leaves open: the number at
/// the end of a name is dropped where there is one, and a counter follows
/// a separator in every name.
#[test]
fn rename_by_example_drops_an_end_number_with_a_second_example() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in [
        "0a31cf50-6f01-421f-89ae-f491427766f3-0.jpg",
        "0acd8dd9-8a10-4b84-8423-a566b4661858.png",
        "0b57fa8f-4bda-4129-8922-8c58df233fda.jpeg",
        "1f255e84-1baa-4f8a-b417-99e89907ce96-0.jpg",
    ] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    preview_now(&app);
    ui.global::<Selection>().invoke_press(0, false, false);
    let panel = ui.global::<Example>();
    panel.invoke_changed("".into());
    panel.invoke_changed("0a31cf50-6f01-421f-89ae-f491427766f3-0001_S01E01.jpg".into());
    assert!(panel.get_proposals().row_count() > 0);
    // Already without a second example, that reading is among the proposals.
    let wanted_second = "0acd8dd9-8a10-4b84-8423-a566b4661858-0002_S01E02.png";
    let offered =
        panel.get_proposals().iter().any(|p| p.samples.row_data(0).is_some_and(|s| s.target == wanted_second));
    assert!(offered, "offered without help");

    panel.set_second_wanted(wanted_second.into());
    panel.set_second_edited(true);
    panel.invoke_second_changed();
    let first = panel.get_proposals().row_data(0).expect("a recipe gives both names");
    assert_eq!(first.warnings.row_count(), 0);
    let targets: Vec<String> = first.samples.iter().map(|s| s.target.to_string()).collect();
    assert_eq!(
        targets,
        [
            wanted_second,
            "0b57fa8f-4bda-4129-8922-8c58df233fda-0003_S01E03.jpeg",
            "1f255e84-1baa-4f8a-b417-99e89907ce96-0004_S01E04.jpg"
        ]
    );
    panel.invoke_use(0);
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_count_problems(), 0);
    assert_eq!(
        ui.global::<Files>().get_rows().row_data(3).unwrap().target,
        "1f255e84-1baa-4f8a-b417-99e89907ce96-0004_S01E04.jpg"
    );
}

/// The example can be any file of a long list, and its numbers count from
/// its place there. A dot in the typed name is part of the name, and the
/// extension may be left out.
#[test]
fn rename_by_example_works_far_down_the_list() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..3010 {
        std::fs::write(root.join(format!("f{i:04}.mp3")), b"").unwrap();
    }
    app.ctx.add_paths(vec![root]);
    preview_now(&app);
    ui.global::<Selection>().invoke_press(3002, false, false);
    let panel = ui.global::<Example>();
    panel.invoke_changed("".into());
    assert_eq!(panel.get_original(), "f3002.mp3");
    // Only the last question is answered.
    panel.invoke_changed("Other".into());
    let old = app.ctx.example_question().unwrap();
    assert!(by_example::answer(&old, &AtomicBool::new(true)).is_none());
    panel.invoke_changed("Album v1.5 - 3003".into());
    assert_eq!(panel.get_second_wanted(), "Album v1.5 - 3004.mp3");
    panel.invoke_use(0);
    preview_now(&app);
    let target = |i: usize| ui.global::<Files>().get_rows().row_data(i).unwrap().target;
    assert_eq!(
        [target(0), target(3002), target(3009)],
        ["Album v1.5 - 0001.mp3", "Album v1.5 - 3003.mp3", "Album v1.5 - 3010.mp3"]
    );
}

/// Names that clash are of no use: such a proposal comes last and says so.
#[test]
fn rename_by_example_warns_of_equal_names() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["IMG_0041.jpg", "IMG_0042.jpg", "IMG_0043.jpg"]);
    ui.global::<Selection>().invoke_press(0, false, false);
    let panel = ui.global::<Example>();
    panel.invoke_changed("".into());
    panel.invoke_changed("Rome 41".into());
    let warnings: Vec<Vec<String>> =
        panel.get_proposals().iter().map(|p| p.warnings.iter().map(|w| w.to_string()).collect()).collect();
    let (last, others) = warnings.split_last().unwrap();
    assert_eq!(last[..], ["3 of 3 files would get the same name as another file"]);
    assert!(others.iter().all(Vec::is_empty) && !others.is_empty(), "{warnings:?}");
}

/// A proposal says what it reads in the current name.
#[test]
fn rename_by_example_explains_dates_in_names() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["IMG-20240715-WA0003.jpg", "IMG-20240801-WA0011.jpg", "IMG-20240801-WA0012.jpg"]);
    ui.global::<Selection>().invoke_press(0, false, false);
    let panel = ui.global::<Example>();
    panel.invoke_changed("".into());
    let texts = |list: ModelRc<SharedString>| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    panel.invoke_changed("2024-07-15 WhatsApp 0003".into());
    let first = panel.get_proposals().row_data(0).unwrap();
    assert_eq!(
        texts(first.lines),
        ["2024-07-15: the date in the current name", "0003: the number in the current name"]
    );
    assert_eq!(first.warnings.row_count(), 0);
    assert_eq!(panel.get_second_wanted(), "2024-08-01 WhatsApp 0011.jpg");
}
