use std::ffi::CStr;
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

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

pub(super) fn cores() -> io::Result<c_int> {
    sysctl(c"hw.ncpu")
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

trait SysctlValue: Copy {}
impl SysctlValue for u64 {}
impl SysctlValue for u32 {}
impl SysctlValue for c_int {}
impl SysctlValue for libc::xsw_usage {}

fn sysctl<T: SysctlValue>(name: &CStr) -> io::Result<T> {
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
    Ok(unsafe { value.assume_init() })
}

#[allow(
    clippy::redundant_closure,
    reason = "Rust 1.100 does not accept an extern \"C\" fn as FnOnce()"
)]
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
    Ok(unsafe { stats.assume_init() })
}

pub(super) struct Rusage {
    pub start: u64,
    pub footprint: u64,
    pub lifetime_max: u64,
    pub resident: u64,
}

pub(super) fn rusage(pid: u32) -> Option<Rusage> {
    let pid = c_int::try_from(pid).ok()?;
    let mut info = MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: info is a writable rusage_info_v4, the layout RUSAGE_INFO_V4 asks the kernel to fill.
    let rc = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, info.as_mut_ptr().cast()) };
    if rc != 0 {
        return None;
    }
    let info = unsafe { info.assume_init() };
    (info.ri_proc_exit_abstime == 0).then_some(Rusage {
        start: info.ri_proc_start_abstime,
        footprint: info.ri_phys_footprint,
        lifetime_max: info.ri_lifetime_max_phys_footprint,
        resident: info.ri_resident_size,
    })
}

pub(super) fn child_pids(pid: u32) -> Vec<u32> {
    list_pids(libc::proc_listchildpids, pid)
}

pub(super) fn group_pids(group: u32) -> Vec<u32> {
    list_pids(libc::proc_listpgrppids, group)
}

fn list_pids(
    list: unsafe extern "C" fn(libc::pid_t, *mut libc::c_void, c_int) -> c_int,
    id: u32,
) -> Vec<u32> {
    let Ok(id) = libc::pid_t::try_from(id) else {
        return Vec::new();
    };
    let mut buf: Vec<libc::pid_t> = vec![0; 64];
    loop {
        let Ok(bytes) = c_int::try_from(buf.len() * size_of::<libc::pid_t>()) else {
            return Vec::new();
        };
        let count = unsafe { list(id, buf.as_mut_ptr().cast(), bytes) };
        let Ok(count) = usize::try_from(count) else {
            return Vec::new();
        };
        if count < buf.len() {
            return buf[..count]
                .iter()
                .filter_map(|&pid| u32::try_from(pid).ok())
                .collect();
        }
        buf.resize(buf.len() * 2, 0);
    }
}

const FORWARDED: [c_int; 4] = [libc::SIGINT, libc::SIGQUIT, libc::SIGHUP, libc::SIGTERM];

static CAUGHT: AtomicI32 = AtomicI32::new(0);

extern "C" fn record(signal: c_int) {
    CAUGHT.store(signal, Ordering::Relaxed);
}

pub(super) struct Signals {
    previous: Vec<(c_int, libc::sighandler_t)>,
}

impl Signals {
    pub(super) fn catch() -> Self {
        let handler = record as extern "C" fn(c_int) as libc::sighandler_t;
        let previous = FORWARDED
            .into_iter()
            .map(|signal| {
                let previous = unsafe { libc::signal(signal, handler) };
                if previous == libc::SIG_IGN {
                    unsafe { libc::signal(signal, libc::SIG_IGN) };
                }
                (signal, previous)
            })
            .collect();
        Self { previous }
    }

    pub(super) fn forward(&self, group: u32) -> bool {
        let signal = CAUGHT.swap(0, Ordering::Relaxed);
        if signal == 0 {
            return false;
        }
        signal_group(group, signal);
        signal_group(group, libc::SIGCONT);
        true
    }
}

impl Drop for Signals {
    fn drop(&mut self) {
        for &(signal, previous) in &self.previous {
            unsafe { libc::signal(signal, previous) };
        }
    }
}

pub(super) fn kill_group(group: u32) {
    signal_group(group, libc::SIGKILL);
}

fn signal_group(group: u32, signal: c_int) {
    if let Ok(group) = libc::pid_t::try_from(group) {
        unsafe { libc::kill(-group, signal) };
    }
}

pub(super) fn name(pid: u32) -> Option<String> {
    let pid = c_int::try_from(pid).ok()?;
    let mut buf = [0u8; 64];
    let len = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if len <= 0 {
        return None;
    }
    let name = CStr::from_bytes_until_nul(&buf).ok()?;
    Some(name.to_string_lossy().into_owned())
}

pub(super) fn self_cpu_time() -> Duration {
    let mut usage = MaybeUninit::<libc::rusage>::zeroed();
    unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    let usage = unsafe { usage.assume_init() };
    let time = |t: libc::timeval| {
        Duration::from_secs(t.tv_sec.unsigned_abs())
            + Duration::from_micros(t.tv_usec.unsigned_abs().into())
    };
    time(usage.ru_utime) + time(usage.ru_stime)
}
