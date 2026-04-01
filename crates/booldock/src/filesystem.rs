use crate::error::Result;
use std::path::Path;

/// Set up the container filesystem: bind-mount rootfs, mount /proc, /dev, /sys,
/// then pivot_root to isolate the filesystem.
#[cfg(target_os = "linux")]
pub fn setup_container_fs(rootfs: &Path) -> Result<()> {
    use nix::mount::{mount, umount2, MntFlags, MsFlags};
    use std::ffi::CString;

    // 1. Bind-mount rootfs on itself (required for pivot_root)
    mount(
        Some(rootfs),
        rootfs,
        None::<&str>,
        MsFlags::MS_BIND | MsFlags::MS_REC,
        None::<&str>,
    )?;

    // 2. Mount /proc inside new root
    let proc_dir = rootfs.join("proc");
    std::fs::create_dir_all(&proc_dir)?;
    mount(
        Some("proc"),
        &proc_dir,
        Some("proc"),
        MsFlags::MS_NOSUID | MsFlags::MS_NODEV | MsFlags::MS_NOEXEC,
        None::<&str>,
    )?;

    // 3. Mount /dev as tmpfs
    let dev_dir = rootfs.join("dev");
    std::fs::create_dir_all(&dev_dir)?;
    mount(
        Some("tmpfs"),
        &dev_dir,
        Some("tmpfs"),
        MsFlags::MS_NOSUID | MsFlags::MS_STRICTATIME,
        Some("mode=755,size=65536k"),
    )?;

    // 4. Mount /sys as sysfs (read-only)
    let sys_dir = rootfs.join("sys");
    std::fs::create_dir_all(&sys_dir)?;
    mount(
        Some("sysfs"),
        &sys_dir,
        Some("sysfs"),
        MsFlags::MS_RDONLY | MsFlags::MS_NOSUID | MsFlags::MS_NODEV | MsFlags::MS_NOEXEC,
        None::<&str>,
    )?;

    // 5. pivot_root
    do_pivot_root(rootfs)?;

    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn setup_container_fs(rootfs: &Path) -> Result<()> {
    use nix::unistd::{chdir, chroot};

    tracing::warn!(
        rootfs = %rootfs.display(),
        "using chroot (no pivot_root, no /proc /dev /sys mounts — not on Linux)"
    );

    chroot(rootfs)?;
    chdir("/")?;

    tracing::debug!("chroot complete");
    Ok(())
}

/// Perform pivot_root(new_root, put_old) and clean up old root.
///
/// This is the most order-sensitive part of container setup:
/// 1. chdir into new root
/// 2. pivot_root(".", "old_root") — swaps the filesystem root
/// 3. unmount old_root
/// 4. remove old_root directory
#[cfg(target_os = "linux")]
fn do_pivot_root(new_root: &Path) -> Result<()> {
    use nix::mount::{umount2, MntFlags};
    use std::ffi::CString;

    let old_root = new_root.join("old_root");
    std::fs::create_dir_all(&old_root)?;

    // pivot_root requires both paths to be mount points and the call to be
    // made from within new_root
    nix::unistd::chdir(new_root)?;

    let new_root_cstr = CString::new(".").unwrap();
    let old_root_cstr = CString::new("old_root").unwrap();

    nix::unistd::pivot_root(&new_root_cstr, &old_root_cstr)?;

    // Now "/" is the new root and "/old_root" is the old root
    // Unmount old root and remove the directory
    umount2("/old_root", MntFlags::MNT_DETACH)?;
    std::fs::remove_dir("/old_root")?;

    // chdir to new root
    nix::unistd::chdir("/")?;

    tracing::debug!("pivot_root complete, old root removed");
    Ok(())
}
