use super::*;

/// Every row is attended but for what it sets.
#[test]
fn the_choice() {
    let none = Vars::default;
    let display = |d| Vars {
        display: Some(d),
        ..none()
    };
    let linux = |display, wayland| Vars {
        display,
        wayland,
        needs_display: true,
        ..none()
    };
    let asked = |net, display| Vars {
        net: Some(net),
        display: Some(display),
        ..none()
    };
    let driver = |d| Vars {
        video_driver: Some(d),
        ..none()
    };
    let host = |v| (v, Net::Host, "attended");
    let null = |v, why| (v, Net::Counted, why);
    let rows = [
        host(none()),
        (asked("host", ":0"), Net::Host, "THESEUS_NET"),
        (asked("host", ":183"), Net::Host, "THESEUS_NET"),
        (asked("null", ":0"), Net::Null, "THESEUS_NET"),
        (asked("off", ":0"), Net::Off, "THESEUS_NET"),
        (asked("loopback", ":0"), Net::Loopback, "THESEUS_NET"),
        (asked("internet", ":0"), Net::Null, "THESEUS_NET"),
        null(
            Vars {
                headless: Some("1"),
                ..none()
            },
            "unattended: THESEUS_HEADLESS",
        ),
        host(Vars {
            headless: Some(""),
            unattended: Some("0"),
            ..none()
        }),
        null(
            Vars {
                unattended: Some("1"),
                ..none()
            },
            "unattended: THESEUS_UNATTENDED",
        ),
        null(
            Vars {
                claude_code: Some("1"),
                display: Some(":0"),
                ..none()
            },
            "unattended: CLAUDECODE",
        ),
        null(
            Vars {
                ai_agent: Some("some agent"),
                display: Some(":0"),
                ..none()
            },
            "unattended: AI_AGENT",
        ),
        null(
            Vars {
                ci: Some("true"),
                ..linux(None, Some("wayland-0"))
            },
            "unattended: CI",
        ),
        null(
            Vars {
                ssh_connection: Some("192.0.2.1 50000 192.0.2.2 22"),
                display: Some("localhost:10.0"),
                ..none()
            },
            "unattended: SSH_CONNECTION",
        ),
        host(Vars {
            claude_code: Some(""),
            ai_agent: Some(""),
            ci: Some(""),
            ssh_connection: Some(""),
            ..none()
        }),
        (
            Vars {
                net: Some("host"),
                ci: Some("true"),
                ..none()
            },
            Net::Host,
            "THESEUS_NET",
        ),
        null(driver("dummy"), "unattended: SDL_VIDEODRIVER dummy"),
        null(
            driver("x11,OffScreen"),
            "unattended: SDL_VIDEODRIVER OffScreen",
        ),
        host(driver("wayland,x11")),
        null(
            Vars {
                video_driver3: Some("offscreen"),
                ..none()
            },
            "unattended: SDL_VIDEO_DRIVER offscreen",
        ),
        host(display(":0")),
        host(display(":1")),
        host(display(":10.0")),
        host(display(":89")),
        null(display(":90"), "unattended: DISPLAY :90"),
        null(display(":180"), "unattended: DISPLAY :180"),
        null(display(":183"), "unattended: DISPLAY :183"),
        null(display(":183.0"), "unattended: DISPLAY :183.0"),
        null(display(":189"), "unattended: DISPLAY :189"),
        null(
            display("localhost:99.0"),
            "unattended: DISPLAY localhost:99.0",
        ),
        null(display("unix:97"), "unattended: DISPLAY unix:97"),
        host(display("")),
        null(linux(None, None), "unattended: no display"),
        null(linux(Some(""), Some("")), "unattended: no display"),
        host(linux(Some(":0"), None)),
        host(linux(None, Some("wayland-0"))),
        null(
            linux(Some(":183"), Some("wayland-0")),
            "unattended: DISPLAY :183",
        ),
        host(display("99")),
        host(display(":none")),
        null(
            Vars {
                vclock: true,
                ..none()
            },
            "virtual clock",
        ),
        null(
            Vars {
                replay: true,
                ..none()
            },
            "replay",
        ),
        null(
            Vars {
                deterministic: true,
                ..none()
            },
            "deterministic turns",
        ),
        null(
            Vars {
                bot: true,
                ..none()
            },
            "a test bot",
        ),
    ];
    for (i, (vars, net, why)) in rows.iter().enumerate() {
        let (chose, because) = choose(vars);
        assert!(chose == *net, "row {i}: {} ({because})", chose.name());
        assert_eq!(because, *why, "row {i}");
    }
}

/// The launcher's call on an unwatched display, then a connect to an address of TEST-NET-1: the
/// null network refuses it and no host socket is made.
#[cfg(target_os = "linux")]
#[test]
fn an_unattended_launch_stays_off_the_host() {
    use crate::wsock32;

    fn host_sockets() -> usize {
        std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
            .filter(|to| to.to_string_lossy().starts_with("socket:"))
            .count()
    }

    crate::test_util::in_own_process_with_env(
        concat!(module_path!(), "::an_unattended_launch_stays_off_the_host"),
        &[
            ("DISPLAY", ":183"),
            ("THESEUS_HEADLESS", ""),
            ("THESEUS_UNATTENDED", "0"),
            ("CLAUDECODE", ""),
            ("AI_AGENT", ""),
            ("CI", ""),
            ("SSH_CONNECTION", ""),
            ("SDL_VIDEODRIVER", ""),
            ("SDL_VIDEO_DRIVER", ""),
        ],
        || {
            for name in [
                "NET",
                "VCLOCK",
                "REPLAY",
                "REPLAY_CAPTURE",
                "DETERMINISTIC",
                "BOT",
            ] {
                // SAFETY: a child process that runs this one test, before anything else reads
                // the environment.
                unsafe {
                    std::env::remove_var(format!("THESEUS_{name}"));
                    std::env::remove_var(format!("UTSUSHI_{name}"));
                }
            }
            launcher_asks_for_network();
            assert_eq!(
                asked().map(|(_, why)| why).as_deref(),
                Some("unattended: DISPLAY :183")
            );
            // Before any socket call: on a host network this test goes no further.
            assert!(wsock32::real_network().is_none());
            let mut ctx = crate::test_util::context();
            crate::kernel32::init_state(0, 0..0);
            let before = host_sockets();
            assert_eq!(wsock32::WSAStartup(&mut ctx, 0x0202, 0x2000), 0);
            let s = wsock32::socket(&mut ctx, 2, 1, 6);
            assert_ne!(s, u32::MAX);
            // 192.0.2.1:80.
            ctx.memory
                .write::<[u8; 16]>(0x3000, [2, 0, 0, 80, 192, 0, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!(wsock32::connect(&mut ctx, s, 0x3000, 16), -1);
            assert_eq!(wsock32::WSAGetLastError(&mut ctx), 10061);
            assert_eq!(host_sockets(), before);
        },
    );
}
