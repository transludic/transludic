//! P34: stops_warning must also warn (in weaker words) when Kind::Stops sites are reached only
//! through pointers (Reach::Pointer).

use super::tcir_steps::{Kind, Reach, Site, stops_warning};

fn site(at: u32, kind: Kind, reach: Reach) -> Site {
    Site {
        func: at,
        at,
        text: "sldt eax".into(),
        bytes: vec![0x0f, 0x00, 0xc0],
        kind,
        in_loop: false,
        reach,
    }
}

#[test]
fn p34_pointer_reached_stops_warn_in_weaker_words() {
    let sites = vec![
        site(0x1020, Kind::Stops, Reach::Pointer),
        site(0x1040, Kind::Stops, Reach::Found),
    ];
    let warning = stops_warning(&sites).expect("pointer-reached Stops must produce a warning");
    assert!(
        warning.contains("1020 sldt eax") && warning.contains("pointer"),
        "{warning}"
    );
    assert!(
        !warning.contains("THE PROGRAM STOPS"),
        "pointer-only warning should use weaker wording: {warning}"
    );

    // Only Reach::Found sites still produce no warning.
    assert_eq!(
        stops_warning(&[site(0x1040, Kind::Stops, Reach::Found)]),
        None
    );
}
