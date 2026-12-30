use crate::library::Config;
use crate::microphone::{MicMode, MicrophoneSettings};
use crate::platform::Hotkey;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct ImportReport {
    pub source: Option<PathBuf>,
    pub imported: Vec<String>,
    pub warnings: Vec<String>,
}

enum SettingGroup {
    Recording,
    Microphone,
    ClipFolder,
}

pub(crate) fn configured_capture_folder() -> Option<PathBuf> {
    let path = settings_source(None).ok()??;
    let values = read_settings(&path, SettingGroup::ClipFolder).ok()?;
    values.get("ClipFolder")?.as_str().map(PathBuf::from)
}

pub(crate) fn import_microphone(
    user_id: Option<&str>,
) -> Result<Option<MicrophoneSettings>, String> {
    let Some(source) = settings_source(user_id)? else {
        return Ok(None);
    };
    microphone_from_settings(&read_settings(&source, SettingGroup::Microphone)?)
}

pub fn import_into(config: &mut Config, user_id: Option<&str>) -> Result<ImportReport, String> {
    let Some(source) = settings_source(user_id)? else {
        return Ok(ImportReport {
            warnings: vec![
                "No local Medal settings were found for this account. Kidal defaults are ready to review."
                    .into(),
            ],
            ..Default::default()
        });
    };
    let values = read_settings(&source, SettingGroup::Recording)?;
    let mut report = apply_settings(config, &values);
    report.source = Some(source);
    Ok(report)
}

fn settings_source(user_id: Option<&str>) -> Result<Option<PathBuf>, String> {
    let Some(app_data) = std::env::var_os("APPDATA") else {
        return Ok(None);
    };
    let root = PathBuf::from(app_data).join("Medal");
    let installed_user = if user_id.is_none() {
        installed_user_id(&root)
    } else {
        None
    };
    let user_id = user_id.or(installed_user.as_deref()).unwrap_or("guest");
    if user_id.is_empty()
        || user_id.len() > 128
        || !user_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("Medal returned an invalid account identifier for settings import.".into());
    }
    let source = root.join(format!("medal-{user_id}.db"));
    Ok(source.is_file().then_some(source))
}

pub(crate) fn active_user_id() -> Option<String> {
    let root = PathBuf::from(std::env::var_os("APPDATA")?).join("Medal");
    installed_user_id(&root)
}

fn installed_user_id(root: &Path) -> Option<String> {
    let path = root.join("store").join("user.json");
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.file_type().is_file() || metadata.len() > 1024 * 1024 {
        return None;
    }
    let profile: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    match profile.get("userId")? {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn read_settings(path: &Path, group: SettingGroup) -> Result<BTreeMap<String, Value>, String> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| {
        "Could not open Medal settings. Close Medal and try importing again.".to_owned()
    })?;
    connection
        .busy_timeout(Duration::from_millis(350))
        .and_then(|_| connection.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;"))
        .map_err(|_| "Could not read the local Medal settings safely.".to_owned())?;
    let mut statement = connection
        .prepare(match group {
            SettingGroup::Recording => "SELECT key, CASE WHEN length(value) <= 65536 THEN json(value) ELSE 'null' END FROM key_values WHERE key IN ('ClipFolder', 'Resolution', 'TargetFPS', 'Bitrate', 'Hotkeys', 'AudioModeConfig', 'MultipleAudioTracks', 'MicEnabled', 'MicSoundGain', 'SelectedMicDevice', 'PushToTalkEnabled')",
            SettingGroup::Microphone => "SELECT key, CASE WHEN length(value) <= 65536 THEN json(value) ELSE 'null' END FROM key_values WHERE key IN ('Hotkeys', 'AudioModeConfig', 'MicEnabled', 'MicSoundGain', 'SelectedMicDevice', 'PushToTalkEnabled')",
            SettingGroup::ClipFolder => "SELECT key, json(value) FROM key_values WHERE key = 'ClipFolder' AND length(value) <= 65536",
        })
        .map_err(|_| "This Medal settings database uses an unsupported format.".to_owned())?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|_| "Could not read the settings stored by Medal.".to_owned())?;
    let mut settings = BTreeMap::new();
    for row in rows {
        let (key, json) = row
            .map_err(|_| "Medal settings could not be decoded. Keep the Kidal defaults or try importing again.".to_owned())?;
        let value = serde_json::from_str(&json)
            .map_err(|_| "Medal returned an invalid recording setting.".to_owned())?;
        settings.insert(key, value);
    }
    Ok(settings)
}

fn microphone_from_settings(
    values: &BTreeMap<String, Value>,
) -> Result<Option<MicrophoneSettings>, String> {
    let audio = values.get("AudioModeConfig");
    let source = audio
        .and_then(|mode| mode.get("sources"))
        .and_then(Value::as_array)
        .and_then(|sources| sources.iter().find(|source| source["id"] == "microphone"));
    let enabled = [
        values.get("MicEnabled"),
        audio.and_then(|mode| mode.get("micEnabled")),
        source.and_then(|source| source.get("enabled")),
    ];
    let disabled = enabled
        .iter()
        .flatten()
        .any(|flag| flag.as_bool() == Some(false));
    let ptt = values.get("PushToTalkEnabled");
    if !disabled
        && (enabled.iter().flatten().any(|flag| !flag.is_boolean())
            || ptt.is_some_and(|flag| !flag.is_boolean()))
    {
        return Err("Medal’s microphone mode is invalid.".into());
    }
    let push_to_talk = ptt.and_then(Value::as_bool) == Some(true);
    if !push_to_talk && enabled.iter().all(Option::is_none) {
        return Ok(None);
    }
    let mut microphone = MicrophoneSettings::default();
    let hotkeys = values.get("Hotkeys");
    let mut hold_keys = hotkeys
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|key| key["action"] == "ptt_hold");
    if !disabled
        && ptt.is_none()
        && (hold_keys.clone().next().is_some() || hotkeys.is_some_and(|keys| !keys.is_array()))
    {
        return Err("Could not confirm Medal’s push-to-talk mode.".into());
    }
    let shortcut = hold_keys.find_map(|key| {
        if key["device"] == "keyboard" && key["type"] == "hold" {
            key["inputs"].as_str().and_then(parse_hotkey)
        } else {
            None
        }
    });
    if let Some(key) = shortcut {
        microphone.hotkey = key;
    } else if push_to_talk && !disabled {
        return Err(
            "Medal has no supported hold key. Choose a keyboard shortcut in Video & audio.".into(),
        );
    }
    microphone.mode = if disabled {
        MicMode::Off
    } else if push_to_talk {
        MicMode::PushToTalk
    } else {
        MicMode::Open
    };
    if let Some(setting) = values.get("SelectedMicDevice") {
        let name = setting.as_str().map(str::trim).filter(|name| {
            !name.is_empty() && name.len() <= 1024 && !name.chars().any(char::is_control)
        });
        match name {
            Some(name) if !name.eq_ignore_ascii_case("Auto") => {
                microphone.device = Some(name.into())
            }
            None if !disabled => {
                return Err("Medal’s microphone device is invalid.".into());
            }
            _ => {}
        }
    }
    if let Some(gain) = values
        .get("MicSoundGain")
        .or_else(|| source.and_then(|s| s.get("volume")))
    {
        match gain.as_f64().filter(|v| (0.0..=200.0).contains(v)) {
            Some(value) => microphone.volume = value.round() as u32,
            None if disabled => {}
            None => {
                return Err("Medal’s microphone level is invalid.".into());
            }
        }
    }
    microphone.validate()?;
    Ok(Some(microphone))
}

fn apply_settings(config: &mut Config, values: &BTreeMap<String, Value>) -> ImportReport {
    let mut report = ImportReport::default();
    for (key, label, allowed, target) in [
        (
            "TargetFPS",
            "Frame rate",
            &[30_u32, 60][..],
            &mut config.capture.fps,
        ),
        (
            "Bitrate",
            "Video bitrate",
            &(2_u32..=80).collect::<Vec<_>>()[..],
            &mut config.capture.bitrate_mbps,
        ),
    ] {
        if let Some(value) = values.get(key) {
            if let Some(value) = value.as_u64().and_then(|value| u32::try_from(value).ok())
                && allowed.contains(&value)
            {
                *target = value;
                report.imported.push(label.into());
            } else {
                report.warnings.push(format!(
                    "Medal's {label} is unsupported. Review the Kidal value below."
                ));
            }
        }
    }
    if let Some(resolution) = values.get("Resolution") {
        if let Some(height) = resolution.get("height").and_then(Value::as_u64)
            && [0, 720, 1080, 1440, 2160].contains(&height)
        {
            config.capture.height = height as u32;
            report.imported.push("Recording resolution".into());
        } else {
            report.warnings.push(
                "Medal's recording resolution is unsupported. Review the Kidal value below.".into(),
            );
        }
    }
    if let Some(hotkeys) = values.get("Hotkeys").and_then(Value::as_array)
        && let Some(hotkey) = hotkeys.iter().find(|hotkey| {
            hotkey.get("device").and_then(Value::as_str) == Some("keyboard")
                && hotkey.get("type").and_then(Value::as_str) == Some("short_press")
                && hotkey
                    .get("action")
                    .and_then(Value::as_str)
                    .is_some_and(|action| action.starts_with("clip;length="))
        })
    {
        if let Some(shortcut) = hotkey
            .get("inputs")
            .and_then(Value::as_str)
            .and_then(parse_hotkey)
        {
            config.hotkey = shortcut;
            report.imported.push("Clip shortcut".into());
        } else {
            report.warnings.push(
                "Medal's clip shortcut is unsupported. Choose a keyboard shortcut below.".into(),
            );
        }
        let duration = hotkey
            .get("action")
            .and_then(Value::as_str)
            .and_then(|action| action.strip_prefix("clip;length="))
            .and_then(|duration| duration.parse::<u32>().ok());
        if let Some(duration) = duration
            .filter(|duration| crate::recorder::CaptureSettings::DURATIONS.contains(duration))
        {
            config.capture.duration_seconds = duration;
            report.imported.push("Clip length".into());
        } else {
            report.warnings.push(
                "Medal's clip length is unsupported. Choose 15, 30, 60 or 120 seconds below."
                    .into(),
            );
        }
    }
    if let Some(audio) = values.get("AudioModeConfig") {
        match audio.get("type").and_then(Value::as_str) {
            Some("allPcAudio") => {
                if let Some(enabled) = audio.get("pcAudioEnabled").and_then(Value::as_bool) {
                    config.capture.capture_audio = enabled;
                    report.imported.push("Desktop audio enabled".into());
                }
            }
            Some("splitByProcess") => {
                if let Some(sources) = audio.get("sources").and_then(Value::as_array) {
                    config.capture.capture_audio = sources
                        .iter()
                        .any(|source| source["id"] != "microphone" && source["enabled"] == true);
                    config.capture.separate_audio = true;
                    report.imported.push("Separate application audio".into());
                    report.warnings.push(
                        "Choose which apps to separate in Video & audio. Medal's custom source list and per-app levels stay in Medal."
                            .into(),
                    );
                }
            }
            Some(_) => report.warnings.push(
                "Medal's audio mode needs review. Kidal keeps its current audio settings.".into(),
            ),
            None => {}
        }
    }
    match microphone_from_settings(values) {
        Ok(Some(microphone)) => {
            report.imported.push(match microphone.mode {
                MicMode::Off => "Microphone off".into(),
                MicMode::Open => "Microphone device and level · Always on".into(),
                MicMode::PushToTalk => format!("Microphone · Hold {}", microphone.hotkey.label()),
            });
            config.capture.microphone = microphone;
            config.follow_medal_microphone = true;
        }
        Ok(None) => {}
        Err(warning) => {
            config.capture.microphone.mode = MicMode::Off;
            report.warnings.push(format!("Microphone off. {warning}"));
        }
    }
    if let Some(separate) = values.get("MultipleAudioTracks").and_then(Value::as_bool) {
        config.capture.separate_audio = separate;
        report.imported.push("Separate audio tracks".into());
    }
    if let Some(directory) = values.get("ClipFolder").and_then(Value::as_str) {
        if let Some(clips) = crate::library::medal_clips_in(Path::new(directory))
            && let Some(root) = clips.parent()
        {
            for candidate in crate::library::medal_media_directories(root) {
                if candidate.is_dir() && !config.import_directories.contains(&candidate) {
                    config.import_directories.push(candidate.clone());
                    if !config.known_medal_directories.contains(&candidate) {
                        config.known_medal_directories.push(candidate);
                    }
                }
            }
            if crate::library::medal_clip_directory().as_ref() == Some(&clips) {
                config.set_capture_directory(clips);
                report.imported.push("Medal recording folder".into());
            } else {
                report.imported.push("Medal library folders".into());
                report.warnings.push("This account uses another Medal folder. Kidal kept your current recording folder.".into());
            }
        } else {
            report.warnings.push(
                "Medal's clip folder is unavailable on this PC. Add it later in Settings.".into(),
            );
        }
    }
    report.warnings.push(
        "Only compatible recording settings are copied. Medal privacy, account, overlays, webcam and per-game settings remain managed by Medal."
            .into(),
    );
    report
}

fn parse_hotkey(value: &str) -> Option<Hotkey> {
    let mut hotkey = Hotkey {
        ctrl: false,
        shift: false,
        alt: false,
        key: 0,
    };
    for part in value.split('+').map(str::trim) {
        match part.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => hotkey.ctrl = true,
            "SHIFT" => hotkey.shift = true,
            "ALT" => hotkey.alt = true,
            part if hotkey.key == 0 => {
                hotkey.key = crate::platform::supported_hotkeys()
                    .into_iter()
                    .find(|(_, label)| label.eq_ignore_ascii_case(part))?
                    .0;
            }
            _ => return None,
        }
    }
    hotkey.validate().ok()?;
    Some(hotkey)
}
