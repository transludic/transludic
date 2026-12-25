// SPDX-License-Identifier: LGPL-2.1-or-later
//! winmm's error texts (the English string table of Wine's winmm.rc, Copyright 1999 Eric Pouech;
//! LGPL-2.1-or-later), kept in their own file so they can be replaced as a unit, and the lookup
//! waveOutGetErrorTextW/midiOutGetErrorTextW make in it.
// provenance-file: wine-port dlls/winmm/winmm.rc STRINGTABLE (MMSYSERR, WAVERR, MIDIERR texts, IDS_MAPPER_NAME); dlls/winmm/waveform.c waveOutGetErrorTextW; dlls/winmm/winmm.c midiOutGetErrorTextW (LGPL-2.1-or-later)

// provenance: wine-data dlls/winmm/winmm.rc STRINGTABLE (LGPL-2.1-or-later)
/// (code, text) for each code the table has; codes in range but absent have no text.
const TEXTS: &[(u32, &str)] = &[
    (0, "The specified command was carried out."),
    (1, "Undefined external error."),
    (
        2,
        "A device ID has been used that is out of range for your system.",
    ),
    (3, "The driver was not enabled."),
    (
        4,
        "The specified device is already in use. Wait until it is free, and then try again.",
    ),
    (5, "The specified device handle is invalid."),
    (6, "There is no driver installed on your system!"),
    (
        7,
        "Not enough memory available for this task. Quit one or more applications to increase available memory, and then try again.",
    ),
    (
        8,
        "This function is not supported. Use the Capabilities function to determine which functions and messages the driver supports.",
    ),
    (
        9,
        "An error number was specified that is not defined in the system.",
    ),
    (10, "An invalid flag was passed to a system function."),
    (11, "An invalid parameter was passed to a system function."),
    (
        32,
        "The specified format is not supported or cannot be translated. Use the Capabilities function to determine the supported formats.",
    ),
    (
        33,
        "Cannot perform this operation while media data is still playing. Reset the device, or wait until the data is finished playing.",
    ),
    (
        34,
        "The wave header was not prepared. Use the Prepare function to prepare the header, and then try again.",
    ),
    (
        35,
        "Cannot open the device without using the WAVE_ALLOWSYNC flag. Use the flag, and then try again.",
    ),
    (
        64,
        "The MIDI header was not prepared. Use the Prepare function to prepare the header, and then try again.",
    ),
    (
        65,
        "Cannot perform this operation while media data is still playing. Reset the device, or wait until the data is finished playing.",
    ),
    (
        66,
        "A MIDI map was not found. There may be a problem with the driver, or the MIDIMAP.CFG file may be corrupt or missing.",
    ),
    (
        67,
        "The port is transmitting data to the device. Wait until the data has been transmitted, and then try again.",
    ),
    (
        68,
        "The current MIDI Mapper setup refers to a MIDI device that is not installed on the system.",
    ),
    (
        69,
        "The current MIDI setup is damaged. Copy the original MIDIMAP.CFG file to the Windows SYSTEM directory, and then try again.",
    ),
];

// provenance: wine-data dlls/winmm/winmm.rc IDS_MAPPER_NAME (LGPL-2.1-or-later)
/// The wave mapper's name (winmm.rc IDS_MAPPER_NAME), as waveInGetDevCaps gives it.
pub(super) const MAPPER_NAME: &str = "Wine Sound Mapper";

// provenance: wine-port dlls/winmm/waveform.c waveOutGetErrorTextW; dlls/winmm/winmm.c midiOutGetErrorTextW (LGPL-2.1-or-later)
/// The text of `code` when it is in the family's range (MMSYSERR_BASE..=MMSYSERR_LASTERROR, or
/// `first..=last`) and the table has it; None: MMSYSERR_BADERRNUM.
// Wine: waveform.c waveOutGetErrorTextW (uError <= MMSYSERR_LASTERROR or in WAVERR_BASE..=
// WAVERR_LASTERROR, then LoadStringW > 0); winmm.c midiOutGetErrorTextW likewise with MIDIERR
pub(super) fn text(code: u32, first: u32, last: u32) -> Option<&'static str> {
    const MMSYSERR_LASTERROR: u32 = 21;
    if code > MMSYSERR_LASTERROR && !(first..=last).contains(&code) {
        return None;
    }
    TEXTS.iter().find(|&&(c, _)| c == code).map(|&(_, t)| t)
}
