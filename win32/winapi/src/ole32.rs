// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

mod app_calls;
pub use app_calls::*;
mod dragdrop;
pub use dragdrop::*;
mod malloc;
pub use malloc::*;
mod propvariant;
pub use propvariant::*;
mod security;
pub use security::*;
#[cfg(test)]
mod tests_app_calls;
#[cfg(all(test, feature = "x64"))]
mod tests_com64;
#[cfg(test)]
mod tests_com_misc;
#[cfg(test)]
mod tests_doom_rev1;
#[cfg(test)]
mod tests_malloc;
#[cfg(test)]
mod tests_mmdevapi;
#[cfg(test)]
mod tests_ole32_dragdrop;
#[cfg(test)]
mod tests_propvariant;

const S_OK: u32 = 0;
const S_FALSE: u32 = 1;
const E_INVALIDARG: u32 = 0x8007_0057;
const CO_E_NOTINITIALIZED: u32 = 0x8004_01f0;
const CO_E_NOT_SUPPORTED: u32 = 0x8000_4021;
const RPC_E_CHANGED_MODE: u32 = 0x8001_0106;
const COINIT_APARTMENTTHREADED: u32 = 0x2;
const APTTYPE_CURRENT: u32 = -1i32 as u32;
const APTTYPE_STA: u32 = 0;
const APTTYPE_MTA: u32 = 1;
const APTTYPE_MAINSTA: u32 = 3;
const APTTYPEQUALIFIER_NONE: u32 = 0;
const APTTYPEQUALIFIER_IMPLICIT_MTA: u32 = 1;

/// Each thread's COM apartment, as Wine's combase keeps it (tlsdata->apt and ->inits): which
/// model the thread entered, how many times, and the process's main STA (the first STA made
/// while there is none) and multithreaded apartment (alive while a thread is in it). No
/// marshalling: objects are used directly from any thread, so this is bookkeeping for what
/// CoInitializeEx and CoGetApartmentType answer.
#[derive(Default)]
struct Apartments {
    /// thread id -> (multithreaded, inits)
    threads: crate::fxhash::FxHashMap<u32, (bool, u32)>,
    /// Threads in the multithreaded apartment.
    mta_threads: u32,
    /// The thread whose STA is the main one.
    main_sta: Option<u32>,
    /// Holds on the multithreaded apartment without a thread in it (Wine's
    /// CoIncrementMTAUsage, which a DirectSound device takes while it exists).
    mta_usage: u32,
    /// The multithreaded apartment's id: 0 for the first, a fresh one for each later one (Wine
    /// makes a new apartment, with a new oxid), so a class registered in an MTA that ended is
    /// never found by the next (issue 1342).
    mta_id: u64,
    /// Apartments that ended, by id, whose registered class objects are still to be revoked
    /// (ole32_inproc::revoke_apartment needs a Context, which mta_usage has not): done by the
    /// next CoInitialize(Ex), CoUninitialize or thread exit.
    ended: Vec<u64>,
    /// thread id -> its OleInitialize count (Wine's tlsdata->ole_inits), apart from `threads`'
    /// CoInitialize count: CoUninitialize doesn't change it.
    ole_inits: crate::fxhash::FxHashMap<u32, u32>,
    /// Single-threaded apartment id (thread id + 1) -> its message filter
    /// (CoRegisterMessageFilter; Wine's apt->filter), AddRef'd; released when it ends.
    filters: crate::fxhash::FxHashMap<u64, u32>,
}

impl Apartments {
    // provenance: wine-informed dlls/combase/combase.c CoGetApartmentType; apartment.c enter_apartment/leave_apartment, static main_sta (borderline: see plans/PROVENANCE_INVENTORY.md)
    // Wine: dlls/combase/combase.c CoInitializeEx, apartment.c enter_apartment
    fn enter(&mut self, thread: u32, model: u32) -> u32 {
        let mta = model & COINIT_APARTMENTTHREADED == 0;
        match self.threads.get_mut(&thread) {
            None => {
                self.threads.insert(thread, (mta, 1));
                if mta {
                    self.mta_threads = self.mta_threads.saturating_add(1);
                } else if self.main_sta.is_none() {
                    self.main_sta = Some(thread);
                }
                S_OK
            }
            Some((m, _)) if *m != mta => RPC_E_CHANGED_MODE,
            Some((_, inits)) => {
                *inits = inits.saturating_add(1);
                S_FALSE
            }
        }
    }

    // Wine: dlls/combase/combase.c CoUninitialize, apartment.c leave_apartment (a mismatched
    // call does nothing).
    fn leave(&mut self, thread: u32) {
        let Some((mta, inits)) = self.threads.get_mut(&thread) else {
            return;
        };
        *inits = inits.saturating_sub(1);
        if *inits > 0 {
            return;
        }
        let mta = *mta;
        self.threads.remove(&thread);
        if mta {
            self.mta_threads = self.mta_threads.saturating_sub(1);
            self.mta_maybe_ended();
        } else {
            if self.main_sta == Some(thread) {
                self.main_sta = None;
            }
            self.ended.push(u64::from(thread) + 1);
        }
    }

    /// The MTA ended when it has neither a thread nor a hold left: its id goes to `ended`, and
    /// the next MTA gets a fresh one (above u32 + 1, past every STA's thread id + 1).
    // Wine: dlls/combase/apartment.c apartment_release (refs 0: apartment_revoke_all_classes)
    fn mta_maybe_ended(&mut self) {
        if self.mta_threads == 0 && self.mta_usage == 0 {
            self.ended.push(self.mta_id);
            self.mta_id = self.mta_id.max(1 << 32).saturating_add(1);
        }
    }

    // Wine: dlls/combase/combase.c CoGetApartmentType: (result, type, qualifier). A thread
    // outside any apartment is in the MTA implicitly while the process has one.
    fn query(&self, thread: u32) -> (u32, u32, u32) {
        match self.threads.get(&thread) {
            Some((true, _)) => (S_OK, APTTYPE_MTA, APTTYPEQUALIFIER_NONE),
            Some((false, _)) if self.main_sta == Some(thread) => {
                (S_OK, APTTYPE_MAINSTA, APTTYPEQUALIFIER_NONE)
            }
            Some((false, _)) => (S_OK, APTTYPE_STA, APTTYPEQUALIFIER_NONE),
            None if self.mta_threads > 0 || self.mta_usage > 0 => {
                (S_OK, APTTYPE_MTA, APTTYPEQUALIFIER_IMPLICIT_MTA)
            }
            None => (CO_E_NOTINITIALIZED, APTTYPE_CURRENT, APTTYPEQUALIFIER_NONE),
        }
    }
}

impl Apartments {
    /// The apartment `thread` is in, as an id: `mta_id` the multithreaded one (the thread's own, or
    /// implicitly while the process has one), else its single-threaded one; None outside any.
    // Wine: dlls/combase/apartment.c apartment_get_current_or_mta (an apartment's oxid)
    fn apartment_id(&self, thread: u32) -> Option<u64> {
        match self.threads.get(&thread) {
            Some((true, _)) => Some(self.mta_id),
            Some((false, _)) => Some(u64::from(thread) + 1),
            None if self.mta_threads > 0 || self.mta_usage > 0 => Some(self.mta_id),
            None => None,
        }
    }
}

/// The calling thread's apartment id (Apartments::apartment_id), for registered class objects.
pub(crate) fn apartment_id(thread: u32) -> Option<u64> {
    apartments(|a| a.apartment_id(thread))
}

static APARTMENTS: std::sync::Mutex<Option<Apartments>> = std::sync::Mutex::new(None);

fn apartments<R>(f: impl FnOnce(&mut Apartments) -> R) -> R {
    let mut guard = APARTMENTS.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(Default::default))
}

/// Keep the multithreaded apartment alive with no thread in it (true), or let one such hold go
/// (false): threads outside any apartment are then in it implicitly. Callers with a `Context`
/// should call [`mta_usage_release`] (or [`revoke_ended`]) when dropping a hold so any ended
/// apartment revokes and releases immediately.
// Wine: dlls/combase/combase.c CoIncrementMTAUsage / CoDecrementMTAUsage (the MTA's refcount)
pub(crate) fn mta_usage(hold: bool) {
    apartments(|a| {
        if hold {
            a.mta_usage = a.mta_usage.saturating_add(1);
        } else if a.mta_usage > 0 {
            a.mta_usage = a.mta_usage.saturating_sub(1);
            a.mta_maybe_ended();
        }
    });
}

/// Drop an MTA usage hold and immediately revoke any apartment that ended with it (X9).
// Wine: dlls/combase/combase.c CoDecrementMTAUsage -> apartment_release
#[cfg(test)]
pub(crate) fn mta_usage_release(ctx: &mut Context) {
    mta_usage(false);
    revoke_ended(ctx);
}

/// CoInitialize: CoInitializeEx with COINIT_APARTMENTTHREADED.
// Wine: dlls/ole32/compobj.c CoInitialize
#[win32_derive::dllexport]
pub fn CoInitialize(ctx: &mut Context, _pvReserved: u32) -> u32 /* HRESULT */ {
    revoke_ended(ctx);
    apartments(|a| a.enter(ctx.thread_id, COINIT_APARTMENTTHREADED))
}

// Wine: dlls/combase/combase.c CoUninitialize (leave_apartment)
#[win32_derive::dllexport]
pub fn CoUninitialize(ctx: &mut Context) {
    let ended = apartments(|a| {
        a.leave(ctx.thread_id);
        std::mem::take(&mut a.ended)
    });
    revoke(ctx, ended);
}

/// Run once, when a thread has left its apartment and is about to release what was in it.
#[cfg(test)]
pub(crate) static TEST_APARTMENT_LEFT: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>> =
    std::sync::Mutex::new(None);

/// The apartments that ended (Apartments::ended) take their registered class objects with
/// them (issue 1342), outside the apartments' lock: Release calls back into the program.
// Wine: dlls/combase/apartment.c apartment_release -> apartment_revoke_all_classes
// Wine: dlls/combase/apartment.c apartment_release (apt->filter: IMessageFilter_Release)
pub(crate) fn revoke_ended(ctx: &mut Context) {
    let ended = apartments(|a| std::mem::take(&mut a.ended));
    revoke(ctx, ended);
}

/// revoke_ended for apartments already taken from Apartments::ended. A thread that leaves its
/// apartment takes them in the same section: its objects are released on this thread before it
/// goes on, never by another thread that looks at `ended` meanwhile.
fn revoke(ctx: &mut Context, ended: Vec<u64>) {
    #[cfg(test)]
    if !ended.is_empty() {
        let hook = TEST_APARTMENT_LEFT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }
    for apartment in ended {
        crate::ole32_inproc::revoke_apartment(ctx, apartment);
        if let Some(filter) = apartments(|a| a.filters.remove(&apartment)) {
            crate::ole32_inproc::call_method(ctx, filter, 2, &[]);
        }
        let locks = {
            let mut g = EXTERNAL_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
            g.as_mut().and_then(|map| map.remove(&apartment))
        };
        if let Some(locks) = locks {
            for (punk, count) in locks {
                for _ in 0..count {
                    guest_method(ctx, punk, 2, &[]);
                }
            }
        }
    }
}

/// CoRegisterMessageFilter: the calling thread's single-threaded apartment keeps
/// `lpMessageFilter` (AddRef'd; NULL removes it) and hands back the previous one in
/// *lplpMessageFilter (or releases it). In the multithreaded apartment, implicitly in it, or
/// outside any apartment: CO_E_NOT_SUPPORTED, *lplpMessageFilter untouched. MFC's
/// COleMessageFilter::Register (AfxOleInit) calls it through GetProcAddress and calls the NULL
/// it got before this existed (issue 1862).
/// The filter is never consulted: Windows calls IMessageFilter only around calls that cross
/// apartments or processes, and there is no marshalling here (objects are called directly).
// Wine: dlls/combase/combase.c CoRegisterMessageFilter (com_get_current_apt: the thread's own
// apartment, not the implicit MTA; the new filter AddRef'd before the swap, the old one
// returned or released after)
#[win32_derive::dllexport]
pub fn CoRegisterMessageFilter(
    ctx: &mut Context,
    lpMessageFilter: u32,
    lplpMessageFilter: u32,
) -> u32 /* HRESULT */ {
    let sta = apartments(|a| match a.threads.get(&ctx.thread_id) {
        Some((false, _)) => Some(u64::from(ctx.thread_id) + 1),
        _ => None,
    });
    let Some(apartment) = sta else {
        return CO_E_NOT_SUPPORTED;
    };
    if lpMessageFilter != 0 {
        crate::ole32_inproc::call_method(ctx, lpMessageFilter, 1, &[]);
    }
    let old = apartments(|a| {
        if lpMessageFilter != 0 {
            a.filters.insert(apartment, lpMessageFilter)
        } else {
            a.filters.remove(&apartment)
        }
    })
    .unwrap_or(0);
    if lplpMessageFilter != 0 {
        if ctx.cpu.long_mode() {
            ctx.memory.write::<u64>(lplpMessageFilter, old.into());
        } else {
            ctx.memory.write::<u32>(lplpMessageFilter, old);
        }
    } else if old != 0 {
        crate::ole32_inproc::call_method(ctx, old, 2, &[]);
    }
    S_OK
}

static ERRORINFO_THREAD_EXIT: std::sync::OnceLock<fn(&mut Context)> = std::sync::OnceLock::new();

/// Register oleaut32's per-thread `IErrorInfo` teardown callback so `ole32::thread_exiting`
/// releases any active error object on thread exit without a reverse crate dependency.
pub fn register_errorinfo_thread_exit(f: fn(&mut Context)) {
    let _ = ERRORINFO_THREAD_EXIT.set(f);
}

/// A thread exits (kernel32 thread return or exit_thread): it leaves its apartment however
/// many CoInitialize(Ex) calls it made, revokes any apartment that ends with it, and then
/// releases any per-thread error info (matching Wine `com_cleanup_tlsdata` teardown order).
// Wine: dlls/combase/combase.c DllMain DLL_THREAD_DETACH, com_cleanup_tlsdata (apartment_release)
pub fn thread_exiting(ctx: &mut Context) {
    let ended = apartments(|a| {
        if let Some((_, inits)) = a.threads.get_mut(&ctx.thread_id) {
            *inits = 1;
        }
        a.leave(ctx.thread_id);
        // Wine: com_cleanup_tlsdata frees the thread's tlsdata, ole_inits with it.
        a.ole_inits.remove(&ctx.thread_id);
        std::mem::take(&mut a.ended)
    });
    revoke(ctx, ended);
    if let Some(f) = ERRORINFO_THREAD_EXIT.get() {
        f(ctx);
    }
}

/// OleInitialize: CoInitializeEx(NULL, COINIT_APARTMENTTHREADED), then this thread's OLE count:
/// S_OK for its first OleInitialize, S_FALSE after. When CoInitializeEx fails (the thread is in
/// the multithreaded apartment: RPC_E_CHANGED_MODE) that is returned and nothing is counted.
/// The count is the thread's own, apart from the apartment's: CoUninitialize doesn't undo it.
// Wine: dlls/ole32/ole2.c OleInitialize (COM_CurrentInfo()->ole_inits). On the process's first,
// Wine also starts the OLE clipboard, drag and drop and shared menus. The OLE clipboard
// (ole32_clip.rs) and drag and drop (ole32/dragdrop.rs) need no upfront start; shared menus
// don't exist in winapi yet.
#[win32_derive::dllexport]
pub fn OleInitialize(ctx: &mut Context, _pvReserved: u32) -> u32 /* HRESULT */ {
    let hr = CoInitializeEx(ctx, 0, COINIT_APARTMENTTHREADED);
    if hr & 0x8000_0000 != 0 {
        return hr;
    }
    apartments(|a| {
        let inits = a.ole_inits.entry(ctx.thread_id).or_insert(0);
        let first = *inits == 0;
        *inits = inits.saturating_add(1);
        if first { S_OK } else { S_FALSE }
    })
}

/// OleUninitialize: undoes one OleInitialize of this thread and its CoInitializeEx. With none
/// to undo (more OleUninitialize calls than OleInitialize ones, or after a failed
/// OleInitialize) it does nothing, CoUninitialize included.
// Wine: dlls/ole32/ole2.c OleUninitialize ("ole_inits is already 0": return)
#[win32_derive::dllexport]
pub fn OleUninitialize(ctx: &mut Context) {
    let counted = apartments(|a| match a.ole_inits.get_mut(&ctx.thread_id) {
        Some(inits) if *inits > 0 => {
            *inits = inits.saturating_sub(1);
            if *inits == 0 {
                a.ole_inits.remove(&ctx.thread_id);
            }
            true
        }
        _ => false,
    });
    if !counted {
        log::warn!("OleUninitialize: ole_inits is already 0");
        return;
    }
    // Wine: OLE_moduleLockCount reaching 0, the process's last OleUninitialize: the OLE
    // clipboard lets its source go (clipbrd_uninitialize).
    if apartments(|a| a.ole_inits.is_empty()) {
        crate::ole32_clip::uninitialize();
    }
    CoUninitialize(ctx);
}

/// Whether this thread has called OleInitialize (Wine: COM_CurrentInfo()->ole_inits != 0).
pub(crate) fn ole_initialized(ctx: &Context) -> bool {
    apartments(|a| a.ole_inits.get(&ctx.thread_id).is_some_and(|&n| n > 0))
}

/// Whether COM is initialized anywhere in the process (Wine: InternalIsProcessInitialized).
pub(crate) fn com_process_initialized() -> bool {
    apartments(|a| !a.threads.is_empty() || a.mta_usage > 0)
}

/// OleSetClipboard: puts `pDataObj`'s formats on the clipboard (NULL empties it). See
/// ole32_clip.rs.
// Wine: dlls/ole32/clipboard.c OleSetClipboard
#[win32_derive::dllexport]
pub fn OleSetClipboard(ctx: &mut Context, pDataObj: u32) -> u32 /* HRESULT */ {
    crate::ole32_clip::ole_set_clipboard(ctx, pDataObj)
}

/// OleGetClipboard: an IDataObject over the clipboard. See ole32_clip.rs.
// Wine: dlls/ole32/clipboard.c OleGetClipboard
#[win32_derive::dllexport]
pub fn OleGetClipboard(ctx: &mut Context, ppDataObj: u32) -> u32 /* HRESULT */ {
    crate::ole32_clip::ole_get_clipboard(ctx, ppDataObj)
}

/// OleFlushClipboard: leaves the rendered formats on the clipboard and lets the source go.
// Wine: dlls/ole32/clipboard.c OleFlushClipboard
#[win32_derive::dllexport]
pub fn OleFlushClipboard(ctx: &mut Context) -> u32 /* HRESULT */ {
    crate::ole32_clip::ole_flush_clipboard(ctx)
}

/// OleIsCurrentClipboard: S_OK when `pDataObj` is the clipboard's source, else S_FALSE.
// Wine: dlls/ole32/clipboard.c OleIsCurrentClipboard
#[win32_derive::dllexport]
pub fn OleIsCurrentClipboard(ctx: &mut Context, pDataObj: u32) -> u32 /* HRESULT */ {
    crate::ole32_clip::ole_is_current_clipboard(ctx, pDataObj)
}

/// ReleaseStgMedium: frees what a STGMEDIUM { tymed, handle, pUnkForRelease } holds.
/// - HGLOBAL, GDI and FILE are freed only when there is no pUnkForRelease (then the data is the
///   releaser's). A FILE's name string is always freed.
/// - ISTREAM and ISTORAGE are always Released.
/// - Then tymed becomes TYMED_NULL, and pUnkForRelease is Released and set to NULL.
// Wine: dlls/ole32/ole2.c ReleaseStgMedium
#[win32_derive::dllexport]
pub fn ReleaseStgMedium(ctx: &mut Context, pmedium: u32) {
    const RELEASE: u32 = 2;
    const TYMED_HGLOBAL: u32 = 1;
    const TYMED_FILE: u32 = 2;
    const TYMED_ISTREAM: u32 = 4;
    const TYMED_ISTORAGE: u32 = 8;
    const TYMED_GDI: u32 = 16;
    const TYMED_MFPICT: u32 = 32;
    const TYMED_ENHMF: u32 = 64;
    if pmedium == 0 {
        return;
    }
    // A STGMEDIUM in the null page, or past guest memory, is a bad pointer (Windows faults):
    // nothing is freed, Released or reset.
    // A 64-bit program's is 24 bytes, its two pointers at +8 and +16 (gdi32's
    // testdata/layouts3.w64.wine.txt "STGMEDIUM").
    let wide = ctx.cpu.long_mode();
    let size: usize = if wide { 24 } else { 12 };
    let Some(m) = crate::guest::user_bytes(&ctx.memory, pmedium, size) else {
        crate::guest::bad_pointer("ReleaseStgMedium", pmedium);
        return;
    };
    let word = |at: usize| {
        m.get(at..at.saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };
    let (handle_at, unk_at) = if wide { (8, 16) } else { (4, 8) };
    let (tymed, mut handle, unk) = (word(0), word(handle_at), word(unk_at));
    // A pointer above 4 GB is nothing of ours: neither freed nor called.
    let (far_handle, far_unk) = (wide && word(12) != 0, wide && word(20) != 0);
    if far_handle {
        crate::guest::bad_pointer("ReleaseStgMedium", handle);
        handle = 0;
    }
    let releaser = unk != 0 || far_unk;
    let mine = !releaser && handle != 0;
    match tymed {
        TYMED_HGLOBAL if mine => {
            crate::kernel32::GlobalFree(ctx, crate::Ptr::new(handle));
        }
        // A bad lpszFileName (null page, past guest memory) is neither deleted nor freed.
        TYMED_FILE if handle != 0 && crate::guest::user_bytes(&ctx.memory, handle, 2).is_none() => {
            crate::guest::bad_pointer("ReleaseStgMedium", handle);
        }
        TYMED_FILE if handle != 0 => {
            if !releaser {
                crate::kernel32::DeleteFileW(ctx, crate::Ptr::new(handle));
            }
            CoTaskMemFree(ctx, handle);
        }
        TYMED_ISTREAM | TYMED_ISTORAGE if handle != 0 => {
            guest_method(ctx, handle, RELEASE, &[]);
        }
        TYMED_GDI if mine => {
            crate::gdi32::DeleteObject(ctx, crate::gdi32::HGDIOBJ::from_raw(handle));
        }
        TYMED_MFPICT if mine => {
            // Wine also DeleteMetaFile's the METAFILEPICT's hMF; gdi32 has no metafiles.
            crate::faked::faked!(
                kind: "differs",
                "ole32",
                "ReleaseStgMedium(TYMED_MFPICT): the METAFILEPICT is freed but its hMF isn't deleted (no metafiles in gdi32)"
            );
            crate::kernel32::GlobalFree(ctx, crate::Ptr::new(handle));
        }
        TYMED_ENHMF if mine => {
            crate::faked::faked!(
                kind: "differs",
                "ole32",
                "ReleaseStgMedium(TYMED_ENHMF): the enhanced metafile isn't deleted (no DeleteEnhMetaFile in gdi32)"
            );
        }
        _ => {}
    }
    crate::guest::write_user(&mut ctx.memory, pmedium, &0u32.to_le_bytes());
    if releaser {
        if !far_unk {
            guest_method(ctx, unk, RELEASE, &[]);
        }
        crate::guest::write_ptr(ctx, pmedium.wrapping_add(unk_at as u32), 0);
    }
}

/// CoRegisterClassObject: `pUnk` serves `rclsid` to this apartment's CoGetClassObject and
/// CoCreateInstance until CoRevokeClassObject or the apartment's end (ole32_inproc.rs).
// Wine: dlls/combase/combase.c CoRegisterClassObject (NULL cookie or object E_INVALIDARG; outside
// any apartment CO_E_NOTINITIALIZED; *cookie = 0 before the rest)
#[win32_derive::dllexport]
pub fn CoRegisterClassObject(
    ctx: &mut Context,
    rclsid: u32,
    pUnk: u32,
    dwClsContext: u32,
    flags: u32,
    lpdwRegister: u32,
) -> u32 {
    if lpdwRegister == 0 || pUnk == 0 {
        return E_INVALIDARG;
    }
    let Some(apartment) = apartment_id(ctx.thread_id) else {
        return CO_E_NOTINITIALIZED;
    };
    ctx.memory.write::<u32>(lpdwRegister, 0);
    crate::ole32_inproc::register_class(
        ctx,
        rclsid,
        pUnk,
        dwClsContext,
        flags,
        lpdwRegister,
        apartment,
    )
}

/// CoRevokeClassObject: the registration CoRegisterClassObject's cookie names ends.
// Wine: dlls/combase/combase.c CoRevokeClassObject (outside any apartment CO_E_NOTINITIALIZED;
// another apartment's cookie RPC_E_WRONG_THREAD; an unknown one E_INVALIDARG)
#[win32_derive::dllexport]
pub fn CoRevokeClassObject(ctx: &mut Context, dwRegister: u32) -> u32 {
    let Some(apartment) = apartment_id(ctx.thread_id) else {
        return CO_E_NOTINITIALIZED;
    };
    crate::ole32_inproc::revoke_class(ctx, dwRegister, apartment)
}

/// CoGetApartmentType: the calling thread's apartment.
// Wine: dlls/combase/combase.c CoGetApartmentType
#[win32_derive::dllexport]
pub fn CoGetApartmentType(ctx: &mut Context, pAptType: u32, pAptQualifier: u32) -> u32 {
    if pAptType == 0 || pAptQualifier == 0 {
        return E_INVALIDARG;
    }
    let (hr, apt, qualifier) = apartments(|a| a.query(ctx.thread_id));
    ctx.memory.write::<u32>(pAptType, apt);
    ctx.memory.write::<u32>(pAptQualifier, qualifier);
    hr
}

/// The classes CoCreateInstance makes (iids.rs names; tc --report-imports reads this).
pub const CLASSES: &[&str] = &[
    "CLSID_DirectSound",
    "CLSID_DirectSound8",
    "CLSID_DxDiagProvider",
    "CLSID_DirectPlay",
    "CLSID_DirectPlayLobby",
    "CLSID_DirectDraw",
    "CLSID_DirectDraw7",
    "CLSID_DirectDrawClipper",
    "CLSID_ShellLink",
    "CLSID_WbemLocator",
];

const CLSID_DIRECTDRAW: u128 = 0xd7b70ee0_4340_11cf_b063_0020afc2cd35;
const CLSID_DIRECTDRAW7: u128 = 0x3c305196_50db_11d3_9cfe_00c04fd930c5;
const CLSID_DIRECTDRAWCLIPPER: u128 = 0x593817a0_7db3_11cf_a2de_00aa00b93356;
const CLSID_DIRECTSOUND: u128 = 0x47d4d946_62e8_11cf_93bc_444553540000;
const CLSID_DIRECTSOUND8: u128 = 0x3901cc3f_84b5_4fa4_ba35_aa8172b8a09b;
const CLSID_DXDIAGPROVIDER: u128 = 0xa65b8071_3bfe_4213_9a5b_491da4461ca7;
const CLSID_WBEMLOCATOR: u128 = 0x4590f811_1d3a_11d0_891f_00aa004b2e24;

/// Each class in CLASSES: its CLSID and the DLL whose methods a program translated whole needs in
/// its layout ("dynamic <dll>") for CoCreateInstance to make it. deusex-web's
/// tools/layout_com_check.py reads this table (one `("CLSID_..", 0x.., "dll"),` per line) and fails
/// a layout whose binaries hold a CLSID here without its DLL's line (issue 302).
pub const CLASS_DLLS: &[(&str, u128, &str)] = &[
    ("CLSID_DirectSound", CLSID_DIRECTSOUND, "dsound"),
    ("CLSID_DirectSound8", CLSID_DIRECTSOUND8, "dsound"),
    ("CLSID_DxDiagProvider", CLSID_DXDIAGPROVIDER, "dxdiagn"),
    (
        "CLSID_DirectPlay",
        crate::dplayx::CLSID_DIRECTPLAY,
        "dplayx",
    ),
    (
        "CLSID_DirectPlayLobby",
        crate::dplayx::CLSID_DIRECTPLAYLOBBY,
        "dplayx",
    ),
    ("CLSID_DirectDraw", CLSID_DIRECTDRAW, "ddraw"),
    ("CLSID_DirectDraw7", CLSID_DIRECTDRAW7, "ddraw"),
    ("CLSID_DirectDrawClipper", CLSID_DIRECTDRAWCLIPPER, "ddraw"),
    (
        "CLSID_ShellLink",
        crate::shelllink::CLSID_SHELLLINK,
        "shelllink",
    ),
    ("CLSID_WbemLocator", CLSID_WBEMLOCATOR, "wbemprox"),
];

/// The classes CoCreateInstance can make: DirectSound (also DirectSound8, whose interface
/// starts the same), the DxDiag provider (dxdiagn.rs), DirectPlay and its lobby (dplayx.rs),
/// and DirectDraw and its clipper (ddraw/), and WMI's locator (wbemprox.rs).
/// Others, such as the A3D and EAX drivers that audio libraries probe for, are reported as not
/// registered.
// provenance: wine-informed dlls/combase/combase.c CoCreateInstance
// Wine: dlls/combase/combase.c CoCreateInstance (CoCreateInstanceEx: REGDB_E_CLASSNOTREG for a class
// without a registered server)
#[win32_derive::dllexport]
pub fn CoCreateInstance(
    ctx: &mut Context,
    rclsid: u32,
    pUnkOuter: u32,
    dwClsContext: u32,
    riid: u32,
    ppv: u32,
) -> u32 /* HRESULT */ {
    const E_POINTER: u32 = 0x8000_4003;
    // Wine: dlls/combase/combase.c CoCreateInstance (no out-pointer: E_POINTER, checked first)
    if ppv == 0 {
        return E_POINTER;
    }
    // A 64-bit program's *ppv is 8 bytes: cleared whole here, so that the makers below, which
    // store the object's address (below 4 GB) or 0 in its low half, leave it whole.
    if ctx.cpu.long_mode() {
        crate::guest::write_ptr(ctx, ppv, 0);
    }
    let hr = create_class(ctx, rclsid, pUnkOuter, dwClsContext, riid, ppv);
    if hr & 0x8000_0000 != 0 {
        let class = crate::guest::bytes(&ctx.memory, rclsid, 16)
            .and_then(|b| <[u8; 16]>::try_from(b).ok())
            .map_or_else(String::new, |g| crate::faked::guid_text(&g));
        log::warn!("CoCreateInstance: class {class} refused, {hr:#010x}");
    }
    hr
}

/// CoCreateInstance's object, stored at `ppv` (which isn't NULL).
fn create_class(
    ctx: &mut Context,
    rclsid: u32,
    pUnkOuter: u32,
    dwClsContext: u32,
    riid: u32,
    ppv: u32,
) -> u32 {
    const REGDB_E_CLASSNOTREG: u32 = crate::com::REGDB_E_CLASSNOTREG;
    // Wine refuses a thread outside any apartment (CO_E_NOTINITIALIZED, unless an MTA gives it
    // the implicit one: tools/wineprobe/ole32_misccov.wine.txt "CoCreateInstance uninitialised:
    // 0x800401f0"); winapi makes the object anyway, so programs that never called CoInitialize
    // keep working. Reported: we do more than Wine.
    if apartments(|a| a.query(ctx.thread_id).0) != S_OK {
        crate::faked::faked!(
            kind: "differs",
            "ole32",
            "CoCreateInstance outside an apartment: Wine fails CO_E_NOTINITIALIZED, winapi creates"
        );
    }
    let clsid = read_guid(ctx, rclsid);
    // A class object the program registered comes first (issue 1342).
    // Wine: dlls/combase/combase.c CoCreateInstanceEx -> com_get_class_object
    // (com_get_registered_class_object before any server).
    let apartment = apartment_id(ctx.thread_id);
    if crate::ole32_inproc::is_registered(ctx, rclsid, apartment, dwClsContext)
        && let Some(hr) = crate::ole32_inproc::create_instance(
            ctx,
            rclsid,
            pUnkOuter,
            dwClsContext,
            riid,
            ppv,
            apartment,
        )
    {
        return hr;
    }
    let obj = match clsid {
        // provenance: wine-informed dlls/dsound/dsound_main.c DSCF_CreateInstance
        // Wine: CoCreateInstanceEx -> dsound's DSCF_CreateInstance: an outer unknown
        // CLASS_E_NOAGGREGATION; IUnknown, IDirectSound, (DirectSound8's class) IDirectSound8,
        // else E_NOINTERFACE.
        CLSID_DIRECTSOUND | CLSID_DIRECTSOUND8 if pUnkOuter != 0 => {
            ctx.memory.write::<u32>(ppv, 0);
            return 0x8004_0110; // CLASS_E_NOAGGREGATION
        }
        CLSID_DIRECTSOUND | CLSID_DIRECTSOUND8
            if !dsound_iid_ok(read_guid(ctx, riid), clsid == CLSID_DIRECTSOUND8) =>
        {
            ctx.memory.write::<u32>(ppv, 0);
            return 0x8000_4002; // E_NOINTERFACE
        }
        // Wine: dlls/dsound/duplex.c DSOUND_FullDuplexCreate, through the same factory.
        crate::dsound8::CLSID_DIRECTSOUNDFULLDUPLEX => {
            if pUnkOuter != 0 {
                ctx.memory.write::<u32>(ppv, 0);
                return 0x8004_0110; // CLASS_E_NOAGGREGATION
            }
            return crate::dsound8::full_duplex_create(ctx, riid, ppv);
        }
        // A layout without "dynamic dsound": refused, faked (com::try_new_object, issue 302).
        // DirectSound8's class makes a DirectSound8 object (its vtable has IDirectSound8's
        // methods), as DirectSoundCreate8 does. Was: an IDirectSound for both, so a program
        // calling VerifyCertification through it jumped past the vtable (dsound8.c).
        // Wine: dlls/dsound/dsound_main.c DSCF_CreateInstance -> IDirectSoundImpl_Create(.., TRUE)
        // provenance: wine-informed dlls/dsound/dsound_main.c DSCF_CreateInstance
        CLSID_DIRECTSOUND8 => match crate::dsound::try_create8(ctx) {
            Ok(obj) => obj,
            Err(hr) => {
                ctx.memory.write::<u32>(ppv, 0);
                return hr;
            }
        },
        CLSID_DIRECTSOUND => match crate::dsound::try_create(ctx) {
            Ok(obj) => obj,
            Err(hr) => {
                ctx.memory.write::<u32>(ppv, 0);
                return hr;
            }
        },
        // DirectSound's standard effects (dsdmo.rs), the DMOs IDirectSoundBuffer8::SetFX makes.
        // Wine: dlls/dsdmo/tests/dsdmo.c makes each through CoCreateInstance (in-process servers).
        _ if crate::dsdmo::is_class(ctx, rclsid) => {
            return crate::dsdmo::create_instance(ctx, rclsid, pUnkOuter, riid, ppv);
        }
        // Wine: dlls/dxdiagn/dxdiag_main.c DXDiagCF_CreateInstance -> DXDiag_CreateDXDiagProvider
        CLSID_DXDIAGPROVIDER => match crate::dxdiagn::create(ctx, riid) {
            Ok(obj) => obj,
            Err(hr) => {
                ctx.memory.write::<u32>(ppv, 0);
                return hr;
            }
        },
        // include/wbemcli.idl CLSID_WbemLocator.
        CLSID_WBEMLOCATOR => match crate::wbemprox::create(ctx, pUnkOuter, riid) {
            Ok(obj) => obj,
            Err(hr) => {
                ctx.memory.write::<u32>(ppv, 0);
                return hr;
            }
        },
        // Wine: dlls/dplayx/dpclassfactory.c IClassFactoryImpl_CreateInstance -> dplay_create,
        // dplobby_create
        crate::dplayx::CLSID_DIRECTPLAY | crate::dplayx::CLSID_DIRECTPLAYLOBBY => {
            let lobby = clsid == crate::dplayx::CLSID_DIRECTPLAYLOBBY;
            match crate::dplayx::create_instance(ctx, lobby, pUnkOuter, riid) {
                Ok(obj) => obj,
                Err(hr) => {
                    ctx.memory.write::<u32>(ppv, 0);
                    return hr;
                }
            }
        }
        // Wine: dlls/ddraw/main.c CF_CreateDirectDraw, CF_CreateDirectDrawClipper. A layout
        // without "dynamic ddraw" can't make the object: refused, faked (com::try_new_object).
        CLSID_DIRECTDRAW | CLSID_DIRECTDRAW7 | CLSID_DIRECTDRAWCLIPPER => {
            let hr = if clsid == CLSID_DIRECTDRAWCLIPPER {
                crate::ddraw::class_create_clipper(ctx, pUnkOuter, riid, ppv)
            } else {
                crate::ddraw::class_create_ddraw(ctx, pUnkOuter, riid, ppv)
            };
            if hr != 0 {
                ctx.memory.write::<u32>(ppv, 0);
            }
            return hr;
        }
        // Wine: dlls/shell32/shellole.c InterfaceTable (DllGetClassObject) -> IShellLink_Constructor
        // provenance: wine-informed dlls/shell32/shelllink.c IShellLink_Constructor
        crate::shelllink::CLSID_SHELLLINK => match crate::shelllink::create(ctx, pUnkOuter, riid) {
            Ok(obj) => obj,
            Err(hr) => {
                ctx.memory.write::<u32>(ppv, 0);
                return hr;
            }
        },
        _ => {
            // A class registered as an in-process server of one of the program's translated
            // modules (a game's own msxml3, ole32_inproc.rs).
            if let Some(hr) = crate::ole32_inproc::create_instance(
                ctx,
                rclsid,
                pUnkOuter,
                dwClsContext,
                riid,
                ppv,
                apartment,
            ) {
                return hr;
            }
            log::info!("CoCreateInstance: class {clsid:032x} not available");
            // A class Windows has (iids.rs) is a faked feature; others (A3D, EAX drivers
            // audio libraries probe for) aren't on a stock system either.
            let g: [u8; 16] = ctx.memory.read(rclsid);
            let known = crate::faked::guid_name(&g).is_some();
            crate::faked::hit_dyn(
                if known { "class" } else { "class-unknown" },
                "ole32",
                &format!(
                    "CoCreateInstance({}) refused (REGDB_E_CLASSNOTREG)",
                    crate::faked::guid_text(&g)
                ),
            );
            0
        }
    };
    ctx.memory.write::<u32>(ppv, obj);
    if obj == 0 {
        REGDB_E_CLASSNOTREG
    } else {
        0 /* S_OK */
    }
}

/// Whether dsound's class factory makes `iid`: IUnknown, IDirectSound, and IDirectSound8 from
/// DirectSound8's class.
fn dsound_iid_ok(iid: u128, ds8: bool) -> bool {
    const IID_IUNKNOWN: u128 = 0x00000000_0000_0000_c000_000000000046;
    const IID_IDIRECTSOUND: u128 = 0x279afa83_4981_11ce_a521_0020af0be560;
    const IID_IDIRECTSOUND8: u128 = 0xc50a7e93_f395_4834_9ef6_7fa99de50966;
    iid == IID_IUNKNOWN || iid == IID_IDIRECTSOUND || (ds8 && iid == IID_IDIRECTSOUND8)
}

// provenance: wine-informed dlls/combase/combase.c CoGetClassObject, com_get_class_object
/// CoGetClassObject: the class object of an in-process class: dsound's classes from its
/// DllGetClassObject (dsound8.rs); any other class isn't registered (REGDB_E_CLASSNOTREG, faked
/// for one Windows has).
// Wine: dlls/combase/combase.c CoGetClassObject -> com_get_class_object (NULL obj E_INVALIDARG,
// *obj = NULL first; the server's DllGetClassObject; none registered REGDB_E_CLASSNOTREG)
#[win32_derive::dllexport]
pub fn CoGetClassObject(
    ctx: &mut Context,
    rclsid: u32,
    dwClsContext: u32,
    _pServerInfo: u32,
    riid: u32,
    ppv: u32,
) -> u32 {
    const E_INVALIDARG: u32 = 0x8007_0057;
    const DSOUND_CLASSES: [u128; 5] = [
        CLSID_DIRECTSOUND,
        CLSID_DIRECTSOUND8,
        crate::dsound8::CLSID_DIRECTSOUNDFULLDUPLEX,
        0xb0210780_89cd_11d0_af08_00a0c925cd16, // CLSID_DirectSoundCapture
        0xe4bcac13_7f99_4908_9a8e_74e3bf24b6e1, // CLSID_DirectSoundCapture8
    ];
    if ppv == 0 {
        return E_INVALIDARG;
    }
    ctx.memory.write::<u32>(ppv, 0);
    // A class object the program registered comes first (issue 1342).
    // Wine: com_get_class_object (com_get_registered_class_object before any server)
    if let Some(hr) = crate::ole32_inproc::registered_class_object(
        ctx,
        rclsid,
        apartment_id(ctx.thread_id),
        dwClsContext,
        riid,
        ppv,
    ) {
        return hr;
    }
    let clsid = read_guid(ctx, rclsid);
    if DSOUND_CLASSES.contains(&clsid) {
        return crate::dsound8::get_class_object(ctx, rclsid, riid, ppv);
    }
    // A class registered as an in-process server of one of the program's translated modules.
    if let Some(hr) = crate::ole32_inproc::class_object(ctx, rclsid, dwClsContext, riid, ppv) {
        return hr;
    }
    let g: [u8; 16] = ctx.memory.read(rclsid);
    let known = crate::faked::guid_name(&g).is_some();
    crate::faked::hit_dyn(
        if known { "class" } else { "class-unknown" },
        "ole32",
        &format!(
            "CoGetClassObject({}) refused (REGDB_E_CLASSNOTREG)",
            crate::faked::guid_text(&g)
        ),
    );
    crate::com::REGDB_E_CLASSNOTREG
}

/// A GUID as the number its usual text form spells (Data1-Data2-Data3-Data4).
fn read_guid(ctx: &Context, addr: u32) -> u128 {
    let data1 = ctx.memory.read::<u32>(addr) as u128;
    let data2 = ctx.memory.read::<u16>(addr + 4) as u128;
    let data3 = ctx.memory.read::<u16>(addr + 6) as u128;
    let data4 = u64::from_be_bytes(ctx.memory[addr + 8..][..8].try_into().unwrap()) as u128;
    data1 << 96 | data2 << 80 | data3 << 64 | data4
}

#[win32_derive::dllexport]
pub fn CoCreateGuid(ctx: &mut Context, pguid: u32) -> u32 /* HRESULT */ {
    // A version-4-shaped GUID from the clock; uniqueness within a run is all that's needed.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = host::host().time_ns();
    let mut x = t ^ (n.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    for i in 0..4 {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ctx.memory.write::<u32>(pguid + 4 * i, (x >> 32) as u32);
    }
    0 // S_OK
}

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

const CO_E_CLASSSTRING: u32 = 0x8004_01f3;

/// The value of a hex digit (0-9, a-f, A-F), else None.
fn hex_digit(c: u16) -> Option<u8> {
    char::from_u32(u32::from(c))
        .and_then(|c| c.to_digit(16))
        .and_then(|d| u8::try_from(d).ok())
}

/// Parse "{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}" (exactly that: the terminator right after
/// the brace) into `guid` (its 16 bytes as stored), field by field in place: a field is zeroed
/// when its first digit is due and each digit shifted in, so a string that goes wrong leaves
/// the fields before it whole, the failing one partly parsed and those after it untouched (as
/// Wine's tests/compobj.c test_CLSIDFromString observes on Windows). `ch(i)` is the string's
/// character i (None past the readable memory). Text not starting with '{' zeroes the GUID.
fn parse_guid(ch: &mut dyn FnMut(usize) -> Option<u16>, guid: &mut [u8; 16]) -> bool {
    if ch(0) != Some(u16::from(b'{')) {
        *guid = [0; 16];
        return false;
    }
    let dash = Some(u16::from(b'-'));
    // Data1 (4 bytes at 0), Data2 (2 at 4), Data3 (2 at 6): little-endian numbers, each
    // followed by a dash.
    let mut at = 1;
    for (offset, len) in [(0usize, 4usize), (4, 2), (6, 2)] {
        let mut v: u32 = 0;
        let store = |v: u32, guid: &mut [u8; 16]| {
            for (i, b) in v.to_le_bytes().iter().take(len).enumerate() {
                if let Some(d) = guid.get_mut(offset.saturating_add(i)) {
                    *d = *b;
                }
            }
        };
        store(0, guid);
        for _ in 0..len.saturating_mul(2) {
            let Some(d) = ch(at).and_then(hex_digit) else {
                return false;
            };
            v = v.wrapping_shl(4) | u32::from(d);
            store(v, guid);
            at = at.saturating_add(1);
        }
        if ch(at) != dash {
            return false;
        }
        at = at.saturating_add(1);
    }
    // Data4: eight bytes of two digits each, a dash after the second.
    for i in 0..8usize {
        if i == 2 {
            if ch(at) != dash {
                return false;
            }
            at = at.saturating_add(1);
        }
        let (Some(hi), Some(lo)) = (
            ch(at).and_then(hex_digit),
            ch(at.saturating_add(1)).and_then(hex_digit),
        ) else {
            return false;
        };
        if let Some(b) = guid.get_mut(i.saturating_add(8)) {
            *b = hi << 4 | lo;
        }
        at = at.saturating_add(2);
    }
    ch(at) == Some(u16::from(b'}')) && ch(at.saturating_add(1)) == Some(0)
}

/// The CLSID registered for a ProgID: <progid>\CLSID's default value under HKEY_CLASSES_ROOT,
/// a GUID in braces. HKEY_CLASSES_ROOT is a view of HKEY_CURRENT_USER\Software\Classes over
/// HKEY_LOCAL_MACHINE\Software\Classes (where installers register classes), so those are
/// looked in: HKCU, then keys written through HKCR (the registry's own HKCR tree here), then
/// HKLM. None when it is missing or isn't a braced GUID.
// Wine: dlls/combase/combase.c clsid_from_string_reg, open_classes_key
fn clsid_from_progid(progid: &[u16]) -> Option<[u8; 16]> {
    const HKEY_CLASSES_ROOT: u32 = 0x8000_0000;
    const HKEY_CURRENT_USER: u32 = 0x8000_0001;
    const HKEY_LOCAL_MACHINE: u32 = 0x8000_0002;
    let name = String::from_utf16(progid).ok()?;
    let value = [
        (
            HKEY_CURRENT_USER,
            format!("Software\\Classes\\{name}\\CLSID"),
        ),
        // (Keys a program wrote through HKEY_CLASSES_ROOT itself are kept in the registry's own
        // HKCR tree here; on Windows they land in the merged view above HKLM's, so they are
        // looked at before HKLM.)
        (HKEY_CLASSES_ROOT, format!("{name}\\CLSID")),
        (
            HKEY_LOCAL_MACHINE,
            format!("Software\\Classes\\{name}\\CLSID"),
        ),
    ]
    .iter()
    .find_map(|(root, key)| crate::advapi32::registry_string(*root, key, ""))?;
    let text: Vec<u16> = value.encode_utf16().collect();
    let mut guid = [0u8; 16];
    let mut ch = |i: usize| Some(text.get(i).copied().unwrap_or(0));
    parse_guid(&mut ch, &mut guid).then_some(guid)
}

/// CLSIDFromString: a NULL CLSID pointer is E_INVALIDARG; a NULL string is CLSID_NULL and
/// S_OK; a GUID in braces is parsed (parse_guid). Anything else is looked up as a ProgID
/// (HKEY_CLASSES_ROOT\<progid>\CLSID, through clsid_from_progid's HKCU, HKCR, HKLM order: S_OK
/// and its CLSID when registered); otherwise
/// CO_E_CLASSSTRING, with the CLSID as the failed parse left it. Only what the registry here
/// holds (THESEUS_REGISTRY, keys the run created) is found: no ProgID is registered by default,
/// as Wine's own classes are (faked, for strings that aren't a braced GUID).
// provenance: wine-informed dlls/combase/combase.c CLSIDFromString
// Wine: dlls/combase/combase.c CLSIDFromString, guid_from_string, clsid_from_string_reg
#[win32_derive::dllexport]
pub fn CLSIDFromString(ctx: &mut Context, lpsz: u32, pclsid: u32) -> u32 {
    /// A ProgID is shorter than this (a registry key name is at most 255 characters).
    const MAX_PROGID: usize = 256;
    if pclsid == 0 {
        return E_INVALIDARG;
    }
    let Some(mut guid) =
        crate::guest::bytes(&ctx.memory, pclsid, 16).and_then(|b| <[u8; 16]>::try_from(b).ok())
    else {
        return E_INVALIDARG;
    };
    if lpsz == 0 {
        crate::guest::write_bytes(&mut ctx.memory, pclsid, &[0; 16]);
        return S_OK;
    }
    let mem = &ctx.memory;
    let mut ch = |i: usize| {
        let off = u32::try_from(i).ok()?.checked_mul(2)?;
        let b = crate::guest::bytes(mem, lpsz.checked_add(off)?, 2)?;
        Some(u16::from_le_bytes(<[u8; 2]>::try_from(b).ok()?))
    };
    let braced = ch(0) == Some(u16::from(b'{'));
    let ok = parse_guid(&mut ch, &mut guid);
    // The string, for the ProgID lookup: up to its terminator. Unreadable is a bad pointer;
    // longer than a key name can be, or empty, is no ProgID (not looked up).
    let mut text = Vec::new();
    let mut readable = true;
    if !ok {
        for i in 0..=MAX_PROGID {
            match ch(i) {
                None => {
                    readable = false;
                    break;
                }
                Some(0) => break,
                Some(c) => text.push(c),
            }
        }
    }
    crate::guest::write_bytes(&mut ctx.memory, pclsid, &guid);
    if ok {
        return S_OK;
    }
    if !readable {
        crate::guest::bad_pointer("CLSIDFromString", lpsz);
        return CO_E_CLASSSTRING;
    }
    if text.is_empty() || text.len() >= MAX_PROGID {
        return CO_E_CLASSSTRING;
    }
    if let Some(found) = clsid_from_progid(&text) {
        crate::guest::write_bytes(&mut ctx.memory, pclsid, &found);
        return S_OK;
    }
    if !braced {
        crate::faked::faked!(
            "ole32",
            "CLSIDFromString: a ProgID not in the registry here (no classes registered): CO_E_CLASSSTRING"
        );
    }
    CO_E_CLASSSTRING
}

/// IID_IRunnableObject {00000126-0000-0000-C000-000000000046}, as stored.
const IID_IRUNNABLEOBJECT: [u8; 16] = [0x26, 0x01, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];

/// Call method `slot` of the guest COM object `obj` (stdcall, `obj` first); None when its
/// vtable or the method can't be read, or the method isn't code (where Windows and Wine fault
/// in the call: faked).
pub fn guest_method(ctx: &mut Context, obj: u32, slot: u32, args: &[u32]) -> Option<u32> {
    let r = try_guest_method(ctx, obj, slot, args);
    if r.is_none() {
        crate::faked::faked!(
            kind: "refused",
            "ole32",
            "a COM object whose vtable or method isn't readable code: the call fails (Windows faults)"
        );
    }
    r
}

fn try_guest_method(ctx: &mut Context, obj: u32, slot: u32, args: &[u32]) -> Option<u32> {
    let method = crate::com::program_method(ctx, obj, slot)?;
    let mut all = vec![obj];
    all.extend_from_slice(args);
    // A slot that isn't code (NULL, or data) is None, not a panic.
    let f = ctx.try_indirect32(method)?;
    Some(ctx.call_guest(f, &all))
}

/// An argument of a method of the program's that takes an 8-byte value by value.
#[derive(Clone, Copy)]
pub(crate) enum Arg {
    /// Anything of 32 bits or fewer, a handle or an address.
    Word(u32),
    /// ULARGE_INTEGER, POINTL: two words on x86, low first, and one slot on x64.
    Quad(u64),
}

impl Arg {
    pub(crate) fn word(self) -> u32 {
        match self {
            Arg::Word(v) => v,
            Arg::Quad(v) => v as u32,
        }
    }

    pub(crate) fn quad(self) -> u64 {
        match self {
            Arg::Word(v) => v.into(),
            Arg::Quad(v) => v,
        }
    }
}

/// The arguments of a method whose last is preceded by a POINTL passed as its two words, x
/// first (IDropTarget's DragEnter, DragOver and Drop: ..., pt, pdwEffect).
pub(crate) fn pointl_before_last(args: &[u32]) -> Vec<Arg> {
    match args {
        [before @ .., x, y, last] => {
            let pt = crate::point_arg(*x as i32, *y as i32);
            let before = before.iter().map(|&v| Arg::Word(v));
            before.chain([Arg::Quad(pt), Arg::Word(*last)]).collect()
        }
        _ => args.iter().map(|&v| Arg::Word(v)).collect(),
    }
}

/// `guest_method` for a method with 8-byte arguments.
pub(crate) fn guest_method_args(
    ctx: &mut Context,
    obj: u32,
    slot: u32,
    args: &[Arg],
) -> Option<u32> {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let f = crate::com::program_method(ctx, obj, slot).and_then(|m| ctx.try_indirect32(m));
        if let Some(f) = f {
            let mut all = vec![u64::from(obj)];
            all.extend(args.iter().map(|a| a.quad()));
            ctx.call_x64(f, &all);
            return Some(ctx.cpu64.regs.rax as u32);
        }
        // guest_method finds the same and says so.
        return guest_method(ctx, obj, slot, &[]);
    }
    let mut words = Vec::with_capacity(args.len().saturating_mul(2));
    for arg in args {
        match *arg {
            Arg::Word(v) => words.push(v),
            Arg::Quad(v) => words.extend([v as u32, (v >> 32) as u32]),
        }
    }
    guest_method(ctx, obj, slot, &words)
}

/// OleRun: asks the object for IRunnableObject; one that doesn't have it is already running
/// (S_OK); otherwise its Run(NULL)'s result, the interface released. A NULL object, or one
/// whose vtable can't be read, is E_INVALIDARG (Wine would fault on it).
// provenance: wine-informed dlls/ole32/ole2.c OleRun
// Wine: dlls/ole32/ole2.c OleRun
#[win32_derive::dllexport]
pub fn OleRun(ctx: &mut Context, pUnknown: u32) -> u32 {
    const QUERY_INTERFACE: u32 = 0;
    const RELEASE: u32 = 2;
    /// IRunnableObject: QueryInterface, AddRef, Release, GetRunningClass, Run.
    const RUN: u32 = 4;
    if pUnknown == 0 {
        crate::faked::faked!(
            kind: "refused",
            "ole32",
            "OleRun(NULL): E_INVALIDARG (Wine faults)"
        );
        return E_INVALIDARG;
    }
    // The IID and the out pointer live below the guest's stack pointer while QueryInterface
    // runs (call_guest pushes its arguments under them).
    let esp = ctx.cpu.regs.esp;
    let scratch = esp.wrapping_sub(32);
    let (iid, out) = (scratch, scratch.wrapping_add(16));
    let mut data = IID_IRUNNABLEOBJECT.to_vec();
    data.extend_from_slice(&[0; 4]);
    if !crate::guest::write_bytes(&mut ctx.memory, iid, &data) {
        return E_INVALIDARG;
    }
    ctx.cpu.regs.esp = scratch;
    let hr = guest_method(ctx, pUnknown, QUERY_INTERFACE, &[iid, out]);
    let runnable = crate::guest::bytes(&ctx.memory, out, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes);
    ctx.cpu.regs.esp = esp;
    let Some(hr) = hr else {
        return E_INVALIDARG;
    };
    if hr & 0x8000_0000 != 0 || runnable == 0 {
        return S_OK; // Wine: "Appears to return no error."
    }
    let run = guest_method(ctx, runnable, RUN, &[0]).unwrap_or(E_INVALIDARG);
    guest_method(ctx, runnable, RELEASE, &[]);
    run
}

/// CoInitializeEx: enter the thread's apartment of `dwCoInit`'s model (Apartments).
// Wine: dlls/combase/combase.c CoInitializeEx
#[win32_derive::dllexport]
pub fn CoInitializeEx(ctx: &mut Context, _pvReserved: u32, dwCoInit: u32) -> u32 {
    revoke_ended(ctx);
    apartments(|a| a.enter(ctx.thread_id, dwCoInit))
}

// The task allocator: the process heap, as Wine's IMalloc (no IMallocSpy here).

/// CoTaskMemAlloc: a block of the process heap.
// provenance: wine-informed dlls/combase/malloc.c allocator_Alloc
// Wine: dlls/combase/malloc.c allocator_Alloc (HeapAlloc(GetProcessHeap()))
#[win32_derive::dllexport]
pub fn CoTaskMemAlloc(ctx: &mut Context, #[size_t] cb: u32) -> u32 {
    let heap = crate::kernel32::GetProcessHeap(ctx);
    crate::kernel32::HeapAlloc(ctx, heap, crate::kernel32::HEAP_FLAGS::empty(), cb)
}

/// CoTaskMemRealloc: NULL allocates, a size of 0 frees (NULL), else HeapReAlloc.
// provenance: wine-informed dlls/combase/malloc.c allocator_Realloc
// Wine: dlls/combase/malloc.c allocator_Realloc
#[win32_derive::dllexport]
pub fn CoTaskMemRealloc(ctx: &mut Context, pv: u32, #[size_t] cb: u32) -> u32 {
    let heap = crate::kernel32::GetProcessHeap(ctx);
    let none = crate::kernel32::HEAP_FLAGS::empty();
    if pv == 0 {
        return crate::kernel32::HeapAlloc(ctx, heap, none, cb);
    }
    if cb == 0 {
        crate::kernel32::HeapFree(ctx, heap, 0, crate::Ptr::new(pv));
        return 0;
    }
    crate::kernel32::HeapReAlloc(ctx, heap, none, crate::Ptr::new(pv), cb)
}

/// CoTaskMemFree: back to the process heap; NULL does nothing.
// provenance: wine-informed dlls/combase/malloc.c allocator_Free
// Wine: dlls/combase/malloc.c allocator_Free
#[win32_derive::dllexport]
pub fn CoTaskMemFree(ctx: &mut Context, pv: u32) {
    if pv == 0 {
        return;
    }
    let heap = crate::kernel32::GetProcessHeap(ctx);
    crate::kernel32::HeapFree(ctx, heap, 0, crate::Ptr::new(pv));
}

/// CLSIDFromProgID: looks up `lpszProgID` in the registry (`HKCU\Software\Classes`, `HKCR`,
/// `HKLM\Software\Classes`) via `clsid_from_progid`. NULL arguments return `E_INVALIDARG`;
/// an unregistered ProgID zeroes `*lpclsid` and returns `CO_E_CLASSSTRING`.
// provenance: wine-informed dlls/combase/combase.c CLSIDFromProgID
// Wine: dlls/combase/combase.c CLSIDFromProgID
#[win32_derive::dllexport]
pub fn CLSIDFromProgID(ctx: &mut Context, lpszProgID: u32, lpclsid: u32) -> u32 {
    const MAX_PROGID: usize = 256;
    if lpszProgID == 0 || lpclsid == 0 {
        return E_INVALIDARG;
    }
    if crate::guest::user_bytes(&ctx.memory, lpclsid, 16).is_none() {
        return E_INVALIDARG;
    }
    let mut text = Vec::new();
    let mut readable = true;
    for i in 0..=MAX_PROGID {
        let ch = u32::try_from(i)
            .ok()
            .and_then(|n| n.checked_mul(2))
            .and_then(|off| lpszProgID.checked_add(off))
            .and_then(|addr| crate::guest::user_bytes(&ctx.memory, addr, 2))
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map(u16::from_le_bytes);
        match ch {
            None => {
                readable = false;
                break;
            }
            Some(0) => break,
            Some(c) => text.push(c),
        }
    }
    if !readable {
        crate::guest::bad_pointer("CLSIDFromProgID", lpszProgID);
        crate::guest::write_user(&mut ctx.memory, lpclsid, &[0; 16]);
        return CO_E_CLASSSTRING;
    }
    if !text.is_empty()
        && text.len() < MAX_PROGID
        && let Some(found) = clsid_from_progid(&text)
    {
        crate::guest::write_user(&mut ctx.memory, lpclsid, &found);
        return S_OK;
    }
    crate::guest::write_user(&mut ctx.memory, lpclsid, &[0; 16]);
    if !text.is_empty() {
        crate::faked::faked!(
            "ole32",
            "CLSIDFromProgID: ProgID not in the registry here: CO_E_CLASSSTRING"
        );
    }
    CO_E_CLASSSTRING
}

/// CLSIDFromProgIDEx: delegates to `CLSIDFromProgID`.
// provenance: wine-informed dlls/combase/combase.c CLSIDFromProgIDEx
// Wine: dlls/combase/combase.c CLSIDFromProgIDEx
#[win32_derive::dllexport]
pub fn CLSIDFromProgIDEx(ctx: &mut Context, lpszProgID: u32, lpclsid: u32) -> u32 {
    CLSIDFromProgID(ctx, lpszProgID, lpclsid)
}

/// StringFromCLSID: allocates a 39-character UTF-16 braced GUID string via `CoTaskMemAlloc`
/// and writes its address to `*lplpsz`.
// provenance: wine-informed dlls/combase/combase.c StringFromCLSID
// Wine: dlls/combase/combase.c StringFromCLSID (CoTaskMemAlloc(39 * sizeof(WCHAR)) + StringFromGUID2)
#[win32_derive::dllexport]
pub fn StringFromCLSID(ctx: &mut Context, rclsid: u32, lplpsz: u32) -> u32 {
    const CHARS_IN_GUID: u32 = 39;
    const E_OUTOFMEMORY: u32 = 0x8007_000e;
    if rclsid == 0 || lplpsz == 0 {
        return E_INVALIDARG;
    }
    if crate::guest::user_bytes(&ctx.memory, rclsid, 16).is_none() {
        crate::guest::bad_pointer("StringFromCLSID", rclsid);
        return E_INVALIDARG;
    }
    let buf = CoTaskMemAlloc(ctx, CHARS_IN_GUID.wrapping_mul(2));
    if buf == 0 {
        crate::guest::write_ptr(ctx, lplpsz, 0);
        return E_OUTOFMEMORY;
    }
    StringFromGUID2(ctx, rclsid, buf, CHARS_IN_GUID as i32);
    if !crate::guest::write_ptr(ctx, lplpsz, buf.into()) {
        CoTaskMemFree(ctx, buf);
        crate::guest::bad_pointer("StringFromCLSID", lplpsz);
        return E_INVALIDARG;
    }
    S_OK
}

/// Per-apartment external strong lock counts: apartment_id -> (pUnk -> count).
static EXTERNAL_LOCKS: std::sync::Mutex<
    Option<crate::fxhash::FxHashMap<u64, crate::fxhash::FxHashMap<u32, u32>>>,
> = std::sync::Mutex::new(None);

/// CoLockObjectExternal: adds or removes an external strong reference on `pUnk` for the
/// current COM apartment. Outside any apartment returns `CO_E_NOTINITIALIZED`.
/// Note: `fLastUnlockReleases` controls stub-manager teardown on Windows when the final external
/// lock is removed; winapi has no cross-apartment stub manager, so each unlock releases one
/// strong reference held by this apartment.
// provenance: wine-informed dlls/combase/combase.c CoLockObjectExternal
// Wine: dlls/combase/combase.c CoLockObjectExternal (CO_E_NOTINITIALIZED outside apartment;
// AddRef on lock, Release on unlock when locked)
#[win32_derive::dllexport]
pub fn CoLockObjectExternal(
    ctx: &mut Context,
    pUnk: u32,
    fLock: u32,
    fLastUnlockReleases: u32,
) -> u32 {
    if pUnk == 0 {
        return E_INVALIDARG;
    }
    let Some(apt) = apartment_id(ctx.thread_id) else {
        return CO_E_NOTINITIALIZED;
    };
    if fLock != 0 {
        if guest_method(ctx, pUnk, 1, &[]).is_some() {
            let mut g = EXTERNAL_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
            let map = g.get_or_insert_with(Default::default);
            let entry = map.entry(apt).or_default().entry(pUnk).or_insert(0);
            *entry = entry.saturating_add(1);
        }
    } else {
        if fLastUnlockReleases == 0 {
            crate::faked::faked!(
                kind: "flag",
                "ole32",
                "CoLockObjectExternal: fLastUnlockReleases=FALSE ignored on unlock (no stub manager)"
            );
        }
        let should_release = {
            let mut g = EXTERNAL_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
            let map = g.get_or_insert_with(Default::default);
            if let Some(apt_locks) = map.get_mut(&apt) {
                match apt_locks.get_mut(&pUnk) {
                    Some(n) if *n > 0 => {
                        *n = n.saturating_sub(1);
                        if *n == 0 {
                            apt_locks.remove(&pUnk);
                        }
                        if apt_locks.is_empty() {
                            map.remove(&apt);
                        }
                        true
                    }
                    _ => false,
                }
            } else {
                false
            }
        };
        if should_release {
            guest_method(ctx, pUnk, 2, &[]);
        }
    }
    S_OK
}

/// CoFreeUnusedLibraries: unloads idle in-process COM servers (none unloaded here).
// provenance: wine-informed dlls/combase/combase.c CoFreeUnusedLibraries
// Wine: dlls/combase/combase.c CoFreeUnusedLibraries -> CoFreeUnusedLibrariesEx(INFINITE, 0)
#[win32_derive::dllexport]
pub fn CoFreeUnusedLibraries(ctx: &mut Context) {
    CoFreeUnusedLibrariesEx(ctx, u32::MAX, 0);
}

/// CoFreeUnusedLibrariesEx: unloads idle in-process COM servers past `dwUnloadDelay`.
// provenance: wine-informed dlls/combase/combase.c CoFreeUnusedLibrariesEx
// Wine: dlls/combase/combase.c CoFreeUnusedLibrariesEx
#[win32_derive::dllexport]
pub fn CoFreeUnusedLibrariesEx(_ctx: &mut Context, _dwUnloadDelay: u32, _dwReserved: u32) {
    crate::faked::faked!(
        "ole32",
        "CoFreeUnusedLibrariesEx: in-process COM server DLLs are not unloaded"
    );
}

/// StringFromGUID2: "{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}" as UTF-16; its length with the NUL
/// (39), or 0 if `cchMax` is too small.
// Wine: dlls/combase/combase.c StringFromGUID2 (uppercase hex; cmax < CHARS_IN_GUID: 0, nothing
// written)
#[win32_derive::dllexport]
pub fn StringFromGUID2(ctx: &mut Context, rguid: u32, lpsz: u32, cchMax: i32) -> i32 {
    let g: [u8; 16] = ctx.memory.read(rguid);
    let d1 = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
    let d2 = u16::from_le_bytes([g[4], g[5]]);
    let d3 = u16::from_le_bytes([g[6], g[7]]);
    let s = format!(
        "{{{d1:08X}-{d2:04X}-{d3:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]
    );
    if cchMax < s.len() as i32 + 1 {
        return 0;
    }
    for (i, c) in s.encode_utf16().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u16>(lpsz + 2 * i as u32, c);
    }
    s.len() as i32 + 1
}

// Wine: dlls/combase/hglobalstream.c CreateStreamOnHGlobal (the stream: ole32_stg.rs)
#[win32_derive::dllexport]
pub fn CreateStreamOnHGlobal(
    ctx: &mut Context,
    hGlobal: u32,
    fDeleteOnRelease: bool,
    ppstm: u32,
) -> u32 {
    let hr = crate::ole32_stg::create_stream_on_hglobal(ctx, hGlobal, fDeleteOnRelease, ppstm);
    if hr == crate::com::REGDB_E_CLASSNOTREG {
        // A layout without "dynamic ole32_stg" can't make the object (Wine would).
        crate::faked::faked!(
            kind: "refused",
            "ole32",
            "CreateStreamOnHGlobal: no \"dynamic ole32_stg\" in the layout: REGDB_E_CLASSNOTREG"
        );
    }
    hr
}

// Wine: dlls/combase/hglobalstream.c GetHGlobalFromStream (not an HGLOBAL stream, or NULL
// arguments: E_INVALIDARG, *phglobal = 0 when it can be written)
#[win32_derive::dllexport]
pub fn GetHGlobalFromStream(ctx: &mut Context, pstm: u32, phglobal: u32) -> u32 {
    let r = crate::ole32_stg::get_hglobal_from_stream(ctx, pstm, phglobal);
    if phglobal != 0 {
        crate::guest::write_ptr(ctx, phglobal, r.unwrap_or(0).into());
    }
    r.err().unwrap_or(0)
}

// Wine: dlls/coml2/memlockbytes.c CreateILockBytesOnHGlobal (the object: ole32_stg.rs)
#[win32_derive::dllexport]
pub fn CreateILockBytesOnHGlobal(
    ctx: &mut Context,
    hGlobal: u32,
    fDeleteOnRelease: bool,
    pplkbyt: u32,
) -> u32 {
    let hr =
        crate::ole32_stg::create_ilockbytes_on_hglobal(ctx, hGlobal, fDeleteOnRelease, pplkbyt);
    if hr == crate::com::REGDB_E_CLASSNOTREG {
        // A layout without "dynamic ole32_stg" can't make the object (Wine would).
        crate::faked::faked!(
            kind: "refused",
            "ole32",
            "CreateILockBytesOnHGlobal: no \"dynamic ole32_stg\" in the layout: REGDB_E_CLASSNOTREG"
        );
    }
    hr
}

// Wine: dlls/coml2/memlockbytes.c GetHGlobalFromILockBytes: ours, its HGLOBAL (0: E_INVALIDARG);
// another ILockBytes, a new GMEM_MOVEABLE | GMEM_SHARE HGLOBAL of its Stat size filled by ReadAt.
#[win32_derive::dllexport]
pub fn GetHGlobalFromILockBytes(ctx: &mut Context, plkbyt: u32, phglobal: u32) -> u32 {
    const E_INVALIDARG: u32 = 0x8007_0057;
    if phglobal == 0 {
        return E_INVALIDARG;
    }
    crate::guest::write_ptr(ctx, phglobal, 0);
    if let Some(h) = crate::ole32_stg::hglobal_of_lockbytes(plkbyt) {
        crate::guest::write_ptr(ctx, phglobal, h.into());
        return if h == 0 { E_INVALIDARG } else { 0 };
    }
    // ILockBytes::Stat (slot 9, STATFLAG_NONAME) then ReadAt (slot 3) of the whole. STATSTG is
    // 72 bytes with cbSize at 8, or 80 with cbSize at 16 for a 64-bit program (its pwcsName is
    // 8 bytes); ReadAt's count goes after it.
    let (cb_size, len) = if ctx.cpu.long_mode() {
        (16, 80)
    } else {
        (8, 72)
    };
    let st = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, len + 4);
    let hr = guest_method(ctx, plkbyt, 9, &[st, 1]).unwrap_or(0x8000_4005);
    let size = ctx.memory.read::<u32>(st.wrapping_add(cb_size));
    let mut out = hr;
    if hr == 0 {
        let h = crate::kernel32::GlobalAlloc(ctx, crate::kernel32::GMEM::MOVEABLE, size);
        if h == 0 {
            out = E_INVALIDARG;
        } else {
            crate::guest::write_ptr(ctx, phglobal, h.into());
            let p = crate::kernel32::GlobalLock(ctx, h);
            let count = st.wrapping_add(len);
            let args = [
                Arg::Quad(0),
                Arg::Word(p),
                Arg::Word(size),
                Arg::Word(count),
            ];
            out = guest_method_args(ctx, plkbyt, 3, &args).unwrap_or(0x8000_4005);
            crate::kernel32::GlobalUnlock(ctx, h);
        }
    }
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, st);
    out
}

// Wine: dlls/coml2/storage32.c WriteClassStm (NULL arguments E_INVALIDARG; IStream::Write of the
// 16 bytes)
#[win32_derive::dllexport]
pub fn WriteClassStm(ctx: &mut Context, pStm: u32, rclsid: u32) -> u32 {
    if pStm == 0 || rclsid == 0 {
        return 0x8007_0057;
    }
    crate::ole32_stg::stream_write(ctx, pStm, rclsid, 16, 0)
}

// Wine: dlls/ole32/storage32.c StgCreateDocfile (the storage: ole32_stg/storage.rs)
#[win32_derive::dllexport]
pub fn StgCreateDocfile(
    ctx: &mut Context,
    pwcsName: u32,
    grfMode: u32,
    reserved: u32,
    ppstgOpen: u32,
) -> u32 {
    let hr =
        crate::ole32_stg::storage::stg_create_docfile(ctx, pwcsName, grfMode, reserved, ppstgOpen);
    if hr == crate::com::REGDB_E_CLASSNOTREG {
        // A layout without "dynamic ole32_stg" can't make the storage (Wine would).
        crate::faked::faked!(
            kind: "refused",
            "ole32",
            "StgCreateDocfile: no \"dynamic ole32_stg\" in the layout: REGDB_E_CLASSNOTREG"
        );
    }
    hr
}

// Wine: dlls/ole32/storage32.c StgCreateStorageEx (ole32_stg/storage.rs)
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport]
pub fn StgCreateStorageEx(
    ctx: &mut Context,
    pwcsName: u32,
    grfMode: u32,
    stgfmt: u32,
    grfAttrs: u32,
    pStgOptions: u32,
    reserved: u32,
    riid: u32,
    ppObjectOpen: u32,
) -> u32 {
    let hr = crate::ole32_stg::storage::stg_create_storage_ex(
        ctx,
        pwcsName,
        grfMode,
        stgfmt,
        grfAttrs,
        pStgOptions,
        reserved,
        riid,
        ppObjectOpen,
    );
    if hr == crate::com::REGDB_E_CLASSNOTREG {
        crate::faked::faked!(
            kind: "refused",
            "ole32",
            "StgCreateStorageEx: no \"dynamic ole32_stg\" in the layout: REGDB_E_CLASSNOTREG"
        );
    }
    hr
}

// Wine: dlls/ole32/storage32.c StgOpenStorageEx (ole32_stg/storage.rs)
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport]
pub fn StgOpenStorageEx(
    ctx: &mut Context,
    pwcsName: u32,
    grfMode: u32,
    stgfmt: u32,
    grfAttrs: u32,
    pStgOptions: u32,
    reserved: u32,
    riid: u32,
    ppObjectOpen: u32,
) -> u32 {
    let hr = crate::ole32_stg::storage::stg_open_storage_ex(
        ctx,
        pwcsName,
        grfMode,
        stgfmt,
        grfAttrs,
        pStgOptions,
        reserved,
        riid,
        ppObjectOpen,
    );
    if hr == crate::com::REGDB_E_CLASSNOTREG {
        crate::faked::faked!(
            kind: "refused",
            "ole32",
            "StgOpenStorageEx: no \"dynamic ole32_stg\" in the layout: REGDB_E_CLASSNOTREG"
        );
    }
    hr
}

// Wine: dlls/ole32/storage32.c StgOpenStorage (the storage: ole32_stg/storage.rs)
#[win32_derive::dllexport]
pub fn StgOpenStorage(
    ctx: &mut Context,
    pwcsName: u32,
    pstgPriority: u32,
    grfMode: u32,
    snbExclude: u32,
    reserved: u32,
    ppstgOpen: u32,
) -> u32 {
    let hr = crate::ole32_stg::storage::stg_open_storage(
        ctx,
        pwcsName,
        pstgPriority,
        grfMode,
        snbExclude,
        reserved,
        ppstgOpen,
    );
    if hr == crate::com::REGDB_E_CLASSNOTREG {
        // A layout without "dynamic ole32_stg" can't make the storage (Wine would).
        crate::faked::faked!(
            kind: "refused",
            "ole32",
            "StgOpenStorage: no \"dynamic ole32_stg\" in the layout: REGDB_E_CLASSNOTREG"
        );
    }
    hr
}

// Wine: dlls/ole32/storage32.c StgCreateDocfileOnILockBytes (ole32_stg/storage.rs)
#[win32_derive::dllexport]
pub fn StgCreateDocfileOnILockBytes(
    ctx: &mut Context,
    plkbyt: u32,
    grfMode: u32,
    reserved: u32,
    ppstgOpen: u32,
) -> u32 {
    let hr = crate::ole32_stg::storage::stg_create_docfile_on_ilockbytes(
        ctx, plkbyt, grfMode, reserved, ppstgOpen,
    );
    if hr == crate::com::REGDB_E_CLASSNOTREG {
        // A layout without "dynamic ole32_stg" can't make the storage (Wine would).
        crate::faked::faked!(
            kind: "refused",
            "ole32",
            "StgCreateDocfileOnILockBytes: no \"dynamic ole32_stg\" in the layout: REGDB_E_CLASSNOTREG"
        );
    }
    hr
}

// Wine: dlls/ole32/storage32.c StgOpenStorageOnILockBytes (ole32_stg/storage.rs)
#[win32_derive::dllexport]
pub fn StgOpenStorageOnILockBytes(
    ctx: &mut Context,
    plkbyt: u32,
    pstgPriority: u32,
    grfMode: u32,
    snbExclude: u32,
    reserved: u32,
    ppstgOpen: u32,
) -> u32 {
    let hr = crate::ole32_stg::storage::stg_open_storage_on_ilockbytes(
        ctx,
        plkbyt,
        pstgPriority,
        grfMode,
        snbExclude,
        reserved,
        ppstgOpen,
    );
    if hr == crate::com::REGDB_E_CLASSNOTREG {
        // A layout without "dynamic ole32_stg" can't make the storage (Wine would).
        crate::faked::faked!(
            kind: "refused",
            "ole32",
            "StgOpenStorageOnILockBytes: no \"dynamic ole32_stg\" in the layout: REGDB_E_CLASSNOTREG"
        );
    }
    hr
}

// Wine: dlls/coml2/storage32.c StgIsStorageFile (not opened STG_E_FILENOTFOUND; the signature
// S_OK, else S_FALSE)
#[win32_derive::dllexport]
pub fn StgIsStorageFile(ctx: &mut Context, fn_: u32) -> u32 {
    crate::ole32_stg::storage::stg_is_storage_file(ctx, fn_)
}

// Wine: dlls/ole32/storage32.c StgIsStorageILockBytes (ReadAt(0, 8); the signature S_OK, else
// S_FALSE)
#[win32_derive::dllexport]
pub fn StgIsStorageILockBytes(ctx: &mut Context, plkbyt: u32) -> u32 {
    crate::ole32_stg::storage::stg_is_storage_ilockbytes(ctx, plkbyt)
}

// Wine: dlls/coml2/storage32.c WriteClassStg (NULL storage E_INVALIDARG, NULL clsid
// STG_E_INVALIDPOINTER; IStorage::SetClass)
#[win32_derive::dllexport]
pub fn WriteClassStg(ctx: &mut Context, pStg: u32, rclsid: u32) -> u32 {
    if pStg == 0 {
        return 0x8007_0057;
    }
    if rclsid == 0 {
        return crate::ole32_stg::STG_E_INVALIDPOINTER;
    }
    crate::ole32_stg::storage::storage_set_class(ctx, pStg, rclsid)
}

// Wine: dlls/coml2/storage32.c ReadClassStg (NULL either E_INVALIDARG; IStorage::Stat with
// STATFLAG_NONAME: its clsid on success, the error as it is)
#[win32_derive::dllexport]
pub fn ReadClassStg(ctx: &mut Context, pstg: u32, pclsid: u32) -> u32 {
    if pstg == 0 || pclsid == 0 {
        return 0x8007_0057;
    }
    let p = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, 72);
    if p == 0 {
        return 0x8007_000e;
    }
    let hr = crate::ole32_stg::storage::storage_stat(ctx, pstg, p, 1);
    if hr & 0x8000_0000 == 0
        && let Some(id) =
            crate::guest::bytes(&ctx.memory, p.wrapping_add(48), 16).map(|b| b.to_vec())
    {
        crate::guest::write_user(&mut ctx.memory, pclsid, &id);
    }
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, p);
    hr
}

// Wine: dlls/ole32/storage32.c WriteFmtUserTypeStg (the "\1CompObj" stream:
// ole32_stg/storage.rs; Wine doesn't check the storage, which would fault: E_INVALIDARG here)
#[win32_derive::dllexport]
pub fn WriteFmtUserTypeStg(ctx: &mut Context, pstg: u32, cf: u32, lpszUserType: u32) -> u32 {
    if pstg == 0 {
        return 0x8007_0057;
    }
    crate::ole32_stg::storage::write_fmt_user_type_stg(ctx, pstg, cf, lpszUserType)
}

// Wine: dlls/ole32/storage32.c ReadFmtUserTypeStg (ole32_stg/storage.rs; a NULL storage
// E_INVALIDARG here, Wine would fault)
#[win32_derive::dllexport]
pub fn ReadFmtUserTypeStg(ctx: &mut Context, pstg: u32, pcf: u32, lplpszUserType: u32) -> u32 {
    if pstg == 0 {
        return 0x8007_0057;
    }
    crate::ole32_stg::storage::read_fmt_user_type_stg(ctx, pstg, pcf, lplpszUserType)
}

// Wine: dlls/ole32/storage32.c SetConvertStg (the "\1Ole" stream's convert flag;
// ole32_stg/storage.rs; a NULL storage E_INVALIDARG here, Wine would fault)
#[win32_derive::dllexport]
pub fn SetConvertStg(ctx: &mut Context, pStg: u32, fConvert: bool) -> u32 {
    if pStg == 0 {
        return 0x8007_0057;
    }
    crate::ole32_stg::storage::set_convert_stg(ctx, pStg, fConvert)
}

// Wine: dlls/coml2/storage32.c ReadClassStm (NULL arguments E_INVALIDARG; *pclsid = CLSID_NULL,
// then IStream::Read; a failure is its error, a short read STG_E_READFAULT)
#[win32_derive::dllexport]
pub fn ReadClassStm(ctx: &mut Context, pStm: u32, pclsid: u32) -> u32 {
    if pStm == 0 || pclsid == 0 {
        return 0x8007_0057;
    }
    crate::guest::write_user(&mut ctx.memory, pclsid, &[0; 16]);
    let pn = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, 4);
    ctx.memory.write::<u32>(pn, 0);
    let hr = crate::ole32_stg::stream_read(ctx, pStm, pclsid, 16, pn);
    let n = ctx.memory.read::<u32>(pn);
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, pn);
    if hr & 0x8000_0000 != 0 {
        hr
    } else if n != 16 {
        0x8003_001e // STG_E_READFAULT
    } else {
        0
    }
}

/// CoSetProxyBlanket: no proxies are handed out (CoCreateInstance makes local objects only).
#[win32_derive::dllexport]
pub fn CoSetProxyBlanket(
    _ctx: &mut Context,
    _pProxy: u32,
    _dwAuthnSvc: u32,
    _dwAuthzSvc: u32,
    _pServerPrincName: u32,
    _dwAuthnLevel: u32,
    _dwImpLevel: u32,
    _pAuthInfo: u32,
    _dwCapabilities: u32,
) -> u32 {
    0
}

#[cfg(test)]
#[path = "ole32_msgfilter_tests.rs"]
mod msgfilter_tests;
#[cfg(test)]
#[path = "ole32_refusal_tests.rs"]
mod refusal_tests;
#[cfg(test)]
#[path = "ole32_run_tests.rs"]
mod run_tests;
#[cfg(test)]
#[path = "ole32_w64_tests.rs"]
mod w64_tests;

#[cfg(test)]
#[path = "ole32_propvariant_tests.rs"]
mod propvariant_tests;

#[cfg(test)]
#[path = "ole32_ole2_tests.rs"]
mod ole2_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// The task allocator over the process heap and CoCreateInstance's out-pointer check, as
    /// Wine 12: deusex-web tools/wineprobe/ole32_misccov.wine.txt ("CoTaskMemAlloc(10): nonnull
    /// 1 HeapSize 10", "CoTaskMemRealloc(100): ... HeapSize 100", "CoTaskMemFree: err
    /// 0xdeadbeef", "CoTaskMemAlloc(0): nonnull 1 HeapSize 0", "CoTaskMemRealloc(NULL, 8):
    /// nonnull 1 HeapSize 8", "CoTaskMemRealloc(p, 0): 00000000", "CoCreateInstance
    /// unregistered: 0x80040154 obj 00000000", "CoCreateInstance NULL ppv: 0x80004003").
    // provenance: clean tools/wineprobe/ole32_misccov.c (Wine 12 run outputs)
    #[test]
    fn task_allocator_as_wine() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::task_allocator_as_wine"),
            || {
                use crate::kernel32::{GetLastError, GetProcessHeap, HeapSize, set_last_error};
                let mut ctx = crate::test_util::context();
                crate::kernel32::init_state(0, 0..0);
                crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
                let heap = GetProcessHeap(&mut ctx);
                let size = |ctx: &mut Context, p: u32| HeapSize(ctx, heap, 0, crate::Ptr::new(p));
                let p = CoTaskMemAlloc(&mut ctx, 10);
                assert_ne!(p, 0);
                assert_eq!(size(&mut ctx, p), 10);
                ctx.memory[p..][..10].copy_from_slice(b"0123456789");
                let q = CoTaskMemRealloc(&mut ctx, p, 100);
                assert_ne!(q, 0);
                assert_eq!(size(&mut ctx, q), 100);
                assert_eq!(&ctx.memory[q..][..10], b"0123456789");
                set_last_error(0xdeadbeef);
                CoTaskMemFree(&mut ctx, q);
                CoTaskMemFree(&mut ctx, 0);
                assert_eq!(GetLastError(&mut ctx), 0xdeadbeef);
                let p = CoTaskMemAlloc(&mut ctx, 0);
                assert_ne!(p, 0);
                assert_eq!(size(&mut ctx, p), 0);
                let q = CoTaskMemRealloc(&mut ctx, 0, 8);
                assert_ne!(q, 0);
                assert_eq!(size(&mut ctx, q), 8);
                assert_eq!(CoTaskMemRealloc(&mut ctx, q, 0), 0);

                // CoCreateInstance: a class nobody registered, inside an apartment.
                const CLSID: u32 = 0x2000;
                const IID: u32 = 0x2010;
                const OUT: u32 = 0x2020;
                ctx.memory.write::<[u8; 16]>(
                    CLSID,
                    [
                        0x78, 0x56, 0x34, 0x12, 0x34, 0x12, 0x78, 0x56, 1, 2, 3, 4, 5, 6, 7, 8,
                    ],
                );
                ctx.memory
                    .write::<[u8; 16]>(IID, [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
                assert_eq!(CoInitialize(&mut ctx, 0), 0);
                ctx.memory.write::<u32>(OUT, 0xdeadbeef);
                assert_eq!(
                    CoCreateInstance(&mut ctx, CLSID, 0, 1, IID, OUT),
                    0x8004_0154
                );
                assert_eq!(ctx.memory.read::<u32>(OUT), 0);
                assert_eq!(CoCreateInstance(&mut ctx, CLSID, 0, 1, IID, 0), 0x8000_4003);
                CoUninitialize(&mut ctx);
            },
        );
    }

    /// CoInitialize/CoInitializeEx/CoUninitialize counts and modes, as Wine 12 (same probe):
    /// "CoInitialize: 0", "again: 0x1", "CoInitializeEx MTA on STA: 0x80010106", "STA on STA:
    /// 0x1", three CoUninitialize end it ("CoInitialize after three uninits: 0"), an extra one
    /// is harmless ("CoInitializeEx MTA after: 0"), "CoInitialize on MTA: 0x80010106".
    // provenance: clean tools/wineprobe/ole32_misccov.c (Wine 12 run outputs)
    #[test]
    fn apartments_as_wine() {
        crate::test_util::in_own_process(concat!(module_path!(), "::apartments_as_wine"), || {
            let mut ctx = crate::test_util::context();
            assert_eq!(CoInitialize(&mut ctx, 0), 0);
            assert_eq!(CoInitialize(&mut ctx, 0), 1);
            assert_eq!(CoInitializeEx(&mut ctx, 0, 0), 0x8001_0106);
            assert_eq!(CoInitializeEx(&mut ctx, 0, 2), 1);
            for _ in 0..3 {
                CoUninitialize(&mut ctx);
            }
            assert_eq!(CoInitialize(&mut ctx, 0), 0);
            CoUninitialize(&mut ctx);
            CoUninitialize(&mut ctx);
            assert_eq!(CoInitializeEx(&mut ctx, 0, 0), 0);
            assert_eq!(CoInitialize(&mut ctx, 0), 0x8001_0106);
            CoUninitialize(&mut ctx);
        });
    }

    /// Every class CoCreateInstance makes (CLASSES), in a program whose layout didn't opt in to
    /// the class's DLL: REGDB_E_CLASSNOTREG and a null object, not a panic (issue 302: Halo's
    /// CLSID_DxDiagProvider without "dynamic dxdiagn"); with the methods registered, S_OK.
    #[test]
    fn classes_without_layout_opt_in() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::classes_without_layout_opt_in"),
            || {
                let mut ctx = crate::test_util::context();
                crate::kernel32::init_state(0, 0..0);
                crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
                // Each class's interfaces, by the DLL CLASS_DLLS names.
                let ifaces = |dll: &str| -> &[&[&str]] {
                    match dll {
                        "dsound" => &[crate::dsound::IDirectSound::EXPORTS],
                        "dxdiagn" => &[
                            crate::dxdiagn::IDxDiagProvider::EXPORTS,
                            crate::dxdiagn::IDxDiagContainer::EXPORTS,
                        ],
                        "dplayx" => &[
                            crate::dplayx::IDirectPlay::EXPORTS,
                            crate::dplayx::IDirectPlay2A::EXPORTS,
                            crate::dplayx::IDirectPlay2::EXPORTS,
                            crate::dplayx::IDirectPlay3A::EXPORTS,
                            crate::dplayx::IDirectPlay3::EXPORTS,
                            crate::dplayx::IDirectPlay4A::EXPORTS,
                            crate::dplayx::IDirectPlay4::EXPORTS,
                            crate::dplayx::IDirectPlayLobby3::EXPORTS,
                            crate::dplayx::IDirectPlayLobby3A::EXPORTS,
                        ],
                        "ddraw" => &[
                            crate::ddraw::IDirectDraw::EXPORTS,
                            crate::ddraw::IDirectDraw2::EXPORTS,
                            crate::ddraw::IDirectDraw4::EXPORTS,
                            crate::ddraw::IDirectDraw7::EXPORTS,
                            crate::ddraw::IDirectDrawClipper::EXPORTS,
                        ],
                        "shelllink" => &[
                            crate::shelllink::IShellLinkA::EXPORTS,
                            crate::shelllink::IShellLinkW::EXPORTS,
                            crate::shelllink::IPersistFile::EXPORTS,
                        ],
                        "wbemprox" => &[
                            crate::wbemprox::IWbemLocator::EXPORTS,
                            crate::wbemprox::IWbemServices::EXPORTS,
                            crate::wbemprox::IEnumWbemClassObject::EXPORTS,
                            crate::wbemprox::IWbemClassObject::EXPORTS,
                        ],
                        _ => panic!("{dll}: add its interfaces to this test"),
                    }
                };
                let classes: Vec<(&str, u128, &str, &[&[&str]])> = CLASS_DLLS
                    .iter()
                    .map(|&(n, g, dll)| (n, g, dll, ifaces(dll)))
                    .collect();
                assert_eq!(
                    classes.iter().map(|c| c.0).collect::<Vec<_>>(),
                    CLASSES,
                    "CLASS_DLLS and CLASSES differ"
                );
                let (clsid, riid, ppv) = (0x2000, 0x2010, 0x2020);
                let write_guid = |ctx: &mut Context, at: u32, g: u128| {
                    ctx.memory.write::<u32>(at, (g >> 96) as u32);
                    ctx.memory.write::<u16>(at + 4, (g >> 80) as u16);
                    ctx.memory.write::<u16>(at + 6, (g >> 64) as u16);
                    ctx.memory
                        .write::<[u8; 8]>(at + 8, (g as u64).to_be_bytes());
                };
                // IID_IUnknown.
                write_guid(&mut ctx, riid, 0x00000000_0000_0000_c000_000000000046);
                for &(name, g, _, _) in &classes {
                    write_guid(&mut ctx, clsid, g);
                    ctx.memory.write::<u32>(ppv, 0xdead);
                    assert_eq!(
                        CoCreateInstance(&mut ctx, clsid, 0, 1, riid, ppv),
                        crate::com::REGDB_E_CLASSNOTREG,
                        "{name} without its layout opt-in"
                    );
                    assert_eq!(ctx.memory.read::<u32>(ppv), 0, "{name}");
                }
                // Opted in: the methods' addresses, as a program's registration gives them.
                let mut addr = 0x100;
                for &(_, _, dll, ifaces) in &classes {
                    for m in ifaces.iter().copied().flatten() {
                        crate::kernel32::register_export(dll, m, addr);
                        addr += 1;
                    }
                }
                for &(name, g, _, _) in &classes {
                    write_guid(&mut ctx, clsid, g);
                    assert_eq!(
                        CoCreateInstance(&mut ctx, clsid, 0, 1, riid, ppv),
                        0,
                        "{name} opted in"
                    );
                    assert_ne!(ctx.memory.read::<u32>(ppv), 0, "{name}");
                }
            },
        );
    }

    /// Wine's combase tests (dlls/combase/tests/roapi.c, dlls/dsound/tests/dsound.c
    /// check_apttype): a thread's apartment, the main STA, the implicit MTA.
    #[test]
    fn apartment_types() {
        let mut a = Apartments::default();
        assert_eq!(a.query(1), (CO_E_NOTINITIALIZED, APTTYPE_CURRENT, 0));
        assert_eq!(a.enter(1, COINIT_APARTMENTTHREADED), S_OK);
        assert_eq!(a.query(1), (S_OK, APTTYPE_MAINSTA, 0));
        // A second STA isn't the main one; other threads aren't in any apartment.
        assert_eq!(a.enter(2, COINIT_APARTMENTTHREADED), S_OK);
        assert_eq!(a.query(2), (S_OK, APTTYPE_STA, 0));
        assert_eq!(a.query(3), (CO_E_NOTINITIALIZED, APTTYPE_CURRENT, 0));
        // Again: S_FALSE; another model: RPC_E_CHANGED_MODE.
        assert_eq!(a.enter(1, COINIT_APARTMENTTHREADED), S_FALSE);
        assert_eq!(a.enter(1, 0), RPC_E_CHANGED_MODE);
        a.leave(1);
        assert_eq!(a.query(1), (S_OK, APTTYPE_MAINSTA, 0));
        a.leave(1);
        assert_eq!(a.query(1), (CO_E_NOTINITIALIZED, APTTYPE_CURRENT, 0));
        // An MTA makes every thread outside an apartment implicitly in it.
        assert_eq!(a.enter(4, 0), S_OK);
        assert_eq!(a.query(4), (S_OK, APTTYPE_MTA, 0));
        assert_eq!(
            a.query(3),
            (S_OK, APTTYPE_MTA, APTTYPEQUALIFIER_IMPLICIT_MTA)
        );
        a.leave(4);
        assert_eq!(a.query(3), (CO_E_NOTINITIALIZED, APTTYPE_CURRENT, 0));
        // A mismatched CoUninitialize does nothing.
        a.leave(5);
        assert_eq!(a.query(2), (S_OK, APTTYPE_STA, 0));
    }
}
