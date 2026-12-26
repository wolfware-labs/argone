//! Check volume ownership settings and manage extended access lists on macOS.

use std::ffi::{CString, c_char, c_int, c_uint, c_void};
use std::io::{self, Error, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;

use nix::mount::MntFlags;
use nix::sys::statfs::statfs;

const ACL_TYPE_EXTENDED: c_uint = 0x100;
const ACL_FIRST_ENTRY: c_int = 0;
const ACL_NEXT_ENTRY: c_int = -1;
const ACL_EXTENDED_DENY: c_uint = 2;

unsafe extern "C" {
    fn acl_get_file(path: *const c_char, kind: c_uint) -> *mut c_void;
    fn acl_get_entry(list: *mut c_void, which: c_int, entry: *mut *mut c_void) -> c_int;
    fn acl_get_tag_type(entry: *mut c_void, tag: *mut c_uint) -> c_int;
    fn acl_init(count: c_int) -> *mut c_void;
    fn acl_set_file(path: *const c_char, kind: c_uint, list: *mut c_void) -> c_int;
    fn acl_free(list: *mut c_void) -> c_int;
}

struct List(*mut c_void);

impl Drop for List {
    fn drop(&mut self) {
        // SAFETY: Each List owns one allocation from acl_get_file or acl_init.
        unsafe { acl_free(self.0) };
    }
}

pub(super) fn ignores_ownership(folder: &Path) -> io::Result<bool> {
    let flags = statfs(folder)?.flags();
    Ok(flags.contains(MntFlags::MNT_IGNORE_OWNERSHIP))
}

pub(super) fn denies_only(folder: &Path) -> io::Result<bool> {
    let path = CString::new(folder.as_os_str().as_bytes())?;
    // SAFETY: The terminated path lives through the call.
    let list = unsafe { acl_get_file(path.as_ptr(), ACL_TYPE_EXTENDED) };
    if list.is_null() {
        let error = Error::last_os_error();
        // An existing folder without an access list reports ENOENT.
        return if error.kind() == ErrorKind::NotFound && folder.try_exists()? {
            Ok(true)
        } else {
            Err(error)
        };
    }
    let list = List(list);
    let mut which = ACL_FIRST_ENTRY;
    loop {
        let mut entry = null_mut();
        // SAFETY: The list is live and entry receives a pointer into it.
        if unsafe { acl_get_entry(list.0, which, &mut entry) } != 0 {
            let error = Error::last_os_error();
            // EINVAL marks the end for these two entry selectors.
            return if error.raw_os_error() == Some(nix::libc::EINVAL) {
                Ok(true)
            } else {
                Err(error)
            };
        }
        let mut tag = 0;
        // SAFETY: The entry belongs to the live list and tag is writable.
        if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 {
            return Err(Error::last_os_error());
        }
        if tag != ACL_EXTENDED_DENY {
            return Ok(false);
        }
        which = ACL_NEXT_ENTRY;
    }
}

pub(super) fn clear(folder: &Path) -> io::Result<()> {
    let path = CString::new(folder.as_os_str().as_bytes())?;
    // SAFETY: Zero requests a new list with no entries.
    let list = unsafe { acl_init(0) };
    if list.is_null() {
        return Err(Error::last_os_error());
    }
    let list = List(list);
    // SAFETY: Both the terminated path and the empty list live through the call.
    if unsafe { acl_set_file(path.as_ptr(), ACL_TYPE_EXTENDED, list.0) } != 0 {
        let error = Error::last_os_error();
        if error.raw_os_error() == Some(nix::libc::ENOTSUP) {
            // The volume has no list to inherit. The folder check still decides access.
            return Ok(());
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_a_missing_folder_when_reading_its_access_list() -> io::Result<()> {
        let folder = std::env::temp_dir().join(format!("argone-missing-{}", std::process::id()));
        assert!(!folder.try_exists()?);
        assert_eq!(
            denies_only(&folder).unwrap_err().kind(),
            ErrorKind::NotFound
        );
        Ok(())
    }
}
