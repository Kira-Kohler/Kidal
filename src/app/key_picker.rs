use crate::platform::{Hotkey, HotkeyManager, supported_hotkeys};
use crate::theme;
use eframe::egui::{self, Event, Key};
use std::time::Duration;
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardState;

#[derive(Default)]
pub(super) struct Picker {
    pending: Option<Pending>,
}

struct Pending {
    pass: u64,
    keys: [u8; 256],
    registered: Option<std::sync::mpsc::Receiver<Hotkey>>,
}

fn keyboard_state() -> [u8; 256] {
    let mut keys = [0; 256];
    let _ = unsafe { GetKeyboardState(&mut keys) };
    keys
}

fn newly_pressed(previous: &[u8; 256], keys: &[u8; 256]) -> Option<Hotkey> {
    let down = |key: usize| keys[key] & 0x80 != 0;
    let key = (8..=254).find(|&key| {
        matches!(key, 8 | 9 | 13 | 0x13 | 0x14 | 0x20..=0x28 | 0x2d..=0x2e
            | 0x30..=0x39 | 0x41..=0x5a | 0x60..=0x87 | 0x90..=0x91
            | 0xba..=0xc0 | 0xdb..=0xdf | 0xe2)
            && down(key)
            && previous[key] & 0x80 == 0
    })?;
    Some(Hotkey {
        key: key as u32,
        ctrl: down(0x11),
        alt: down(0x12),
        shift: down(0x10),
    })
}

fn tapped_key(event: &Event) -> Option<Hotkey> {
    let Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    let key = match key {
        Key::Backspace => 8,
        Key::Tab => 9,
        Key::Enter => 13,
        _ => {
            supported_hotkeys()
                .into_iter()
                .find(|(_, label)| label.replace(' ', "") == key.name())?
                .0
        }
    };
    Some(Hotkey {
        key,
        ctrl: modifiers.ctrl,
        shift: modifiers.shift,
        alt: modifiers.alt,
    })
}

impl Picker {
    pub(super) fn listening(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn finish_pass(&mut self, ctx: &egui::Context) {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.pass != ctx.cumulative_pass_nr())
        {
            self.pending = None;
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        hotkey: &mut Hotkey,
        manager: Option<&HotkeyManager>,
    ) {
        let pass = ui.ctx().cumulative_pass_nr();
        let pending = self
            .pending
            .take()
            .filter(|state| state.pass + 1 == pass && ui.is_enabled());
        let label = if pending.is_some() {
            "Press a key…".to_owned()
        } else {
            hotkey.label()
        };
        let button = ui
            .add(
                egui::Button::new(egui::RichText::new(label).font(theme::bold(14.0)))
                    .min_size(egui::vec2(124.0, 34.0))
                    .selected(pending.is_some()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let Some(state) = pending else {
            if button.clicked() && ui.input(|input| input.focused) {
                button.request_focus();
                self.pending = Some(Pending {
                    pass,
                    keys: keyboard_state(),
                    registered: manager.map(HotkeyManager::listen_for_binding),
                });
                ui.ctx().request_repaint();
            } else {
                button.on_hover_text("Click and press a key or combination");
            }
            return;
        };
        let cancelled = !button.has_focus()
            || !ui.is_rect_visible(button.rect)
            || button.clicked_by(egui::PointerButton::Primary)
            || button.clicked_elsewhere()
            || ui.input(|input| input.key_pressed(Key::Escape));
        if !cancelled {
            ui.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    button.id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
            let keys = keyboard_state();
            let pressed = state
                .registered
                .as_ref()
                .and_then(|keys| keys.try_recv().ok())
                .or_else(|| newly_pressed(&state.keys, &keys))
                .or_else(|| ui.input(|input| input.events.iter().find_map(tapped_key)));
            if let Some(pressed) = pressed {
                *hotkey = pressed;
            } else {
                self.pending = Some(Pending {
                    pass,
                    keys,
                    ..state
                });
                ui.ctx().request_repaint_after(Duration::from_millis(32));
                return;
            }
        }
        button.surrender_focus();
        ui.ctx().request_repaint();
    }
}
