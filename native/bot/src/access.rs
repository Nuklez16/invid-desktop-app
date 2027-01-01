//! Who else can open the bot's files on Windows. On Unix the mode says it
//! (`config::private`); here it is the list of permissions, which a file takes
//! from the folder it is made in.
#![cfg_attr(not(windows), allow(dead_code))]

/// Whom a file's permissions let in beside the user `me`, Windows itself and
/// the computer's administrators, who can open everything anyway. `sddl` is
/// the owner and the permissions as Windows writes them out:
/// `O:<sid>D:<flags>(<type>;<flags>;<rights>;;;<sid>)…`. Any permission
/// counts, and one that is refused elsewhere in the list counts too.
fn others(sddl: &str, me: &str) -> Vec<String> {
    let known = |sid: &str| {
        // Windows, administrators, whoever makes or owns the file, and the
        // short name of the first administrator's account.
        matches!(sid, "SY" | "BA" | "CO" | "OW")
            || matches!(sid, "S-1-5-18" | "S-1-5-32-544" | "S-1-3-0" | "S-1-3-4")
            || sid.eq_ignore_ascii_case(me)
            || (sid == "LA" && me.ends_with("-500"))
    };
    let mut found = Vec::new();
    let mut add = |sid: &str| {
        if !known(sid) && !found.iter().any(|f| f == sid) {
            found.push(sid.to_owned());
        }
    };
    let (head, list) = sddl.split_once("D:").unwrap_or((sddl, ""));
    if let Some(owner) = head.strip_prefix("O:") {
        add(owner.split("G:").next().unwrap_or_default());
    }
    // Without a list, everyone may do everything.
    if !sddl.contains("D:") || list.starts_with("NO_ACCESS_CONTROL") {
        add("WD");
    }
    // One may end with a condition, which has brackets of its own.
    for entry in list.split('(').skip(1).filter(|e| e.contains(';')) {
        let parts: Vec<_> = entry.split([';', ')']).collect();
        // Those that refuse start with D.
        if !parts[0].ends_with('D') {
            add(parts.get(5).copied().unwrap_or("?"));
        }
    }
    found
}

/// Warns of each of these that someone else can open. It doesn't stop: some
/// computers are set up in ways nobody thought of here.
#[cfg(windows)]
pub fn warn(paths: &[&std::path::Path]) {
    use crate::say;
    for path in paths {
        let shown = path.display();
        match system::permissions(path) {
            Ok((sddl, me)) => {
                let others = others(&sddl, &me);
                if others.is_empty() {
                    continue;
                }
                let names: Vec<_> = others.iter().map(|sid| name(sid)).collect();
                say!(
                    "WARNING: others on this computer can open {shown}: {}. Whoever reads the \
                     bot's files can act as the bot. Move them into a folder of your own, as \
                     docs/user/bots.md says",
                    names.join(", ")
                );
            }
            Err(e) => say!("WARNING: can't tell who may open {shown}: {e}"),
        }
    }
}
#[cfg(not(windows))]
pub fn warn(_: &[&std::path::Path]) {}

fn name(sid: &str) -> &str {
    match sid {
        "WD" => "everyone",
        "BU" => "all users",
        "AU" => "everyone who signs in",
        "IU" => "whoever uses the computer",
        other => other,
    }
}

#[cfg(windows)]
mod system {
    use std::{io, os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, LocalFree},
        Security::{
            Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
                GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            DACL_SECURITY_INFORMATION, GetTokenInformation, OWNER_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    /// Text that Windows allocated, which is freed here.
    ///
    /// # Safety
    /// `text` ends with a zero and came from an API that says to free it with
    /// `LocalFree`.
    unsafe fn take(text: *mut u16) -> String {
        // SAFETY: as the caller promises.
        unsafe {
            let length = (0..).take_while(|&i| *text.add(i) != 0).count();
            let out = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            out
        }
    }

    /// A path's owner and permissions, and who runs this program.
    pub fn permissions(path: &Path) -> io::Result<(String, String)> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let what = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let mut about: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: `wide` ends with a zero and outlives the call, and what
        // isn't asked for may be null.
        let failed = unsafe {
            GetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                what,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut about,
            )
        };
        if failed != 0 {
            return Err(io::Error::from_raw_os_error(failed as i32));
        }
        let mut text = null_mut();
        // SAFETY: `about` is the descriptor just given, freed once, here. The
        // text is taken only where the call says it made one.
        let sddl = unsafe {
            let made = ConvertSecurityDescriptorToStringSecurityDescriptorW(
                about,
                SDDL_REVISION_1,
                what,
                &mut text,
                null_mut(),
            );
            let error = io::Error::last_os_error();
            LocalFree(about);
            if made == 0 {
                return Err(error);
            }
            take(text)
        };
        Ok((sddl, user()?))
    }

    fn user() -> io::Result<String> {
        let mut token: HANDLE = null_mut();
        // SAFETY: the pseudo handle needs no closing, and `token` is a place
        // for the handle.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // TOKEN_USER and the longest SID after it, aligned for its pointer.
        let mut room = [0u64; 32];
        let (mut used, mut text) = (0, null_mut());
        // SAFETY: the buffer is as long as is said and outlives its use, the
        // SID points into it, and `token` is closed once.
        unsafe {
            let size = size_of_val(&room) as u32;
            let told =
                GetTokenInformation(token, TokenUser, room.as_mut_ptr().cast(), size, &mut used);
            let error = io::Error::last_os_error();
            CloseHandle(token);
            if told == 0 {
                return Err(error);
            }
            let user = &*room.as_ptr().cast::<TOKEN_USER>();
            if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(take(text))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "S-1-5-21-1-2-3-1001";

    #[test]
    fn a_folder_in_the_users_profile_is_their_own() {
        let own = format!("O:{ME}D:(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)(A;OICIID;FA;;;{ME})");
        assert_eq!(others(&own, ME), [""; 0]);
        // Made by an administrator, and by icacls as the guide has it.
        assert_eq!(others(&format!("O:BAD:PAI(A;OICI;FA;;;{ME})"), ME), [""; 0]);
        let first = "S-1-5-21-1-2-3-500";
        assert_eq!(others("O:LAD:P(A;;FA;;;LA)", first), [""; 0]);
        assert_eq!(others("O:LAD:P(A;;FA;;;LA)", ME), ["LA"]);
    }

    #[test]
    fn a_folder_on_the_disks_root_is_everyones() {
        let root = format!(
            "O:{ME}D:AI(A;OICIID;FA;;;BA)(A;OICIID;FA;;;SY)(A;OICIID;0x1200a9;;;BU)\
             (A;ID;0x1301bf;;;AU)(A;OICIIOID;SDGXGWGR;;;AU)"
        );
        assert_eq!(others(&root, ME), ["BU", "AU"]);
        let other = "S-1-5-21-1-2-3-1002";
        assert_eq!(others(&format!("O:{other}D:P(A;;FA;;;{ME})"), ME), [other]);
        assert_eq!(
            others(&format!("O:{ME}D:(D;;FA;;;BU)(XA;;FR;;;WD;(x))"), ME),
            ["WD"]
        );
        for open in ["", "D:NO_ACCESS_CONTROL", "O:BA"] {
            assert_eq!(others(open, ME), ["WD"], "{open}");
        }
    }
}
