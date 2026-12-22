//! Says where a driver crashed.  Windows keeps no record of that for every
//! program, and the name of the library and the place in it are what one
//! needs to find out more.

use std::ffi::c_void;
use std::ptr::{null_mut, with_exposed_provenance};

use windows_sys::Win32::Foundation::EXCEPTION_ACCESS_VIOLATION;
use windows_sys::Win32::System::Diagnostics::Debug::{
    RtlLookupFunctionEntry, RtlVirtualUnwind, SetUnhandledExceptionFilter, EXCEPTION_POINTERS, UNW_FLAG_NHANDLER,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};

/// More callers than this are of no interest.
const MOST_CALLERS: usize = 40;

/// Print a report when this process crashes, before it ends.
pub fn report_crashes() {
    // SAFETY: the function has the right signature and stays.
    unsafe { SetUnhandledExceptionFilter(Some(report)) };
}

unsafe extern "system" fn report(exception: *const EXCEPTION_POINTERS) -> i32 {
    /// End the process without asking anybody.
    const EXECUTE_HANDLER: i32 = 1;
    let record = &*(*exception).ExceptionRecord;
    eprintln!("\nCRASH: {:#x} at {}", record.ExceptionCode, place(record.ExceptionAddress as u64));
    if record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION {
        let what = match record.ExceptionInformation[0] {
            0 => "read",
            1 => "write to",
            _ => "run",
        };
        eprintln!("  it tried to {what} {:#x}", record.ExceptionInformation[1]);
    }
    let mut context = *(*exception).ContextRecord;
    eprintln!(
        "  rax {:x} rbx {:x} rcx {:x} rdx {:x}\n  rsi {:x} rdi {:x} r8 {:x} r9 {:x} r10 {:x} r11 {:x}\n  r12 {:x} r13 {:x} r14 {:x} r15 {:x}",
        context.Rax,
        context.Rbx,
        context.Rcx,
        context.Rdx,
        context.Rsi,
        context.Rdi,
        context.R8,
        context.R9,
        context.R10,
        context.R11,
        context.R12,
        context.R13,
        context.R14,
        context.R15,
    );
    for _ in 0..MOST_CALLERS {
        let mut base = 0;
        let function = RtlLookupFunctionEntry(context.Rip, &mut base, null_mut());
        if function.is_null() {
            // A function without an entry doesn't touch the stack, so the
            // caller's address is on top.  A jump to nowhere looks the same.
            context.Rip = with_exposed_provenance::<u64>(context.Rsp as usize).read();
            context.Rsp += 8;
        } else {
            let (mut data, mut frame): (*mut c_void, u64) = (null_mut(), 0);
            RtlVirtualUnwind(UNW_FLAG_NHANDLER, base, context.Rip, function, &mut context, &mut data, &mut frame, null_mut());
        }
        if context.Rip == 0 {
            break;
        }
        eprintln!("  called from {}", place(context.Rip));
    }
    EXECUTE_HANDLER
}

/// An address as a library's name and a place in it.
fn place(address: u64) -> String {
    let mut module = null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    // SAFETY: with these flags the address is only looked up, and the name is
    // cut off at the end of the buffer.
    let name = unsafe {
        if GetModuleHandleExW(flags, with_exposed_provenance(address as usize), &mut module) == 0 {
            return format!("{address:#x}");
        }
        let mut name = [0; 520];
        let length = GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32);
        String::from_utf16_lossy(&name[..length as usize])
    };
    let name = name.rsplit('\\').next().unwrap_or_default();
    format!("{name}+{:#x}", address - module as u64)
}
