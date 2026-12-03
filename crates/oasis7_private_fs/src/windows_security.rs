use std::{
    fs::File,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_TOKEN, GENERIC_ALL, GENERIC_WRITE, HANDLE},
    Security::*,
    Storage::FileSystem::{
        DELETE, FILE_ALL_ACCESS, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES,
        FILE_WRITE_DATA, FILE_WRITE_EA, WRITE_DAC, WRITE_OWNER,
    },
    System::{
        SystemServices::{
            ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, SECURITY_DESCRIPTOR_REVISION,
        },
        Threading::*,
    },
};

pub(super) const MAX_DESCRIPTOR_BYTES: usize = 128 << 10;
pub(super) const FOREIGN_MODIFY: u32 = GENERIC_ALL
    | GENERIC_WRITE
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER
    | FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_ATTRIBUTES
    | FILE_WRITE_EA
    | FILE_DELETE_CHILD;

pub(super) fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "private SID/DACL or namespace",
    )
}
fn checked(success: i32) -> io::Result<()> {
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct AccessMasks {
    pub foreign_allow: u32,
    pub owner_allow: u32,
    pub owner_deny: u32,
    pub all_deny: u32,
}
pub(super) struct Sid([u32; 17]);
impl Sid {
    fn pointer(&self) -> PSID {
        self.0.as_ptr().cast_mut().cast()
    }
    pub(super) fn current() -> io::Result<Self> {
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: pseudo-handles are borrowed; successful calls initialize the
        // owned token. No token handle is inherited or exposed to callers.
        unsafe {
            if OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) == 0 {
                if io::Error::last_os_error().raw_os_error() != Some(ERROR_NO_TOKEN as i32) {
                    return Err(io::Error::last_os_error());
                }
                checked(OpenProcessToken(
                    GetCurrentProcess(),
                    TOKEN_QUERY,
                    &mut token,
                ))?;
            }
        }
        // SAFETY: token came from one successful token-opening call above.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut buffer = [0usize; 1024];
        let mut needed = 0;
        // SAFETY: buffer is aligned for TOKEN_USER and its exact byte capacity
        // is supplied. The token and returned SID remain live until copied.
        unsafe {
            checked(GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buffer.as_mut_ptr().cast(),
                std::mem::size_of_val(&buffer) as u32,
                &mut needed,
            ))?;
            let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
            if IsValidSid(user.User.Sid) == 0 {
                return Err(invalid());
            }
            let length = GetLengthSid(user.User.Sid) as usize;
            if !(8..=68).contains(&length) || needed as usize > std::mem::size_of_val(&buffer) {
                return Err(invalid());
            }
            let mut sid = Self([0; 17]);
            ptr::copy_nonoverlapping(
                user.User.Sid.cast::<u8>(),
                sid.0.as_mut_ptr().cast(),
                length,
            );
            Ok(sid)
        }
    }

    pub(super) fn create<R>(
        &self,
        operation: impl FnOnce(&SECURITY_ATTRIBUTES) -> io::Result<R>,
    ) -> io::Result<R> {
        let mut acl = [0u32; 32];
        let mut descriptor = SECURITY_DESCRIPTOR::default();
        // SAFETY: all buffers are aligned, fixed-capacity and live through the
        // synchronous operation. A maximum SID and one ACE fit this ACL.
        unsafe {
            let acl_ptr = acl.as_mut_ptr().cast::<ACL>();
            checked(InitializeAcl(
                acl_ptr,
                std::mem::size_of_val(&acl) as u32,
                ACL_REVISION,
            ))?;
            checked(AddAccessAllowedAceEx(
                acl_ptr,
                ACL_REVISION,
                0,
                FILE_ALL_ACCESS,
                self.pointer(),
            ))?;
            let sd = (&raw mut descriptor).cast();
            checked(InitializeSecurityDescriptor(
                sd,
                SECURITY_DESCRIPTOR_REVISION,
            ))?;
            checked(SetSecurityDescriptorOwner(sd, self.pointer(), 0))?;
            checked(SetSecurityDescriptorDacl(sd, 1, acl_ptr, 0))?;
            checked(SetSecurityDescriptorControl(
                sd,
                SE_DACL_PROTECTED,
                SE_DACL_PROTECTED,
            ))?;
            operation(&SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            })
        }
    }

    /// Facts from the current held handle, not a permission/owner receipt.
    /// Deny ACEs cannot add access; unfamiliar ACE formats fail closed.
    pub(super) fn access_masks(&self, file: &File) -> io::Result<AccessMasks> {
        let mut buffer = [0usize; MAX_DESCRIPTOR_BYTES / std::mem::size_of::<usize>()];
        let mut needed = 0;
        // SAFETY: the aligned buffer remains live throughout all descriptor
        // queries. GetKernelObjectSecurity never allocates an unbounded buffer.
        unsafe {
            let sd = buffer.as_mut_ptr().cast();
            checked(GetKernelObjectSecurity(
                file.as_raw_handle(),
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                sd,
                std::mem::size_of_val(&buffer) as u32,
                &mut needed,
            ))?;
            if needed as usize > MAX_DESCRIPTOR_BYTES || IsValidSecurityDescriptor(sd) == 0 {
                return Err(invalid());
            }
            let mut owner = ptr::null_mut();
            let mut defaulted = 0;
            let mut control = 0;
            let mut revision = 0;
            checked(GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted))?;
            checked(GetSecurityDescriptorControl(
                sd,
                &mut control,
                &mut revision,
            ))?;
            if owner.is_null()
                || IsValidSid(owner) == 0
                || EqualSid(owner, self.pointer()) == 0
                || control & SE_DACL_PROTECTED == 0
            {
                return Err(invalid());
            }
            let mut present = 0;
            let mut dacl = ptr::null_mut();
            checked(GetSecurityDescriptorDacl(
                sd,
                &mut present,
                &mut dacl,
                &mut defaulted,
            ))?;
            if present == 0 || dacl.is_null() || IsValidAcl(dacl) == 0 {
                return Err(invalid());
            }
            let mut info = ACL_SIZE_INFORMATION::default();
            checked(GetAclInformation(
                dacl,
                (&raw mut info).cast(),
                std::mem::size_of_val(&info) as u32,
                AclSizeInformation,
            ))?;
            if info.AceCount > 256 {
                return Err(invalid());
            }
            let mut masks = AccessMasks::default();
            for index in 0..info.AceCount {
                let mut raw = ptr::null_mut();
                checked(GetAce(dacl, index, &mut raw))?;
                let header = &*raw.cast::<ACE_HEADER>();
                let ace_type = u32::from(header.AceType);
                // Only ordinary inheritance flags are interpretable here.
                if u32::from(header.AceFlags) & !0x1f != 0 {
                    return Err(invalid());
                }
                let applies = u32::from(header.AceFlags) & 0x08 == 0;
                if !matches!(ace_type, ACCESS_ALLOWED_ACE_TYPE | ACCESS_DENIED_ACE_TYPE) {
                    return Err(invalid());
                }
                let available = usize::from(header.AceSize)
                    .checked_sub(8)
                    .ok_or_else(invalid)?;
                if available < 8 {
                    return Err(invalid());
                }
                let ace = &*raw.cast::<ACCESS_ALLOWED_ACE>();
                let sid = (&raw const ace.SidStart).cast::<u8>();
                if *sid.add(1) > 15 || 8 + usize::from(*sid.add(1)) * 4 > available {
                    return Err(invalid());
                }
                if IsValidSid(sid.cast_mut().cast()) == 0 {
                    return Err(invalid());
                }
                if ace_type == ACCESS_DENIED_ACE_TYPE {
                    masks.all_deny |= ace.Mask;
                }
                let owner = EqualSid(sid.cast_mut().cast(), self.pointer()) != 0;
                match (owner, ace_type) {
                    (true, ACCESS_ALLOWED_ACE_TYPE) if applies => masks.owner_allow |= ace.Mask,
                    (true, ACCESS_DENIED_ACE_TYPE) if applies => masks.owner_deny |= ace.Mask,
                    (false, ACCESS_ALLOWED_ACE_TYPE) => masks.foreign_allow |= ace.Mask,
                    _ => (),
                }
            }
            Ok(masks)
        }
    }
}
