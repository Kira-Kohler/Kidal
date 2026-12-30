use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const MAX_APP_TRACKS: usize = 7;

#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum AudioSource {
    Discord,
    Spotify,
    AppleMusic,
    Browsers,
    TeamSpeak,
    Teams,
    Zoom,
    WhatsApp,
    Telegram,
    Vlc,
    Tidal,
    Custom(String),
}

impl AudioSource {
    pub const PRESETS: &'static [Self] = &[
        Self::Discord,
        Self::Spotify,
        Self::AppleMusic,
        Self::Browsers,
        Self::TeamSpeak,
        Self::Teams,
        Self::Zoom,
        Self::WhatsApp,
        Self::Telegram,
        Self::Vlc,
        Self::Tidal,
    ];

    pub fn label(&self) -> &str {
        match self {
            Self::Discord => "Discord",
            Self::Spotify => "Spotify",
            Self::AppleMusic => "Apple Music",
            Self::Browsers => "Browsers",
            Self::TeamSpeak => "TeamSpeak",
            Self::Teams => "Microsoft Teams",
            Self::Zoom => "Zoom",
            Self::WhatsApp => "WhatsApp",
            Self::Telegram => "Telegram",
            Self::Vlc => "VLC",
            Self::Tidal => "TIDAL",
            Self::Custom(name) => name,
        }
    }

    pub fn from_executable(name: &str) -> Result<Self, String> {
        let name = name.trim().to_lowercase();
        let invalid = || {
            "Enter an executable name such as game.exe, without a folder or arguments.".to_owned()
        };
        let stem = name.strip_suffix(".exe").ok_or_else(invalid)?;
        let base = stem.split('.').next().unwrap_or_default().trim_end();
        if stem.trim_matches([' ', '.']).is_empty()
            || name.encode_utf16().count() > 255
            || name
                .chars()
                .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
            || matches!(base, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
            || matches!(
                base.as_bytes(),
                [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
            )
        {
            return Err(invalid());
        }
        Ok(match Self::preset(&name) {
            Some(Self::Browsers) | None => Self::Custom(name),
            Some(source) => source,
        })
    }

    fn preset(name: &str) -> Option<Self> {
        Some(match name {
            "discord.exe" | "discordptb.exe" | "discordcanary.exe" | "discorddevelopment.exe" => {
                Self::Discord
            }
            "spotify.exe" | "spotifyhelper.exe" | "spotifywebhelper.exe" => Self::Spotify,
            "applemusic.exe"
            | "applemusicpreview.exe"
            | "applemusichelper.exe"
            | "itunes.exe"
            | "ituneshelper.exe" => Self::AppleMusic,
            "chrome.exe" | "chromium.exe" | "msedge.exe" | "firefox.exe" | "brave.exe"
            | "opera.exe" | "operagx.exe" | "vivaldi.exe" | "arc.exe" | "waterfox.exe"
            | "librewolf.exe" | "floorp.exe" | "zen.exe" | "thorium.exe" => Self::Browsers,
            "ts3client_win64.exe"
            | "ts3client_win32.exe"
            | "teamspeak.exe"
            | "teamspeak3.exe"
            | "teamspeak5.exe"
            | "teamspeak6.exe" => Self::TeamSpeak,
            "teams.exe" | "ms-teams.exe" | "msteams.exe" => Self::Teams,
            "zoom.exe" | "zoomhost.exe" | "cpthost.exe" => Self::Zoom,
            "whatsapp.exe" | "whatsappbeta.exe" | "whatsapp.root.exe" | "whatsappdesktop.exe" => {
                Self::WhatsApp
            }
            "telegram.exe" | "telegramdesktop.exe" => Self::Telegram,
            "vlc.exe" => Self::Vlc,
            "tidal.exe" | "tidalplayer.exe" => Self::Tidal,
            _ => return None,
        })
    }

    pub(crate) fn track(name: &str, sources: &[Self]) -> Option<usize> {
        if let Some(index) = sources
            .iter()
            .position(|source| matches!(source, Self::Custom(file) if file == name))
        {
            return Some(index + 1);
        }
        let preset = Self::preset(name)?;
        Some(
            sources
                .iter()
                .position(|source| *source == preset)
                .map_or(0, |index| index + 1),
        )
    }
}

pub fn default_sources() -> Vec<AudioSource> {
    vec![
        AudioSource::Discord,
        AudioSource::Spotify,
        AudioSource::AppleMusic,
        AudioSource::Browsers,
    ]
}

pub fn track_labels(sources: &[AudioSource]) -> Vec<String> {
    std::iter::once("Desktop")
        .chain(sources.iter().map(AudioSource::label))
        .map(str::to_owned)
        .collect()
}

pub fn validate_sources(sources: &[AudioSource]) -> Result<(), String> {
    if sources.len() > MAX_APP_TRACKS {
        return Err(format!(
            "Choose up to {MAX_APP_TRACKS} app tracks in addition to Desktop."
        ));
    }
    let mut seen = HashSet::new();
    for source in sources {
        if let AudioSource::Custom(name) = source
            && AudioSource::from_executable(name)? != *source
        {
            return Err(
                "Add the executable again using its app name or lowercase .exe name.".into(),
            );
        }
        if !seen.insert(source) {
            return Err(format!("{} already has a separate track.", source.label()));
        }
    }
    Ok(())
}
