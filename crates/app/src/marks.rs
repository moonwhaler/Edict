//! A file name as the list shows it: what changes is marked, and where the
//! name doesn't fit, what says least is left out.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::workbench::{INSERTED, REMOVED, SAME, diff, without};

/// The folder a file stays in: a kind of piece besides those of [`diff`].
pub const FOLDER: i32 = 5;
/// A folder that is new to the file. Shown as [`INSERTED`].
const NEW_FOLDER: i32 = 6;

type Pieces = Vec<(String, i32)>;

/// The current name with what goes away marked, after the folder it is in.
pub fn old_name(folder: &str, before: &str, after: &str, room: usize) -> Pieces {
    let name = changes(before, after).map_or_else(|| plain(before), |spans| without(spans, INSERTED));
    fit([(folder, FOLDER)], name, room)
}

/// The new name with what is added marked, after the folder that stays and the
/// folders that are new.
pub fn new_name(kept_folder: &str, new_folder: &str, before: &str, after: &str, room: usize) -> Pieces {
    let name = changes(before, after).map_or_else(|| plain(after), |spans| without(spans, REMOVED));
    fit([(kept_folder, FOLDER), (new_folder, NEW_FOLDER)], name, room)
}

fn plain(name: &str) -> Pieces {
    vec![(name.to_owned(), SAME)]
}

/// What changes, or `None` where marks would say nothing: a name written anew
/// shares only chance letters with the old one, and pieces of a name that is
/// read from right to left would be put in the wrong order.
pub fn changes(before: &str, after: &str) -> Option<Pieces> {
    if [before, after].into_iter().any(reads_leftwards) {
        return None;
    }
    let spans = diff(before, after, true);
    let extension = extension(before).filter(|e| Some(*e) == extension(after)).map_or(0, count);
    let kept = spans.iter().filter(|(_, kind)| *kind == SAME).map(|(text, _)| count(text)).sum::<usize>();
    let shorter = count(before).min(count(after));
    let anew = kept.saturating_sub(extension) * 2 < shorter - extension;
    (!anew || before.to_lowercase() == after.to_lowercase()).then_some(spans)
}

fn count(text: &str) -> usize {
    text.graphemes(true).count()
}

/// The extension with its dot.
fn extension(name: &str) -> Option<&str> {
    name.rfind('.').filter(|dot| *dot > 0).map(|dot| &name[dot..])
}

/// Whether `text` has letters of Hebrew, Arabic or another script written from
/// right to left.
pub fn reads_leftwards(text: &str) -> bool {
    text.chars().any(|c| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}' | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}'))
}

/// Shortens the pieces to `room` characters in all (wide ones count twice).
/// The folder a file stays in gives way first, then what stays the same in the
/// name, new folders, and last what changes. Each loses its middle; the
/// extension stays as long as possible.
fn fit<const N: usize>(folders: [(&str, i32); N], name: Pieces, room: usize) -> Pieces {
    let extension = name.last().and_then(|(text, _)| extension(text)).map_or(0, UnicodeWidthStr::width);
    let mut pieces: Pieces =
        folders.into_iter().filter(|(f, _)| !f.is_empty()).map(|(f, kind)| (f.to_owned(), kind)).collect();
    pieces.extend(name);
    let mut widths: Vec<usize> = pieces.iter().map(|(text, _)| text.width()).collect();
    const ALL: &[i32] = &[FOLDER, NEW_FOLDER, SAME, INSERTED, REMOVED];
    let givers: [(&[i32], usize); 6] =
        [(&[FOLDER], 8), (&[SAME], 16), (&[NEW_FOLDER], 10), (&[SAME], 9), (ALL, 9), (ALL, 1)];
    for (kinds, least) in givers {
        if widths.iter().sum::<usize>() <= room {
            break;
        }
        let limited = |limit: usize| -> Vec<usize> {
            let gives = pieces.iter().map(|(_, kind)| kinds.contains(kind));
            widths.iter().zip(gives).map(|(w, gives)| if gives { limit.min(*w) } else { *w }).collect()
        };
        let widest = widths.iter().copied().max().unwrap_or_default();
        let limit = (least..=widest).rev().find(|limit| limited(*limit).iter().sum::<usize>() <= room);
        widths = limited(limit.unwrap_or(least));
    }
    let last = pieces.len().saturating_sub(1);
    for (i, ((text, kind), width)) in pieces.iter_mut().zip(widths).enumerate() {
        if text.width() > width {
            *text = shortened(text, width, if i == last { extension + 3 } else { 0 });
        }
        if *kind == NEW_FOLDER {
            *kind = INSERTED;
        }
    }
    pieces
}

/// The start and the end of `text` in `width` characters. The end gets half
/// the room, or `ending` if that is more.
fn shortened(text: &str, width: usize, ending: usize) -> String {
    let room = width.saturating_sub(1);
    let ending = (room / 2).max(ending.min(room.saturating_sub(1)));
    let graphemes: Vec<&str> = text.graphemes(true).collect();
    let fitting = |graphemes: &mut dyn Iterator<Item = &&str>, room: usize| {
        let mut used = 0;
        graphemes
            .take_while(|g| {
                used += g.width();
                used <= room
            })
            .count()
    };
    let start = fitting(&mut graphemes.iter(), room - ending);
    let end = fitting(&mut graphemes.iter().rev(), ending);
    format!("{}…{}", graphemes[..start].concat(), graphemes[graphemes.len() - end..].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(pieces: &Pieces) -> String {
        let mark = |(text, kind): &(String, i32)| match *kind {
            INSERTED => format!("[+{text}]"),
            REMOVED => format!("[-{text}]"),
            FOLDER => format!("({text})"),
            _ => text.clone(),
        };
        pieces.iter().map(mark).collect()
    }

    fn both(before: &str, after: &str, room: usize) -> [String; 2] {
        [shown(&old_name("", before, after, room)), shown(&new_name("", "", before, after, room))]
    }

    #[test]
    fn each_column_marks_its_side_of_the_change() {
        assert_eq!(
            both("our_trip.jpg", "2026-12-26 our trip.jpg", 60),
            ["our[-_]trip.jpg", "[+2026-12-26 ]our[+ ]trip.jpg"]
        );
        assert_eq!(both("same.txt", "same.txt", 60), ["same.txt", "same.txt"]);
        assert_eq!(both("a.txt", "A.txt", 60), ["[-a].txt", "[+A].txt"]);
        assert_eq!(both("PHOTO.JPEG", "PHOTO.jpg", 60), ["PHOTO.[-JPEG]", "PHOTO.[+jpg]"]);
        assert_eq!(
            shown(&new_name("Backup/", "2026/", "a photo.jpg", "a photo.jpg", 60)),
            "(Backup/)[+2026/]a photo.jpg"
        );
        assert_eq!(shown(&old_name("Trip/", "a.txt", "a.txt", 60)), "(Trip/)a.txt");
    }

    #[test]
    fn a_name_written_anew_has_no_marks() {
        assert_eq!(both("IMG_1.jpg", "Iceland 001.jpg", 60), ["IMG_1.jpg", "Iceland 001.jpg"]);
        assert_eq!(both("DSC_1001.jpg", "2024-07-15 14.30.05.jpg", 60), ["DSC_1001.jpg", "2024-07-15 14.30.05.jpg"]);
    }

    /// Pieces of a line that is read from right to left can't be placed one
    /// after the other.
    #[test]
    fn names_read_from_right_to_left_stay_whole() {
        assert_eq!(both("חופשה 1.jpg", "2024 חופשה 1.jpg", 60)[1], "2024 חופשה 1.jpg");
        assert_eq!(new_name("", "", "صيف.jpg", "1 صيف.jpg", 60).len(), 1);
    }

    #[test]
    fn a_long_name_keeps_its_change_and_its_extension() {
        let name = "Summer holiday in Portugal with the whole family.jpg";
        assert_eq!(
            both(name, &format!("2026-12-26 {name}"), 30),
            ["Summer holiday …ole family.jpg", "[+2026-12-26 ]Summer ho…amily.jpg"]
        );
        let changed = name.replace("Portugal", "Lisbon");
        let [old, new] = both(name, &changed, 30);
        assert!(old.contains("[-Portugal]") && new.contains("[+Lisbon]"), "{old} | {new}");
        assert!(old.ends_with(".jpg") && new.ends_with(".jpg"), "{old} | {new}");
        // The end of a name is where its number is.
        let [_, new] = both(name, &name.replace(".jpg", " 0001.jpg"), 24);
        assert!(new.contains("[+ 0001]") && new.ends_with(".jpg"), "{new}");
    }

    #[test]
    fn folders_give_way_to_the_name() {
        assert_eq!(
            shown(&old_name("Holiday in Portugal/", "IMG_0042.jpg", "IMG_0042.jpg", 21)),
            "(Holi…gal/)IMG_0042.jpg"
        );
        let new = shown(&new_name("/home/me/Pictures/", "2026/", "a.jpg", "a.jpg", 19));
        assert_eq!(new, "(/hom…res/)[+2026/]a.jpg");
        let new = shown(&new_name("", "2026/2026-12-26/", "beach party at night.jpg", "beach party at night.jpg", 28));
        assert_eq!(new, "[+2026/2…2-26/]beach pa…ght.jpg");
    }

    /// However little room there is: nothing is too wide, no letter is torn
    /// apart, and the cut is visible.
    #[test]
    fn every_name_fits_every_room() {
        let names = [
            (
                "cafe\u{301} cre\u{300}me bru\u{302}le\u{301}e a\u{300} Paris.txt",
                "001 cafe\u{301} cre\u{300}me bru\u{302}le\u{301}e a\u{300} Paris.txt",
            ),
            ("Летний отпуск в Португалии вся семья.jpg", "Летний отпуск в Лиссабоне вся семья.jpg"),
            ("千と千尋の神隠し 完全版 日本語字幕付き.mkv", "2001 千と千尋の神隠し 完全版 日本語字幕付き.mkv"),
            ("👨‍👩‍👧‍👦 family 👍🏽 pictures of the summer.png", "👨‍👩‍👧‍👦 Family 👍🏽 pictures of the summer.png"),
        ];
        for (before, after) in names {
            for room in 8..70 {
                for (pieces, whole) in
                    [(old_name("", before, after, room), before), (new_name("", "", before, after, room), after)]
                {
                    let text: String = pieces.iter().map(|(t, _)| t.as_str()).collect();
                    assert!(text.width() <= room, "{text} in {room}");
                    assert!(text == whole || text.contains('…'), "{text} in {room}");
                    let letters: Vec<&str> = whole.graphemes(true).collect();
                    assert!(text.graphemes(true).all(|g| g == "…" || letters.contains(&g)), "{text} in {room}");
                    assert!(room < 24 || text.ends_with(&whole[whole.len() - 4..]), "{text} in {room}");
                }
            }
        }
    }
}
