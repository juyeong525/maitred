use std::ffi::CStr;
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::sync::OnceLock;

use libc::c_int;

use super::{Pressure, SystemMemory};

unsafe extern "C" {
    safe fn mach_host_self() -> libc::mach_port_t;
}

pub(super) fn system_memory() -> io::Result<SystemMemory> {
    let page = sysctl::<u64>(c"hw.pagesize")?;
    let vm = vm_statistics()?;
    let swap = sysctl::<libc::xsw_usage>(c"vm.swapusage")?;
    let bytes = |pages: u32| u64::from(pages) * page;
    let app = vm.internal_page_count.saturating_sub(vm.purgeable_count);
    Ok(SystemMemory {
        total: sysctl(c"hw.memsize")?,
        used: bytes(app) + bytes(vm.wire_count) + bytes(vm.compressor_page_count),
        compressed: bytes(vm.compressor_page_count),
        swap_used: swap.xsu_used,
        swap_total: swap.xsu_total,
        pressure: pressure(sysctl(c"kern.memorystatus_vm_pressure_level")?)?,
        available_percent: available_percent(sysctl(c"kern.memorystatus_level")?)?,
    })
}

fn pressure(level: c_int) -> io::Result<Pressure> {
    match level {
        1 => Ok(Pressure::Normal),
        2 => Ok(Pressure::Warning),
        4 => Ok(Pressure::Critical),
        other => Err(io::Error::other(format!(
            "kern.memorystatus_vm_pressure_level: unexpected value {other}"
        ))),
    }
}

fn available_percent(level: u32) -> io::Result<u8> {
    u8::try_from(level)
        .ok()
        .filter(|percent| *percent <= 100)
        .ok_or_else(|| {
            io::Error::other(format!("kern.memorystatus_level: unexpected value {level}"))
        })
}

fn sysctl<T: Copy>(name: &CStr) -> io::Result<T> {
    let mut value = MaybeUninit::<T>::uninit();
    let mut len = size_of::<T>();
    // SAFETY: value is writable for len bytes and the kernel writes at most len bytes.
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    let name = name.to_string_lossy();
    if rc != 0 {
        let err = io::Error::last_os_error();
        return Err(io::Error::new(err.kind(), format!("{name}: {err}")));
    }
    if len != size_of::<T>() {
        return Err(io::Error::other(format!(
            "{name}: {len} bytes, expected {}",
            size_of::<T>()
        )));
    }
    // SAFETY: the kernel filled all size_of::<T>() bytes of a plain-integer type.
    Ok(unsafe { value.assume_init() })
}

fn vm_statistics() -> io::Result<libc::vm_statistics64> {
    static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();
    let host = *HOST.get_or_init(|| mach_host_self());
    let mut stats = MaybeUninit::<libc::vm_statistics64>::zeroed();
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: stats has room for count integers and the kernel writes at most count.
    let rc = unsafe {
        libc::host_statistics64(
            host,
            libc::HOST_VM_INFO64,
            stats.as_mut_ptr().cast(),
            &mut count,
        )
    };
    if rc != libc::KERN_SUCCESS {
        return Err(io::Error::other(format!(
            "host_statistics64: kern_return_t {rc}"
        )));
    }
    // SAFETY: zeroed() initialized every byte before the kernel overwrote a prefix.
    Ok(unsafe { stats.assume_init() })
}
