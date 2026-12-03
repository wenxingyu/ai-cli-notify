use std::{fs, io, path::Path};

#[cfg(unix)]
pub fn ensure(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error),
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "daemon data directory must be private and owned by the current user",
        ));
    }
    Ok(())
}

#[cfg(windows)]
pub fn ensure(path: &Path) -> io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    use std::ptr::null_mut;
    use windows_sys::Win32::{
        Foundation::{LocalFree, ERROR_ALREADY_EXISTS},
        Security::{
            Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::{CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT},
    };
    let sid = notify_ipc::user_identity()?;
    let sddl: Vec<_> = format!("O:{sid}D:P(A;OICI;FA;;;{sid})")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let attrs = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let created = unsafe { CreateDirectoryW(name.as_ptr(), &attrs) };
    let error = io::Error::last_os_error();
    unsafe { LocalFree(descriptor) };
    if created == 0 && error.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
        return Err(error);
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid daemon data directory",
        ));
    }
    notify_ipc::verify_private_directory(path, &sid)
}

#[cfg(test)]
mod tests {
    #[test]
    fn daemon_data_directory_requires_its_private_permissions() {
        let base = tempfile::tempdir().unwrap();
        let unsafe_dir = base.path().join("unsecured");
        std::fs::create_dir(&unsafe_dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&unsafe_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(super::ensure(&unsafe_dir).is_err());
        let secured = base.path().join("secured");
        super::ensure(&secured).unwrap();
        super::ensure(&secured).unwrap();
    }
}
