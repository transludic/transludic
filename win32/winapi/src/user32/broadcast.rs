// provenance-default: wine-informed (dlls/user32/message.c BroadcastSystemMessageExW, bcast_childwindow; plans/PROVENANCE.md in deusex-web)
//! BroadcastSystemMessage(A/W/ExA/ExW): a message to every top-level window. Only this
//! program's windows exist here (one desktop, as FindWindow's faked line says), so every
//! recipient set that reaches windows (BSM_APPLICATIONS, BSM_ALLDESKTOPS, BSM_ALLCOMPONENTS)
//! reaches these, all on the thread that owns them.

use runtime::Context;

use super::{HWND, LPARAM, WPARAM};

const BSF_QUERY: u32 = 0x1;
const BSF_IGNORECURRENTTASK: u32 = 0x2;
const BSF_FLUSHDISK: u32 = 0x4;
const BSF_NOHANG: u32 = 0x8;
const BSF_POSTMESSAGE: u32 = 0x10;
const BSF_FORCEIFHUNG: u32 = 0x20;
const BSF_NOTIMEOUTIFNOTHUNG: u32 = 0x40;
const BSF_ALLOWSFW: u32 = 0x80;
const BSF_SENDNOTIFYMESSAGE: u32 = 0x100;
const BSF_RETURNHDESK: u32 = 0x200;
const BSF_LUID: u32 = 0x400;
const ALL_FLAGS: u32 = BSF_QUERY
    | BSF_IGNORECURRENTTASK
    | BSF_FLUSHDISK
    | BSF_NOHANG
    | BSF_POSTMESSAGE
    | BSF_FORCEIFHUNG
    | BSF_NOTIMEOUTIFNOTHUNG
    | BSF_ALLOWSFW
    | BSF_SENDNOTIFYMESSAGE
    | BSF_RETURNHDESK
    | BSF_LUID;
const BSM_ALLCOMPONENTS: u32 = 0;
const BSM_APPLICATIONS: u32 = 0x8;
const BSM_ALLDESKTOPS: u32 = 0x10;
const BROADCAST_QUERY_DENY: u32 = 0x424D_5144;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// Wine: dlls/user32/message.c BroadcastSystemMessageExW: an unknown flag fails with
/// ERROR_INVALID_PARAMETER; NULL recipients is BSM_ALLCOMPONENTS; each window is told by
/// bcast_childwindow: BSF_QUERY sends (SendMessageTimeout; this thread's windows answer at once)
/// and a BROADCAST_QUERY_DENY answer stops the broadcast and fails it, BSF_POSTMESSAGE posts,
/// otherwise SendNotifyMessage (a call, the window being this thread's);
/// BSF_IGNORECURRENTTASK skips this process's windows (all of them here). TRUE otherwise.
pub(super) fn broadcast(
    ctx: &mut Context,
    flags: u32,
    recipients: u32,
    msg: u32,
    wp: u64,
    lp: u64,
    wide: bool,
) -> i32 {
    if flags & !ALL_FLAGS != 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let recips = if recipients == 0 {
        BSM_ALLCOMPONENTS
    } else {
        match crate::Ptr::<u32>::new(recipients).read(&ctx.memory) {
            Some(r) => r,
            None => {
                crate::guest::bad_pointer("BroadcastSystemMessage", recipients);
                return 0;
            }
        }
    };
    if recips & (BSM_ALLDESKTOPS | BSM_APPLICATIONS) == 0 && recips != BSM_ALLCOMPONENTS {
        // Wine: a FIXME and TRUE (drivers and network drives aren't windows).
        crate::faked::faked!(
            kind: "flag",
            "user32",
            "BroadcastSystemMessage: recipients other than applications and desktops get nothing"
        );
        return 1;
    }
    if flags & BSF_IGNORECURRENTTASK != 0 {
        return 1;
    }
    // Wine: dlls/user32/message.c BroadcastSystemMessageExA: a character is mapped to Unicode
    // (map_wparam_AtoW) and the broadcast is the W one; each send reaches an ANSI procedure
    // mapped back (call_wndproc, issue 1634), and a post is queued in Unicode.
    let wp = if wide {
        wp
    } else {
        super::message::char_wide(msg, wp, super::message::char_wparam_a_to_w)
    };
    for hwnd in super::extra::top_level_windows() {
        if !super::wnd::is_window(hwnd) {
            continue;
        }
        if flags & BSF_QUERY != 0 {
            let r = super::wnd::send_kind(true, || {
                super::wnd::send_message_wide(ctx, hwnd, msg, wp, lp)
            });
            if r as u32 == BROADCAST_QUERY_DENY {
                return 0;
            }
        } else if flags & BSF_POSTMESSAGE != 0 {
            super::message::post_message_wide(HWND::from_raw(hwnd), msg, wp, lp);
        } else {
            super::wnd::send_kind(true, || {
                super::wnd::send_message_wide(ctx, hwnd, msg, wp, lp)
            });
        }
    }
    1
}

// The program's calls of these enter in wide.rs; what follows is for code inside winapi.

#[allow(dead_code)]
pub fn BroadcastSystemMessageA(
    ctx: &mut Context,
    flags: u32,
    lpdwRecipients: u32,
    uiMessage: u32,
    wParam: WPARAM,
    lParam: LPARAM,
) -> i32 {
    broadcast(
        ctx,
        flags,
        lpdwRecipients,
        uiMessage,
        wParam.into(),
        lParam.into(),
        false,
    )
}

#[allow(dead_code)]
pub fn BroadcastSystemMessageW(
    ctx: &mut Context,
    flags: u32,
    lpdwRecipients: u32,
    uiMessage: u32,
    wParam: WPARAM,
    lParam: LPARAM,
) -> i32 {
    broadcast(
        ctx,
        flags,
        lpdwRecipients,
        uiMessage,
        wParam.into(),
        lParam.into(),
        true,
    )
}

#[allow(dead_code)]
pub fn BroadcastSystemMessageExA(
    ctx: &mut Context,
    flags: u32,
    lpdwRecipients: u32,
    uiMessage: u32,
    wParam: WPARAM,
    lParam: LPARAM,
    pbsmInfo: u32,
) -> i32 {
    info_not_filled(flags, pbsmInfo);
    broadcast(
        ctx,
        flags,
        lpdwRecipients,
        uiMessage,
        wParam.into(),
        lParam.into(),
        false,
    )
}

#[allow(dead_code)]
pub fn BroadcastSystemMessageExW(
    ctx: &mut Context,
    flags: u32,
    lpdwRecipients: u32,
    uiMessage: u32,
    wParam: WPARAM,
    lParam: LPARAM,
    pbsmInfo: u32,
) -> i32 {
    info_not_filled(flags, pbsmInfo);
    broadcast(
        ctx,
        flags,
        lpdwRecipients,
        uiMessage,
        wParam.into(),
        lParam.into(),
        true,
    )
}

pub(super) fn info_not_filled(flags: u32, info: u32) {
    if info != 0 && flags & BSF_QUERY != 0 {
        crate::faked::faked!(
            kind: "flag",
            "user32",
            "BroadcastSystemMessageEx: the BSMINFO of a denied BSF_QUERY isn't filled (as Wine)"
        );
    }
}
