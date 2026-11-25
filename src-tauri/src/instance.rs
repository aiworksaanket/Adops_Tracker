use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND,
    ERROR_INVALID_PARAMETER, ERROR_SUCCESS, HANDLE, HWND, LPARAM,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegQueryValueExW, RegSetValueExW,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
    TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, MessageBoxW, SetForegroundWindow,
    ShowWindow, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, SW_RESTORE, SW_SHOW,
};

const WINDOW_TITLE: &str = "AdOps Work Tracker";
const MUTEX_NAME: &str = "Local\\AdOpsWorkTracker.SingleInstance";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const PREF_KEY: &str = "Software\\AdOps Work Tracker";
const VALUE_NAME: &str = "AdOps Work Tracker";
const PREF_NAME: &str = "LaunchAtLogin";

static DISMISS_GENERATION: AtomicU64 = AtomicU64::new(0);
static USER_DISMISSED: AtomicBool = AtomicBool::new(false);

/// The user asked the window to disappear. Returns the generation the hide belongs to.
pub fn dismiss_panel() -> u64 {
    USER_DISMISSED.store(true, Ordering::SeqCst);
    DISMISS_GENERATION.fetch_add(1, Ordering::SeqCst) + 1
}

/// The user asked to see the window again. Cancels a hide that has not finished.
pub fn release_panel() {
    USER_DISMISSED.store(false, Ordering::SeqCst);
    DISMISS_GENERATION.fetch_add(1, Ordering::SeqCst);
}

pub fn panel_still_dismissed(generation: u64) -> bool {
    DISMISS_GENERATION.load(Ordering::SeqCst) == generation
}

pub fn user_dismissed() -> bool {
    USER_DISMISSED.load(Ordering::SeqCst)
}

struct TrackerProcess {
    pid: u32,
    path: Option<String>,
}

/// Keep this process as the only tracker. A second launch, including an older
/// version, is sent back to the copy that is already running.
pub fn claim_single_instance() -> bool {
    let others = other_trackers();
    if !others.is_empty() {
        if !different_install(&others) {
            reveal_window(None);
            return false;
        }
        // A newer install replaces the copy already running so only one writer stays.
        if others.iter().any(|other| !retire_process(other.pid)) {
            tell_user_one_copy_is_open();
            reveal_window(None);
            return false;
        }
    }
    if !hold_instance_mutex() {
        reveal_window(None);
        return false;
    }
    watch_for_later_copies();
    true
}

pub fn ensure_launch_at_login() {
    if cfg!(debug_assertions) {
        return;
    }
    match read_launch_pref() {
        Some(false) => {
            let _ = delete_run_value();
        }
        Some(true) | None => {
            let _ = write_launch_pref(true);
            let _ = write_run_value();
        }
    }
}

#[tauri::command]
pub fn launch_at_login() -> bool {
    read_launch_pref().unwrap_or(false)
}

#[tauri::command]
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    write_launch_pref(enabled).map_err(|error| error.to_string())?;
    if enabled {
        write_run_value().map_err(|error| error.to_string())?;
    } else {
        let _ = delete_run_value();
    }
    Ok(())
}

fn hold_instance_mutex() -> bool {
    let name = wide(MUTEX_NAME);
    unsafe { SetLastError(0) };
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(handle) };
        return false;
    }
    // The handle stays open until this process exits, which holds the mutex.
    true
}

fn watch_for_later_copies() {
    let me = unsafe { GetCurrentProcessId() };
    let started = creation_ticks(me);
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(300));
        for other in other_trackers() {
            let later = match (started, creation_ticks(other.pid)) {
                (Some(mine), Some(theirs)) => theirs > mine,
                _ => true,
            };
            if !later {
                reveal_window(Some(other.pid));
                std::process::exit(0);
            }
            // A known different install is a newer launch taking over. Don't kill it.
            if other.path.is_some() && different_install(std::slice::from_ref(&other)) {
                continue;
            }
            if retire_process(other.pid) {
                if !user_dismissed() {
                    reveal_window(Some(me));
                }
                continue;
            }
            reveal_window(Some(other.pid));
            std::process::exit(0);
        }
    });
}

fn other_trackers() -> Vec<TrackerProcess> {
    let me = unsafe { GetCurrentProcessId() };
    let mut found = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap == usize::MAX as HANDLE {
            return found;
        }
        let mut entry = PROCESSENTRY32W::default();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let name = utf16_text(&entry.szExeFile);
                if entry.th32ProcessID != me && name.eq_ignore_ascii_case("adops-tracker.exe") {
                    found.push(TrackerProcess {
                        pid: entry.th32ProcessID,
                        path: image_path(entry.th32ProcessID),
                    });
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    found
}

fn image_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut length = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut length);
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        Some(utf16_text(&buffer[..length as usize]))
    }
}

fn creation_ticks(pid: u32) -> Option<u64> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut created = zero_filetime();
        let mut exited = zero_filetime();
        let mut kernel = zero_filetime();
        let mut user = zero_filetime();
        let ok = GetProcessTimes(
            handle,
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        );
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        Some(((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64)
    }
}

fn zero_filetime() -> windows_sys::Win32::Foundation::FILETIME {
    windows_sys::Win32::Foundation::FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }
}

fn process_is_running(pid: u32) -> bool {
    unsafe {
        SetLastError(0);
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !handle.is_null() {
            CloseHandle(handle);
            return true;
        }
        // Access denied still means the process exists. Only a missing pid is gone.
        GetLastError() != ERROR_INVALID_PARAMETER
    }
}

/// Stop the other tracker and wait until it is actually gone.
fn retire_process(pid: u32) -> bool {
    let _ = stop_process(pid);
    for _ in 0..10 {
        if !process_is_running(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    !process_is_running(pid)
}

fn stop_process(pid: u32) -> bool {
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if handle.is_null() {
            return false;
        }
        let stopped = TerminateProcess(handle, 0) != 0;
        CloseHandle(handle);
        stopped
    }
}

fn different_install(others: &[TrackerProcess]) -> bool {
    let Ok(ours) = std::env::current_exe() else {
        return false;
    };
    let ours = normalize_path(&ours.to_string_lossy());
    others.iter().any(|other| match &other.path {
        Some(path) => normalize_path(path) != ours,
        None => true,
    })
}

fn tell_user_one_copy_is_open() {
    let text = wide(
        "AdOps Work Tracker is already open. Close it from the tray icon before opening another copy. A second copy was not started.",
    );
    let title = wide(WINDOW_TITLE);
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        );
    }
}

fn reveal_window(pid: Option<u32>) {
    let target = pid.unwrap_or(0) as LPARAM;
    unsafe {
        EnumWindows(Some(on_tracker_window), target);
    }
}

unsafe extern "system" fn on_tracker_window(hwnd: HWND, target: LPARAM) -> i32 {
    let mut owner = 0u32;
    GetWindowThreadProcessId(hwnd, &mut owner);
    let me = GetCurrentProcessId();
    let wanted = if target == 0 {
        owner != me
    } else {
        owner == target as u32
    };
    if !wanted {
        return 1;
    }
    let mut title = [0u16; 256];
    let length = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
    if length <= 0 {
        return 1;
    }
    if utf16_text(&title[..length as usize]) != WINDOW_TITLE {
        return 1;
    }
    ShowWindow(hwnd, SW_SHOW);
    ShowWindow(hwnd, SW_RESTORE);
    SetForegroundWindow(hwnd);
    0
}

fn read_launch_pref() -> Option<bool> {
    let key = open_key(PREF_KEY)?;
    let name = wide(PREF_NAME);
    let mut kind = 0u32;
    let mut size = 4u32;
    let mut data = [0u8; 4];
    let status = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            std::ptr::null(),
            &mut kind,
            data.as_mut_ptr(),
            &mut size,
        )
    };
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS || kind != REG_DWORD || size < 4 {
        return None;
    }
    Some(u32::from_le_bytes(data) != 0)
}

fn write_launch_pref(enabled: bool) -> Result<(), String> {
    let key = open_key(PREF_KEY).ok_or_else(|| "Windows sign-in setting could not be saved.".to_string())?;
    let name = wide(PREF_NAME);
    let data = u32::from(enabled).to_le_bytes();
    let status = unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_DWORD,
            data.as_ptr(),
            data.len() as u32,
        )
    };
    unsafe { RegCloseKey(key) };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err("Windows sign-in setting could not be saved.".into())
    }
}

fn write_run_value() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|_| "The app path could not be read.".to_string())?;
    let key = open_key(RUN_KEY).ok_or_else(|| "Windows sign-in could not be updated.".to_string())?;
    let name = wide(VALUE_NAME);
    let command = wide(&quote_command(&exe));
    let status = unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_SZ,
            command.as_ptr() as *const u8,
            (command.len() * 2) as u32,
        )
    };
    unsafe { RegCloseKey(key) };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err("Windows sign-in could not be updated.".into())
    }
}

fn delete_run_value() -> Result<(), String> {
    let Some(key) = open_key(RUN_KEY) else {
        return Ok(());
    };
    let name = wide(VALUE_NAME);
    let status = unsafe { RegDeleteValueW(key, name.as_ptr()) };
    unsafe { RegCloseKey(key) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err("Windows sign-in could not be updated.".into())
    }
}

fn open_key(subkey: &str) -> Option<windows_sys::Win32::System::Registry::HKEY> {
    let name = wide(subkey);
    let mut key = std::ptr::null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            name.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        )
    };
    if status == ERROR_SUCCESS && !key.is_null() {
        Some(key)
    } else {
        None
    }
}

fn quote_command(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

fn normalize_path(path: &str) -> String {
    let trimmed = path.trim().trim_start_matches(r"\\?\");
    trimmed.replace('/', "\\").to_ascii_lowercase()
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn utf16_text(value: &[u16]) -> String {
    let end = value.iter().position(|unit| *unit == 0).unwrap_or(value.len());
    String::from_utf16_lossy(&value[..end])
}

#[cfg(test)]
mod tests {
    use super::normalize_path;

    #[test]
    fn the_same_install_path_is_one_copy() {
        assert_eq!(
            normalize_path(r"C:\Users\A\AppData\Local\AdOps Work Tracker\adops-tracker.exe"),
            normalize_path(r"\\?\C:\Users\A\AppData\Local\AdOps Work Tracker\adops-tracker.exe"),
        );
    }

    #[test]
    fn an_older_install_path_is_a_second_copy() {
        assert_ne!(
            normalize_path(r"C:\Users\A\AppData\Local\Temp\adops-tracker.exe"),
            normalize_path(r"C:\Users\A\AppData\Local\AdOps Work Tracker\adops-tracker.exe"),
        );
    }
}
