use std::os::windows::ffi::OsStrExt;
use windows::ApplicationModel::{StartupTask, StartupTaskState};
use windows::Win32::Foundation::{
    APPMODEL_ERROR_NO_PACKAGE, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER,
    ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, RPC_E_CHANGED_MODE,
};
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_ROUTINE_FLAGS, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize};
use windows::core::{Error, HSTRING, PCWSTR, w};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const APPROVAL: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
const NAME: PCWSTR = w!("Kidal");
const DISABLED_BY_USER: &str = "Enable Kidal in Windows Settings > Apps > Startup first.";

fn startup_error(error: Error) -> String {
    format!("Windows could not access Kidal’s startup setting. {error}")
}

fn packaged() -> Result<bool, String> {
    let mut length = 0;
    match unsafe { GetCurrentPackageFullName(&mut length, None) } {
        ERROR_INSUFFICIENT_BUFFER | ERROR_SUCCESS => Ok(true),
        APPMODEL_ERROR_NO_PACKAGE => Ok(false),
        error => Err(startup_error(error.into())),
    }
}

fn packaged_setting(change: Option<bool>) -> Result<bool, String> {
    let initialized = match unsafe { RoInitialize(RO_INIT_SINGLETHREADED) } {
        Ok(()) => true,
        Err(error) if error.code() == RPC_E_CHANGED_MODE => false,
        Err(error) => return Err(startup_error(error)),
    };
    let result = access_task(change);
    if initialized {
        unsafe { RoUninitialize() };
    }
    result
}

fn access_task(change: Option<bool>) -> Result<bool, String> {
    use StartupTaskState as State;
    let task = StartupTask::GetAsync(&HSTRING::from("KidalStartup"))
        .and_then(|op| op.join())
        .map_err(startup_error)?;
    let state = task.State().map_err(startup_error)?;
    match (change, state) {
        (Some(true), State::DisabledByUser) => return Err(DISABLED_BY_USER.into()),
        (Some(true), State::DisabledByPolicy) | (Some(false), State::EnabledByPolicy) => {
            return Err("Your organization manages Kidal’s startup setting.".into());
        }
        (Some(true), State::Disabled) => {
            task.RequestEnableAsync()
                .and_then(|op| op.join())
                .map_err(startup_error)?;
        }
        (Some(false), State::Enabled) => task.Disable().map_err(startup_error)?,
        _ => {}
    }
    let enabled = matches!(
        task.State().map_err(startup_error)?,
        State::Enabled | State::EnabledByPolicy
    );
    if change.is_some_and(|requested| requested != enabled) {
        return Err("Windows did not apply the change. Check Settings > Apps > Startup.".into());
    }
    Ok(enabled)
}

fn read_value(key: PCWSTR, kind: REG_ROUTINE_FLAGS) -> Result<Option<Vec<u16>>, String> {
    let mut data = [0u16; 261];
    let mut length = size_of_val(&data) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            NAME,
            kind,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut length),
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        ERROR_SUCCESS => Ok(Some(data[..length as usize / 2].to_vec())),
        error => Err(startup_error(error.into())),
    }
}

fn blocked_by_windows() -> Result<bool, String> {
    let approval = read_value(APPROVAL, RRF_RT_REG_BINARY)?;
    Ok(approval
        .as_ref()
        .and_then(|data| data.first())
        .is_some_and(|state| state & 1 != 0))
}

fn portable_command() -> Result<Vec<u16>, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let command = "\""
        .encode_utf16()
        .chain(exe.as_os_str().encode_wide())
        .chain("\" --tray\0".encode_utf16())
        .collect::<Vec<_>>();
    if command.len() > 261 {
        return Err("Move Kidal to a shorter path to start it with Windows.".into());
    }
    Ok(command)
}

fn register_portable() -> Result<bool, String> {
    let command = portable_command()?;
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            REG_SZ.0,
            Some(command.as_ptr().cast()),
            size_of_val(command.as_slice()) as u32,
        )
    }
    .ok()
    .map_err(startup_error)?;
    Ok(true)
}

pub fn initialize(first_run: bool) -> Result<bool, String> {
    if packaged()? {
        return packaged_setting(None);
    }
    if blocked_by_windows()? {
        return Ok(false);
    }
    match read_value(RUN, RRF_RT_REG_SZ)? {
        Some(entry) => Ok(entry == portable_command()?),
        None if first_run => register_portable(),
        None => Ok(false),
    }
}

pub fn enabled() -> Result<bool, String> {
    initialize(false)
}

pub fn set_enabled(enabled: bool) -> Result<bool, String> {
    if packaged()? {
        return packaged_setting(Some(enabled));
    }
    if enabled {
        if blocked_by_windows()? {
            return Err(DISABLED_BY_USER.into());
        }
        return register_portable();
    }
    if read_value(RUN, RRF_RT_REG_SZ)?.as_ref() == Some(&portable_command()?) {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME) }
            .ok()
            .map_err(startup_error)?;
    }
    Ok(false)
}
