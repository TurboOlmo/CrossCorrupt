//! Adds / removes a CrossCorrupt entry in the desktop's application launcher
//! (freedesktop.org `.desktop` file in ~/.local/share/applications). Linux and BSD only.

use std::fs;
use std::path::{Path, PathBuf};

const DESKTOP_FILE: &str = "io.github.turboolmo.crosscorrupt.desktop";
const ICON_FILE: &str = "crosscorrupt.png";
const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    NotInstalled,
    Installed,
    /// Installed, but pointing at a different copy of the program (e.g. it was moved).
    Outdated,
}

/// Whether this platform uses freedesktop.org launcher entries.
pub fn supported() -> bool {
    cfg!(all(unix, not(target_os = "macos")))
}

/// Where launcher entries and icons go: $XDG_DATA_HOME, or ~/.local/share.
fn data_dir() -> Result<PathBuf, String> {
    if let Some(d) = std::env::var_os("XDG_DATA_HOME").filter(|d| Path::new(d).is_absolute()) {
        return Ok(d.into());
    }
    let home = std::env::var_os("HOME").ok_or("Can't find your home folder ($HOME isn't set).")?;
    Ok(Path::new(&home).join(".local/share"))
}

fn current_exe() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Can't find this program's location: {e}"))?;
    Ok(fs::canonicalize(&exe).unwrap_or(exe))
}

pub fn status() -> Status {
    let (Ok(data), Ok(exe)) = (data_dir(), current_exe()) else { return Status::NotInstalled };
    status_in(&data, &exe)
}

fn status_in(data: &Path, exe: &Path) -> Status {
    let Ok(existing) = fs::read_to_string(data.join("applications").join(DESKTOP_FILE)) else {
        return Status::NotInstalled;
    };
    let icon = data.join("icons").join(ICON_FILE);
    if existing == desktop_entry(exe, &icon) && icon.exists() { Status::Installed } else { Status::Outdated }
}

/// Creates or refreshes the launcher entry. Returns the path of the `.desktop` file.
pub fn install() -> Result<PathBuf, String> {
    let exe = current_exe()?;
    // Inside a container (e.g. distrobox/toolbox) the host's launcher can only start programs
    // that live in a folder shared with the host, like the home folder.
    if Path::new("/run/.containerenv").exists() || Path::new("/.dockerenv").exists() {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if !home.is_some_and(|h| exe.starts_with(h)) {
            return Err(format!(
                "CrossCorrupt is running inside a container from {}, which your desktop can't see. \
                 Move it somewhere in your home folder and try again.",
                exe.display()
            ));
        }
    }
    let path = install_in(&data_dir()?, &exe).map_err(|e| format!("Couldn't add the launcher entry: {e}"))?;
    refresh_launcher_cache();
    Ok(path)
}

fn install_in(data: &Path, exe: &Path) -> std::io::Result<PathBuf> {
    let icon = data.join("icons").join(ICON_FILE);
    fs::create_dir_all(icon.parent().unwrap())?;
    fs::write(&icon, ICON_PNG)?;

    let apps = data.join("applications");
    fs::create_dir_all(&apps)?;
    let path = apps.join(DESKTOP_FILE);
    // Write to a temp file and rename, so the launcher never sees a half-written entry.
    let tmp = apps.join(format!(".{DESKTOP_FILE}.tmp"));
    fs::write(&tmp, desktop_entry(exe, &icon))?;
    fs::rename(&tmp, &path)?;
    Ok(path)
}

pub fn uninstall() -> Result<(), String> {
    uninstall_in(&data_dir()?).map_err(|e| format!("Couldn't remove the launcher entry: {e}"))?;
    refresh_launcher_cache();
    Ok(())
}

fn uninstall_in(data: &Path) -> std::io::Result<()> {
    for path in [data.join("applications").join(DESKTOP_FILE), data.join("icons").join(ICON_FILE)] {
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Most desktops notice new entries on their own; nudge the ones that cache them. Failures don't matter.
fn refresh_launcher_cache() {
    let Ok(data) = data_dir() else { return };
    let _ = std::process::Command::new("update-desktop-database")
        .arg(data.join("applications"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

fn desktop_entry(exe: &Path, icon: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=CrossCorrupt\n\
         GenericName=File Corruptor\n\
         Comment=Corrupt files and folders byte by byte\n\
         Exec={}\n\
         Icon={}\n\
         Terminal=false\n\
         Categories=Utility;\n\
         Keywords=corrupt;corruptor;glitch;rom;\n\
         StartupWMClass=crosscorrupt\n",
        exec_value(exe),
        escape_string(&icon.to_string_lossy()),
    )
}

/// Quotes a path for the Exec key, following the Desktop Entry spec: quote the argument,
/// backslash-escape `"` `` ` `` `$` `\` inside the quotes, double `%`, then apply the
/// general string escaping (which doubles backslashes again).
fn exec_value(exe: &Path) -> String {
    let mut quoted = String::from("\"");
    for c in exe.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    escape_string(&quoted)
}

/// General escaping for desktop entry string values.
fn escape_string(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t").replace('\r', "\\r")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_quoting() {
        assert_eq!(exec_value(Path::new("/opt/cc/crosscorrupt")), r#""/opt/cc/crosscorrupt""#);
        assert_eq!(exec_value(Path::new("/home/a b/100%/x")), r#""/home/a b/100%%/x""#);
        assert_eq!(exec_value(Path::new(r#"/a"$`\b"#)), r#""/a\\"\\$\\`\\\\b""#);
    }

    #[test]
    fn install_status_uninstall() {
        let data = std::env::temp_dir().join(format!("crosscorrupt-launcher-{}", std::process::id()));
        let _ = fs::remove_dir_all(&data);
        let exe = Path::new("/somewhere/crosscorrupt");

        assert_eq!(status_in(&data, exe), Status::NotInstalled);
        let path = install_in(&data, exe).unwrap();
        assert_eq!(status_in(&data, exe), Status::Installed);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("Exec=\"/somewhere/crosscorrupt\"\n"), "{text}");
        assert!(data.join("icons").join(ICON_FILE).exists());

        // The program moved: the entry is now stale.
        assert_eq!(status_in(&data, Path::new("/elsewhere/crosscorrupt")), Status::Outdated);

        uninstall_in(&data).unwrap();
        assert_eq!(status_in(&data, exe), Status::NotInstalled);
        uninstall_in(&data).unwrap(); // removing twice is fine
        fs::remove_dir_all(&data).unwrap();
    }
}
