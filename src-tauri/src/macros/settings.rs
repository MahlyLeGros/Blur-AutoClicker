//! Macro preferences, kept in their own file next to the app settings so the
//! clicker's settings format does not change.

use super::playback::PlaybackOptions;
use serde::{Deserialize, Serialize};

pub const SETTINGS_FILE_NAME: &str = "macro-settings.json";
pub const DEFAULT_RECORD_HOTKEY: &str = "f9";
pub const DEFAULT_PLAY_HOTKEY: &str = "f10";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MacroSettings {
    /// Starts and stops recording.
    pub record_hotkey: String,
    /// Starts and stops playback.
    pub play_hotkey: String,
    pub playback: PlaybackOptions,
}

impl Default for MacroSettings {
    fn default() -> Self {
        Self {
            record_hotkey: DEFAULT_RECORD_HOTKEY.into(),
            play_hotkey: DEFAULT_PLAY_HOTKEY.into(),
            playback: PlaybackOptions::default(),
        }
    }
}

impl MacroSettings {
    /// Reads the settings file body. Anything unreadable falls back to the
    /// defaults, field by field where possible.
    pub fn from_json_or_default(body: &str) -> Self {
        serde_json::from_str::<MacroSettings>(body)
            .unwrap_or_default()
            .sanitized()
    }

    pub fn sanitized(mut self) -> Self {
        self.record_hotkey = self.record_hotkey.trim().to_ascii_lowercase();
        self.play_hotkey = self.play_hotkey.trim().to_ascii_lowercase();
        if self.record_hotkey.is_empty() {
            self.record_hotkey = DEFAULT_RECORD_HOTKEY.into();
        }
        if self.play_hotkey.is_empty() {
            self.play_hotkey = DEFAULT_PLAY_HOTKEY.into();
        }
        self.playback = self.playback.sanitized();
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::playback::MoveMode;

    #[test]
    fn missing_fields_use_defaults() {
        let s = MacroSettings::from_json_or_default(r#"{"playHotkey":"F8"}"#);
        assert_eq!(s.record_hotkey, DEFAULT_RECORD_HOTKEY);
        assert_eq!(s.play_hotkey, "f8");
        assert_eq!(s.playback, PlaybackOptions::default());
    }

    #[test]
    fn garbage_falls_back_to_defaults() {
        assert_eq!(
            MacroSettings::from_json_or_default("not json"),
            MacroSettings::default()
        );
    }

    #[test]
    fn round_trip_keeps_playback_options() {
        let s = MacroSettings {
            record_hotkey: "ctrl+f9".into(),
            play_hotkey: "f10".into(),
            playback: PlaybackOptions {
                speed: 2.0,
                repeat: 0,
                repeat_gap_ms: 500,
                desktop_move: MoveMode::Relative,
                game_move: MoveMode::Absolute,
            },
        };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(MacroSettings::from_json_or_default(&json), s);
    }

    #[test]
    fn blank_hotkeys_are_restored() {
        let s = MacroSettings {
            record_hotkey: "  ".into(),
            play_hotkey: String::new(),
            ..Default::default()
        }
        .sanitized();
        assert_eq!(s.record_hotkey, DEFAULT_RECORD_HOTKEY);
        assert_eq!(s.play_hotkey, DEFAULT_PLAY_HOTKEY);
    }
}
