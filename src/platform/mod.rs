use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::error::ShellError;

pub mod console;
pub mod curl;
pub mod filesystem;
pub mod interrupt;
pub mod menu;
pub mod nano;
pub mod npm;
pub mod open;
pub(crate) mod package_identity;
pub(crate) mod package_process;
pub mod ssh;
pub mod system;
pub mod vscode;

// Resolve before spawning: Rust may otherwise implicitly run batch files via
// cmd.exe on Windows. Batch compatibility is intentionally not enabled.
pub fn resolve_executable(name: &str, cwd: &Path) -> Result<PathBuf, ShellError> {
    let path = Path::new(name);
    let extension = path.extension().and_then(|extension| extension.to_str());
    if extension
        .is_some_and(|ext| ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd"))
    {
        return Err(ShellError::new(
            ".bat/.cmd compatibility is not implemented; use a native executable",
            126,
        ));
    }
    #[cfg(windows)]
    if extension
        .is_some_and(|ext| !ext.eq_ignore_ascii_case("exe") && !ext.eq_ignore_ascii_case("com"))
    {
        return Err(ShellError::new(
            "only native .exe and .com executables are supported",
            126,
        ));
    }

    let explicit = path.is_absolute() || path.components().count() > 1;
    let directories: Vec<PathBuf> = if explicit {
        vec![cwd.to_path_buf()]
    } else {
        env::var_os("PATH")
            .map(|value| env::split_paths(&value).collect())
            .unwrap_or_default()
    };
    for directory in directories {
        let candidate = cwd.join(directory).join(path);
        #[cfg(windows)]
        if extension.is_none() {
            let extensions = env::var_os("PATHEXT").unwrap_or_else(|| OsString::from(".COM;.EXE"));
            for ext in extensions.to_string_lossy().split(';') {
                if ext.eq_ignore_ascii_case(".exe") || ext.eq_ignore_ascii_case(".com") {
                    let mut filename = candidate.as_os_str().to_os_string();
                    filename.push(ext);
                    let filename = PathBuf::from(filename);
                    if filename.is_file() {
                        return Ok(filename);
                    }
                }
            }
            continue;
        }
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    #[cfg(windows)]
    if !explicit && (name.eq_ignore_ascii_case("curl") || name.eq_ignore_ascii_case("curl.exe")) {
        return curl::default_client().ok_or_else(|| ShellError::new(
            "curl: curl.exe was not found; install curl for Windows and add its directory to PATH", 127,
        ));
    }
    #[cfg(windows)]
    if !explicit && (name.eq_ignore_ascii_case("ssh") || name.eq_ignore_ascii_case("ssh.exe")) {
        return ssh::default_client().ok_or_else(|| ShellError::new(
            "ssh: OpenSSH Client was not found; enable OpenSSH Client in Windows Settings > Optional features, or add a native ssh.exe to PATH", 127,
        ));
    }
    #[cfg(windows)]
    if !explicit && (name.eq_ignore_ascii_case("nano") || name.eq_ignore_ascii_case("nano.exe")) {
        return nano::default_editor(cwd).ok_or_else(|| ShellError::new(
            "nano: nano.exe was not found; install a Windows build of GNU nano and add its folder to PATH (Git for Windows' bundled Nano is also supported)", 127,
        ));
    }
    Err(ShellError::new(format!("command not found: {name}"), 127))
}

pub fn home_directory() -> Option<OsString> {
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
}

/// Interactive sessions refresh process `PATH` from the Windows Registry so
/// software installed before or during a session becomes runnable immediately.
/// Non-interactive execution and tests keep their inherited/explicit `PATH`.
pub fn refresh_interactive_path_from_registry() -> bool {
    #[cfg(windows)]
    {
        windows_path::refresh_from_registry()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(any(windows, test))]
fn expand_env_vars<F>(input: &str, lookup: F) -> OsString
where
    F: Fn(&str) -> Option<OsString>,
{
    let mut output = OsString::new();
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        output.push(&rest[..start]);
        let after_start = &rest[start + 1..];
        if let Some(end) = after_start.find('%') {
            let name = &after_start[..end];
            if !name.is_empty()
                && let Some(value) = lookup(name)
            {
                output.push(value);
                rest = &after_start[end + 1..];
                continue;
            }
            output.push("%");
            output.push(name);
            output.push("%");
            rest = &after_start[end + 1..];
        } else {
            output.push(&rest[start..]);
            rest = "";
        }
    }
    output.push(rest);
    output
}

#[cfg(any(windows, test))]
fn normalize_path_key(path: &Path) -> String {
    let text = path.to_string_lossy();
    let trimmed = if text.len() > 3 || !text.ends_with(['\\', '/']) {
        text.trim_end_matches(['\\', '/'])
    } else {
        text.as_ref()
    };
    if cfg!(windows) {
        trimmed.replace('/', "\\").to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(any(windows, test))]
fn merge_path_entries(
    current: Option<&std::ffi::OsStr>,
    additions: &[OsString],
) -> Option<OsString> {
    let mut entries: Vec<PathBuf> = current
        .map(|value| env::split_paths(value).collect())
        .unwrap_or_default();
    let mut seen: std::collections::BTreeSet<String> = entries
        .iter()
        .map(|entry| normalize_path_key(entry))
        .collect();
    let mut changed = false;
    for raw in additions {
        let text = raw.to_string_lossy();
        for segment in text.split(';') {
            let trimmed = segment.trim().trim_matches('"').trim();
            if trimmed.is_empty() {
                continue;
            }
            let candidate = PathBuf::from(trimmed);
            let key = normalize_path_key(&candidate);
            if seen.insert(key) {
                entries.push(candidate);
                changed = true;
            }
        }
    }
    if !changed {
        return None;
    }
    env::join_paths(entries).ok()
}

#[cfg(windows)]
mod windows_path {
    use std::{env, ffi::OsString, os::windows::ffi::OsStringExt, ptr};

    use windows_sys::{
        Win32::{
            Foundation::ERROR_SUCCESS,
            System::Registry::{
                HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ,
                RRF_RT_REG_SZ, RegGetValueW,
            },
        },
        core::w,
    };

    use super::{expand_env_vars, merge_path_entries};

    pub(super) fn refresh_from_registry() -> bool {
        let mut additions = Vec::new();
        for (root, subkey) in [
            (
                HKEY_LOCAL_MACHINE,
                w!("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment"),
            ),
            (HKEY_CURRENT_USER, w!("Environment")),
        ] {
            if let Some(value) = read_registry_string(root, subkey, w!("Path")) {
                let expanded =
                    expand_env_vars(&value.to_string_lossy(), lookup_process_or_registry_var);
                additions.push(expanded);
            }
        }
        let Some(updated) = merge_path_entries(env::var_os("PATH").as_deref(), &additions) else {
            return false;
        };
        // SAFETY: Called only on the interactive REPL thread before editor startup
        // and before/after foreground commands when no worker threads read PATH.
        unsafe {
            env::set_var("PATH", updated);
        }
        true
    }

    fn lookup_process_or_registry_var(name: &str) -> Option<OsString> {
        if let Some(value) = env::var_os(name).filter(|v| !v.is_empty()) {
            return Some(value);
        }
        let wide_name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        for (root, subkey) in [
            (HKEY_CURRENT_USER, w!("Environment")),
            (
                HKEY_LOCAL_MACHINE,
                w!("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment"),
            ),
        ] {
            if let Some(value) = read_registry_string(root, subkey, wide_name.as_ptr()) {
                return Some(expand_env_vars(&value.to_string_lossy(), |inner| {
                    env::var_os(inner)
                }));
            }
        }
        None
    }

    fn read_registry_string(
        root: HKEY,
        subkey: *const u16,
        value_name: *const u16,
    ) -> Option<OsString> {
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
        let mut bytes = 0u32;
        // SAFETY: NUL-terminated subkey/value names and valid size out pointer.
        let status = unsafe {
            RegGetValueW(
                root,
                subkey,
                value_name,
                flags,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut bytes,
            )
        };
        if status != ERROR_SUCCESS || bytes == 0 || bytes > 128 * 1024 {
            return None;
        }
        let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
        // SAFETY: buffer owns `bytes` capacity for the UTF-16 registry string.
        let status = unsafe {
            RegGetValueW(
                root,
                subkey,
                value_name,
                flags,
                ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        Some(OsString::from_wide(&buffer[..len]))
    }
}

/// Windows canonical paths can have a verbatim prefix. Hide it only for
/// presentation; all filesystem and process operations retain the original path.
pub fn display_path(path: &Path) -> String {
    let text = path.display().to_string();
    #[cfg(windows)]
    {
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        if let Some(rest) = text.strip_prefix(r"\\?\")
            && rest.as_bytes().get(1) == Some(&b':')
        {
            return rest.to_owned();
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_windows_environment_placeholders_and_keeps_unknown_literal() {
        let expanded = expand_env_vars(
            r"%USERPROFILE%\.cargo\bin;%MISSING%\bin;C:\plain",
            |name| match name {
                "USERPROFILE" => Some(OsString::from(r"C:\Users\Test ឯក")),
                _ => None,
            },
        );
        assert_eq!(
            expanded,
            OsString::from(r"C:\Users\Test ឯក\.cargo\bin;%MISSING%\bin;C:\plain")
        );
        assert_eq!(
            expand_env_vars("%%;%TRAILING", |_| Some(OsString::from("x"))),
            OsString::from("%%;%TRAILING")
        );
    }

    #[test]
    fn merges_registry_path_additions_without_duplicating_or_reordering_existing_entries() {
        let current = OsString::from(r"C:\Existing\Bin\;D:\Tools");
        let additions = vec![
            OsString::from(r#"c:\existing\bin;"C:\Program Files\New Tool\bin\";;D:\tools\"#),
            OsString::from(r"C:\Users\Test\AppData\Local\Microsoft\WinGet\Links"),
        ];
        let merged = merge_path_entries(Some(&current), &additions).unwrap();
        let entries: Vec<PathBuf> = env::split_paths(&merged).collect();
        assert_eq!(
            entries,
            vec![
                PathBuf::from(r"C:\Existing\Bin\"),
                PathBuf::from(r"D:\Tools"),
                PathBuf::from(r"C:\Program Files\New Tool\bin\"),
                PathBuf::from(r"C:\Users\Test\AppData\Local\Microsoft\WinGet\Links"),
            ]
        );
        assert!(merge_path_entries(Some(&merged), &additions).is_none());
        if cfg!(windows) {
            assert!(
                merge_path_entries(Some(&merged), &[OsString::from("C:/Existing/Bin")]).is_none()
            );
        }
    }
}
