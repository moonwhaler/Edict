//! Screenshots rendered headless with Slint's software renderer, written as
//! PPM files (convert with `magick shot.ppm shot.png`).

use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel};
use slint::platform::{Platform, WindowAdapter};

use super::tests::preview_now;
use super::*;

/// Makes every window of this test process a software window of this size.
pub(super) fn software_window(w: u32, h: u32) -> Rc<MinimalSoftwareWindow> {
    struct P(Rc<MinimalSoftwareWindow>);
    impl Platform for P {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(P(window.clone()))).unwrap();
    window.set_size(slint::PhysicalSize::new(w, h));
    window
}

/// Renders the window once animations (button colours, slides) are done.
pub(super) fn write_ppm(window: &MinimalSoftwareWindow, path: &Path) {
    std::thread::sleep(Duration::from_millis(250));
    slint::platform::update_timers_and_animations();
    let size = window.size();
    let (w, h) = (size.width, size.height);
    let mut buf = vec![Rgb565Pixel(0); (w * h) as usize];
    window.request_redraw();
    window.draw_if_needed(|r| {
        r.render(&mut buf, w as usize);
    });
    let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
    for p in &buf {
        let v = p.0;
        ppm.extend([((v >> 11) << 3) as u8, (((v >> 5) & 0x3f) << 2) as u8, ((v & 0x1f) << 3) as u8]);
    }
    std::fs::write(path, ppm).unwrap();
}

/// The README's screenshots: a photo folder tidied by a three-step recipe,
/// in both themes, the same files in Inspect, and the Problems panel.
/// `EDICT_SHOTS=folder cargo test -p edict-app readme_shots -- --ignored`
#[test]
#[ignore = "writes the README screenshots"]
fn readme_shots() {
    let Some(out) = std::env::var_os("EDICT_SHOTS").map(PathBuf::from) else { return };
    let window = software_window(1280, 800);
    let dir = tempfile::tempdir().unwrap();
    let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs)).unwrap();
    ui.show().unwrap();
    let shot = |name: &str| {
        ui.set_toast("".into());
        write_ppm(&window, &out.join(format!("{name}.ppm")));
    };

    let files = dir.path().join("Portugal 2024");
    std::fs::create_dir_all(&files).unwrap();
    // One photo a day from 2024-07-14, 10:00 UTC.
    let day = |n: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(1_720_951_200 + n * 86_400);
    let photos = [
        "beach_party [HD].jpg",
        "kids_at_the_pool.jpg",
        "sunset over the harbour.jpg",
        "dinner_in_lisbon.jpg",
        "old_town_walk.jpg",
        "surfing lesson [edited].jpg",
        "train_to_porto.jpg",
        "family photo {final}.jpg",
    ];
    let write = |name: &str, n: u64| {
        let path = files.join(name);
        std::fs::write(&path, "x").unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(day(n)).unwrap();
    };
    for (n, name) in photos.iter().enumerate() {
        write(name, n as u64);
    }
    app.ctx.add_paths(vec![files.clone()]);
    {
        let mut st = app.ctx.st.borrow_mut();
        st.recipe.steps.clear();
        for s in ["type = \"clean\"", "type = \"case\"\nmode = \"title\"", "type = \"date\"\nsource = \"modified\""] {
            st.recipe.steps.push(toml::from_str(s).unwrap());
        }
        st.selected_step = 1;
    }
    app.ctx.refresh_recipe();
    preview_now(&app);
    shot("overview");
    ui.global::<Theme>().set_mode(2);
    shot("overview-dark");
    ui.global::<Theme>().set_mode(1);

    ui.invoke_mode_changed(1);
    preview_now(&app);
    ui.global::<Inspect>().invoke_search("beach".into());
    ui.global::<Inspect>().invoke_pick(0);
    preview_now(&app);
    shot("inspect");
    ui.invoke_mode_changed(0);

    // A second beach photo from the same day gets the same new name.
    write("Beach Party.jpg", 0);
    app.ctx.add_paths(vec![files.join("Beach Party.jpg")]);
    preview_now(&app);
    ui.global::<Problems>().set_open(true);
    shot("problems");
}
