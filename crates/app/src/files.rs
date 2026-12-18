//! Where recordings go, what they are called, and the small text forms shown next to them.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};
use time::OffsetDateTime;

/// The system Videos folder, in an `OPR` subfolder.
pub fn default_folder() -> PathBuf {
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
    Ok(unused(folder, &stem(now()), "mp4"))
}

/// Gives `path` the file name `name` (without extension) in the same folder.
pub fn rename(path: &Path, name: &str) -> Result<PathBuf, String> {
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
    let target = path.with_file_name(format!("{name}.mp4"));
    if target == path {
        return Ok(target);
    }
    // On a case-insensitive disk the target of a change of case is the file itself.
    if target.exists() && fs::canonicalize(path).ok() != fs::canonicalize(&target).ok() {
        return Err("A file with this name already exists. Choose another name.".into());
    }
    fs::rename(path, &target).map_err(|e| format!("The file could not be renamed: {e}"))?;
    // The pointer log and camera file follow their recording; without it there is nothing to move.
    drop(fs::rename(pointer_log(path), pointer_log(&target)));
    drop(fs::rename(camera_file(path), camera_file(&target)));
    Ok(target)
}

/// The pointer log of a recording (see opr_engine::pointer): `name.mp4` has `name.pointer.csv`.
pub fn pointer_log(path: &Path) -> PathBuf {
    path.with_extension("pointer.csv")
}

/// The separate camera file of a recording (see opr_engine::session::Config::camera_file).
pub fn camera_file(path: &Path) -> PathBuf {
    path.with_extension("camera.mp4")
}

/// The recording and the files that continue it (`name (2).mp4`, ...) as far as they exist.
pub fn parts(path: &Path) -> Vec<PathBuf> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let more = (2..).map(|n| path.with_file_name(format!("{stem} ({n}).mp4"))).take_while(|p| p.exists());
    std::iter::once(path.to_owned()).filter(|p| p.exists()).chain(more).collect()
}

/// Deletes the files; one that is gone already counts as deleted, so that a retry can finish the job.
pub fn delete(files: &[PathBuf]) -> io::Result<()> {
    files.iter().cloned().chain(files.first().into_iter().flat_map(|f| [pointer_log(f), camera_file(f)])).try_for_each(
        |f| match fs::remove_file(f) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    )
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

    #[test]
    fn renaming_checks_the_name_and_refuses_to_overwrite() {
        let dir = temp("rename");
        let (a, b) = (dir.join("a.mp4"), dir.join("b.mp4"));
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        assert!(rename(&a, "  ").is_err());
        assert!(rename(&a, "x/y").is_err());
        assert!(rename(&a, "con").is_err());
        assert!(rename(&a, "LPT1").is_err());
        assert!(rename(&a, "b").unwrap_err().contains("already exists"));
        assert_eq!(rename(&a, "Lecture 3.mp4 ").unwrap(), dir.join("Lecture 3.mp4"));
        assert!(!a.exists() && dir.join("Lecture 3.mp4").exists() && b.exists());
        assert_eq!(rename(&b, "b").unwrap(), b);
    }

    #[test]
    fn a_name_that_differs_only_in_case_is_the_same_file_not_a_clash() {
        let dir = temp("case");
        let path = dir.join("lecture.mp4");
        fs::write(&path, b"a").unwrap();
        assert_eq!(rename(&path, "Lecture").unwrap(), dir.join("Lecture.mp4"));
        let names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["Lecture.mp4"]);
    }

    #[test]
    fn a_recording_and_its_continuations_are_found_and_deleted_even_after_a_partial_delete() {
        let dir = temp("parts");
        let name = |n: &str| dir.join(n);
        for n in ["a.mp4", "a (2).mp4", "a (3).mp4", "a (5).mp4", "b.mp4", "a.camera.mp4"] {
            fs::write(name(n), b"x").unwrap();
        }
        let all = parts(&name("a.mp4"));
        assert_eq!(all, [name("a.mp4"), name("a (2).mp4"), name("a (3).mp4")]);
        fs::remove_file(name("a (2).mp4")).unwrap();
        delete(&all).unwrap();
        assert!(!name("a.mp4").exists() && !name("a (3).mp4").exists() && name("b.mp4").exists());
        assert!(!name("a.camera.mp4").exists(), "the camera file goes with its recording");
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
