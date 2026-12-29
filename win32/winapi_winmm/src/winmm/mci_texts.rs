// SPDX-License-Identifier: Apache-2.0
//! The English texts mciGetErrorStringA/W return for the MCIERR codes of mmsystem.h.
//! Each text is written from the meaning in Microsoft's "MCIERR Return Values" pages
//! (General MCI Errors, mciSendString Errors, Sequencer Errors, Waveform-Audio Errors) and
//! is shorter than 128 characters, the longest string MCI is documented to return.

/// MCIERR_BASE of mmsystem.h: the first code of the MCI error range.
const MCIERR_BASE: u32 = 256;

/// The message for an MCIERR code of mmsystem.h, or None for a code without one: anything
/// outside the range, the unnamed gaps inside it, and MCIERR_CUSTOM_DRIVER_BASE, which marks the
/// start of the codes private to a driver and names no error. MCIERR_NO_IDENTITY (94) isn't on
/// Microsoft's pages, so it has none either.
pub(super) fn text(code: u32) -> Option<&'static str> {
    let msg = match code.checked_sub(MCIERR_BASE)? {
        1 => "The device ID is not valid. Use the ID the device was given when it was opened.",
        3 => "A parameter of the command is not known.",
        5 => "The device driver does not understand this command.",
        6 => "The device reports a hardware problem. Check that it works, or contact its maker.",
        7 => "No open device or known device type has that name.",
        8 => "There is not enough memory for this. Close other programs and try again.",
        9 => "This program already uses that name as an alias. Choose an alias not yet in use.",
        10 => "The device driver could not be loaded.",
        11 => "The command string is empty.",
        12 => "The output string is too short for the result.",
        13 => "The command needs a string value and none was given.",
        14 => "An integer in the command is missing or not valid.",
        15 => "The command parser met an internal fault.",
        16 => "The device driver has a fault. Ask its maker for an updated driver.",
        17 => "The command needs a parameter that was not supplied.",
        18 => "The device driver in use does not support this command.",
        19 => "The file could not be found. Check the path and the file name.",
        20 => "The device driver is not ready yet.",
        21 => "MCI could not initialize itself. Restarting Windows may help.",
        22 => "The device driver has a fault. Ask its maker for an updated driver.",
        23 => "The device name \"all\" cannot be used with this command.",
        24 => "More than one device reported an error. Send the command to each device on its own.",
        25 => "The file extension is not tied to a device type. Name the device type.",
        26 => "A parameter value is outside the range this command accepts.",
        28 => "These parameters cannot be combined in one command.",
        30 => "The file could not be saved. Check the free disk space or the network link.",
        31 => "No such device was found. Check that it is installed and the name is spelled right.",
        32 => "The device is being closed just now. Wait a moment and try again.",
        33 => "That alias is already taken in this program. Choose a different alias.",
        34 => "The value given for a parameter is not known.",
        35 => "The device is in use. Every open command must say \"shareable\" to share it.",
        36 => "The command does not name a device.",
        37 => "The time format given is not valid.",
        38 => "A quoted string has no closing quotation mark.",
        39 => "A flag or value appears twice in the command.",
        40 => "The device cannot play this file. It may be damaged or in the wrong format.",
        41 => "A null parameter block was passed to MCI.",
        42 => "An unnamed file cannot be stored. Give it a file name.",
        43 => "The device name \"new\" must be used together with an alias.",
        44 => "The \"notify\" flag cannot be used when the device is opened automatically.",
        45 => "This device does not work with a file name.",
        46 => "The command cannot be carried out at this point of the command sequence.",
        47 => "MCI does not run this command on a device it opened automatically.",
        48 => "A valid file name is required for this command.",
        49 => "Characters follow the closing quotation mark of a string. They are not allowed.",
        50 => "That device is not installed. Install its driver and try again.",
        51 => "The file or device was not found. Try another directory, or restart the system.",
        52 => "The file or device cannot be reached because the directory could not be changed.",
        53 => "The file or device cannot be reached because the drive could not be changed.",
        54 => "The device or driver name is too long. Use fewer than 79 characters.",
        55 => "The device or driver name is too long. Use fewer than 79 characters.",
        56 => "This command needs a whole number as its parameter.",
        64 => "Every waveform device able to play this format is busy. Wait until one is free.",
        65 => {
            "The chosen waveform device is busy. Wait until it is free, then set it for playback."
        }
        66 => "Every waveform device able to record this format is busy. Wait until one is free.",
        67 => {
            "The chosen waveform device is busy. Wait until it is free, then set it for recording."
        }
        68 => "Any waveform playback device that is compatible may be chosen.",
        69 => "Any waveform recording device that is compatible may be chosen.",
        70 => "No installed waveform device can play this format. Install a suitable one.",
        71 => "The playback device you use does not recognize the data format.",
        72 => "No installed waveform device can record this format. Install a suitable one.",
        73 => "The recording device you use does not recognize the data format.",
        80 => "The song pointer and SMPTE time formats cannot be used together.",
        81 => "The MIDI port is already in use. Wait until it is free and try again.",
        82 => "The chosen MIDI device is not installed. Install its driver and try again.",
        83 => "The MIDI Mapper setup names a MIDI device that is not installed. Correct the setup.",
        84 => "An error occurred on the chosen MIDI port.",
        85 => "Other programs hold all multimedia timers. Close one of them and try again.",
        86 => "No MIDI port is currently selected.",
        87 => "No MIDI device is installed on this system. Install a MIDI driver.",
        90 => "The device has no display window.",
        91 => "The window could not be created or used.",
        92 => "Reading from the file failed. Check that the file and any network link are intact.",
        93 => "Writing to the file failed. Check the free disk space and any network link.",
        _ => return None,
    };
    Some(msg)
}
