#![expect(
    unsafe_code,
    reason = "macOS has no /proc, and sysctl is how a process reads another without running a program"
)]

use libc::c_int;

fn sysctl(mib: &mut [c_int], buf: &mut [u8]) -> Option<usize> {
    let names = u32::try_from(mib.len()).ok()?;
    let mut len = buf.len();
    let status = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            names,
            buf.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0).then_some(len)
}

pub fn kinfo(pid: u32, size: usize) -> Option<Vec<u8>> {
    let pid = c_int::try_from(pid).ok()?;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
    let mut buf = vec![0; size];
    let len = sysctl(&mut mib, &mut buf)?;
    (len == size).then_some(buf)
}

pub fn procargs(pid: u32) -> Option<Vec<u8>> {
    let pid = c_int::try_from(pid).ok()?;
    let mut max = [0; size_of::<c_int>()];
    let len = sysctl(&mut [libc::CTL_KERN, libc::KERN_ARGMAX], &mut max)?;
    if len != max.len() {
        return None;
    }
    let max = usize::try_from(c_int::from_ne_bytes(max)).ok()?;
    let mut buf = vec![0; max];
    let len = sysctl(&mut [libc::CTL_KERN, libc::KERN_PROCARGS2, pid], &mut buf)?;
    buf.truncate(len);
    Some(buf)
}
