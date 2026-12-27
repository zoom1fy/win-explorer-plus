//! Detached helper that waits for the update installer and relaunches the app.
//!
//! The running application and CLI are replaced by the installer, so they
//! cannot wait around or keep the old executable file open. [`spawn_finish_helper`]
//! copies the current executable to the updates directory under a unique name
//! and starts it with [`FINISH_UPDATE_FLAG`]. The helper waits for the installer
//! process to exit, selects the installed desktop executable, and launches it.
//! Both `wxp` and `wxp-desktop` check their command line with
//! [`finish_update_helper`] before any other startup work.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

/// First argument that selects the detached post-install helper mode.
pub const FINISH_UPDATE_FLAG: &str = "--wxp-update-finish";

/// Maximum time to wait for the installer process (ten minutes).
const INSTALLER_WAIT_TIMEOUT_MS: u32 = 10 * 60 * 1000;
/// Brief settle delay after setup exits before the new executable is started.
const POST_INSTALL_SETTLE: Duration = Duration::from_millis(400);
/// `CREATE_NO_WINDOW` prevents a console flash when `wxp.exe` is the helper.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Copies the current executable to the updates directory and starts the
/// detached post-install helper for `installer_pid`.
pub(crate) fn spawn_finish_helper(
    installer_pid: u32,
    original_exe: &Path,
    updates_dir: &Path,
) -> Result<PathBuf> {
    std::fs::create_dir_all(updates_dir)
        .with_context(|| format!("create updates directory {}", updates_dir.display()))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let helper_path = updates_dir.join(format!(
        "wxp-update-helper-{}-{stamp}.exe",
        std::process::id()
    ));
    std::fs::copy(original_exe, &helper_path).with_context(|| {
        format!(
            "copy update helper {} to {}",
            original_exe.display(),
            helper_path.display()
        )
    })?;

    let mut command = Command::new(&helper_path);
    command
        .arg(FINISH_UPDATE_FLAG)
        .arg(installer_pid.to_string())
        .arg(original_exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
        .spawn()
        .with_context(|| format!("launch detached update helper {}", helper_path.display()))?;
    Ok(helper_path)
}

/// Returns `Some` when this process was started with the post-install helper
/// flag; otherwise returns `None` so normal startup continues unchanged.
///
/// The helper waits for the installer process, then relaunches the installed
/// desktop app. Errors are returned to the caller so the binary can report them.
pub fn finish_update_helper<I>(args: I) -> Option<Result<()>>
where
    I: IntoIterator<Item = OsString>,
{
    let request = parse_finish_request(args)?;
    Some(
        request.and_then(|(installer_pid, original_exe)| {
            wait_and_relaunch(installer_pid, &original_exe)
        }),
    )
}

fn parse_finish_request<I>(args: I) -> Option<Result<(u32, PathBuf)>>
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter();
    let first = args.next()?;
    if first != OsStr::new(FINISH_UPDATE_FLAG) {
        return None;
    }
    let Some(pid_arg) = args.next() else {
        return Some(Err(anyhow!(
            "update helper is missing the installer process id"
        )));
    };
    let Some(pid) = pid_arg.to_str().and_then(|text| text.parse::<u32>().ok()) else {
        return Some(Err(anyhow!(
            "update helper has an invalid installer process id {pid_arg:?}"
        )));
    };
    let Some(original_exe) = args.next().map(PathBuf::from) else {
        return Some(Err(anyhow!(
            "update helper is missing the original executable path"
        )));
    };
    if args.next().is_some() {
        return Some(Err(anyhow!(
            "update helper received unexpected extra arguments"
        )));
    }
    Some(Ok((pid, original_exe)))
}

fn wait_and_relaunch(installer_pid: u32, original_exe: &Path) -> Result<()> {
    wait_for_installer(installer_pid);
    std::thread::sleep(POST_INSTALL_SETTLE);

    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
    let target = choose_relaunch_target(
        original_exe,
        local_app_data.as_deref(),
        program_files.as_deref(),
        program_files_x86.as_deref(),
    );
    Command::new(&target)
        .spawn()
        .with_context(|| format!("relaunch WinExplorer+ at {}", target.display()))?;
    schedule_helper_cleanup();
    Ok(())
}

/// Removes the temporary helper copy shortly after this helper exits.
fn schedule_helper_cleanup() {
    let Ok(helper_exe) = std::env::current_exe() else {
        return;
    };
    let mut command = Command::new("cmd.exe");
    command
        .args([
            "/C",
            "ping -n 2 127.0.0.1 >nul & del /f /q \"%WXP_UPDATE_HELPER_SELF%\"",
        ])
        .env("WXP_UPDATE_HELPER_SELF", &helper_exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = command.spawn();
}

fn wait_for_installer(installer_pid: u32) {
    if installer_pid == 0 {
        return;
    }
    // SAFETY: OpenProcess only requests synchronize access to the installer
    // process id we just spawned; failure (already exited) is handled below.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, installer_pid) };
    if let Ok(handle) = handle {
        // SAFETY: `handle` is a valid synchronization handle owned by this
        // function; the bounded timeout prevents hanging forever.
        let _ = unsafe { WaitForSingleObject(handle, INSTALLER_WAIT_TIMEOUT_MS) };
        // SAFETY: closes the owned process handle exactly once.
        let _ = unsafe { CloseHandle(handle) };
    }
}

fn choose_relaunch_target(
    original_exe: &Path,
    local_app_data: Option<&Path>,
    program_files: Option<&Path>,
    program_files_x86: Option<&Path>,
) -> PathBuf {
    let original_dir = original_exe.parent().unwrap_or_else(|| Path::new("."));
    let directory_is_install = original_dir.join("unins000.exe").is_file();
    if directory_is_install {
        if original_exe
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("wxp-desktop.exe"))
        {
            return original_exe.to_path_buf();
        }
        let sibling = original_dir.join("wxp-desktop.exe");
        if sibling.is_file() {
            return sibling;
        }
        return original_exe.to_path_buf();
    }

    let installed_candidates = [
        local_app_data.map(|root| {
            root.join("Programs")
                .join("WinExplorer+")
                .join("wxp-desktop.exe")
        }),
        program_files.map(|root| root.join("WinExplorer+").join("wxp-desktop.exe")),
        program_files_x86.map(|root| root.join("WinExplorer+").join("wxp-desktop.exe")),
    ];
    for candidate in installed_candidates.into_iter().flatten() {
        if candidate.is_file() {
            return candidate;
        }
    }

    let sibling = original_dir.join("wxp-desktop.exe");
    if sibling.is_file() {
        return sibling;
    }
    original_exe.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(path, b"stub").expect("write stub");
    }

    fn os_args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_only_the_helper_invocation() {
        assert!(parse_finish_request(os_args(&["--safe-mode"])).is_none());
        assert!(parse_finish_request(Vec::<OsString>::new()).is_none());

        let (pid, exe) = parse_finish_request(os_args(&[
            FINISH_UPDATE_FLAG,
            "1234",
            r"C:\Apps\WinExplorer+\wxp-desktop.exe",
        ]))
        .expect("helper mode")
        .expect("valid request");
        assert_eq!(pid, 1234);
        assert_eq!(exe, PathBuf::from(r"C:\Apps\WinExplorer+\wxp-desktop.exe"));

        assert!(
            parse_finish_request(os_args(&[FINISH_UPDATE_FLAG]))
                .expect("helper mode")
                .is_err()
        );
        assert!(
            parse_finish_request(os_args(&[FINISH_UPDATE_FLAG, "nope", "x"]))
                .expect("helper mode")
                .is_err()
        );
        assert!(
            parse_finish_request(os_args(&[FINISH_UPDATE_FLAG, "1", "x", "extra"]))
                .expect("helper mode")
                .is_err()
        );
    }

    #[test]
    fn chooses_the_installed_desktop_executable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let helper = dir.path().join("update-helper.exe");

        let installed_dir = dir.path().join("installed");
        touch(&installed_dir.join("unins000.exe"));
        touch(&installed_dir.join("wxp.exe"));
        touch(&installed_dir.join("wxp-desktop.exe"));
        assert_eq!(
            choose_relaunch_target(&installed_dir.join("wxp-desktop.exe"), None, None, None),
            installed_dir.join("wxp-desktop.exe")
        );
        assert_eq!(
            choose_relaunch_target(&installed_dir.join("wxp.exe"), None, None, None),
            installed_dir.join("wxp-desktop.exe")
        );

        let local = dir.path().join("local");
        touch(&local.join("Programs/WinExplorer+/wxp-desktop.exe"));
        let portable = dir.path().join("portable/wxp.exe");
        touch(&portable);
        assert_eq!(
            choose_relaunch_target(
                &portable,
                Some(&local),
                Some(&dir.path().join("no-pf")),
                None
            ),
            local.join("Programs/WinExplorer+/wxp-desktop.exe")
        );

        let program_files = dir.path().join("pf");
        touch(&program_files.join("WinExplorer+/wxp-desktop.exe"));
        assert_eq!(
            choose_relaunch_target(
                &helper,
                Some(&dir.path().join("no-local")),
                Some(&program_files),
                None
            ),
            program_files.join("WinExplorer+/wxp-desktop.exe")
        );

        let fallback_dir = dir.path().join("fallback");
        let fallback_desktop = fallback_dir.join("wxp-desktop.exe");
        touch(&fallback_desktop);
        assert_eq!(
            choose_relaunch_target(&fallback_dir.join("wxp.exe"), None, None, None),
            fallback_desktop
        );
        assert_eq!(choose_relaunch_target(&helper, None, None, None), helper);
    }
}
