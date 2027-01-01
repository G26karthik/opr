//! Where recordings go, what they are called, and the small text forms shown next to them.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};
use time::OffsetDateTime;

/// The system Videos folder, in an `OPR` subfolder.
pub fn default_folder() -> PathBuf {
    if cfg!(feature = "test-devices") {
        return crate::settings::config_dir().join("videos"); // not among the user's own recordings
    }
    dirs::video_dir().or_else(dirs::home_dir).unwrap_or_else(std::env::temp_dir).join("OPR")
}

/// `Recording 2026-12-13 14.05.09`: sorts by time and avoids characters Windows forbids.
pub fn stem(t: OffsetDateTime) -> String {
    format!(
        "Recording {:04}-{:02}-{:02} {:02}.{:02}.{:02}",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

pub fn now() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}

/// `folder/stem.ext`, or `folder/stem (2).ext` and so on while the name is taken.
pub fn unused(folder: &Path, stem: &str, ext: &str) -> PathBuf {
    (1..)
        .map(|n| if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") })
        .map(|name| folder.join(name))
        .find(|p| !p.exists())
        .expect("the counter is unbounded")
}

/// A new recording path; the folder is created if needed.
pub fn new_recording(folder: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    Ok(fresh(folder, &stem(now())))
}

/// `folder/base.mp4`, or `folder/base-2.mp4` and so on until no file has a name the recording could create
/// (`.mp4`, `.pointer.csv`, `.camera.mp4`, ` (n).mp4`), so that crash recovery, which finds the parts of a dead
/// recording by name, cannot mistake another file for one of them.
fn fresh(folder: &Path, base: &str) -> PathBuf {
    // Lower case, as Windows and macOS compare names.
    let names: Vec<String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_lowercase())
        .collect();
    let ours = |tail: &str| {
        matches!(tail, ".mp4" | ".pointer.csv" | ".camera.mp4")
            || tail.strip_prefix(" (").and_then(|t| t.strip_suffix(").mp4")).is_some_and(|n| n.parse::<u32>().is_ok())
    };
    (1..)
        .map(|n| if n == 1 { base.to_owned() } else { format!("{base}-{n}") })
        .find(|s| {
            let s = s.to_lowercase();
            !names.iter().any(|n| n.strip_prefix(s.as_str()).is_some_and(ours))
        })
        .map(|s| folder.join(format!("{s}.mp4")))
        .expect("the counter is unbounded")
}

/// Gives the recording's parts the file name `name` (without extension), `name (2).mp4` and so on, and its
/// extra files (pointer log, camera file) the same name. Nothing is overwritten and nothing is moved unless
/// every target is free; a move that fails is undone. Returns the new paths in the order given.
pub fn rename(files: &[PathBuf], aux: &[PathBuf], name: &str) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let name = name.trim().trim_end_matches('.').trim();
    let name = name.strip_suffix(".mp4").unwrap_or(name).trim_end();
    let reserved = |n: &str| {
        let base = n.split('.').next().unwrap_or("").to_ascii_uppercase();
        matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (base.len() == 4
                && (base.starts_with("COM") || base.starts_with("LPT"))
                && base.ends_with(|c: char| c.is_ascii_digit()))
    };
    if name.is_empty() {
        return Err("Type a name for the recording.".into());
    }
    if name.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c)) || reserved(name) || name.chars().count() > 120
    {
        return Err("This name cannot be used. Avoid \\ / : * ? \" < > | and very long names.".into());
    }
    let first = files.first().ok_or("There is no file to rename.")?;
    let old = first.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let part = |i: usize| if i == 0 { format!("{name}.mp4") } else { format!("{name} ({}).mp4", i + 1) };
    let parts: Vec<PathBuf> = files.iter().enumerate().map(|(i, f)| f.with_file_name(part(i))).collect();
    // An extra file keeps what follows the old name (`.pointer.csv`); one that is gone is not ours to wait for.
    let mut extras = Vec::new();
    for extra in aux.iter().filter(|a| a.exists()) {
        let file = extra.file_name().unwrap_or_default().to_string_lossy();
        let tail = file.strip_prefix(old.as_str()).ok_or("A file of the recording has an unexpected name.")?;
        extras.push(extra.with_file_name(format!("{name}{tail}")));
    }
    let existing: Vec<&PathBuf> = aux.iter().filter(|a| a.exists()).collect();
    let moves: Vec<(&PathBuf, &PathBuf)> =
        files.iter().chain(existing).zip(parts.iter().chain(&extras)).filter(|(from, to)| from != to).collect();
    for (from, to) in &moves {
        // On a case-insensitive disk the target of a change of case is the file itself.
        if to.exists() && fs::canonicalize(from).ok() != fs::canonicalize(to).ok() {
            return Err("A file with this name already exists. Choose another name.".into());
        }
    }
    for (done, (from, to)) in moves.iter().enumerate() {
        if let Err(e) = fs::rename(from, to) {
            for (from, to) in moves[..done].iter().rev() {
                drop(fs::rename(to, from));
            }
            return Err(format!("The file could not be renamed: {e}"));
        }
    }
    Ok((parts, extras))
}

/// The pointer log of a recording (see opr_engine::pointer): `name.mp4` has `name.pointer.csv`.
pub fn pointer_log(path: &Path) -> PathBuf {
    path.with_extension("pointer.csv")
}

/// The separate camera file of a recording (see opr_engine::session::Config::camera_file).
pub fn camera_file(path: &Path) -> PathBuf {
    path.with_extension("camera.mp4")
}

/// The recording and the files that continue it (`name (2).mp4`, ...) as far as they exist. Only the
/// recovery of a marker from an older version guesses this way.
pub fn parts(path: &Path) -> Vec<PathBuf> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let more = (2..).map(|n| path.with_file_name(format!("{stem} ({n}).mp4"))).take_while(|p| p.exists());
    std::iter::once(path.to_owned()).filter(|p| p.exists()).chain(more).collect()
}

/// Deletes exactly these files; one that is gone already counts as deleted, so that a retry can finish the job.
pub fn delete(files: &[PathBuf], aux: &[PathBuf]) -> io::Result<()> {
    files.iter().chain(aux).try_for_each(|f| match fs::remove_file(f) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    })
}

/// Copies an imported shape or frame into `dir` under an unused name, so that it stays available
/// when the original moves away.
pub fn import(dir: &Path, source: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let stem = source.file_stem().map_or_else(|| "shape".into(), |s| s.to_string_lossy());
    let ext = source.extension().map_or_else(String::new, |e| e.to_string_lossy().to_ascii_lowercase());
    let target = unused(dir, &stem, &ext);
    fs::copy(source, &target)?;
    Ok(target)
}

/// `Videos\OPR`: the last two folders, which is what a person recognises of a long path.
pub fn short_path(path: &Path) -> String {
    let names: Vec<_> = path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(n) => Some(n.to_string_lossy()),
            _ => None,
        })
        .collect();
    names[names.len().saturating_sub(2)..].join(std::path::MAIN_SEPARATOR_STR)
}

/// `0:07`, `12:30`, `1:02:03`.
pub fn duration_text(d: Duration) -> String {
    let s = d.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, m, s) => format!("{m}:{s:02}"),
        (h, m, s) => format!("{h}:{m:02}:{s:02}"),
    }
}

/// `45 s`, `12 min 30 s`, `1 h 02 min`: for reading, where the timer shows `12:30`.
pub fn duration_words(d: Duration) -> String {
    let s = d.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s:02} s"),
        (h, m, _) => format!("{h} h {m:02} min"),
    }
}

/// `850 KB`, `12.4 MB`, `1.20 GB`.
pub fn size_text(bytes: u64) -> String {
    let b = bytes as f64;
    match bytes {
        0..1_000_000 => format!("{:.0} KB", (b / 1e3).max(1.0)),
        1_000_000..1_000_000_000 => format!("{:.1} MB", b / 1e6),
        _ => format!("{:.2} GB", b / 1e9),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("opr-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_long_folder_is_shown_by_its_last_two_names() {
        let sep = std::path::MAIN_SEPARATOR_STR;
        let path: PathBuf = ["C:\\", "Users", "student", "Videos", "OPR"].iter().collect();
        assert_eq!(short_path(&path), format!("Videos{sep}OPR"));
        assert_eq!(short_path(Path::new("/")), "");
        assert_eq!(short_path(Path::new("rec")), "rec");
    }

    #[test]
    fn names_follow_the_product_pattern() {
        assert_eq!(stem(datetime!(2026-12-13 14:05:09 UTC)), "Recording 2026-12-13 14.05.09");
    }

    #[test]
    fn an_existing_file_is_never_chosen_again() {
        let dir = temp("unused");
        let first = unused(&dir, "A", "mp4");
        assert_eq!(first, dir.join("A.mp4"));
        fs::write(&first, b"x").unwrap();
        fs::write(dir.join("A (2).mp4"), b"x").unwrap();
        assert_eq!(unused(&dir, "A", "mp4"), dir.join("A (3).mp4"));
    }

    fn write_all(dir: &Path, names: &[&str]) {
        for n in names {
            fs::write(dir.join(n), n).unwrap();
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut all: Vec<_> =
            fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect();
        all.sort();
        all
    }

    #[test]
    fn renaming_checks_the_name_and_refuses_to_overwrite() {
        let dir = temp("rename");
        let (a, b) = (dir.join("a.mp4"), dir.join("b.mp4"));
        write_all(&dir, &["a.mp4", "b.mp4"]);
        let one = |file: &Path, name: &str| rename(&[file.to_owned()], &[], name).map(|(files, _)| files);
        assert!(one(&a, "  ").is_err());
        assert!(one(&a, "x/y").is_err());
        assert!(one(&a, "con").is_err());
        assert!(one(&a, "LPT1").is_err());
        assert!(one(&a, "b").unwrap_err().contains("already exists"));
        assert_eq!(one(&a, "Lecture 3.mp4 ").unwrap(), [dir.join("Lecture 3.mp4")]);
        assert!(!a.exists() && dir.join("Lecture 3.mp4").exists() && b.exists());
        assert_eq!(one(&b, "b").unwrap(), [b]);
    }

    #[test]
    fn a_name_that_differs_only_in_case_is_the_same_file_not_a_clash() {
        let dir = temp("case");
        let path = dir.join("lecture.mp4");
        fs::write(&path, b"a").unwrap();
        assert_eq!(rename(&[path], &[], "Lecture").unwrap().0, [dir.join("Lecture.mp4")]);
        assert_eq!(names(&dir), ["Lecture.mp4"]);
    }

    #[test]
    fn renaming_moves_every_part_and_extra_file_and_nothing_else() {
        let dir = temp("rename-all");
        let at = |n: &str| dir.join(n);
        write_all(
            &dir,
            &["a.mp4", "a (2).mp4", "a (3).mp4", "a.pointer.csv", "a.camera.mp4", "b (2).mp4", "b.pointer.csv"],
        );
        let files = [at("a.mp4"), at("a (2).mp4"), at("a (3).mp4")];
        let aux = [at("a.pointer.csv"), at("a.camera.mp4")];
        let (files, aux) = rename(&files, &aux, "n").unwrap();
        assert_eq!(files, [at("n.mp4"), at("n (2).mp4"), at("n (3).mp4")]);
        assert_eq!(aux, [at("n.pointer.csv"), at("n.camera.mp4")]);
        assert_eq!(
            names(&dir),
            ["b (2).mp4", "b.pointer.csv", "n (2).mp4", "n (3).mp4", "n.camera.mp4", "n.mp4", "n.pointer.csv"]
        );
        assert_eq!(fs::read_to_string(at("n (3).mp4")).unwrap(), "a (3).mp4");
    }

    #[test]
    fn a_rename_that_would_overwrite_anything_changes_nothing() {
        for taken in ["n (2).mp4", "n.pointer.csv"] {
            let dir = temp("rename-clash");
            write_all(&dir, &["a.mp4", "a (2).mp4", "a.pointer.csv", taken]);
            let files = [dir.join("a.mp4"), dir.join("a (2).mp4")];
            let err = rename(&files, &[dir.join("a.pointer.csv")], "n").unwrap_err();
            assert!(err.contains("already exists"), "{err}");
            let mut before = vec!["a (2).mp4", "a.mp4", "a.pointer.csv", taken];
            before.sort();
            assert_eq!(names(&dir), before);
            assert_eq!(fs::read_to_string(dir.join(taken)).unwrap(), taken, "the other file is untouched");
        }
    }

    #[test]
    fn a_rename_that_fails_midway_is_undone() {
        let dir = temp("rename-undo");
        write_all(&dir, &["a.mp4"]);
        // The second part is gone, so its move fails after the first one is done.
        let files = [dir.join("a.mp4"), dir.join("a (2).mp4")];
        assert!(rename(&files, &[], "n").is_err());
        assert_eq!(names(&dir), ["a.mp4"]);
    }

    #[test]
    fn deleting_removes_the_given_files_and_no_look_alike() {
        let dir = temp("delete");
        let at = |n: &str| dir.join(n);
        write_all(&dir, &["a.mp4", "a (3).mp4", "a.pointer.csv", "a (2).mp4", "a.camera.mp4", "b.mp4"]);
        // "a (2).mp4" and "a.camera.mp4" belong to someone else; "a (3).mp4" was deleted by an earlier try.
        fs::remove_file(at("a (3).mp4")).unwrap();
        delete(&[at("a.mp4"), at("a (3).mp4")], &[at("a.pointer.csv")]).unwrap();
        assert_eq!(names(&dir), ["a (2).mp4", "a.camera.mp4", "b.mp4"]);
    }

    #[test]
    fn the_parts_of_a_dead_recording_are_found_by_name() {
        let dir = temp("parts");
        write_all(&dir, &["a.mp4", "a (2).mp4", "a (3).mp4", "a (5).mp4", "b.mp4"]);
        assert_eq!(parts(&dir.join("a.mp4")), [dir.join("a.mp4"), dir.join("a (2).mp4"), dir.join("a (3).mp4")]);
    }

    #[test]
    fn a_new_recording_never_takes_a_name_another_recording_could_use() {
        let dir = temp("fresh");
        let base = "Recording 2026-12-13 14.05.09";
        assert_eq!(fresh(&dir, base), dir.join(format!("{base}.mp4")));
        for (taken, expect) in [
            (format!("{base}.mp4"), format!("{base}-2.mp4")),
            (format!("{base} (2).mp4"), format!("{base}-2.mp4")),
            (format!("{base}.pointer.csv"), format!("{base}-2.mp4")),
            (format!("{base}.camera.mp4"), format!("{base}-2.mp4")),
            (format!("{base}-2.pointer.csv"), format!("{base}-3.mp4")),
        ] {
            let dir = temp("fresh-taken");
            write_all(&dir, &[&format!("{base}.mp4"), &taken]);
            assert_eq!(fresh(&dir, base), dir.join(expect), "{taken}");
        }
        // A later part of a dead recording would be found by name, so a stranger there blocks the name too.
        let dir = temp("fresh-part");
        write_all(&dir, &[&format!("{base} (3).mp4")]);
        assert_eq!(fresh(&dir, base), dir.join(format!("{base}-2.mp4")));
    }

    #[test]
    fn imports_get_their_own_name() {
        let dir = temp("import");
        let src = dir.join("Face.PNG");
        fs::write(&src, b"1").unwrap();
        let (one, two) = (import(&dir.join("cfg"), &src).unwrap(), import(&dir.join("cfg"), &src).unwrap());
        assert_eq!(
            (one.file_name().unwrap(), two.file_name().unwrap()),
            ("Face.png".as_ref(), "Face (2).png".as_ref())
        );
    }

    #[test]
    fn durations_and_sizes_read_naturally() {
        assert_eq!(duration_text(Duration::from_millis(7900)), "0:07");
        assert_eq!(duration_text(Duration::from_secs(750)), "12:30");
        assert_eq!(duration_text(Duration::from_secs(3723)), "1:02:03");
        assert_eq!(duration_words(Duration::from_secs(45)), "45 s");
        assert_eq!(duration_words(Duration::from_secs(750)), "12 min 30 s");
        assert_eq!(duration_words(Duration::from_secs(3723)), "1 h 02 min");
        assert_eq!(size_text(0), "1 KB");
        assert_eq!(size_text(12_400_000), "12.4 MB");
        assert_eq!(size_text(1_200_000_000), "1.20 GB");
    }
}
