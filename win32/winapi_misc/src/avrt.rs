//! avrt.dll: the Multimedia Class Scheduler Service's thread registration. There is no MMCSS
//! (no thread priorities to raise), so a registration only checks its arguments, as Wine's stub
//! does, and returns Wine's stand-in handle.
// provenance-default: wine-informed (dlls/avrt/main.c behaviour; the values are its)

use runtime::Context;

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_TASK_NAME: u32 = 1550;
/// The handle Wine's stub returns for every registration.
const AVRT_HANDLE: u32 = 0x1234_5678;

/// AvSetMmThreadCharacteristicsA: no task name is ERROR_INVALID_TASK_NAME and no TaskIndex
/// ERROR_INVALID_HANDLE (each NULL); otherwise a handle, the thread unchanged (faked!: no
/// MMCSS) and *TaskIndex untouched, as Wine.
// Wine: dlls/avrt/main.c AvSetMmThreadCharacteristicsA -> AvSetMmThreadCharacteristicsW (FIXME
// stub: the two checks, then (HANDLE)0x12345678)
#[win32_derive::dllexport]
pub fn AvSetMmThreadCharacteristicsA(_ctx: &mut Context, TaskName: u32, TaskIndex: u32) -> u32 {
    if TaskName == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_TASK_NAME);
        return 0;
    }
    if TaskIndex == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    crate::faked::faked!(
        "avrt",
        "AvSetMmThreadCharacteristicsA: no MMCSS; the thread's scheduling is unchanged (Wine stub)"
    );
    AVRT_HANDLE
}

#[cfg(test)]
mod tests {
    use super::*;

    // Wine: dlls/avrt/main.c AvSetMmThreadCharacteristicsW (no Wine conformance test).
    #[test]
    fn set_mm_thread_characteristics() {
        let mut ctx = crate::test_util::context();
        ctx.memory.write::<[u8; 6]>(0x2000, *b"Games\0");
        ctx.memory.write::<u32>(0x2010, 7);
        crate::kernel32::set_last_error(0);
        assert_eq!(AvSetMmThreadCharacteristicsA(&mut ctx, 0, 0x2010), 0);
        assert_eq!(crate::kernel32::last_error(), 1550);
        assert_eq!(AvSetMmThreadCharacteristicsA(&mut ctx, 0x2000, 0), 0);
        assert_eq!(crate::kernel32::last_error(), 6);
        assert_eq!(
            AvSetMmThreadCharacteristicsA(&mut ctx, 0x2000, 0x2010),
            0x1234_5678
        );
        assert_eq!(ctx.memory.read::<u32>(0x2010), 7);
    }
}
