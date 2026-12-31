pub mod startup;
pub mod tray;

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkey {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: u32,
}

impl Default for Hotkey {
    fn default() -> Self {
        Self {
            ctrl: false,
            shift: false,
            alt: false,
            key: 0x72,
        }
    }
}

impl Hotkey {
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_owned());
        }
        if self.shift {
            parts.push("Shift".to_owned());
        }
        if self.alt {
            parts.push("Alt".to_owned());
        }
        parts.push(key_label(self.key));
        parts.join(" + ")
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.key < 0x08
            || self.key > 0xFE
            || matches!(self.key, 0x10..=0x12 | 0x5B..=0x5D | 0xA0..=0xA5)
        {
            return Err("Choose a valid key for saving clips.".to_owned());
        }
        Ok(())
    }
}

pub fn supported_hotkeys() -> Vec<(u32, String)> {
    let mut keys = Vec::new();
    keys.extend((0x70..=0x87).map(|key| (key, key_label(key))));
    keys.extend((0x41..=0x5A).map(|key| (key, key_label(key))));
    keys.extend((0x30..=0x39).map(|key| (key, key_label(key))));
    keys.extend((0x60..=0x69).map(|key| (key, key_label(key))));
    keys.extend(
        [
            0x2D, 0x2E, 0x24, 0x23, 0x21, 0x22, 0x13, 0x91, 0x20, 0x25, 0x26, 0x27, 0x28,
        ]
        .into_iter()
        .map(|key| (key, key_label(key))),
    );
    keys
}

pub fn key_label(key: u32) -> String {
    match key {
        0x08 => "Backspace".to_owned(),
        0x09 => "Tab".to_owned(),
        0x0D => "Enter".to_owned(),
        0x14 => "Caps Lock".to_owned(),
        0x90 => "Num Lock".to_owned(),
        0x70..=0x87 => format!("F{}", key - 0x70 + 1),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(key).unwrap_or_default().to_string(),
        0x60..=0x69 => format!("Num {}", key - 0x60),
        0x6A => "Num *".to_owned(),
        0x6B => "Num +".to_owned(),
        0x6C => "Num Separator".to_owned(),
        0x6D => "Num -".to_owned(),
        0x6E => "Num .".to_owned(),
        0x6F => "Num /".to_owned(),
        0x2D => "Insert".to_owned(),
        0x2E => "Delete".to_owned(),
        0x24 => "Home".to_owned(),
        0x23 => "End".to_owned(),
        0x21 => "Page Up".to_owned(),
        0x22 => "Page Down".to_owned(),
        0x13 => "Pause".to_owned(),
        0x91 => "Scroll Lock".to_owned(),
        0x20 => "Space".to_owned(),
        0x25 => "Left".to_owned(),
        0x26 => "Up".to_owned(),
        0x27 => "Right".to_owned(),
        0x28 => "Down".to_owned(),
        _ => {
            use windows::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_CHAR, MapVirtualKeyW};
            let symbol = unsafe { MapVirtualKeyW(key, MAPVK_VK_TO_CHAR) } & 0xFFFF;
            char::from_u32(symbol)
                .filter(|value| !value.is_control() && !value.is_whitespace())
                .map_or_else(|| format!("Key {key:#X}"), |value| value.to_string())
        }
    }
}

#[cfg(windows)]
struct RebindRequest {
    id: usize,
    hotkey: Hotkey,
    reply: mpsc::SyncSender<Result<(), String>>,
}

#[cfg(windows)]
pub struct HotkeyManager {
    requests: mpsc::Sender<RebindRequest>,
    capture: std::sync::Arc<std::sync::Mutex<Option<mpsc::Sender<Hotkey>>>>,
    thread_id: u32,
    next_request: std::sync::atomic::AtomicUsize,
    worker: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl HotkeyManager {
    pub fn new(trigger: Box<dyn Fn() + Send>) -> Result<Self, String> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, WM_APP, WM_HOTKEY,
        };
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThreadId() -> u32;
        }
        let (requests, receiver) = mpsc::channel::<RebindRequest>();
        let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
        let capture = std::sync::Arc::new(std::sync::Mutex::new(None::<mpsc::Sender<Hotkey>>));
        let listener = capture.clone();
        let worker = std::thread::Builder::new().name("medal-editable-hotkey".to_owned()).spawn(move || {
            let mut message = MSG::default();
            let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE) };
            if ready_sender.send(unsafe { GetCurrentThreadId() }).is_err() { return; }
            let mut registered: Option<(i32, Hotkey)> = None;
            let mut pending = std::collections::HashMap::new();
            loop {
                let result = unsafe { GetMessageW(&mut message, None, 0, 0) }.0;
                if result <= 0 { break; }
                if message.message == WM_HOTKEY {
                    if let Some((id, key)) = registered.as_ref()
                        && message.wParam.0 == *id as usize
                    {
                        let intercepted = listener.lock().ok()
                            .and_then(|mut slot| slot.take())
                            .is_some_and(|sender| sender.send(key.clone()).is_ok());
                        if !intercepted { trigger(); }
                    }
                } else if message.message == WM_APP + 0x3A {
                    for request in receiver.try_iter() { pending.insert(request.id, request); }
                    if let Some(request) = pending.remove(&message.wParam.0) {
                        if registered.as_ref().is_some_and(|(_, hotkey)| *hotkey == request.hotkey) {
                            let _ = request.reply.send(Ok(()));
                            continue;
                        }
                        let new_id = if registered.as_ref().is_some_and(|(id, _)| *id == 1) { 2 } else { 1 };
                        let mut modifiers = MOD_NOREPEAT;
                        if request.hotkey.ctrl { modifiers |= MOD_CONTROL; }
                        if request.hotkey.shift { modifiers |= MOD_SHIFT; }
                        if request.hotkey.alt { modifiers |= MOD_ALT; }
                        let result = unsafe { RegisterHotKey(None, new_id, modifiers, request.hotkey.key) };
                        if let Err(error) = result {
                            let _ = request.reply.send(Err(format!("Could not register {}. Another app may be using the shortcut. {error}", request.hotkey.label())));
                            continue;
                        }
                        if let Some((old_id, _)) = registered.as_ref()
                            && let Err(error) = unsafe { UnregisterHotKey(None, *old_id) }
                        {
                            let _ = unsafe { UnregisterHotKey(None, new_id) };
                            let _ = request.reply.send(Err(format!("Could not replace the previous shortcut. {error}")));
                            continue;
                        }
                        registered = Some((new_id, request.hotkey));
                        let _ = request.reply.send(Ok(()));
                    }
                }
            }
            if let Some((id, _)) = registered { let _ = unsafe { UnregisterHotKey(None, id) }; }
        }).map_err(|error| format!("Could not start the shortcut service. {error}"))?;
        let thread_id = ready_receiver
            .recv_timeout(std::time::Duration::from_secs(3))
            .map_err(|_| "Could not initialize the shortcut service.".to_owned())?;
        Ok(Self {
            requests,
            capture,
            thread_id,
            next_request: std::sync::atomic::AtomicUsize::new(1),
            worker: Some(worker),
        })
    }

    pub fn listen_for_binding(&self) -> mpsc::Receiver<Hotkey> {
        let (sender, receiver) = mpsc::channel();
        if let Ok(mut slot) = self.capture.lock() {
            *slot = Some(sender);
        }
        receiver
    }

    pub fn set_hotkey(&self, hotkey: &Hotkey) -> Result<(), String> {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_APP};
        hotkey.validate()?;
        let id = self
            .next_request
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (reply, result) = mpsc::sync_channel(1);
        self.requests
            .send(RebindRequest {
                id,
                hotkey: hotkey.clone(),
                reply,
            })
            .map_err(|_| "The shortcut service is unavailable.".to_owned())?;
        unsafe { PostThreadMessageW(self.thread_id, WM_APP + 0x3A, WPARAM(id), LPARAM(0)) }
            .map_err(|error| format!("Could not update the shortcut. {error}"))?;
        result
            .recv_timeout(std::time::Duration::from_secs(3))
            .map_err(|_| "The shortcut service did not respond.".to_owned())?
    }
}

#[cfg(windows)]
impl Drop for HotkeyManager {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
        if unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok()
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }
}

#[cfg(not(windows))]
pub struct HotkeyManager;

#[cfg(not(windows))]
impl HotkeyManager {
    pub fn new(_: Box<dyn Fn() + Send>) -> Result<Self, String> {
        Err("Global shortcuts require Windows.".to_owned())
    }

    pub fn listen_for_binding(&self) -> mpsc::Receiver<Hotkey> {
        mpsc::channel().1
    }

    pub fn set_hotkey(&self, _: &Hotkey) -> Result<(), String> {
        Err("Global shortcuts require Windows.".to_owned())
    }
}

pub fn drag_clip(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{DROPEFFECT_COPY, OleInitialize, OleUninitialize};
    use windows::Win32::UI::Shell::{
        BHID_DataObject, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop,
    };
    use windows_core::PCWSTR;
    if !path.is_file() || !crate::library::is_video(path) {
        return Err("This video is no longer available.".into());
    }
    let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        OleInitialize(None)
            .map_err(|e| format!("Windows could not start the drag operation. {e}"))?;
        let result = (|| -> windows_core::Result<()> {
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(file.as_ptr()), None)?;
            let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
            SHDoDragDrop(None, &data, None, DROPEFFECT_COPY)?;
            Ok(())
        })();
        OleUninitialize();
        result.map_err(|e| format!("Could not drag the clip. {e}"))
    }
}

pub fn copy_clip_file(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || !path.is_file() || !crate::library::is_video(path) {
        return Err("Select an available local video file.".into());
    }
    let file = path
        .to_str()
        .ok_or("Windows could not read this file name.")?;
    let _clipboard = clipboard_win::Clipboard::new_attempts(10)
        .map_err(|_| "The clipboard is busy. Try again.")?;
    clipboard_win::raw::set_file_list(&[file])
        .map_err(|_| "Could not copy the clip to the clipboard.".to_owned())
}

mod clip_sound;
pub(crate) use clip_sound::ClipSound;

pub fn medal_executable() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .map(|dir| dir.join("Medal").join("Medal.exe"))
        .filter(|file| file.is_file())
}

pub fn open_medal() -> Result<(), String> {
    let path = medal_executable().ok_or("Medal Desktop was not found on this PC.")?;
    Command::new(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not open Medal. {e}"))
}

pub fn open_file(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err("The file is no longer available at this location.".to_owned());
    }
    open::that(path).map_err(|error| format!("Could not open the clip. {error}"))
}

pub fn open_folder(path: &Path) -> Result<(), String> {
    if !path.is_dir() {
        return Err("This folder is unavailable.".to_owned());
    }
    open::that(path).map_err(|error| format!("Could not open the folder. {error}"))
}

pub fn reveal_file(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("The file is no longer available at this location.".to_owned());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut argument = std::ffi::OsString::from("/select,");
        argument.push(path.as_os_str());
        Command::new("explorer.exe")
            .arg(argument)
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|error| format!("Could not show the clip in Explorer. {error}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let parent = path
            .parent()
            .ok_or_else(|| "Invalid clip path.".to_owned())?;
        open_folder(parent)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalClipVersion {
    size_bytes: u64,
    modified: std::time::SystemTime,
    created: Option<std::time::SystemTime>,
}

impl LocalClipVersion {
    pub(crate) fn from_metadata(metadata: &std::fs::Metadata) -> Option<Self> {
        Some(Self {
            size_bytes: metadata.len(),
            modified: metadata.modified().ok()?,
            created: metadata.created().ok(),
        })
    }
}

pub fn local_clip_version(path: &Path) -> Result<LocalClipVersion, String> {
    if !path.is_absolute()
        || !crate::library::is_video(path)
        || path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("Choose one available local video using its absolute file path.".into());
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        ) {
            return Err("Only clips on a local drive can be moved to the Recycle Bin here.".into());
        }
    }
    for ancestor in path.ancestors() {
        let metadata = std::fs::symlink_metadata(ancestor)
            .map_err(|_| "This clip or its folder is no longer available.".to_owned())?;
        if metadata.file_type().is_symlink() {
            return Err("Symbolic links cannot be deleted from Kidal. Open their original location instead.".into());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err("Linked folders and cloud placeholders cannot be recycled here. Choose a regular local video.".into());
            }
        }
    }
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|_| "This clip is no longer available.".to_owned())?;
    if !metadata.file_type().is_file() || !crate::library::available_locally(&metadata) {
        return Err("Choose a regular video downloaded to this PC.".into());
    }
    LocalClipVersion::from_metadata(&metadata)
        .ok_or_else(|| "Could not verify this version of the clip.".to_owned())
}

pub fn recycle_clip(path: &Path, confirmed_version: &LocalClipVersion) -> Result<(), String> {
    #[cfg(windows)]
    {
        recycle_confirmed_clip(path, confirmed_version, recycle::move_to_bin)
    }
    #[cfg(not(windows))]
    {
        recycle_confirmed_clip(path, confirmed_version, |_, _| {
            Err("Moving clips to the Recycle Bin requires Windows.".into())
        })
    }
}

fn recycle_confirmed_clip(
    path: &Path,
    confirmed_version: &LocalClipVersion,
    operation: impl FnOnce(&Path, LocalClipVersion) -> Result<(), String>,
) -> Result<(), String> {
    if local_clip_version(path)? != *confirmed_version {
        return Err("The clip changed after confirmation. Choose it again before deleting.".into());
    }
    operation(path, confirmed_version.clone())
}

#[cfg(windows)]
mod recycle {
    use super::{LocalClipVersion, local_clip_version};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use windows::Win32::Foundation::E_ABORT;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD, FOFX_EARLYFAILURE,
        FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IFileOperationProgressSink,
        IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName,
        TSF_DELETE_RECYCLE_IF_POSSIBLE,
    };
    use windows::core::{HRESULT, PCWSTR, Ref, implement};

    type RecycleResult = Arc<Mutex<Option<Result<(), String>>>>;

    struct Apartment;

    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    #[implement(IFileOperationProgressSink)]
    struct RecycleSink {
        path: PathBuf,
        version: LocalClipVersion,
        result: RecycleResult,
    }

    impl RecycleSink_Impl {
        fn refuse(&self, message: impl Into<String>) -> windows::core::Result<()> {
            if let Ok(mut result) = self.result.lock() {
                *result = Some(Err(message.into()));
            }
            Err(windows::core::Error::from_hresult(E_ABORT))
        }
    }

    #[allow(non_snake_case)]
    impl IFileOperationProgressSink_Impl for RecycleSink_Impl {
        fn StartOperations(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreRenameItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostRenameItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreMoveItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostMoveItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreCopyItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostCopyItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
            if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
                return self.refuse(
                    "Windows could not recycle this clip. Permanent deletion was refused.",
                );
            }
            match local_clip_version(&self.path) {
                Ok(version) if version == self.version => Ok(()),
                _ => self.refuse(
                    "The clip changed after confirmation. Choose it again before deleting.",
                ),
            }
        }
        fn PostDeleteItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            result: HRESULT,
            recycled: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            if result.is_err() {
                return self.refuse("Windows could not move this clip to the Recycle Bin. Close other apps using it and try again.");
            }
            if recycled.as_ref().is_none() {
                return self.refuse("Windows did not confirm a Recycle Bin item. Check the original folder before trying again.");
            }
            if let Ok(mut result) = self.result.lock() {
                *result = Some(Ok(()));
            }
            Ok(())
        }
        fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostNewItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: &PCWSTR,
            _: u32,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResetTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn PauseTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResumeTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
    }

    pub(super) fn move_to_bin(path: &Path, version: LocalClipVersion) -> Result<(), String> {
        use std::os::windows::ffi::OsStrExt;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|_| "Windows could not start a recoverable file operation.".to_owned())?;
        let _apartment = Apartment;
        let result = Arc::new(Mutex::new(None));
        let sink: IFileOperationProgressSink = RecycleSink {
            path: path.to_owned(),
            version,
            result: result.clone(),
        }
        .into();
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let operation: IFileOperation =
            unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER) }
                .map_err(|_| "Windows Recycle Bin is unavailable.".to_owned())?;
        unsafe {
            operation
                .SetOperationFlags(
                    FOFX_RECYCLEONDELETE
                        | FOFX_ADDUNDORECORD
                        | FOF_NOERRORUI
                        | FOFX_EARLYFAILURE
                        | FOF_SILENT
                        | FOF_WANTNUKEWARNING,
                )
                .map_err(|_| "Windows could not require recoverable deletion.".to_owned())?;
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
                .map_err(|_| "Windows could not open this clip for recycling.".to_owned())?;
            operation
                .DeleteItem(&item, &sink)
                .map_err(|_| "Windows could not queue this clip for the Recycle Bin.".to_owned())?;
            let performed = operation.PerformOperations();
            let aborted = operation
                .GetAnyOperationsAborted()
                .map_err(|_| "Windows could not confirm the recycle operation.".to_owned())?;
            let reported = result
                .lock()
                .map_err(|_| "Could not verify the Recycle Bin result.".to_owned())?
                .take();
            if let Some(Err(error)) = reported {
                return Err(error);
            }
            if performed.is_err() || aborted.as_bool() {
                return Err("The clip was not recycled. Close other apps using it or cancel the Windows dialog, then try again.".into());
            }
            if !matches!(reported, Some(Ok(()))) {
                return Err(
                    "Windows did not confirm that the clip reached the Recycle Bin.".into(),
                );
            }
        }
        if path
            .try_exists()
            .map_err(|_| "Could not verify the original clip location.".to_owned())?
        {
            return Err(
                "The original clip is still present. Kidal kept it in your library.".into(),
            );
        }
        Ok(())
    }
}
