//! What the user chose, kept as JSON in the configuration folder.

use opr_engine::{
    audio,
    camera::{Border, CameraLayout},
    frame::Rect,
    platform::{Quality, Resolution, Source},
    video::VideoCodec,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceKind {
    #[default]
    Screen,
    Window,
    Area,
}

/// The chosen part of a display, in physical pixels from its top left corner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area {
    pub display: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Area {
    pub fn source(&self) -> Source {
        Source::Region(self.display.clone(), Rect { x: self.x, y: self.y, w: self.w, h: self.h })
    }
}

/// A window as the user knows it: its id does not survive a restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowChoice {
    pub app: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub layout: CameraLayout,
}

/// Key combinations such as `Ctrl+Alt+R`, in the notation of the `global-hotkey` crate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shortcuts {
    pub record: String,
    pub pause: String,
    pub camera: String,
    pub replay: String,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            record: "Ctrl+Alt+R".into(),
            pause: "Ctrl+Alt+P".into(),
            camera: "Ctrl+Alt+C".into(),
            replay: "Ctrl+Alt+S".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub source: SourceKind,
    /// Display id; empty selects the primary display.
    pub display: String,
    pub area: Option<Area>,
    /// The window the user picked last, to pick it again after a restart.
    pub window: Option<WindowChoice>,
    pub camera_on: bool,
    /// Device id; empty selects the default.
    pub camera: String,
    pub microphone_on: bool,
    pub microphone: String,
    pub system_audio: bool,
    pub quality: Quality,
    /// H.264 shares anywhere; AV1 makes smaller files where the graphics chip encodes it.
    pub codec: VideoCodec,
    /// Never larger than the source; see `Resolution`.
    pub resolution: Resolution,
    /// One of `FRAME_RATES`.
    pub fps: u32,
    /// Bits per second of the sound; `None` follows the quality.
    pub audio_bitrate: Option<u32>,
    /// Besides the mixed sound, a track each for the microphone and the system sound.
    pub separate_audio: bool,
    /// Bring the voice at the microphone to one level (see `opr_engine::voice`).
    pub even_voice: bool,
    /// Ask Windows to cancel the speaker sound out of the microphone. Ignored on other systems.
    pub reduce_echo: bool,
    /// Write `<recording>.pointer.csv` beside the recording: pointer movement and button presses. Off unless asked.
    pub pointer: bool,
    /// Zoom the recording in where the left button is pressed, following the pointer. Off unless asked.
    pub click_zoom: bool,
    /// Write the camera to `<recording>.camera.mp4` at its own size instead of into the picture. Off unless asked.
    pub camera_file: bool,
    /// Wayland: ask the desktop's portal for the start, pause and camera shortcuts. Off unless asked,
    /// as the desktop may show a dialog.
    pub desktop_shortcuts: bool,
    /// Keep the last 30 seconds of the recording, to save on a shortcut.
    pub replay: bool,
    pub folder: Option<PathBuf>,
    pub cursor: bool,
    pub countdown: bool,
    /// The look of the camera bubble, including mirror, border and zoom.
    pub layout: CameraLayout,
    /// Kept while the border is switched off.
    pub border_color: [u8; 3],
    /// How to change the camera is still to be explained, once.
    pub camera_hint: bool,
    pub presets: Vec<Preset>,
    pub shortcuts: Shortcuts,
    /// The file being recorded, so that a crash can be repaired at the next start.
    pub active: Option<PathBuf>,
    /// The pointer log and camera file that recording creates. Only these count as its own when it is
    /// repaired; a marker from an older version lists none.
    pub active_aux: Vec<PathBuf>,
    /// Every file that recording has created, and so all that recovery may touch. `None` in a marker from an
    /// older version, which is repaired by its names.
    pub active_files: Option<Vec<PathBuf>>,
    /// Markers of earlier recordings that still wait for a repair, oldest first.
    pub unfinished: Vec<Unfinished>,
}

/// The marker of one recording: see [Settings::active], [Settings::active_aux] and [Settings::active_files].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unfinished {
    pub path: PathBuf,
    pub aux: Vec<PathBuf>,
    pub files: Option<Vec<PathBuf>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            source: SourceKind::Screen,
            display: String::new(),
            area: None,
            window: None,
            camera_on: false,
            camera: String::new(),
            microphone_on: false,
            microphone: String::new(),
            system_audio: true,
            quality: Quality::Automatic,
            codec: VideoCodec::H264,
            resolution: Resolution::Automatic,
            fps: 30,
            audio_bitrate: None,
            separate_audio: false,
            even_voice: false,
            reduce_echo: false,
            pointer: false,
            click_zoom: false,
            camera_file: false,
            desktop_shortcuts: false,
            replay: false,
            folder: None,
            cursor: true,
            countdown: true,
            layout: CameraLayout::default(),
            border_color: [255, 255, 255],
            camera_hint: true,
            presets: Vec::new(),
            shortcuts: Shortcuts::default(),
            active: None,
            active_aux: Vec::new(),
            active_files: None,
            unfinished: Vec::new(),
        }
    }
}

const BORDER_WIDTH: f32 = 0.03;

/// 120 is not offered: it has not been measured as sustained, and 4K at 120 is beyond H.264 levels.
pub const FRAME_RATES: [u32; 3] = [24, 30, 60];

impl Settings {
    /// Reads `dir/settings.json`. A missing file gives the defaults; so does every field that is
    /// unreadable or has the wrong type, while the other fields keep their values.
    pub fn load(dir: &Path) -> Self {
        let Ok(Value::Object(saved)) =
            fs::read_to_string(dir.join(FILE)).map(|t| serde_json::from_str(&t).unwrap_or_default())
        else {
            return Self::default();
        };
        let Ok(Value::Object(mut merged)) = serde_json::to_value(Self::default()) else { return Self::default() };
        for (key, value) in saved {
            let Some(old) = merged.insert(key.clone(), value) else { continue };
            if serde_json::from_value::<Self>(Value::Object(merged.clone())).is_err() {
                merged.insert(key, old);
            }
        }
        let mut settings: Self = serde_json::from_value(Value::Object(merged)).unwrap_or_default();
        if !FRAME_RATES.contains(&settings.fps) {
            settings.fps = 30;
        }
        settings.audio_bitrate = settings.audio_bitrate.filter(|b| audio::BITRATES.contains(b));
        if let Quality::Custom(strength) = settings.quality {
            settings.quality = Quality::Custom(strength.min(100));
        }
        // Hiding the camera is a moment in a recording, not a preference.
        settings.layout.visible = true;
        settings
    }

    /// Writes next to the file first and then replaces it, so a crash never leaves half a file.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let temp = dir.join(format!("{FILE}.tmp"));
        let mut file = fs::File::create(&temp)?;
        file.write_all(&serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        // It holds the crash marker: on disk before it takes the old file's place, or a power cut can leave it empty.
        file.sync_all()?;
        drop(file);
        fs::rename(temp, dir.join(FILE))
    }

    /// Marks `output` as the recording under way.
    pub fn begin_marker(&mut self, output: PathBuf) {
        let earlier = self.markers();
        // A marker of the same name lists nothing that exists, or the name would not be free.
        self.unfinished = earlier.into_iter().filter(|m| m.path != output).collect();
        (self.active, self.active_aux, self.active_files) = (Some(output), Vec::new(), Some(Vec::new()));
    }

    /// The recording at `path` is finished, repaired or given up: nothing is left to repair.
    pub fn clear_marker(&mut self, path: &Path) {
        self.unfinished.retain(|m| m.path != path);
        if self.active.as_deref() == Some(path) {
            (self.active, self.active_aux, self.active_files) = (None, Vec::new(), None);
        }
    }

    /// The files `from` are now called `to`: a repair that still waits for them has to look for the new names.
    pub fn renamed(&mut self, from: &[PathBuf], to: &[PathBuf]) {
        let follow = |path: &mut PathBuf| {
            if let Some((_, new)) = from.iter().zip(to).find(|(old, _)| *old == path) {
                path.clone_from(new);
            }
        };
        self.active
            .iter_mut()
            .chain(&mut self.active_aux)
            .chain(self.active_files.iter_mut().flatten())
            .for_each(follow);
        for u in &mut self.unfinished {
            std::iter::once(&mut u.path).chain(&mut u.aux).chain(u.files.iter_mut().flatten()).for_each(follow);
        }
    }

    /// Every recording that still waits for a repair, oldest first.
    pub fn markers(&self) -> Vec<Unfinished> {
        let active = self.active.clone().map(|path| Unfinished {
            path,
            aux: self.active_aux.clone(),
            files: self.active_files.clone(),
        });
        self.unfinished.iter().cloned().chain(active).collect()
    }

    /// Puts quality, size, frame rate and sound back to their defaults and leaves the rest alone.
    pub fn restore_recording_defaults(&mut self) {
        let d = Self::default();
        (self.quality, self.codec, self.resolution, self.fps, self.audio_bitrate) =
            (d.quality, d.codec, d.resolution, d.fps, d.audio_bitrate);
    }

    pub fn border(&mut self, on: bool) {
        self.layout.border = on.then_some(Border { width: BORDER_WIDTH, rgb: self.border_color });
    }

    pub fn border_color(&mut self, rgb: [u8; 3]) {
        self.border_color = rgb;
        if self.layout.border.is_some() {
            self.border(true);
        }
    }
}

const FILE: &str = "settings.json";

/// The folder of settings and imported shapes. `OPR_CONFIG_DIR` replaces it, which keeps automated
/// runs away from the real settings. The build that scripts drive (`test-devices`) never reads them: without the
/// variable it keeps its settings, and its recordings (files.rs), in the temporary folder.
pub fn config_dir() -> PathBuf {
    std::env::var_os("OPR_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| {
        if cfg!(feature = "test-devices") {
            return std::env::temp_dir().join("opr-test-devices");
        }
        dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("OPR")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("opr-settings-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        assert_eq!(Settings::load(&temp("missing")), Settings::default());
    }

    #[test]
    fn saved_settings_come_back() {
        let dir = temp("roundtrip");
        let mut s = Settings { fps: 60, microphone_on: true, ..Default::default() };
        s.border_color([1, 2, 3]);
        s.border(true);
        s.presets.push(Preset { name: "Corner".into(), layout: s.layout.clone() });
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), s);
        assert!(!dir.join("settings.json.tmp").exists());
    }

    #[test]
    fn broken_fields_fall_back_one_by_one() {
        let dir = temp("fields");
        let json =
            r#"{"fps": 60, "countdown": "yes", "quality": "Loud", "microphone": "usb", "future": [1], "layout": 5}"#;
        fs::write(dir.join("settings.json"), json).unwrap();
        let s = Settings::load(&dir);
        assert_eq!((s.fps, s.microphone.as_str()), (60, "usb"));
        assert_eq!(s.countdown, Settings::default().countdown);
        assert_eq!(s.quality, Quality::Automatic);
        assert_eq!(s.layout, CameraLayout::default());
    }

    #[test]
    fn garbage_and_odd_values_are_tamed() {
        let dir = temp("garbage");
        fs::write(dir.join("settings.json"), "\u{0}not json").unwrap();
        assert_eq!(Settings::load(&dir), Settings::default());
        fs::write(dir.join("settings.json"), r#"{"fps": 144}"#).unwrap();
        assert_eq!(Settings::load(&dir).fps, 30);
        fs::write(dir.join("settings.json"), r#"{"fps": 120, "audio_bitrate": 100, "quality": {"Custom": 250}}"#)
            .unwrap();
        let s = Settings::load(&dir);
        assert_eq!((s.fps, s.audio_bitrate, s.quality), (30, None, Quality::Custom(100)));
    }

    #[test]
    fn the_recording_choices_round_trip_and_old_files_get_defaults() {
        let dir = temp("recording");
        let chosen = Settings {
            quality: Quality::Custom(40),
            resolution: Resolution::P1080,
            fps: 24,
            audio_bitrate: Some(192_000),
            ..Default::default()
        };
        chosen.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), chosen);
        fs::write(dir.join("settings.json"), r#"{"fps": 60, "quality": "High"}"#).unwrap();
        let old = Settings::load(&dir);
        assert_eq!((old.resolution, old.audio_bitrate, old.quality), (Resolution::Automatic, None, Quality::High));
        assert!(!old.separate_audio, "separate audio tracks are opt-in");
        fs::write(dir.join("settings.json"), r#"{"separate_audio": true}"#).unwrap();
        assert!(Settings::load(&dir).separate_audio);
        assert!(!old.reduce_echo, "echo reduction is opt-in");
        assert!(!old.even_voice, "until real speech has been judged");
        fs::write(dir.join("settings.json"), r#"{"reduce_echo": true}"#).unwrap();
        assert!(Settings::load(&dir).reduce_echo);
        assert!(!old.pointer, "the pointer log is opt-in");
        fs::write(dir.join("settings.json"), r#"{"pointer": true}"#).unwrap();
        assert!(Settings::load(&dir).pointer);
        assert!(!old.click_zoom, "click zoom is opt-in");
        assert!(!old.camera_file, "the separate camera file is opt-in");
        assert!(!old.desktop_shortcuts, "asking the desktop for shortcuts is opt-in");
        assert_eq!(old.codec, VideoCodec::H264, "AV1 is opt-in");
        fs::write(dir.join("settings.json"), r#"{"codec": "Av1"}"#).unwrap();
        assert_eq!(Settings::load(&dir).codec, VideoCodec::Av1);
        assert!(!old.replay, "the replay buffer is opt-in");
        fs::write(dir.join("settings.json"), r#"{"shortcuts": {"record": "Ctrl+Alt+K"}}"#).unwrap();
        let kept = Settings::load(&dir).shortcuts;
        assert_eq!((kept.record.as_str(), kept.replay.as_str()), ("Ctrl+Alt+K", "Ctrl+Alt+S"));
        let mut s = Settings { microphone: "usb".into(), ..chosen };
        s.restore_recording_defaults();
        assert_eq!(s, Settings { microphone: "usb".into(), ..Default::default() });
    }

    #[test]
    fn a_new_recording_does_not_forget_one_that_still_needs_repair() {
        let dir = temp("markers");
        let mut s = Settings::default();
        s.begin_marker("a.mp4".into());
        s.active_files = Some(vec!["a.mp4".into()]);
        // Its stop failed; the user records again, and that recording finishes.
        s.begin_marker("b.mp4".into());
        s.save(&dir).unwrap();
        let mut s = Settings::load(&dir);
        s.clear_marker(Path::new("b.mp4"));
        let left = s.markers();
        assert_eq!(left.len(), 1, "a.mp4 is still waiting: {left:?}");
        assert_eq!((left[0].path.as_path(), &left[0].files), (Path::new("a.mp4"), &Some(vec!["a.mp4".into()])));
        // Repaired while a third one records: only its own marker goes.
        s.begin_marker("c.mp4".into());
        s.clear_marker(Path::new("a.mp4"));
        assert_eq!(s.markers().iter().map(|m| m.path.as_path()).collect::<Vec<_>>(), [Path::new("c.mp4")]);
    }

    /// The result page shows a recording whose end could not be written, and it can be renamed there.
    #[test]
    fn a_recording_that_waits_for_repair_is_still_found_under_a_new_name() {
        let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        for later in [false, true] {
            let mut s = Settings::default();
            s.begin_marker("a.mp4".into());
            s.active_aux = paths(&["a.pointer.csv"]);
            s.active_files = Some(paths(&["a.mp4", "a.pointer.csv", "a (2).mp4"]));
            if later {
                s.begin_marker("b.mp4".into());
            }
            s.renamed(
                &paths(&["a.mp4", "a (2).mp4", "a.pointer.csv"]),
                &paths(&["x.mp4", "x (2).mp4", "x.pointer.csv"]),
            );
            let first = &s.markers()[0];
            assert_eq!((first.path.as_path(), &first.aux), (Path::new("x.mp4"), &paths(&["x.pointer.csv"])));
            assert_eq!(first.files, Some(paths(&["x.mp4", "x.pointer.csv", "x (2).mp4"])));
        }
    }

    #[test]
    fn the_border_colour_survives_switching_the_border_off() {
        let mut s = Settings::default();
        s.border_color([9, 8, 7]);
        s.border(true);
        assert_eq!(s.layout.border.as_ref().map(|b| b.rgb), Some([9, 8, 7]));
        s.border(false);
        assert!(s.layout.border.is_none());
        s.border(true);
        assert_eq!(s.layout.border.as_ref().map(|b| b.rgb), Some([9, 8, 7]));
    }
}
