use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use zip::ZipArchive;

use crate::paths::AppPaths;

const EXIFTOOL_VER_URL: &str = "https://exiftool.org/ver.txt";
const FFMPEG_PRIMARY_URL: &str =
    "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";
const FFMPEG_MIRROR_URL: &str =
    "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip";

const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
const PROGRESS_THROTTLE_BYTES: u64 = 256 * 1024;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// External helper tool managed by GeoRustSetter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolKind {
    ExifTool,
    Ffmpeg,
}

impl ToolKind {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::ExifTool => "ExifTool",
            Self::Ffmpeg => "FFmpeg",
        }
    }

    pub const fn folder_name(self) -> &'static str {
        match self {
            Self::ExifTool => "exiftool",
            Self::Ffmpeg => "ffmpeg",
        }
    }
}

/// Discovery status of a single external tool.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolStatus {
    pub installed: bool,
    pub path: Option<PathBuf>,
    pub ffprobe_path: Option<PathBuf>,
    pub version: Option<String>,
    pub source: String,
}

/// Combined status of ExifTool and FFmpeg/ffprobe.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DepsStatus {
    pub exiftool: ToolStatus,
    pub ffmpeg: ToolStatus,
}

impl DepsStatus {
    pub const fn all_installed(&self) -> bool {
        self.exiftool.installed && self.ffmpeg.installed
    }

    #[allow(dead_code)]
    pub const fn missing_count(&self) -> usize {
        (!self.exiftool.installed as usize) + (!self.ffmpeg.installed as usize)
    }
}

/// Streaming progress payload emitted during tool installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProgress {
    pub tool: ToolKind,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub phase: String,
}

/// Detect installed ExifTool and FFmpeg/ffprobe across managed, bundled, WinGet, PATH, and system folders.
pub fn check_dependencies(
    paths: &AppPaths,
    custom_exiftool: Option<&Path>,
    custom_ffmpeg: Option<&Path>,
) -> DepsStatus {
    let exiftool = find_exiftool(paths, custom_exiftool);
    let ffmpeg = find_ffmpeg(paths, custom_ffmpeg);
    DepsStatus { exiftool, ffmpeg }
}

fn candidate_dirs(paths: &AppPaths, tool: ToolKind) -> Vec<(PathBuf, &'static str)> {
    let mut dirs = Vec::new();
    let folder = tool.folder_name();

    if let Some(tools_dir) = paths.tools_dir() {
        dirs.push((tools_dir.join(folder), "managed"));
        dirs.push((tools_dir.join(folder).join("bin"), "managed"));
    }

    let exe_tools = paths.exe_tools_dir();
    dirs.push((exe_tools.join(folder), "bundled"));
    dirs.push((exe_tools.join(folder).join("bin"), "bundled"));

    if let Some(local) = dirs::data_local_dir() {
        match tool {
            ToolKind::ExifTool => {
                dirs.push((local.join("Programs").join("ExifTool"), "local_programs"));
            }
            ToolKind::Ffmpeg => {
                dirs.push((local.join("Programs").join("ffmpeg").join("bin"), "local_programs"));
                dirs.push((local.join("ffmpeg").join("bin"), "local_programs"));
            }
        }
        dirs.push((
            local.join("Microsoft").join("WinGet").join("Links"),
            "winget",
        ));
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for p in std::env::split_paths(&path_var) {
            if !p.as_os_str().is_empty() {
                dirs.push((p, "path"));
            }
        }
    }

    #[cfg(windows)]
    {
        for pf in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Ok(root) = std::env::var(pf) {
                let root = PathBuf::from(root);
                match tool {
                    ToolKind::ExifTool => {
                        dirs.push((root.join("ExifTool"), "program_files"));
                    }
                    ToolKind::Ffmpeg => {
                        dirs.push((root.join("ffmpeg").join("bin"), "program_files"));
                        dirs.push((root.join("FFmpeg").join("bin"), "program_files"));
                    }
                }
            }
        }
    }

    #[cfg(not(windows))]
    {
        dirs.push((PathBuf::from("/usr/local/bin"), "system"));
        dirs.push((PathBuf::from("/usr/bin"), "system"));
        dirs.push((PathBuf::from("/opt/homebrew/bin"), "system"));
    }

    dirs
}

fn find_exiftool(paths: &AppPaths, custom: Option<&Path>) -> ToolStatus {
    if let Some(p) = custom {
        if p.is_file() {
            let version = probe_exiftool_version(p);
            return ToolStatus {
                installed: true,
                path: Some(p.to_path_buf()),
                ffprobe_path: None,
                version,
                source: "custom".to_owned(),
            };
        }
    }

    let names: &[&str] = if cfg!(windows) {
        &["exiftool.exe", "ExifTool.exe", "exiftool(-k).exe"]
    } else {
        &["exiftool"]
    };

    for (dir, source) in candidate_dirs(paths, ToolKind::ExifTool) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                let version = if *name == "exiftool(-k).exe" {
                    None
                } else {
                    probe_exiftool_version(&candidate)
                };
                return ToolStatus {
                    installed: true,
                    path: Some(candidate),
                    ffprobe_path: None,
                    version,
                    source: source.to_owned(),
                };
            }
        }
    }

    ToolStatus::default()
}

fn find_ffmpeg(paths: &AppPaths, custom: Option<&Path>) -> ToolStatus {
    let ffprobe_name = if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    };
    let ffmpeg_name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };

    if let Some(p) = custom {
        if p.is_file() {
            let sibling_probe = p.parent().map(|d| d.join(ffprobe_name)).filter(|f| f.is_file());
            let ffprobe_path = sibling_probe.or_else(|| find_ffprobe_in_candidates(paths, ffprobe_name));
            let version = probe_ffmpeg_version(p);
            return ToolStatus {
                installed: true,
                path: Some(p.to_path_buf()),
                ffprobe_path,
                version,
                source: "custom".to_owned(),
            };
        }
    }

    for (dir, source) in candidate_dirs(paths, ToolKind::Ffmpeg) {
        let candidate = dir.join(ffmpeg_name);
        if candidate.is_file() {
            let sibling = dir.join(ffprobe_name);
            let ffprobe_path = if sibling.is_file() {
                Some(sibling)
            } else {
                find_ffprobe_in_candidates(paths, ffprobe_name)
            };
            let version = probe_ffmpeg_version(&candidate);
            return ToolStatus {
                installed: true,
                path: Some(candidate),
                ffprobe_path,
                version,
                source: source.to_owned(),
            };
        }
    }

    ToolStatus::default()
}

fn find_ffprobe_in_candidates(paths: &AppPaths, ffprobe_name: &str) -> Option<PathBuf> {
    candidate_dirs(paths, ToolKind::Ffmpeg)
        .into_iter()
        .map(|(d, _)| d.join(ffprobe_name))
        .find(|p| p.is_file())
}

fn hidden_command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn probe_exiftool_version(exe: &Path) -> Option<String> {
    let out = hidden_command(exe).arg("-ver").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let ver = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!ver.is_empty()).then_some(ver)
}

fn probe_ffmpeg_version(exe: &Path) -> Option<String> {
    let out = hidden_command(exe).arg("-version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next()?.trim();
    if let Some(rest) = first.strip_prefix("ffmpeg version ") {
        let token = rest.split_whitespace().next().unwrap_or(rest);
        return (!token.is_empty()).then_some(token.to_owned());
    }
    (!first.is_empty()).then_some(first.to_owned())
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Download, extract, and atomically install `tool` into `<tools_dir>/<tool>/`.
///
/// Falls back to `winget` on Windows if direct archive download fails and installation was not
/// cancelled.
pub fn install_tool_blocking(
    tool: ToolKind,
    tools_dir: &Path,
    cancel: &AtomicBool,
    on_progress: impl Fn(DownloadProgress),
) -> Result<ToolStatus, String> {
    fs::create_dir_all(tools_dir)
        .map_err(|e| format!("failed to create tools dir {}: {e}", tools_dir.display()))?;

    let direct_result = match tool {
        ToolKind::ExifTool => install_exiftool_direct(tools_dir, cancel, &on_progress),
        ToolKind::Ffmpeg => install_ffmpeg_direct(tools_dir, cancel, &on_progress),
    };

    match direct_result {
        Ok(status) => Ok(status),
        Err(direct_err) => {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".to_owned());
            }
            #[cfg(windows)]
            {
                if is_portable_tools_dir(tools_dir) {
                    return Err(format!(
                        "Direct download failed ({direct_err}). Portable mode skips system-wide winget fallback to avoid writing to %LOCALAPPDATA%."
                    ));
                }
                on_progress(DownloadProgress {
                    tool,
                    downloaded_bytes: 0,
                    total_bytes: None,
                    phase: "winget_fallback".to_owned(),
                });
                let pkg_id = match tool {
                    ToolKind::ExifTool => "OliverBetz.ExifTool",
                    ToolKind::Ffmpeg => "Gyan.FFmpeg.Essentials",
                };
                match run_winget_install(pkg_id) {
                    Ok(()) => {
                        let dummy_paths = AppPaths {
                            mode: crate::paths::StorageMode::Installed,
                            exe_dir: tools_dir.to_path_buf(),
                            data_dir: tools_dir.parent().map(Path::to_path_buf),
                        };
                        let status = match tool {
                            ToolKind::ExifTool => find_exiftool(&dummy_paths, None),
                            ToolKind::Ffmpeg => find_ffmpeg(&dummy_paths, None),
                        };
                        if status.installed {
                            on_progress(DownloadProgress {
                                tool,
                                downloaded_bytes: 0,
                                total_bytes: None,
                                phase: "done".to_owned(),
                            });
                            return Ok(status);
                        }
                        Err(format!(
                            "Direct download failed ({direct_err}); winget succeeded but binary not found"
                        ))
                    }
                    Err(winget_err) => Err(format!(
                        "Direct download failed ({direct_err}); winget fallback failed ({winget_err})"
                    )),
                }
            }
            #[cfg(not(windows))]
            {
                Err(direct_err)
            }
        }
    }
}

fn is_portable_tools_dir(tools_dir: &Path) -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .is_some_and(|exe_dir| tools_dir.starts_with(&exe_dir))
}

fn is_valid_exiftool_version(ver: &str) -> bool {
    if ver.is_empty() || ver.starts_with('.') || ver.ends_with('.') || ver.contains("..") {
        return false;
    }
    ver.split('.')
        .all(|seg| !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit()))
}

fn build_http_client() -> Result<Client, String> {
    Client::builder()
        .user_agent("GeoRustSetter/0.2 (Windows Desktop)")
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| format!("failed to build HTTP client: {e}"))
}

fn install_exiftool_direct(
    tools_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &impl Fn(DownloadProgress),
) -> Result<ToolStatus, String> {
    let client = build_http_client()?;

    on_progress(DownloadProgress {
        tool: ToolKind::ExifTool,
        downloaded_bytes: 0,
        total_bytes: None,
        phase: "resolving_version".to_owned(),
    });

    let ver_resp = client
        .get(EXIFTOOL_VER_URL)
        .send()
        .map_err(|e| format!("ExifTool version request failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("ExifTool version HTTP error: {e}"))?;
    let ver = ver_resp
        .text()
        .map_err(|e| format!("ExifTool version read failed: {e}"))?
        .trim()
        .to_owned();

    if !is_valid_exiftool_version(&ver) {
        return Err(format!("unexpected ExifTool version string: {ver:?}"));
    }

    let zip_url = format!(
        "https://sourceforge.net/projects/exiftool/files/exiftool-{ver}_64.zip/download"
    );

    let tmp_root = tools_dir.join(format!(".tmp_exiftool_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_root);
    fs::create_dir_all(&tmp_root).map_err(|e| format!("create staging dir failed: {e}"))?;
    let _guard = TempDirGuard(tmp_root.clone());

    let zip_path = tmp_root.join("exiftool.zip");
    download_to_file(
        &client,
        &zip_url,
        &zip_path,
        ToolKind::ExifTool,
        cancel,
        on_progress,
    )?;

    on_progress(DownloadProgress {
        tool: ToolKind::ExifTool,
        downloaded_bytes: 0,
        total_bytes: None,
        phase: "extracting".to_owned(),
    });

    let extract_dir = tmp_root.join("extracted");
    extract_zip_safely(&zip_path, &extract_dir, cancel)?;

    let exe_src = find_file_recursive(&extract_dir, &["exiftool(-k).exe", "exiftool.exe"])
        .ok_or_else(|| "ExifTool archive missing exiftool(-k).exe / exiftool.exe".to_owned())?;
    let root_dir = exe_src
        .parent()
        .ok_or_else(|| "ExifTool executable has no parent directory".to_owned())?
        .to_path_buf();

    let staging_final = tmp_root.join("ready");
    fs::rename(&root_dir, &staging_final)
        .map_err(|e| format!("failed to prepare ExifTool staging dir: {e}"))?;

    let k_exe = staging_final.join("exiftool(-k).exe");
    let clean_exe = staging_final.join("exiftool.exe");
    if k_exe.exists() {
        if clean_exe.exists() {
            let _ = fs::remove_file(&clean_exe);
        }
        fs::rename(&k_exe, &clean_exe)
            .map_err(|e| format!("failed to rename exiftool(-k).exe -> exiftool.exe: {e}"))?;
    }

    if !clean_exe.is_file() {
        return Err("prepared ExifTool directory missing exiftool.exe".to_owned());
    }

    let target_dir = tools_dir.join(ToolKind::ExifTool.folder_name());
    atomic_swap_dir(&staging_final, &target_dir)?;

    let final_exe = target_dir.join("exiftool.exe");
    let version = probe_exiftool_version(&final_exe).or(Some(ver));
    on_progress(DownloadProgress {
        tool: ToolKind::ExifTool,
        downloaded_bytes: 0,
        total_bytes: None,
        phase: "done".to_owned(),
    });

    Ok(ToolStatus {
        installed: true,
        path: Some(final_exe),
        ffprobe_path: None,
        version,
        source: "managed".to_owned(),
    })
}

fn install_ffmpeg_direct(
    tools_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &impl Fn(DownloadProgress),
) -> Result<ToolStatus, String> {
    let client = build_http_client()?;

    let tmp_root = tools_dir.join(format!(".tmp_ffmpeg_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_root);
    fs::create_dir_all(&tmp_root).map_err(|e| format!("create staging dir failed: {e}"))?;
    let _guard = TempDirGuard(tmp_root.clone());

    let zip_path = tmp_root.join("ffmpeg.zip");
    let mut last_err = String::new();
    let mut downloaded = false;

    for url in [FFMPEG_PRIMARY_URL, FFMPEG_MIRROR_URL] {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".to_owned());
        }
        match download_to_file(
            &client,
            url,
            &zip_path,
            ToolKind::Ffmpeg,
            cancel,
            on_progress,
        ) {
            Ok(()) => {
                downloaded = true;
                break;
            }
            Err(err) => {
                last_err = err;
                let _ = fs::remove_file(&zip_path);
            }
        }
    }

    if !downloaded {
        return Err(format!("all FFmpeg mirrors failed: {last_err}"));
    }

    on_progress(DownloadProgress {
        tool: ToolKind::Ffmpeg,
        downloaded_bytes: 0,
        total_bytes: None,
        phase: "extracting".to_owned(),
    });

    let staging_final = tmp_root.join("ready");
    fs::create_dir_all(&staging_final).map_err(|e| format!("create FFmpeg ready dir failed: {e}"))?;
    extract_ffmpeg_bins(&zip_path, &staging_final, cancel)?;

    let ffmpeg_exe = staging_final.join("ffmpeg.exe");
    let ffprobe_exe = staging_final.join("ffprobe.exe");
    if !ffmpeg_exe.is_file() || !ffprobe_exe.is_file() {
        return Err("FFmpeg archive missing bin/ffmpeg.exe or bin/ffprobe.exe".to_owned());
    }

    let target_dir = tools_dir.join(ToolKind::Ffmpeg.folder_name());
    atomic_swap_dir(&staging_final, &target_dir)?;

    let final_ffmpeg = target_dir.join("ffmpeg.exe");
    let final_ffprobe = target_dir.join("ffprobe.exe");
    let version = probe_ffmpeg_version(&final_ffmpeg);
    on_progress(DownloadProgress {
        tool: ToolKind::Ffmpeg,
        downloaded_bytes: 0,
        total_bytes: None,
        phase: "done".to_owned(),
    });

    Ok(ToolStatus {
        installed: true,
        path: Some(final_ffmpeg),
        ffprobe_path: final_ffprobe.is_file().then_some(final_ffprobe),
        version,
        source: "managed".to_owned(),
    })
}

fn download_to_file(
    client: &Client,
    url: &str,
    dest: &Path,
    tool: ToolKind,
    cancel: &AtomicBool,
    on_progress: &impl Fn(DownloadProgress),
) -> Result<(), String> {
    let mut resp = client
        .get(url)
        .send()
        .map_err(|e| format!("request to {url} failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("HTTP error from {url}: {e}"))?;

    let total_bytes = resp.content_length();
    let mut file = File::create(dest).map_err(|e| format!("create download file failed: {e}"))?;
    let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];
    let mut downloaded = 0u64;
    let mut last_reported = 0u64;
    let mut last_tick = Instant::now();

    on_progress(DownloadProgress {
        tool,
        downloaded_bytes: 0,
        total_bytes,
        phase: "downloading".to_owned(),
    });

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".to_owned());
        }
        let n = resp
            .read(&mut buf)
            .map_err(|e| format!("download read error: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("download write error: {e}"))?;
        downloaded = downloaded.saturating_add(n as u64);

        if downloaded.saturating_sub(last_reported) >= PROGRESS_THROTTLE_BYTES
            || last_tick.elapsed() >= Duration::from_millis(120)
        {
            last_reported = downloaded;
            last_tick = Instant::now();
            on_progress(DownloadProgress {
                tool,
                downloaded_bytes: downloaded,
                total_bytes,
                phase: "downloading".to_owned(),
            });
        }
    }

    file.flush()
        .map_err(|e| format!("download flush error: {e}"))?;
    on_progress(DownloadProgress {
        tool,
        downloaded_bytes: downloaded,
        total_bytes,
        phase: "downloading".to_owned(),
    });
    Ok(())
}

fn extract_zip_safely(zip_path: &Path, dest: &Path, cancel: &AtomicBool) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("create extract dir failed: {e}"))?;
    let file = File::open(zip_path).map_err(|e| format!("open zip failed: {e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("invalid zip archive: {e}"))?;

    for i in 0..archive.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".to_owned());
        }
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("zip entry {i} error: {e}"))?;
        let Some(rel_path) = entry.enclosed_name() else {
            continue;
        };
        let out_path = dest.join(rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("create dir {} failed: {e}", out_path.display()))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("create parent {} failed: {e}", parent.display()))?;
            }
            let mut out = File::create(&out_path)
                .map_err(|e| format!("create {} failed: {e}", out_path.display()))?;
            io::copy(&mut entry, &mut out)
                .map_err(|e| format!("extract {} failed: {e}", out_path.display()))?;
        }
    }
    Ok(())
}

fn extract_ffmpeg_bins(zip_path: &Path, dest: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let file = File::open(zip_path).map_err(|e| format!("open ffmpeg zip failed: {e}"))?;
    let mut archive =
        ZipArchive::new(file).map_err(|e| format!("invalid ffmpeg zip archive: {e}"))?;

    for i in 0..archive.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".to_owned());
        }
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("zip entry {i} error: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let Some(enclosed) = entry.enclosed_name() else {
            continue;
        };
        let normalized = enclosed.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        let target_name = if normalized.ends_with("/bin/ffmpeg.exe") {
            Some("ffmpeg.exe")
        } else if normalized.ends_with("/bin/ffprobe.exe") {
            Some("ffprobe.exe")
        } else {
            None
        };

        if let Some(name) = target_name {
            let out_path = dest.join(name);
            let mut out = File::create(&out_path)
                .map_err(|e| format!("create {} failed: {e}", out_path.display()))?;
            io::copy(&mut entry, &mut out)
                .map_err(|e| format!("extract {} failed: {e}", out_path.display()))?;
        }
    }
    Ok(())
}

fn find_file_recursive(root: &Path, names: &[&str]) -> Option<PathBuf> {
    for target in names {
        let found = walkdir::WalkDir::new(root)
            .into_iter()
            .filter_map(|e| e.ok())
            .find(|e| {
                e.file_type().is_file()
                    && e.file_name()
                        .to_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(target))
            })
            .map(|e| e.into_path());
        if found.is_some() {
            return found;
        }
    }
    None
}

fn atomic_swap_dir(staging: &Path, target: &Path) -> Result<(), String> {
    let mut old_name = target.as_os_str().to_os_string();
    old_name.push(".old");
    let backup = PathBuf::from(old_name);

    if backup.exists() {
        let _ = fs::remove_dir_all(&backup);
    }

    let had_target = target.exists();
    if had_target {
        fs::rename(target, &backup)
            .map_err(|e| format!("failed to move existing {} aside: {e}", target.display()))?;
    }

    if let Err(err) = fs::rename(staging, target) {
        if had_target && backup.exists() {
            let _ = fs::rename(&backup, target);
        }
        return Err(format!("failed to swap {} into place: {err}", target.display()));
    }

    if backup.exists() {
        let _ = fs::remove_dir_all(&backup);
    }
    Ok(())
}

#[cfg(windows)]
fn run_winget_install(pkg_id: &str) -> Result<(), String> {
    let out = hidden_command(Path::new("winget"))
        .args([
            "install",
            "--id",
            pkg_id,
            "--exact",
            "--scope",
            "user",
            "--silent",
            "--accept-package-agreements",
            "--accept-source-agreements",
        ])
        .output()
        .map_err(|e| format!("failed to launch winget: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        Err(format!(
            "winget exited {}: {} {}",
            out.status,
            stdout.trim(),
            stderr.trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::is_valid_exiftool_version;

    #[test]
    fn exiftool_version_validation_rejects_traversal_and_junk() {
        assert!(is_valid_exiftool_version("13.72"));
        assert!(is_valid_exiftool_version("13.72.1"));
        assert!(is_valid_exiftool_version("12"));
        assert!(!is_valid_exiftool_version(""));
        assert!(!is_valid_exiftool_version("."));
        assert!(!is_valid_exiftool_version(".."));
        assert!(!is_valid_exiftool_version("13..72"));
        assert!(!is_valid_exiftool_version(".13.72"));
        assert!(!is_valid_exiftool_version("13.72."));
        assert!(!is_valid_exiftool_version("13/72"));
        assert!(!is_valid_exiftool_version("13.72-beta"));
    }
}
