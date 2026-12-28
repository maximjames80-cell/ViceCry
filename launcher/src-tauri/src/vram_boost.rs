//! VRAM Booster / GPU Focus Mode.
//!
//! Lists the processes that hold GPU memory (PDH "GPU Process Memory"), and,
//! only for apps the user explicitly selected, puts them into Windows
//! Efficiency Mode (EcoQoS + below-normal priority), trims their RAM working
//! set, and optionally suspends them. Nothing is ever terminated. Every change
//! is recorded and undone by "Restore", when the game exits, and when the
//! launcher exits.

use serde::{Deserialize, Serialize};
use std::sync::Mutex;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuProcess {
    pub pid: u32,
    pub name: String,
    pub dedicated_mb: f64,
    pub shared_mb: f64,
    pub protected: bool,
    pub is_self: bool,
    pub trimmed: bool,
    pub suspended: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BoosterStatus {
    pub supported: bool,
    pub processes: Vec<GpuProcess>,
    pub dedicated_total_mb: f64,
    pub shared_total_mb: f64,
    pub trimmed_count: usize,
    pub suspended_count: usize,
    pub gpu_preference: Option<String>,
    pub adapter: Option<String>,
    pub dedicated_vram_mb: Option<u64>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusRequest {
    pub pids: Vec<u32>,
    #[serde(default)]
    pub suspend: bool,
}

const PROTECTED: &[&str] = &[
    "dwm.exe", "csrss.exe", "winlogon.exe", "services.exe", "lsass.exe", "smss.exe", "svchost.exe",
    "explorer.exe", "fontdrvhost.exe", "sihost.exe", "audiodg.exe", "msmpeng.exe",
    "securityhealthservice.exe", "vicecry.exe", "vicecry-launcher.exe", "system", "registry",
    "wininit.exe", "memory compression", "runtimebroker.exe", "shellexperiencehost.exe",
    "startmenuexperiencehost.exe", "searchhost.exe", "ctfmon.exe", "systemsettings.exe",
    "taskmgr.exe", "msedgewebview2.exe",
];

fn is_protected_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    PROTECTED.contains(&lower.as_str())
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::collections::HashMap;
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Performance::{
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PdhOpenQueryW,
    };
    use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
    use windows::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, GetPriorityClass, OpenProcess, PROCESS_CREATION_FLAGS,
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        GetProcessTimes, PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
        PROCESS_SET_QUOTA, PROCESS_SUSPEND_RESUME, ProcessPowerThrottling, SetPriorityClass,
        SetProcessInformation,
    };
    use windows::core::{PCWSTR, w};

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtSuspendProcess(handle: HANDLE) -> i32;
        fn NtResumeProcess(handle: HANDLE) -> i32;
    }

    #[derive(Clone, Debug)]
    struct Saved {
        pid: u32,
        created: u64,
        priority: u32,
        suspended: bool,
    }

    fn created_at(handle: HANDLE) -> u64 {
        let mut created = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: handle is open; FILETIME outputs are local.
        unsafe {
            if GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user).is_err() {
                return 0;
            }
        }
        (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
    }

    static SAVED: Mutex<Vec<Saved>> = Mutex::new(Vec::new());

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn process_names() -> HashMap<u32, String> {
        let mut map = HashMap::new();
        // SAFETY: snapshot handle is closed below.
        unsafe {
            let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return map;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snapshot, &mut entry).is_ok() {
                loop {
                    let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                    map.insert(entry.th32ProcessID, String::from_utf16_lossy(&entry.szExeFile[..len]));
                    if Process32NextW(snapshot, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snapshot);
        }
        map
    }

    /// Instance names look like pid_1234_luid_0x..._phys_0.
    fn pid_of(instance: &str) -> Option<u32> {
        let rest = instance.strip_prefix("pid_")?;
        rest.split('_').next()?.parse().ok()
    }

    fn read_array(counter: PDH_HCOUNTER) -> Vec<(String, i64)> {
        let mut out = Vec::new();
        if counter.is_invalid() {
            return out;
        }
        // SAFETY: PDH fills our sized buffer.
        unsafe {
            let mut size = 0u32;
            let mut count = 0u32;
            let status = PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut size, &mut count, None);
            if status != PDH_MORE_DATA || size == 0 {
                return out;
            }
            let mut buffer = vec![0u8; size as usize + 64];
            let items = buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut size, &mut count, Some(items)) != 0 {
                return out;
            }
            for i in 0..count as usize {
                let item = &*items.add(i);
                out.push((item.szName.to_string().unwrap_or_default(), item.FmtValue.Anonymous.largeValue));
            }
        }
        out
    }

    fn gpu_memory() -> HashMap<u32, (i64, i64)> {
        let mut map: HashMap<u32, (i64, i64)> = HashMap::new();
        // SAFETY: query closed at the end.
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return map;
            }
            let mut dedicated = PDH_HCOUNTER::default();
            let mut shared = PDH_HCOUNTER::default();
            let _ = PdhAddEnglishCounterW(query, w!("\\GPU Process Memory(*)\\Dedicated Usage"), 0, &mut dedicated);
            let _ = PdhAddEnglishCounterW(query, w!("\\GPU Process Memory(*)\\Shared Usage"), 0, &mut shared);
            let _ = PdhCollectQueryData(query);
            for (name, value) in read_array(dedicated) {
                if let Some(pid) = pid_of(&name) {
                    map.entry(pid).or_default().0 += value.max(0);
                }
            }
            for (name, value) in read_array(shared) {
                if let Some(pid) = pid_of(&name) {
                    map.entry(pid).or_default().1 += value.max(0);
                }
            }
            let _ = PdhCloseQuery(query);
        }
        map
    }

    fn gpu_preference(exe: &std::path::Path) -> Option<String> {
        use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
        let name = wide(&exe.to_string_lossy());
        let mut buf = [0u16; 512];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: buffers sized as passed.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\DirectX\\UserGpuPreferences"),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if status.is_err() {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    pub fn set_gpu_preference(exe: &std::path::Path, high_performance: bool) -> Result<(), String> {
        use windows::Win32::System::Registry::{
            HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW,
            RegDeleteValueW, RegSetValueExW,
        };
        let name = wide(&exe.to_string_lossy());
        // SAFETY: registry handles are closed before returning.
        unsafe {
            let mut key = Default::default();
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\DirectX\\UserGpuPreferences"),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
            .ok()
            .map_err(|e| e.to_string())?;
            let result = if high_performance {
                let value = wide("GpuPreference=2;");
                let bytes = std::slice::from_raw_parts(value.as_ptr().cast::<u8>(), value.len() * 2);
                RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(bytes)).ok()
            } else {
                let r = RegDeleteValueW(key, PCWSTR(name.as_ptr()));
                if r.0 == 2 { Ok(()) } else { r.ok() }
            };
            let _ = RegCloseKey(key);
            result.map_err(|e| e.to_string())
        }
    }

    pub fn status(exe: Option<&std::path::Path>, adapter: Option<String>, vram: Option<u64>) -> BoosterStatus {
        let names = process_names();
        let memory = gpu_memory();
        let saved = SAVED.lock().unwrap_or_else(|e| e.into_inner());
        let me = std::process::id();
        let mut processes: Vec<GpuProcess> = memory
            .into_iter()
            .filter_map(|(pid, (dedicated, shared))| {
                if dedicated == 0 && shared == 0 {
                    return None;
                }
                let name = names.get(&pid).cloned().unwrap_or_else(|| format!("PID {pid}"));
                let is_self = pid == me || name.eq_ignore_ascii_case("vicecry-launcher.exe");
                let entry = saved.iter().find(|s| s.pid == pid);
                Some(GpuProcess {
                    pid,
                    protected: is_protected_name(&name) || pid <= 4 || is_self,
                    is_self,
                    trimmed: entry.is_some(),
                    suspended: entry.is_some_and(|s| s.suspended),
                    name,
                    dedicated_mb: dedicated as f64 / 1048576.0,
                    shared_mb: shared as f64 / 1048576.0,
                })
            })
            .collect();
        processes.sort_by(|a, b| b.dedicated_mb.total_cmp(&a.dedicated_mb).then(b.shared_mb.total_cmp(&a.shared_mb)));
        processes.truncate(40);
        BoosterStatus {
            supported: true,
            dedicated_total_mb: processes.iter().map(|p| p.dedicated_mb).sum(),
            shared_total_mb: processes.iter().map(|p| p.shared_mb).sum(),
            trimmed_count: saved.len(),
            suspended_count: saved.iter().filter(|s| s.suspended).count(),
            gpu_preference: exe.and_then(gpu_preference),
            adapter,
            dedicated_vram_mb: vram.map(|b| b >> 20),
            processes,
            note: None,
        }
    }

    fn open(pid: u32) -> Option<HANDLE> {
        let rights = PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA | PROCESS_SUSPEND_RESUME;
        // SAFETY: plain open.
        unsafe { OpenProcess(rights, false, pid).ok() }
    }

    pub fn focus(request: FocusRequest) -> Result<usize, String> {
        let names = process_names();
        let me = std::process::id();
        let mut saved = SAVED.lock().unwrap_or_else(|e| e.into_inner());
        let mut changed = 0;
        for pid in request.pids {
            let Some(name) = names.get(&pid).cloned() else { continue };
            if pid == me || pid <= 4 || is_protected_name(&name) {
                continue;
            }
            if saved.iter().any(|s| s.pid == pid) {
                continue;
            }
            let Some(handle) = open(pid) else { continue };
            // SAFETY: handle is valid and closed below.
            unsafe {
                let priority = GetPriorityClass(handle);
                let created = created_at(handle);
                let throttle = PROCESS_POWER_THROTTLING_STATE {
                    Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                    ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                    StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                };
                let _ = SetProcessInformation(
                    handle,
                    ProcessPowerThrottling,
                    (&raw const throttle).cast(),
                    size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
                );
                let _ = SetPriorityClass(handle, BELOW_NORMAL_PRIORITY_CLASS);
                let _ = K32EmptyWorkingSet(handle);
                let mut suspended = false;
                if request.suspend {
                    suspended = NtSuspendProcess(handle) >= 0;
                }
                let _ = CloseHandle(handle);
                saved.push(Saved { pid, created, priority, suspended });
                changed += 1;
            }
        }
        Ok(changed)
    }

    fn restore_one(entry: &Saved) {
        let Some(handle) = open(entry.pid) else { return };
        // A reused PID belongs to a different process. Leave it alone.
        if entry.created != 0 && created_at(handle) != entry.created {
            unsafe { let _ = CloseHandle(handle); }
            return;
        }
        // SAFETY: handle valid and, when creation time was recorded, the same process.
        unsafe {
            if entry.suspended {
                let _ = NtResumeProcess(handle);
            }
            let throttle = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: 0,
                StateMask: 0,
            };
            let _ = SetProcessInformation(
                handle,
                ProcessPowerThrottling,
                (&raw const throttle).cast(),
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            );
            if entry.priority != 0 {
                let _ = SetPriorityClass(handle, PROCESS_CREATION_FLAGS(entry.priority));
            }
            let _ = CloseHandle(handle);
        }
    }

    pub fn restore() -> usize {
        let mut saved = SAVED.lock().unwrap_or_else(|e| e.into_inner());
        let n = saved.len();
        for entry in saved.iter() {
            restore_one(entry);
        }
        saved.clear();
        n
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn status(_exe: Option<&std::path::Path>, adapter: Option<String>, vram: Option<u64>) -> BoosterStatus {
        BoosterStatus {
            supported: false,
            processes: Vec::new(),
            dedicated_total_mb: 0.0,
            shared_total_mb: 0.0,
            trimmed_count: 0,
            suspended_count: 0,
            gpu_preference: None,
            adapter,
            dedicated_vram_mb: vram.map(|b| b >> 20),
            note: Some("Windows only".into()),
        }
    }
    pub fn focus(_request: FocusRequest) -> Result<usize, String> {
        Err("The VRAM Booster is available on Windows only.".into())
    }
    pub fn restore() -> usize {
        0
    }
    pub fn set_gpu_preference(_exe: &std::path::Path, _high: bool) -> Result<(), String> {
        Err("Windows only".into())
    }
}

fn exe_path(state: &crate::Launcher) -> Option<std::path::PathBuf> {
    crate::config::Config::load(&state.base).ok().map(|c| c.paths.vicecry_exe)
}

#[tauri::command]
pub fn vram_booster_status(state: tauri::State<'_, crate::Launcher>) -> BoosterStatus {
    let hw = crate::hardware::detect();
    imp::status(exe_path(&state).as_deref(), hw.gpu.clone(), hw.vram_bytes.map(|b| b as u64))
}

#[tauri::command]
pub fn vram_booster_focus(request: FocusRequest) -> Result<usize, String> {
    imp::focus(request)
}

#[tauri::command]
pub fn vram_booster_restore() -> usize {
    imp::restore()
}

#[tauri::command]
pub fn vram_booster_gpu_preference(
    state: tauri::State<'_, crate::Launcher>,
    high_performance: bool,
) -> Result<(), String> {
    let exe = exe_path(&state).ok_or("No vicecry.exe path")?;
    imp::set_gpu_preference(&exe, high_performance)
}

/// Called when the game exits and when the launcher closes.
pub fn restore_all() {
    imp::restore();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critical_processes_are_protected() {
        for name in ["dwm.exe", "DWM.EXE", "explorer.exe", "vicecry.exe", "vicecry-launcher.exe", "msedgewebview2.exe"] {
            assert!(is_protected_name(name), "{name}");
        }
        assert!(!is_protected_name("chrome.exe"));
        assert!(!is_protected_name("Discord.exe"));
    }
}
