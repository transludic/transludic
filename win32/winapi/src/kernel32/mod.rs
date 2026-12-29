mod apc;
mod change;
mod child;
mod child_context;
mod child_image;
mod child_vm;
mod codepage_wine;
mod comm;
mod console;
mod console_wine;
mod cp1251;
mod cp1252_bestfit;
mod cp437;
mod dirchanges;
mod procmem;
pub(crate) mod xproc;
pub(crate) use cp1252_bestfit::unicode_to_cp1252_best_fit;
mod atom;
mod builtin_refs;
mod byhandle_info;
mod cwd;
mod datetime_format;
#[cfg(test)]
mod datetime_format_tests;
mod dbcs;
#[cfg(test)]
mod dbcs_tests;
mod debug;
mod dll;
mod dosdev;
mod env;
mod event;
mod expand_env_wine;
pub mod export_table;
#[cfg(test)]
mod export_table_tests;
mod extra;
mod file;
mod find_short_wine;
mod fls;
mod format_msg;
mod ftime;
mod heap;
mod hlocal;
mod image_file;
mod iocb;
mod iocp;
mod k32file3;
mod ldr;
mod legacy;
mod lfile;
mod load_module;
mod locale;
mod locale_data;
#[cfg(test)]
mod lstrcatw_tests;
pub(crate) mod mailslot;
mod memstatus_wine;
mod misc;
pub mod ms_sort;
pub(crate) mod ms_sort_table;
mod mui;
mod nls;
pub mod osversion;
#[cfg(feature = "x64")]
mod peb64;
pub(crate) mod pipe;
mod process;
mod profile_wine;
mod query_imports;
mod resource;
mod seh;
mod share;
mod shortname;
mod state;
mod strings;
mod sync;
mod sysmsg;
mod sysmsg_data;
mod system;
#[cfg(test)]
mod tests_doom_rev1;
#[cfg(test)]
mod tests_query_imports;
mod thread;
mod time;
mod toolhelp;
mod verify_version_wine;
mod vista;
pub(crate) mod vprot;
mod whiteout;
mod wide;

pub use apc::*;
pub use atom::*;
pub use change::*;
pub use child::{PARENT_PID_VAR, PROCESS_ID_VAR, Spawner, set_spawner};
pub(crate) use child::{Target as ChildTarget, suspended_child};
pub(crate) use child_image::PEB as CHILD_PEB;
pub use comm::*;
pub use console::*;
pub use datetime_format::*;
pub use dbcs::*;
pub use debug::*;
pub use dirchanges::*;
pub use dll::*;
pub use dosdev::*;
pub use env::*;
pub use event::*;
pub use export_table::ModuleExports;
pub use extra::*;
pub use file::*;
pub use fls::*;
pub use format_msg::*;
pub use heap::*;
pub use iocb::*;
pub use iocp::*;
pub use legacy::*;
pub use lfile::*;
pub use load_module::*;
pub use locale::*;
pub use mailslot::*;
pub use misc::*;
pub use mui::*;
pub use nls::*;
pub use pipe::*;
pub(crate) use process::exit_process;
pub use process::*;
pub use procmem::*;
pub use profile_wine::*;
pub use query_imports::*;
pub use resource::*;
pub use seh::*;
pub use state::{Lock, MappingsGuard, State, image_base, init_state, lock, mappings, start_ns};
pub use strings::*;
pub use sync::*;
pub use system::*;
pub use thread::*;
pub use time::*;
pub use toolhelp::*;
pub use vista::*;
pub use wide::*;

mod unimpl;
pub use unimpl::*;
mod attrlist;
pub use attrlist::*;
mod handleinfo;
pub use handleinfo::*;
mod session;
pub use session::*;
mod console_rect;
mod startinfo;
mod startinfo_block;
pub use console_rect::*;
mod console_cp;
pub use console_cp::*;
mod console_ctrl;
mod console_echo;
pub use console_ctrl::*;
mod console_input;
pub use console_input::*;
mod console_inherit;
pub use console_inherit::seed_inherited_console;
pub(crate) mod selfproc;
mod sysinfo2;
pub use sysinfo2::*;
mod waitreg;
pub use waitreg::*;
mod hardlink;
pub use hardlink::*;
mod namedpipe_call;
pub use namedpipe_call::*;
#[cfg(test)]
mod nolock_cs_tests;
#[cfg(test)]
mod nolock_file_tests;
#[cfg(test)]
mod nolock_heap_vm_tests;
#[cfg(test)]
mod nolock_sync_tests;
#[cfg(test)]
mod nolock_tests;
mod ntquery_file;
pub(crate) mod overlapped;
pub(crate) use ntquery_file::nt_query_information_file;
#[cfg(test)]
mod tests_civ4_k32;
#[cfg(test)]
mod tests_getfiletype;
#[cfg(test)]
mod tests_heap_user_info_realloc;
#[cfg(test)]
mod tests_k32c;
#[cfg(test)]
mod tests_k32d;

#[cfg(test)]
mod locale_tests;
#[cfg(test)]
mod sort_locale_tests;
#[cfg(test)]
mod test_tmpdir;
#[cfg(test)]
mod tests_atom;
#[cfg(test)]
mod tests_attrlist;
#[cfg(test)]
mod tests_barrier;
#[cfg(test)]
mod tests_builtin_unload;
#[cfg(test)]
mod tests_child;
#[cfg(test)]
mod tests_child_image;
#[cfg(test)]
mod tests_child_vm;
#[cfg(test)]
mod tests_child_vm_model;
#[cfg(test)]
mod tests_cmdline_peb;
#[cfg(test)]
mod tests_cname;
#[cfg(test)]
mod tests_comm_dcb;
#[cfg(test)]
mod tests_console_child;
#[cfg(test)]
mod tests_console_cp;
#[cfg(test)]
mod tests_console_cp_nocon;
#[cfg(test)]
mod tests_console_cp_windows;
#[cfg(test)]
mod tests_console_echo;
#[cfg(test)]
mod tests_console_fixes;
#[cfg(test)]
mod tests_console_inherit;
#[cfg(test)]
mod tests_console_peb;
#[cfg(test)]
mod tests_copyfile_checks;
#[cfg(test)]
mod tests_cow;
#[cfg(test)]
mod tests_cpconv;
#[cfg(test)]
mod tests_cpsymbol;
#[cfg(test)]
mod tests_cpvol;
#[cfg(test)]
mod tests_critsec_debug;
#[cfg(test)]
mod tests_crys_refused;
#[cfg(test)]
mod tests_crysis_k32;
#[cfg(test)]
mod tests_datafile;
#[cfg(test)]
mod tests_debug_events;
#[cfg(test)]
mod tests_delete_on_close_map;
#[cfg(test)]
mod tests_delete_on_close_overlay;
#[cfg(test)]
mod tests_dir_handle;
#[cfg(test)]
mod tests_dirchanges_latch;
#[cfg(test)]
mod tests_dont_resolve;
#[cfg(test)]
mod tests_doom_start_kept;
#[cfg(test)]
mod tests_doom_start_review;
#[cfg(test)]
mod tests_dosdev;
#[cfg(test)]
mod tests_dots;
#[cfg(test)]
mod tests_drives;
#[cfg(test)]
mod tests_dup_access;
#[cfg(test)]
mod tests_dup_fetch;
#[cfg(test)]
mod tests_dup_handle;
#[cfg(test)]
mod tests_dup_mapping_access;
#[cfg(test)]
mod tests_dup_review1;
#[cfg(test)]
mod tests_env_a;
#[cfg(test)]
mod tests_env_defaults;
#[cfg(test)]
mod tests_event_handoff;
#[cfg(test)]
mod tests_file_refusals;
#[cfg(all(test, feature = "x64"))]
mod tests_file_refusals_x64;
#[cfg(test)]
mod tests_find_altname;
#[cfg(test)]
mod tests_find_file_times;
#[cfg(test)]
mod tests_flush_view;
#[cfg(test)]
mod tests_format_eaten;
#[cfg(test)]
mod tests_format_sysmsg;
#[cfg(test)]
mod tests_format_wide;
#[cfg(test)]
mod tests_gsize;
#[cfg(test)]
mod tests_handle_find_time;
#[cfg(all(test, feature = "x64"))]
mod tests_handle_find_time_x64;
#[cfg(test)]
mod tests_handle_flags;
#[cfg(test)]
mod tests_handle_flags_dup;
#[cfg(test)]
mod tests_handle_info;
#[cfg(test)]
mod tests_hardlink;
#[cfg(test)]
mod tests_hardlink2;
#[cfg(test)]
mod tests_heap_addresses32;
#[cfg(test)]
mod tests_heap_align;
#[cfg(test)]
mod tests_heap_fixed_widths;
#[cfg(test)]
mod tests_heap_fragmented;
#[cfg(test)]
mod tests_heap_grow;
#[cfg(test)]
mod tests_heap_inplace;
#[cfg(test)]
mod tests_heap_large_zero;
#[cfg(test)]
mod tests_heap_own_lock;
#[cfg(test)]
mod tests_heap_ranges;
#[cfg(test)]
mod tests_heap_rtl;
#[cfg(test)]
mod tests_heap_validate;
#[cfg(test)]
mod tests_heap_zeroed_tail;
#[cfg(test)]
mod tests_heapcreate;
#[cfg(test)]
mod tests_heapwalk;
#[cfg(test)]
mod tests_hlocal;
#[cfg(test)]
mod tests_ini_mapping;
#[cfg(test)]
mod tests_initonce_word;
#[cfg(test)]
mod tests_k32byhandle;
#[cfg(test)]
mod tests_k32byhandle2;
#[cfg(test)]
mod tests_k32con;
#[cfg(test)]
mod tests_k32e;
#[cfg(test)]
mod tests_k32e_cov;
#[cfg(test)]
mod tests_k32e_r1;
#[cfg(test)]
mod tests_k32e_refused;
#[cfg(test)]
mod tests_k32file3;
#[cfg(test)]
mod tests_k32file3_r1;
#[cfg(test)]
mod tests_k32ntquery;
#[cfg(test)]
mod tests_k32ntquery2;
#[cfg(test)]
mod tests_k32proc3;
#[cfg(test)]
mod tests_load_file;
#[cfg(test)]
mod tests_load_imports;
#[cfg(test)]
mod tests_locale_enum;
#[cfg(test)]
mod tests_lockfileex;
#[cfg(all(test, feature = "x64"))]
mod tests_lockfileex_x64;
#[cfg(test)]
mod tests_low_pointers;
#[cfg(test)]
mod tests_mailslot;
#[cfg(test)]
mod tests_mapping_protect;
#[cfg(test)]
mod tests_memstatus;
#[cfg(all(test, feature = "x64"))]
mod tests_memstatus_x64;
#[cfg(test)]
mod tests_minor;
#[cfg(test)]
mod tests_minor_review;
#[cfg(test)]
mod tests_minor_review2;
#[cfg(test)]
mod tests_module_file_name;
#[cfg(test)]
mod tests_module_ldr;
#[cfg(test)]
mod tests_mui;
#[cfg(test)]
mod tests_nt_map_fixed_base;
#[cfg(test)]
mod tests_nt_map_image_view;
#[cfg(test)]
mod tests_nt_section;
#[cfg(test)]
mod tests_nt_thread_info;
#[cfg(test)]
mod tests_nt_thread_priority;
#[cfg(test)]
mod tests_nul_device;
#[cfg(test)]
mod tests_null_strings;
#[cfg(test)]
mod tests_oem;
#[cfg(test)]
mod tests_overlapped;
#[cfg(all(test, feature = "x64"))]
mod tests_overlapped_x64;
#[cfg(test)]
mod tests_ovl_apc;
#[cfg(test)]
mod tests_path_long;
#[cfg(test)]
mod tests_pointers_x64;
#[cfg(test)]
mod tests_profile_wine;
#[cfg(test)]
mod tests_pseudo;
#[cfg(test)]
mod tests_push25;
#[cfg(test)]
mod tests_qpc;
#[cfg(test)]
mod tests_replace_file;
#[cfg(test)]
mod tests_replace_mapped;
#[cfg(test)]
mod tests_retro;
#[cfg(test)]
mod tests_retro2;
#[cfg(test)]
mod tests_rmdir;
#[cfg(test)]
mod tests_rsrc_bounds;
#[cfg(test)]
mod tests_self_suspend;
#[cfg(test)]
mod tests_session;
#[cfg(test)]
mod tests_share;
#[cfg(test)]
mod tests_shortname;
#[cfg(test)]
mod tests_shortname_overlay;
#[cfg(test)]
mod tests_slist_initonce;
#[cfg(test)]
mod tests_stack_guarantee;
#[cfg(test)]
mod tests_startinfo_reserved2;
#[cfg(test)]
mod tests_startup_child;
#[cfg(test)]
mod tests_startupinfo;
#[cfg(test)]
mod tests_structs_x64;
#[cfg(test)]
mod tests_suspend_own;
#[cfg(test)]
mod tests_sweep;
#[cfg(test)]
mod tests_sweep2;
#[cfg(test)]
mod tests_sweep3;
#[cfg(test)]
mod tests_sync_alias;
#[cfg(test)]
mod tests_sync_open;
#[cfg(test)]
mod tests_sysproc;
#[cfg(test)]
mod tests_teb64_error_kept;
#[cfg(test)]
mod tests_teb64_fields;
#[cfg(test)]
mod tests_teb_openthread;
#[cfg(test)]
mod tests_teblocale;
#[cfg(test)]
mod tests_terminate;
#[cfg(test)]
mod tests_threadcp;
#[cfg(test)]
mod tests_thunkconnect;
#[cfg(test)]
mod tests_time_conv;
#[cfg(test)]
mod tests_tlj3;
#[cfg(test)]
mod tests_tlj4;
#[cfg(test)]
mod tests_tlj5;
#[cfg(test)]
mod tests_tlj6;
#[cfg(test)]
mod tests_tlj_review;
#[cfg(test)]
mod tests_toolhelp;
#[cfg(test)]
mod tests_unc_long;
#[cfg(test)]
mod tests_unc_short;
#[cfg(test)]
mod tests_valloc_fileview;
#[cfg(test)]
mod tests_values_x64;
#[cfg(test)]
mod tests_veh;
#[cfg(test)]
mod tests_view_races;
#[cfg(test)]
mod tests_view_set_back;
#[cfg(test)]
mod tests_view_sizes;
#[cfg(test)]
mod tests_virtual_views;
#[cfg(test)]
mod tests_volguid;
#[cfg(test)]
mod tests_volpath;
#[cfg(test)]
mod tests_vprot;
#[cfg(test)]
mod tests_vq;
#[cfg(test)]
mod tests_w64_module_entries;
#[cfg(test)]
mod tests_w64_programs;
#[cfg(test)]
mod tests_w64_review1;
#[cfg(all(test, feature = "x64"))]
mod tests_w64_sizes;
#[cfg(test)]
mod tests_w64_sizes_r1;
#[cfg(test)]
mod tests_w64_sizes_r1_plain;
#[cfg(test)]
mod tests_w64_sizes_r2;
#[cfg(test)]
mod tests_w64_sizes_r3;
#[cfg(test)]
mod tests_w64_sizes_r4;
#[cfg(test)]
mod tests_w64_sizes_r5;
#[cfg(all(test, feature = "x64"))]
mod tests_w64_structs2;
#[cfg(test)]
mod tests_w64_toolhelp_layouts;
#[cfg(test)]
mod tests_waits_tagged;
#[cfg(all(test, feature = "x64"))]
mod tests_waits_tagged_x64;
#[cfg(test)]
mod tests_whiteout;
#[cfg(test)]
mod tests_whiteout2;
#[cfg(test)]
mod tests_xproc;
#[cfg(test)]
mod tests_xproc_events;
#[cfg(test)]
mod wine_ported_tests;
