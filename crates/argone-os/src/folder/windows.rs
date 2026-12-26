//! Read the owner and access list of a folder and create one without inheritance.

use std::fs::OpenOptions;
use std::io::{self, Error, ErrorKind};
use std::mem::{MaybeUninit, offset_of};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce, GetTokenInformation,
    IsValidAcl, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, SID,
    TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, FILE_FLAG_BACKUP_SEMANTICS, READ_CONTROL,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::{Access, Entry};

const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_DENIED_ACE_TYPE: u8 = 1;

struct Local(HLOCAL);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: Each Local owns one buffer that Windows requires us to free with LocalFree.
        unsafe { LocalFree(self.0) };
    }
}

/// The caller keeps the complete SID in memory through the conversion.
unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    // SAFETY: The caller supplies a live SID and text is a writable output.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(Error::last_os_error());
    }
    let _buffer = Local(text.cast());
    let mut len = 0;
    // SAFETY: Windows returned a terminated UTF-16 string owned by _buffer.
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: The scan counted these initialized units in the same allocation.
    let units = unsafe { std::slice::from_raw_parts(text, len) };
    String::from_utf16(units).map_err(|_| ErrorKind::InvalidData.into())
}

fn user_sid() -> io::Result<String> {
    let mut handle = null_mut();
    // SAFETY: The process handle is current and handle receives the new token.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) } == 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: The successful call transferred ownership of a handle closed with CloseHandle.
    let token = unsafe { OwnedHandle::from_raw_handle(handle) };
    const BYTES: usize = size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize;
    let mut buffer = MaybeUninit::<[u64; BYTES.div_ceil(8)]>::uninit();
    let data = buffer.as_mut_ptr().cast();
    let mut written = 0;
    // SAFETY: The token is live and data points to at least BYTES of 8-byte aligned storage.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            data,
            BYTES as u32,
            &mut written,
        )
    };
    if ok == 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: TokenUser initialized a TOKEN_USER and its SID in the live buffer.
    unsafe { sid_text((*data.cast::<TOKEN_USER>()).User.Sid) }
}

/// The caller keeps the descriptor containing this non-null ACL alive.
unsafe fn entries(list: *mut ACL) -> io::Result<Vec<Entry>> {
    // SAFETY: The descriptor owns the list throughout this function.
    if unsafe { IsValidAcl(list) } == 0 {
        return Err(ErrorKind::InvalidData.into());
    }
    // SAFETY: The validated list starts with an ACL header.
    let count = unsafe { (*list).AceCount };
    let mut entries = Vec::with_capacity(usize::from(count));
    for index in 0..u32::from(count) {
        let mut entry = null_mut();
        // SAFETY: The index is in range and entry receives a pointer into the list.
        if unsafe { GetAce(list, index, &mut entry) } == 0 {
            return Err(Error::last_os_error());
        }
        // SAFETY: Every entry returned by GetAce starts with an aligned header.
        let header = unsafe { *entry.cast::<ACE_HEADER>() };
        entries.push(match header.AceType {
            ACCESS_ALLOWED_ACE_TYPE => {
                const START: usize = offset_of!(ACCESS_ALLOWED_ACE, SidStart);
                const PREFIX: usize = START + offset_of!(SID, SubAuthority);
                let size = usize::from(header.AceSize);
                if size < PREFIX {
                    return Err(ErrorKind::InvalidData.into());
                }
                // SAFETY: The SID prefix fits in this DWORD-aligned allow entry.
                let sid = unsafe { entry.byte_add(START).cast::<SID>() };
                // SAFETY: SubAuthorityCount lies within the checked prefix.
                let count = unsafe { (*sid).SubAuthorityCount };
                if PREFIX + usize::from(count) * size_of::<u32>() > size {
                    return Err(ErrorKind::InvalidData.into());
                }
                // SAFETY: The complete SID fits in the entry and the descriptor is live.
                Entry::Allow(unsafe { sid_text(sid.cast()) }?)
            }
            ACCESS_DENIED_ACE_TYPE => Entry::Deny,
            _ => Entry::Other,
        });
    }
    Ok(entries)
}

pub(super) fn access(folder: &Path) -> io::Result<Access> {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)?;
    let mut owner = null_mut();
    let mut list = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: The file is open for READ_CONTROL and each requested field has a writable output.
    let code = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut list,
            null_mut(),
            &mut descriptor,
        )
    };
    if code != ERROR_SUCCESS {
        return Err(Error::from_raw_os_error(code as i32));
    }
    let _descriptor = Local(descriptor);
    // SAFETY: Both non-null outputs point into the live descriptor. Only owned data escapes.
    unsafe {
        Ok(Access {
            user: user_sid()?,
            owner: (!owner.is_null()).then(|| sid_text(owner)).transpose()?,
            entries: (!list.is_null()).then(|| entries(list)).transpose()?,
        })
    }
}

pub(super) fn create(folder: &Path) -> io::Result<()> {
    let mut path: Vec<_> = folder.as_os_str().encode_wide().collect();
    if path.contains(&0) {
        return Err(ErrorKind::InvalidInput.into());
    }
    path.push(0);
    let rules = format!(
        "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{})\0",
        user_sid()?
    );
    let wide: Vec<_> = rules.encode_utf16().collect();
    let mut descriptor = null_mut();
    // SAFETY: The terminated string lives through the call and descriptor is writable.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    };
    if ok == 0 {
        return Err(Error::last_os_error());
    }
    let descriptor = Local(descriptor);
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    // SAFETY: The path is terminated and attributes borrows a live descriptor.
    if unsafe { CreateDirectoryW(path.as_ptr(), &attributes) } == 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}
