use eframe::egui::{FontData, FontDefinitions};
use std::borrow::Cow;
use std::path::Path;

pub fn display_text(value: &str) -> Cow<'_, str> {
    if value.contains(['\u{fe0e}', '\u{fe0f}']) {
        Cow::Owned(
            value
                .chars()
                .filter(|character| !matches!(character, '\u{fe0e}' | '\u{fe0f}'))
                .collect(),
        )
    } else {
        Cow::Borrowed(value)
    }
}

pub fn install_fonts(fonts: &mut FontDefinitions, fonts_directory: &Path) {
    for (name, filename) in [
        ("SegoeUIEmoji", "seguiemj.ttf"),
        ("SegoeUISymbol", "seguisym.ttf"),
    ] {
        let Ok(bytes) = std::fs::read(fonts_directory.join(filename)) else {
            continue;
        };
        fonts
            .font_data
            .insert(name.into(), FontData::from_owned(bytes).into());
        for fallback in fonts.families.values_mut() {
            if !fallback.iter().any(|existing| existing == name) {
                fallback.push(name.into());
            }
        }
    }
}
