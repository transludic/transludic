#[cfg(test)]
mod accel_tests;
mod activate;
pub(crate) use activate::OTHER_APP_THREAD;
pub(crate) use activate::foreground_window;
mod accel_entries;
#[cfg(test)]
mod activate_tests;
mod broadcast;
mod caret;
#[cfg(test)]
mod caret_tests;
#[cfg(test)]
mod charcase_tests;
mod clipboard_bitmap;
mod clipboard_data;
mod combo;
mod controls;
mod cursor_clip;
mod cursor_file;
#[cfg(test)]
mod cursor_file_tests;
pub(crate) mod dce;
mod default_item;
mod draw_state;
mod layered_update;
mod lower_caret;
#[cfg(test)]
mod tests_dce;
#[cfg(test)]
mod tests_dce_layout;
#[cfg(test)]
mod tests_dce_review;
#[cfg(test)]
mod tests_default_item;
#[cfg(test)]
mod tests_doom_rev1;
#[cfg(test)]
mod tests_draw_state;
#[cfg(test)]
mod tests_file_cursor_use;
#[cfg(test)]
mod tests_layered_update;
#[cfg(test)]
mod tests_lower_caret;
pub use dce::*;
mod dde;
mod dialog;
mod dialog_canvas;
mod dialog_create;
mod dialog_modal;
pub(crate) use dialog_modal::unattended_of;
mod dialog_wine;
#[cfg(test)]
mod dialog_wine_tests;
mod display;
mod dpi;
mod edit;
mod extra;
mod frame_control;
pub(crate) mod fullscreen;
pub mod gamma;
#[cfg(test)]
mod host_focus_tests;
mod mfc;
#[cfg(test)]
mod tests_combo;
#[cfg(test)]
mod tests_controls_review;
#[cfg(test)]
mod tests_edit;
#[cfg(test)]
mod tests_fullscreen;
#[cfg(test)]
mod tests_gamma_objects;
#[cfg(test)]
mod tests_gamma_owners;
#[cfg(test)]
mod tests_gamma_ramp;
#[cfg(test)]
mod tests_input_wide;
#[cfg(test)]
mod tests_message_seen;
#[cfg(test)]
mod tests_msg64_review;
#[cfg(test)]
mod tests_msg_layout;
#[cfg(test)]
mod tests_msg_wide;
#[cfg(test)]
mod tests_paint_minimized;
#[cfg(test)]
mod tests_registry_mode;
#[cfg(test)]
mod window_tree_tests;
pub use mfc::*;
pub use rawinput::*;
mod cursoricon;
#[cfg(test)]
mod fillrect_tests;
pub(crate) mod guestmem;
pub(crate) mod hooks;
#[cfg(test)]
mod hooks_tests;
pub(crate) mod iconic;
mod input;
#[cfg(test)]
mod input_first_motion_tests;
#[cfg(test)]
mod keystate_tests;
mod layout;
mod legacy;
mod listbox;
mod llkeys;
#[cfg(test)]
mod loadstring_tests;
mod mdi;
mod menu;
#[cfg(test)]
mod menu_hilite_tests;
#[cfg(test)]
mod menu_info_tests;
#[cfg(test)]
mod menu_iteminfo_tests;
#[cfg(test)]
mod menu_review_tests;
#[cfg(test)]
mod menu_sysmenu_tests;
#[cfg(test)]
mod menu_tests;
#[cfg(test)]
mod menu_track_tests;
mod menubar;
pub(crate) mod message;
pub use cursoricon::*;
mod misc;
#[cfg(test)]
mod monitorinfo_tests;
mod msgbox_ex;
#[cfg(test)]
mod ncframe_tests;
mod oem;
pub(crate) mod paint;
#[cfg(test)]
mod queue_status_tests;
pub(crate) mod rawinput;
mod rect;
mod resource;
pub(crate) mod script;
#[cfg(test)]
mod scrollinfo_tests;
mod sent;
mod stdctrl;
mod sysparams;
#[cfg(test)]
mod tests_activate_owned;
#[cfg(test)]
mod tests_autoradio_c11;
#[cfg(test)]
mod tests_broadcast;
#[cfg(all(test, feature = "x64"))]
mod tests_byval_x64;
#[cfg(test)]
mod tests_cbt_activate;
#[cfg(test)]
mod tests_cbt_review;
#[cfg(test)]
mod tests_child_activate;
#[cfg(test)]
mod tests_class_instance;
#[cfg(test)]
mod tests_class_sys_color;
#[cfg(test)]
mod tests_clip_cursor;
#[cfg(test)]
mod tests_clip_hold;
#[cfg(all(test, feature = "x64"))]
mod tests_clip_hold_x64;
#[cfg(test)]
mod tests_clip_path;
#[cfg(test)]
mod tests_clip_release;
#[cfg(test)]
mod tests_create_builtin_class;
#[cfg(test)]
mod tests_create_maximized;
#[cfg(test)]
mod tests_create_minmax;
#[cfg(test)]
mod tests_create_missing_class;
#[cfg(test)]
mod tests_create_size;
#[cfg(test)]
mod tests_create_styles;
#[cfg(test)]
mod tests_ctlcolor_controls;
#[cfg(test)]
mod tests_cursor_info;
#[cfg(test)]
mod tests_cursor_thread;
#[cfg(test)]
mod tests_cursoricon;
#[cfg(test)]
mod tests_default_screen;
#[cfg(test)]
mod tests_device_notify;
#[cfg(test)]
mod tests_dialog_canvas;
#[cfg(test)]
mod tests_dialog_create;
#[cfg(test)]
mod tests_dialog_items;
#[cfg(test)]
mod tests_dialog_keys;
#[cfg(test)]
mod tests_dialog_modal;
#[cfg(test)]
mod tests_dialog_proc;
#[cfg(test)]
mod tests_dialog_show;
#[cfg(test)]
mod tests_display_c17;
#[cfg(test)]
mod tests_display_fixes;
#[cfg(all(test, feature = "x64"))]
mod tests_doom_calls_x64;
#[cfg(all(test, feature = "x64"))]
mod tests_enum_callbacks_x64;
#[cfg(test)]
mod tests_enum_display_settings;
#[cfg(test)]
mod tests_flash_invert_wait;
#[cfg(test)]
mod tests_foreground_lock;
#[cfg(test)]
mod tests_frame_control_rgn;
#[cfg(test)]
mod tests_frame_pixels_wanted;
#[cfg(test)]
mod tests_get_message_gone;
#[cfg(test)]
mod tests_get_message_threads;
#[cfg(test)]
mod tests_guest_ptrs;
#[cfg(test)]
mod tests_host_focus_sent;
#[cfg(test)]
mod tests_key_state;
#[cfg(test)]
mod tests_keyboard_ll;
#[cfg(test)]
mod tests_keyboard_ll_limit;
#[cfg(test)]
mod tests_keyboard_ll_more;
#[cfg(test)]
mod tests_layout_rtl;
#[cfg(test)]
mod tests_legacy_create_faked;
#[cfg(test)]
mod tests_listbox;
#[cfg(test)]
mod tests_load_keyboard_layout;
#[cfg(test)]
mod tests_mdi;
#[cfg(test)]
mod tests_menu_bar;
#[cfg(test)]
mod tests_message_masks_recorded;
#[cfg(test)]
mod tests_message_order;
#[cfg(all(test, feature = "x64"))]
mod tests_message_order_x64;
#[cfg(test)]
mod tests_mfc;
#[cfg(test)]
mod tests_minimize_focus;
#[cfg(test)]
mod tests_monitor_from;
#[cfg(test)]
mod tests_mouse_ll;
#[cfg(test)]
mod tests_msg_char_ansi;
#[cfg(test)]
mod tests_msgbox_modal;
#[cfg(test)]
mod tests_msgwait_grants;
#[cfg(test)]
mod tests_msgwait_review;
#[cfg(test)]
mod tests_notify_win_event;
#[cfg(test)]
mod tests_oem_wide;
#[cfg(test)]
mod tests_post_thread_hwnd;
#[cfg(test)]
mod tests_present_shown;
#[cfg(test)]
mod tests_queue_bits_race;
#[cfg(test)]
mod tests_quick_exports;
#[cfg(test)]
mod tests_raw_input_buffer;
#[cfg(test)]
mod tests_rawinput;
#[cfg(test)]
mod tests_resource_accel;
#[cfg(test)]
mod tests_retro_fixes;
#[cfg(test)]
mod tests_retro_minor;
#[cfg(test)]
mod tests_route_clock;
#[cfg(test)]
mod tests_screen_coords;
#[cfg(test)]
mod tests_section_copies;
#[cfg(test)]
mod tests_send_registerclass;
#[cfg(test)]
mod tests_sendmessage;
#[cfg(test)]
mod tests_sendmessage_cleanup;
#[cfg(test)]
mod tests_set_cursor;
#[cfg(test)]
mod tests_set_parent;
#[cfg(test)]
mod tests_set_parent_races;
#[cfg(test)]
mod tests_show_noactivate;
#[cfg(test)]
mod tests_show_window_state;
#[cfg(test)]
mod tests_strict_gate;
#[cfg(test)]
mod tests_struct_wide;
#[cfg(test)]
mod tests_subtract_rect;
#[cfg(test)]
mod tests_sys_color_brush;
#[cfg(test)]
mod tests_sysparams;
#[cfg(test)]
mod tests_thread_input;
#[cfg(test)]
mod tests_thread_quit;
#[cfg(test)]
mod tests_to_ascii;
#[cfg(test)]
mod tests_translate_time;
#[cfg(test)]
mod tests_unimpl_constants;
#[cfg(test)]
mod tests_vkkeyscan;
#[cfg(test)]
mod tests_vulkan_window;
#[cfg(test)]
mod tests_vulkan_window_review;
#[cfg(test)]
mod tests_wait_message;
#[cfg(test)]
mod tests_window_iconic;
#[cfg(test)]
mod tests_window_long_index;
#[cfg(test)]
mod tests_window_long_null_proc;
#[cfg(test)]
mod tests_window_long_ptr_kept_x64;
#[cfg(test)]
mod tests_window_long_ptr_review_x64;
#[cfg(all(test, feature = "x64"))]
mod tests_window_long_ptr_x64;
#[cfg(test)]
mod tests_window_messages_as_before;
#[cfg(test)]
mod tests_window_pos_changing;
#[cfg(test)]
mod tests_window_pos_client;
#[cfg(test)]
mod tests_window_wide;
#[cfg(test)]
mod tests_wm_close;
#[cfg(test)]
mod tests_wm_move_client;
#[cfg(test)]
mod tests_wndproc_char_map;
#[cfg(test)]
mod tests_wndproc_guard;
#[cfg(test)]
mod tests_wndproc_kind;
#[cfg(test)]
mod tests_wsprintf_bounds;
#[cfg(test)]
mod tests_zorder;
mod text;
mod thread_input;
#[cfg(test)]
mod tlj_basics_tests;
#[cfg(test)]
mod tljgaps_tests;
mod vulkan;
pub(crate) mod window;
mod window_rgn;
#[cfg(test)]
mod wine_tests;
mod winstation;
#[cfg(test)]
mod winstation_tests;
mod wnd;

use std::sync::Mutex;

use crate::locked_state::LockedState;

pub(crate) use accel_entries::accelerator_entries;
pub use broadcast::*;
pub use caret::*;
pub use combo::*;
pub use controls::{
    BUTTON_PROC, COMBO_PROC, EDIT_PROC, LISTBOX_PROC, STATIC_PROC, button_proc_stdcall,
    combo_proc_stdcall, edit_proc_stdcall, listbox_proc_stdcall, static_proc_stdcall,
};
pub use cursor_clip::*;
pub use cursor_file::*;
pub use dde::*;
pub use default_item::*;
pub use dialog::*;
pub use display::*;
pub use dpi::*;
pub use draw_state::*;
pub use extra::*;
pub use layered_update::*;
pub use lower_caret::*;
// Explicit, so these names are exported in place of the glob-imported ones.
mod section_copy;
pub use frame_control::*;
pub use input::*;
pub use legacy::*;
pub use mdi::*;
pub use menu::*;
pub use message::*;
pub use misc::*;
pub use msgbox_ex::*;
pub use oem::*;
pub use rect::*;
pub use resource::*;
#[cfg(feature = "x64")]
pub use section_copy::CopyImage_win64;
pub use section_copy::{CopyImage, CopyImage_POPS, CopyImage_STUB, CopyImage_stdcall};
pub use sent::*;
pub use sysparams::*;
pub use text::*;
pub use vulkan::*;
pub use window::*;
pub use window_rgn::*;
pub use winstation::*;
pub use wnd::*;
// The exports with pointer-sized values are wide.rs's. The plain functions of the same names,
// which take u32 and are what code inside winapi calls, stay where they were.
mod wide;
// Also for the split-out crates (dinput8).
pub use wide::call_whole;
#[cfg(feature = "x64")]
pub use wide::{
    AppendMenuA_CUT64, AppendMenuA_win64, AppendMenuW_CUT64, AppendMenuW_win64, BeginPaint_CUT64,
    BeginPaint_win64, BroadcastSystemMessageA_CUT64, BroadcastSystemMessageA_win64,
    BroadcastSystemMessageExA_CUT64, BroadcastSystemMessageExA_win64,
    BroadcastSystemMessageExW_CUT64, BroadcastSystemMessageExW_win64,
    BroadcastSystemMessageW_CUT64, BroadcastSystemMessageW_win64, CallNextHookEx_CUT64,
    CallNextHookEx_win64, CallWindowProcA_CUT64, CallWindowProcA_win64, CallWindowProcW_CUT64,
    CallWindowProcW_win64, CreateDialogIndirectParamA_CUT64, CreateDialogIndirectParamA_win64,
    CreateDialogIndirectParamW_CUT64, CreateDialogIndirectParamW_win64, CreateDialogParamA_CUT64,
    CreateDialogParamA_win64, CreateDialogParamW_CUT64, CreateDialogParamW_win64,
    CreateWindowExA_CUT64, CreateWindowExA_win64, CreateWindowExW_CUT64, CreateWindowExW_win64,
    DefDlgProcA_CUT64, DefDlgProcA_win64, DefDlgProcW_CUT64, DefDlgProcW_win64,
    DefWindowProcA_CUT64, DefWindowProcA_win64, DefWindowProcW_CUT64, DefWindowProcW_win64,
    DialogBoxIndirectParamA_CUT64, DialogBoxIndirectParamA_win64, DialogBoxParamA_CUT64,
    DialogBoxParamA_win64, DialogBoxParamW_CUT64, DialogBoxParamW_win64, DispatchMessageA_CUT64,
    DispatchMessageA_win64, DispatchMessageW_CUT64, DispatchMessageW_win64, EndDialog_CUT64,
    EndDialog_win64, GetPropA_CUT64, GetPropA_win64, GetPropW_CUT64, GetPropW_win64,
    InsertMenuA_CUT64, InsertMenuA_win64, InsertMenuW_CUT64, InsertMenuW_win64, ModifyMenuA_CUT64,
    ModifyMenuA_win64, ModifyMenuW_CUT64, ModifyMenuW_win64, PostMessageA_CUT64,
    PostMessageA_win64, PostMessageW_CUT64, PostMessageW_win64, PostThreadMessageA_CUT64,
    PostThreadMessageA_win64, PostThreadMessageW_CUT64, PostThreadMessageW_win64,
    RemovePropA_CUT64, RemovePropA_win64, RemovePropW_CUT64, RemovePropW_win64, ReplyMessage_CUT64,
    ReplyMessage_win64, SendMessageA_CUT64, SendMessageA_win64, SendMessageCallbackA_CUT64,
    SendMessageCallbackA_win64, SendMessageCallbackW_CUT64, SendMessageCallbackW_win64,
    SendMessageTimeoutA_CUT64, SendMessageTimeoutA_win64, SendMessageTimeoutW_CUT64,
    SendMessageTimeoutW_win64, SendMessageW_CUT64, SendMessageW_win64, SendNotifyMessageA_CUT64,
    SendNotifyMessageA_win64, SendNotifyMessageW_CUT64, SendNotifyMessageW_win64, SetPropA_CUT64,
    SetPropA_win64, SetPropW_CUT64, SetPropW_win64,
};
pub use wide::{
    AppendMenuA_POPS, AppendMenuA_STUB, AppendMenuA_stdcall, AppendMenuW_POPS, AppendMenuW_STUB,
    AppendMenuW_stdcall, BeginPaint_POPS, BeginPaint_STUB, BeginPaint_stdcall,
    BroadcastSystemMessageA_POPS, BroadcastSystemMessageA_STUB, BroadcastSystemMessageA_stdcall,
    BroadcastSystemMessageExA_POPS, BroadcastSystemMessageExA_STUB,
    BroadcastSystemMessageExA_stdcall, BroadcastSystemMessageExW_POPS,
    BroadcastSystemMessageExW_STUB, BroadcastSystemMessageExW_stdcall,
    BroadcastSystemMessageW_POPS, BroadcastSystemMessageW_STUB, BroadcastSystemMessageW_stdcall,
    CallNextHookEx_POPS, CallNextHookEx_STUB, CallNextHookEx_stdcall, CallWindowProcA_POPS,
    CallWindowProcA_STUB, CallWindowProcA_stdcall, CallWindowProcW_POPS, CallWindowProcW_STUB,
    CallWindowProcW_stdcall, CreateDialogIndirectParamA_POPS, CreateDialogIndirectParamA_STUB,
    CreateDialogIndirectParamA_stdcall, CreateDialogIndirectParamW_POPS,
    CreateDialogIndirectParamW_STUB, CreateDialogIndirectParamW_stdcall, CreateDialogParamA_POPS,
    CreateDialogParamA_STUB, CreateDialogParamA_stdcall, CreateDialogParamW_POPS,
    CreateDialogParamW_STUB, CreateDialogParamW_stdcall, CreateWindowExA_POPS,
    CreateWindowExA_STUB, CreateWindowExA_stdcall, CreateWindowExW_POPS, CreateWindowExW_STUB,
    CreateWindowExW_stdcall, DefDlgProcA_POPS, DefDlgProcA_STUB, DefDlgProcA_stdcall,
    DefDlgProcW_POPS, DefDlgProcW_STUB, DefDlgProcW_stdcall, DefWindowProcA_POPS,
    DefWindowProcA_STUB, DefWindowProcA_stdcall, DefWindowProcW_POPS, DefWindowProcW_STUB,
    DefWindowProcW_stdcall, DialogBoxIndirectParamA_POPS, DialogBoxIndirectParamA_STUB,
    DialogBoxIndirectParamA_stdcall, DialogBoxParamA_POPS, DialogBoxParamA_STUB,
    DialogBoxParamA_stdcall, DialogBoxParamW_POPS, DialogBoxParamW_STUB, DialogBoxParamW_stdcall,
    DispatchMessageA_POPS, DispatchMessageA_STUB, DispatchMessageA_stdcall, DispatchMessageW_POPS,
    DispatchMessageW_STUB, DispatchMessageW_stdcall, EndDialog_POPS, EndDialog_STUB,
    EndDialog_stdcall, GetPropA_POPS, GetPropA_STUB, GetPropA_stdcall, GetPropW_POPS,
    GetPropW_STUB, GetPropW_stdcall, InsertMenuA_POPS, InsertMenuA_STUB, InsertMenuA_stdcall,
    InsertMenuW_POPS, InsertMenuW_STUB, InsertMenuW_stdcall, ModifyMenuA_POPS, ModifyMenuA_STUB,
    ModifyMenuA_stdcall, ModifyMenuW_POPS, ModifyMenuW_STUB, ModifyMenuW_stdcall,
    PostMessageA_POPS, PostMessageA_STUB, PostMessageA_stdcall, PostMessageW_POPS,
    PostMessageW_STUB, PostMessageW_stdcall, PostThreadMessageA_POPS, PostThreadMessageA_STUB,
    PostThreadMessageA_stdcall, PostThreadMessageW_POPS, PostThreadMessageW_STUB,
    PostThreadMessageW_stdcall, RemovePropA_POPS, RemovePropA_STUB, RemovePropA_stdcall,
    RemovePropW_POPS, RemovePropW_STUB, RemovePropW_stdcall, ReplyMessage_POPS, ReplyMessage_STUB,
    ReplyMessage_stdcall, SendMessageA_POPS, SendMessageA_STUB, SendMessageA_stdcall,
    SendMessageCallbackA_POPS, SendMessageCallbackA_STUB, SendMessageCallbackA_stdcall,
    SendMessageCallbackW_POPS, SendMessageCallbackW_STUB, SendMessageCallbackW_stdcall,
    SendMessageTimeoutA_POPS, SendMessageTimeoutA_STUB, SendMessageTimeoutA_stdcall,
    SendMessageTimeoutW_POPS, SendMessageTimeoutW_STUB, SendMessageTimeoutW_stdcall,
    SendMessageW_POPS, SendMessageW_STUB, SendMessageW_stdcall, SendNotifyMessageA_POPS,
    SendNotifyMessageA_STUB, SendNotifyMessageA_stdcall, SendNotifyMessageW_POPS,
    SendNotifyMessageW_STUB, SendNotifyMessageW_stdcall, SetPropA_POPS, SetPropA_STUB,
    SetPropA_stdcall, SetPropW_POPS, SetPropW_STUB, SetPropW_stdcall,
};

use crate::HANDLE;

pub type HWND = HANDLE;
pub type HMENU = u32;
pub type HINSTANCE = u32;
pub type HCURSOR = u32;
pub type HICON = u32;
pub type HACCEL = u32;

pub struct State {
    pub wndclass: Option<WndClass>,
    pub window: Option<Window>,
    pub message_queue: MessageQueue,
    pub input: Input,
    pub windows: Windows,
    /// Live Direct3D devices and the window each presents to (window.rs set_device_window).
    pub devices_3d: std::collections::BTreeMap<u32, u32>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub fn lock() -> LockedState<State> {
    LockedState::from_or_init_ranked(
        &STATE,
        crate::gil::lock_audit::USER32,
        "user32::STATE",
        || State {
            window: None,
            wndclass: None,
            message_queue: MessageQueue::default(),
            input: Input::default(),
            windows: Windows::default(),
            devices_3d: std::collections::BTreeMap::new(),
        },
    )
}

#[cfg(test)]
mod nolock_user32_tests;

mod legacy_stubs;
pub use legacy_stubs::*;
mod unimpl;
pub use unimpl::*;
mod wininfo;
pub use wininfo::*;
#[cfg(test)]
mod edge_tests_load_bitmap;
#[cfg(test)]
mod tests_char_buff;
#[cfg(test)]
mod tests_civ4_user32;
#[cfg(test)]
mod tests_class_extra;
#[cfg(test)]
mod tests_clipboard_destroy_c18;
#[cfg(test)]
mod tests_clipboard_extra;
#[cfg(test)]
mod tests_clipboard_formats;
#[cfg(all(test, feature = "x64"))]
mod tests_clipboard_formats_x64;
#[cfg(test)]
mod tests_clipboard_made;
#[cfg(test)]
mod tests_clipboard_rules;
#[cfg(test)]
mod tests_close_window;
#[cfg(test)]
mod tests_copy_icon;
#[cfg(test)]
mod tests_copy_icon_c16;
#[cfg(test)]
mod tests_copy_image;
#[cfg(test)]
mod tests_copy_image_c15;
#[cfg(test)]
mod tests_dialog_extra;
#[cfg(test)]
mod tests_dlgdir;
#[cfg(test)]
mod tests_key_name;
#[cfg(test)]
mod tests_listbox_c37;
#[cfg(test)]
mod tests_listbox_fixes;
#[cfg(test)]
mod tests_load_accel_a;
#[cfg(test)]
mod tests_mouse_params_c35;
#[cfg(test)]
mod tests_post_dead_thread_c36;
#[cfg(test)]
mod tests_post_wake;
#[cfg(test)]
mod tests_post_wake_more;
#[cfg(test)]
mod tests_post_wake_steps;
#[cfg(test)]
mod tests_stdctrl;
#[cfg(test)]
mod tests_stdctrl_class_c13;
#[cfg(test)]
mod tests_stdctrl_long_text;
#[cfg(test)]
mod tests_stdctrl_paint_c12;
#[cfg(test)]
mod tests_sysparams_c34;
#[cfg(test)]
mod tests_user32_review;
#[cfg(test)]
mod tests_win_quickwins;
#[cfg(test)]
mod tests_window_huge;
#[cfg(test)]
mod tests_window_icon_c14;
#[cfg(test)]
mod tests_window_icons;
#[cfg(test)]
mod tests_window_rgn;
#[cfg(test)]
mod tests_wininfo;
