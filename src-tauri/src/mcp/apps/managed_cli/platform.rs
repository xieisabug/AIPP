#[cfg(windows)]
fn windows_arch(machine: u16) -> Result<&'static str, String> {
    use windows_sys::Win32::System::SystemInformation::{
        IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_I386,
    };
    match machine {
        IMAGE_FILE_MACHINE_AMD64 => Ok("x86_64"),
        IMAGE_FILE_MACHINE_ARM64 => Ok("aarch64"),
        IMAGE_FILE_MACHINE_I386 => Ok("x86"),
        _ => Err(format!("不支持的 Windows 原生架构（{machine:#x}）")),
    }
}

#[cfg(windows)]
pub fn host_arch() -> Result<&'static str, String> {
    use windows_sys::Win32::{
        Foundation::HANDLE,
        System::{
            LibraryLoader::{GetModuleHandleA, GetProcAddress},
            Threading::GetCurrentProcess,
        },
    };
    type Query = unsafe extern "system" fn(HANDLE, *mut u16, *mut u16) -> i32;
    // Load on demand so an older OS can still start AIPP when this API is absent.
    unsafe {
        let module = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
        let address = GetProcAddress(module, c"IsWow64Process2".as_ptr().cast())
            .ok_or("此系统不支持检测原生架构")?;
        let query: Query = std::mem::transmute(address);
        let (mut process, mut native) = (0, 0);
        if query(GetCurrentProcess(), &mut process, &mut native) == 0 {
            return Err("Windows 原生架构检测失败".into());
        }
        windows_arch(native)
    }
}

#[cfg(target_os = "macos")]
pub fn host_arch() -> Result<&'static str, String> {
    // Rosetta reports the process as x86_64. hw.optional.arm64 describes the hardware.
    let mut arm = 0i32;
    let mut size = std::mem::size_of_val(&arm);
    let result = unsafe {
        libc::sysctlbyname(
            c"hw.optional.arm64".as_ptr(),
            (&mut arm as *mut i32).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result == 0 && arm == 1 {
        return Ok("aarch64");
    }
    Ok(std::env::consts::ARCH)
}

#[cfg(target_os = "linux")]
pub fn host_arch() -> Result<&'static str, String> {
    let mut info = std::mem::MaybeUninit::<libc::utsname>::uninit();
    if unsafe { libc::uname(info.as_mut_ptr()) } != 0 {
        return Err("无法检测 Linux 内核架构".into());
    }
    let info = unsafe { info.assume_init() };
    match unsafe { std::ffi::CStr::from_ptr(info.machine.as_ptr()) }.to_bytes() {
        b"x86_64" => Ok("x86_64"),
        b"aarch64" => Ok("aarch64"),
        b"riscv64" => Ok("riscv64"),
        other => Err(format!("不支持的 Linux 架构（{}）", String::from_utf8_lossy(other))),
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn host_arch() -> Result<&'static str, String> {
    Ok(std::env::consts::ARCH)
}

#[cfg(all(test, windows))]
#[test]
fn test_native_windows_machine_selects_arm64_even_for_an_emulated_client() {
    assert_eq!(windows_arch(0xaa64).unwrap(), "aarch64");
    assert_eq!(windows_arch(0x8664).unwrap(), "x86_64");
    assert!(windows_arch(0).is_err());
    assert!(host_arch().is_ok());
}
