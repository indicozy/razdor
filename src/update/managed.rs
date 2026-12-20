//! Installs that another launcher manages: an itch app, Steam, Flatpak, Snap, winget, or any packager
//! that drops a `razdor-managed` file next to the program. Such an install checks nothing: the
//! launcher updates it, and a second update would fight it.
//!
//! [`managed_by`] runs the checks of [`CHECKS`] in order; the first one that matches names the
//! launcher. The variable checks also need the program's path: a launcher or terminal running
//! inside Flatpak, Snap or Steam passes their variables to every child process, and a variable
//! alone would stop the updates of a plain install started from there.

use std::path::Path;

/// The environment as the checks read it (`std::env::var`, or a fake one in the tests).
type Env<'a> = dyn Fn(&str) -> Option<String> + 'a;

/// One check: the launcher's name and whether the program is that launcher's install.
struct Check {
    name: &'static str,
    matches: fn(&Path, &Env) -> bool,
}

/// The checks, first match wins.
const CHECKS: &[Check] = &[
    Check { name: "marker", matches: marker },
    Check { name: "itch", matches: itch },
    Check { name: "winget", matches: winget },
    Check { name: "steam", matches: steam },
    Check { name: "flatpak", matches: flatpak },
    Check { name: "snap", matches: snap },
];

/// Which launcher manages this install, if any (desktop only: the phones' stores are deferred).
pub fn managed_by() -> Option<&'static str> {
    if crate::platform::MOBILE {
        return None;
    }
    let program = super::program()?;
    managed_by_in(&program, &|key| std::env::var(key).ok())
}

/// [`managed_by`] for a given program path and environment.
pub fn managed_by_in(program: &Path, env: &Env) -> Option<&'static str> {
    CHECKS.iter().find(|check| (check.matches)(program, env)).map(|check| check.name)
}

/// A `razdor-managed` file in the program's folder.
fn marker(program: &Path, _env: &Env) -> bool {
    program.parent().is_some_and(|folder| folder.join("razdor-managed").is_file())
}

/// A `.itch` folder in the program's folder or its parent. The itch app puts its receipt folder at the
/// install folder's root, so two levels is the most that is checked: a folder deeper up (a home folder
/// holding a `.itch`, say) must not manage every game under it. UNCONFIRMED on a real itch install
/// (VERIFY), so this may need another folder name.
fn itch(program: &Path, _env: &Env) -> bool {
    program.ancestors().skip(1).take(2).any(|folder| folder.join(".itch").is_dir())
}

/// A winget install: the program under `Microsoft\WinGet\Packages` (the portable install's folder) or
/// under `Microsoft\WinGet\Links` (the symlink folder `current_exe` may return). The folder names
/// are matched whole and without case, with `/` and `\` alike, so a folder only named `WinGet` does not count.
fn winget(program: &Path, _env: &Env) -> bool {
    let path = program.to_string_lossy().to_lowercase().replace('/', "\\");
    let framed = format!("\\{path}\\");
    framed.contains("\\microsoft\\winget\\packages\\") || framed.contains("\\microsoft\\winget\\links\\")
}

/// `steam_appid.txt` next to the program, or Steam's `SteamAppId` variable with the program
/// under a `steamapps` folder.
fn steam(program: &Path, env: &Env) -> bool {
    let beside = program.parent().is_some_and(|folder| folder.join("steam_appid.txt").is_file());
    let launched = env("SteamAppId").is_some() && program.components().any(|c| c.as_os_str() == "steamapps");
    beside || launched
}

/// The `FLATPAK_ID` variable with the program under `/app/` (where Flatpak puts the app).
fn flatpak(program: &Path, env: &Env) -> bool {
    env("FLATPAK_ID").is_some() && program.starts_with("/app/")
}

/// The `SNAP` variable (the snap's mount folder) with the program under it.
fn snap(program: &Path, env: &Env) -> bool {
    env("SNAP").is_some_and(|mount| !mount.is_empty() && program.starts_with(&mount))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// A unique folder under the temp dir, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let root = std::env::temp_dir().join(format!("razdor-managed-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).expect("scratch folder");
            Scratch(root)
        }

        /// The program file in `folder` (relative to the scratch folder); the file need not exist.
        fn program(&self, folder: &str) -> PathBuf {
            let dir = self.0.join(folder);
            fs::create_dir_all(&dir).expect("program folder");
            dir.join("Razdor")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn vars<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| pairs.iter().find(|(name, _)| *name == key).map(|(_, value)| value.to_string())
    }

    #[test]
    fn a_marker_file_next_to_the_program_manages_it() {
        let s = Scratch::new("marker");
        let program = s.program("game");
        assert_eq!(managed_by_in(&program, &vars(&[])), None);
        fs::write(program.parent().unwrap().join("razdor-managed"), "").unwrap();
        assert_eq!(managed_by_in(&program, &vars(&[])), Some("marker"));
    }

    #[test]
    fn an_itch_folder_in_the_program_folder_or_its_parent_manages_it() {
        let s = Scratch::new("itch");
        let program = s.program("a/b/game");
        assert_eq!(managed_by_in(&program, &vars(&[])), None);
        fs::create_dir_all(s.0.join("a/b/.itch")).unwrap();
        assert_eq!(managed_by_in(&program, &vars(&[])), Some("itch"), "the parent folder is checked");
        fs::remove_dir_all(s.0.join("a/b/.itch")).unwrap();
        fs::create_dir_all(s.0.join("a/b/game/.itch")).unwrap();
        assert_eq!(managed_by_in(&program, &vars(&[])), Some("itch"), "the program's own folder counts");
    }

    #[test]
    fn an_itch_folder_two_levels_above_the_program_folder_does_not_manage_it() {
        let s = Scratch::new("itch-far");
        let program = s.program("a/b/game");
        fs::create_dir_all(s.0.join("a/.itch")).unwrap();
        assert_eq!(managed_by_in(&program, &vars(&[])), None, "a/ is the grandparent: not checked");
    }

    #[test]
    fn an_itch_folder_three_levels_up_does_not_manage_it() {
        let s = Scratch::new("itch-deeper");
        let program = s.program("a/b/c/game");
        fs::create_dir_all(s.0.join("a/.itch")).unwrap();
        assert_eq!(managed_by_in(&program, &vars(&[])), None);
    }

    #[test]
    fn steam_appid_file_next_to_the_program_manages_it() {
        let s = Scratch::new("steam-file");
        let program = s.program("game");
        fs::write(program.parent().unwrap().join("steam_appid.txt"), "1").unwrap();
        assert_eq!(managed_by_in(&program, &vars(&[])), Some("steam"));
    }

    #[test]
    fn the_steam_variable_manages_only_a_program_under_steamapps() {
        let s = Scratch::new("steam-var");
        let outside = s.program("game");
        assert_eq!(managed_by_in(&outside, &vars(&[("SteamAppId", "1")])), None, "no steamapps folder in the path");
        let inside = s.program("steamapps/common/game");
        assert_eq!(managed_by_in(&inside, &vars(&[("SteamAppId", "1")])), Some("steam"));
    }

    #[test]
    fn the_flatpak_variable_manages_only_a_program_under_app() {
        let program = Path::new("/app/bin/Razdor");
        assert_eq!(managed_by_in(program, &vars(&[("FLATPAK_ID", "dev.razdor")])), Some("flatpak"));
        let home = Path::new("/home/player/Razdor");
        assert_eq!(managed_by_in(home, &vars(&[("FLATPAK_ID", "dev.razdor")])), None);
    }

    #[test]
    fn the_snap_variable_manages_only_a_program_under_it() {
        let program = Path::new("/snap/razdor/current/Razdor");
        assert_eq!(managed_by_in(program, &vars(&[("SNAP", "/snap/razdor/current")])), Some("snap"));
        let home = Path::new("/home/player/Razdor");
        assert_eq!(managed_by_in(home, &vars(&[("SNAP", "/snap/razdor/current")])), None);
        assert_eq!(managed_by_in(home, &vars(&[("SNAP", "")])), None, "an empty mount matches nothing");
    }

    #[test]
    fn a_winget_packages_folder_manages_the_program() {
        let windows = Path::new("C:\\Users\\player\\AppData\\Local\\Microsoft\\WinGet\\Packages\\Razdor.Razdor_Microsoft.Winget.Source_8wekyb3d8bbwe\\Razdor.exe");
        let slashes = Path::new("C:/Users/player/AppData/Local/Microsoft/WinGet/Packages/Razdor.Razdor_Microsoft.Winget.Source_8wekyb3d8bbwe/Razdor.exe");
        assert_eq!(managed_by_in(windows, &vars(&[])), Some("winget"));
        assert_eq!(managed_by_in(slashes, &vars(&[])), Some("winget"));
    }

    #[test]
    fn a_winget_links_folder_manages_the_program() {
        let windows = Path::new("C:\\Users\\player\\AppData\\Local\\Microsoft\\WinGet\\Links\\Razdor.exe");
        let slashes = Path::new("C:/Users/player/AppData/Local/Microsoft/WinGet/Links/Razdor.exe");
        assert_eq!(managed_by_in(windows, &vars(&[])), Some("winget"));
        assert_eq!(managed_by_in(slashes, &vars(&[])), Some("winget"));
    }

    #[test]
    fn winget_folder_names_match_without_case() {
        let lower = Path::new("c:\\users\\player\\appdata\\local\\microsoft\\winget\\packages\\razdor\\Razdor.exe");
        assert_eq!(managed_by_in(lower, &vars(&[])), Some("winget"));
    }

    #[test]
    fn a_plain_install_is_not_winget() {
        let plain = Path::new("C:\\Games\\Razdor\\Razdor.exe");
        assert_eq!(managed_by_in(plain, &vars(&[])), None);
    }

    #[test]
    fn a_folder_only_named_winget_is_not_winget() {
        let named = Path::new("C:\\WinGet\\Razdor.exe");
        assert_eq!(managed_by_in(named, &vars(&[])), None);
        let slashes = Path::new("C:/WinGet/Razdor.exe");
        assert_eq!(managed_by_in(slashes, &vars(&[])), None);
    }

    #[test]
    fn a_plain_folder_matches_nothing() {
        let s = Scratch::new("plain");
        let program = s.program("game");
        assert_eq!(managed_by_in(&program, &vars(&[])), None);
    }

    #[test]
    fn the_first_match_wins() {
        let s = Scratch::new("first");
        let program = s.program("game");
        let folder = program.parent().unwrap();
        fs::write(folder.join("razdor-managed"), "").unwrap();
        fs::create_dir_all(folder.join(".itch")).unwrap();
        assert_eq!(managed_by_in(&program, &vars(&[])), Some("marker"));
    }
}
