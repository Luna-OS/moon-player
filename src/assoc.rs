//! Windows "Default apps": registers Moon Player for its video, music and picture files, so that
//! it can be picked as the default app and is offered in Explorer's "Open with". Pictures are an
//! app of their own there ([`PICTURES`]): the player and the picture viewer are chosen separately.
//!
//! Windows lets only the user choose a default app, never the app itself. So there are two steps:
//! register (the installer does it, and Settings → General → Default apps, for the portable
//! version), then open the Windows settings page where the choice is made.

// Used on Windows only.
#![cfg_attr(not(windows), allow(dead_code))]

use crate::library::{AUDIO_EXT, VIDEO_EXT};

/// The name in `RegisteredApplications`; the Windows settings page is opened by it.
const APP: &str = "Moon Player";
const CAPABILITIES: &str = r"MoonPlayer\Capabilities";
/// The same for pictures.
const PICTURES: &str = "Moon Player Pictures";
const PICTURE_CAPABILITIES: &str = r"MoonPlayer\Pictures";
const APP_KEY: &str = r"Classes\Applications\moon-player.exe";
/// Also TypeScript sources: offered in "Open with", but not taken over by the "Set default"
/// button of Windows, which sets every listed type at once.
const NOT_BY_DEFAULT: &[&str] = &["ts"];

/// Which of the two default apps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Player,
    Pictures,
}

impl Role {
    fn app(self) -> &'static str {
        match self {
            Self::Player => APP,
            Self::Pictures => PICTURES,
        }
    }
}

/// What the command line asks for (`--register-player` and so on).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Register {
        all_users: bool,
    },
    Unregister {
        all_users: bool,
    },
    /// Register for this user, then open the Windows page of the player or of the pictures.
    Choose(Role),
}

impl Task {
    pub fn from_arg(a: &str) -> Option<Self> {
        Some(match a {
            "--register-player" => Self::Register { all_users: false },
            "--register-player-all-users" => Self::Register { all_users: true },
            "--unregister-player" => Self::Unregister { all_users: false },
            "--unregister-player-all-users" => Self::Unregister { all_users: true },
            "--default-player" => Self::Choose(Role::Player),
            "--default-pictures" => Self::Choose(Role::Pictures),
            _ => return None,
        })
    }
}

/// A registry value; `key` is below `Software`, an empty `name` is the default value.
#[derive(Debug, PartialEq)]
struct Value {
    key: String,
    name: String,
    data: String,
}

fn extensions() -> impl Iterator<Item = (&'static str, &'static str)> {
    let video = VIDEO_EXT.iter().map(|e| (*e, "video"));
    video
        .chain(AUDIO_EXT.iter().map(|e| (*e, "audio")))
        .chain(crate::photo::file::extensions().map(|e| (e, "picture")))
}

/// The file type's own name in the registry, e.g. `MoonPlayer.mkv`.
fn prog_id(ext: &str) -> String {
    format!("MoonPlayer.{ext}")
}

/// Everything registered for the program at `exe`.
fn values(exe: &str) -> Vec<Value> {
    let mut v = Vec::new();
    let mut add = |key: &str, name: &str, data: &str| {
        v.push(Value {
            key: key.into(),
            name: name.into(),
            data: data.into(),
        })
    };
    let icon = format!("\"{exe}\",0");
    let open = format!("\"{exe}\" \"%1\"");

    add(APP_KEY, "FriendlyAppName", APP);
    add(&format!(r"{APP_KEY}\DefaultIcon"), "", &icon);
    add(&format!(r"{APP_KEY}\shell\open\command"), "", &open);
    for (key, name, text) in [
        (
            CAPABILITIES,
            APP,
            "Plays videos and music, calmly under the moon.",
        ),
        (
            PICTURE_CAPABILITIES,
            PICTURES,
            "Shows and edits pictures, calmly under the moon.",
        ),
    ] {
        add(key, "ApplicationName", name);
        add(key, "ApplicationDescription", text);
        add(key, "ApplicationIcon", &icon);
    }
    for (ext, kind) in extensions() {
        let id = prog_id(ext);
        let class = format!(r"Classes\{id}");
        let label = format!("{} {kind}", ext.to_uppercase());
        add(&class, "", &label);
        add(&format!(r"{class}\DefaultIcon"), "", &icon);
        add(&format!(r"{class}\shell\open\command"), "", &open);
        add(&format!(r"Classes\.{ext}\OpenWithProgids"), &id, "");
        add(
            &format!(r"{APP_KEY}\SupportedTypes"),
            &format!(".{ext}"),
            "",
        );
        if !NOT_BY_DEFAULT.contains(&ext) {
            let app = if kind == "picture" {
                PICTURE_CAPABILITIES
            } else {
                CAPABILITIES
            };
            add(&format!(r"{app}\FileAssociations"), &format!(".{ext}"), &id);
        }
    }
    // Last: from here on Windows lists the app.
    for (name, key) in [(APP, CAPABILITIES), (PICTURES, PICTURE_CAPABILITIES)] {
        add("RegisteredApplications", name, &format!(r"Software\{key}"));
    }
    v
}

/// Keys that are ours alone; the shared ones (`.mkv`, `RegisteredApplications`) only lose our value.
fn own_keys() -> Vec<String> {
    let mut v = vec!["MoonPlayer".to_string(), APP_KEY.to_string()];
    v.extend(extensions().map(|(e, _)| format!(r"Classes\{}", prog_id(e))));
    v
}

/// Do a command line task; false when it failed (the reason is on stderr).
#[cfg(windows)]
pub fn run(task: Task) -> bool {
    let done = match task {
        Task::Register { all_users } => win::register(win::root(all_users), "Software"),
        Task::Unregister { all_users } => {
            win::unregister(win::root(all_users), "Software");
            Ok(())
        }
        Task::Choose(role) => choose(role),
    };
    if let Err(e) = &done {
        eprintln!("vivi: default player: {e}");
    }
    done.is_ok()
}

#[cfg(not(windows))]
pub fn run(_task: Task) -> bool {
    eprintln!("vivi: default player: only on Windows");
    false
}

/// Register this program (unless an installation for all users did) and open the Windows
/// page where the user picks the default app.
#[cfg(windows)]
pub fn choose(role: Role) -> Result<(), String> {
    let machine = win::registered(win::root(true), role.app());
    let registered = if machine {
        Ok(())
    } else {
        win::register(win::root(false), "Software")
    };
    // Older Windows 10 ignores the part after "?" and shows the general page.
    let by = if machine {
        "registeredAppMachine"
    } else {
        "registeredAppUser"
    };
    let page = format!(
        "ms-settings:defaultapps?{by}={}",
        role.app().replace(' ', "%20")
    );
    registered.and(win::open(&page))
}

#[cfg(not(windows))]
pub fn choose(_role: Role) -> Result<(), String> {
    Err("only on Windows".into())
}

#[cfg(windows)]
mod win {
    use super::{own_keys, values};
    use core::ffi::c_void;
    use std::ptr::null;

    type Hkey = *mut c_void;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegSetKeyValueW(
            key: Hkey,
            sub_key: *const u16,
            name: *const u16,
            kind: u32,
            data: *const c_void,
            size: u32,
        ) -> i32;
        fn RegGetValueW(
            key: Hkey,
            sub_key: *const u16,
            name: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut c_void,
            size: *mut u32,
        ) -> i32;
        fn RegDeleteTreeW(key: Hkey, sub_key: *const u16) -> i32;
        fn RegDeleteKeyValueW(key: Hkey, sub_key: *const u16, name: *const u16) -> i32;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn SHChangeNotify(event: i32, flags: u32, a: *const c_void, b: *const c_void);
        fn ShellExecuteW(
            window: *mut c_void,
            verb: *const u16,
            file: *const u16,
            args: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }

    /// HKEY_LOCAL_MACHINE for all users (needs admin rights), else HKEY_CURRENT_USER.
    pub fn root(all_users: bool) -> Hkey {
        let id: u32 = if all_users { 0x8000_0002 } else { 0x8000_0001 };
        id as i32 as isize as Hkey
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Explorer reads the file types again.
    fn notify() {
        const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
        // SAFETY: this event takes no items.
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, 0, null(), null()) };
    }

    /// `base` is `Software`; the test uses a key of its own.
    pub fn register(root: Hkey, base: &str) -> Result<(), String> {
        const REG_SZ: u32 = 1;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        for v in values(&exe.to_string_lossy()) {
            let key = format!(r"{base}\{}", v.key);
            let (k, n, d) = (wide(&key), wide(&v.name), wide(&v.data));
            // SAFETY: NUL-terminated strings that outlive the call; the size is in bytes.
            let code = unsafe {
                RegSetKeyValueW(
                    root,
                    k.as_ptr(),
                    n.as_ptr(),
                    REG_SZ,
                    d.as_ptr().cast(),
                    (d.len() * 2) as u32,
                )
            };
            if code != 0 {
                return Err(format!("cannot write {key} (error {code})"));
            }
        }
        notify();
        Ok(())
    }

    /// What is not there is fine.
    pub fn unregister(root: Hkey, base: &str) {
        for v in values("") {
            let (k, n) = (wide(&format!(r"{base}\{}", v.key)), wide(&v.name));
            // SAFETY: NUL-terminated strings that outlive the call.
            unsafe { RegDeleteKeyValueW(root, k.as_ptr(), n.as_ptr()) };
        }
        for key in own_keys() {
            // SAFETY: as above.
            unsafe { RegDeleteTreeW(root, wide(&format!(r"{base}\{key}")).as_ptr()) };
        }
        notify();
    }

    pub fn has(root: Hkey, key: &str, name: &str) -> bool {
        const RRF_RT_REG_SZ: u32 = 2;
        let (k, n) = (wide(key), wide(name));
        let mut size = 0;
        // SAFETY: NUL-terminated strings; without a buffer only the size is asked for.
        unsafe {
            RegGetValueW(
                root,
                k.as_ptr(),
                n.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            ) == 0
        }
    }

    pub fn registered(root: Hkey, app: &str) -> bool {
        has(root, r"Software\RegisteredApplications", app)
    }

    #[cfg(test)]
    pub fn drop_tree(root: Hkey, key: &str) {
        // SAFETY: a NUL-terminated string that outlives the call.
        unsafe { RegDeleteTreeW(root, wide(key).as_ptr()) };
    }

    pub fn open(uri: &str) -> Result<(), String> {
        const SW_SHOWNORMAL: i32 = 1;
        let (verb, file) = (wide("open"), wide(uri));
        // SAFETY: NUL-terminated strings that outlive the call; the rest may be null.
        let code = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        };
        if code > 32 {
            Ok(())
        } else {
            Err(format!("cannot open the Windows settings (error {code})"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\Test User\Moon Player\moon-player.exe";

    fn data(v: &[Value], key: &str, name: &str) -> Option<String> {
        let hit = v.iter().find(|x| x.key == key && x.name == name)?;
        Some(hit.data.clone())
    }

    #[test]
    fn every_library_type_is_registered() {
        let v = values(EXE);
        for (ext, kind) in extensions() {
            let id = prog_id(ext);
            assert_eq!(
                data(&v, &format!(r"Classes\{id}\shell\open\command"), "").unwrap(),
                format!("\"{EXE}\" \"%1\"")
            );
            let open_with = format!(r"Classes\.{ext}\OpenWithProgids");
            assert!(data(&v, &open_with, &id).is_some());
            let in_app = |app: &str| {
                let key = format!(r"MoonPlayer\{app}\FileAssociations");
                data(&v, &key, &format!(".{ext}"))
            };
            // Listed in one of the two apps, never in both.
            let picture = kind == "picture";
            let (player, pictures) = (in_app("Capabilities"), in_app("Pictures"));
            assert_eq!(
                player,
                (!picture && ext != "ts").then(|| id.clone()),
                "{ext}"
            );
            assert_eq!(pictures, picture.then_some(id), "{ext}");
        }
        assert_eq!(
            data(&v, r"Classes\MoonPlayer.mkv", "").unwrap(),
            "MKV video"
        );
        assert_eq!(
            data(&v, "RegisteredApplications", APP).unwrap(),
            r"Software\MoonPlayer\Capabilities"
        );
        assert_eq!(
            data(&v, "RegisteredApplications", PICTURES).unwrap(),
            r"Software\MoonPlayer\Pictures"
        );
        assert_eq!(
            data(&v, r"Classes\MoonPlayer.jpg", "").unwrap(),
            "JPG picture"
        );
    }

    #[test]
    fn removing_never_deletes_shared_keys() {
        for k in own_keys() {
            assert!(
                k.contains("MoonPlayer") || k.ends_with("moon-player.exe"),
                "{k}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn registry_round_trip() {
        let (root, base) = (win::root(false), r"Software\MoonPlayerTest");
        win::register(root, base).unwrap();
        let all = values(EXE);
        let has = |v: &Value| win::has(root, &format!(r"{base}\{}", v.key), &v.name);
        let missing: Vec<_> = all.iter().filter(|v| !has(v)).collect();
        win::unregister(root, base);
        let left: Vec<_> = all.iter().filter(|v| has(v)).collect();
        win::drop_tree(root, base);
        assert!(missing.is_empty(), "{missing:?}");
        assert!(left.is_empty(), "{left:?}");
    }
}
