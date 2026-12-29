//! The waveOut thread's timed wait for the next block (wave.rs recv_within, issue 1594): what
//! `Receiver::recv_timeout` answers, without reading std's `Instant`, which wasm32 lacks. The
//! expected answers are std's own recv_timeout contract (a queued value, Timeout when nothing
//! comes, Disconnected once the sender is gone), not values from Wine or our output.

use super::*;

#[test]
fn a_queued_block_comes_at_once() {
    let (sender, receiver) = std::sync::mpsc::channel::<u32>();
    sender.send(0x1234).unwrap();
    assert_eq!(recv_within(&receiver, 50), Ok(0x1234));
}

#[test]
fn nothing_written_times_out() {
    let (_sender, receiver) = std::sync::mpsc::channel::<u32>();
    assert_eq!(
        recv_within(&receiver, 10),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    );
    assert_eq!(
        recv_within(&receiver, 0),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    );
}

#[test]
fn a_closed_device_is_disconnected() {
    let (sender, receiver) = std::sync::mpsc::channel::<u32>();
    drop(sender);
    assert_eq!(
        recv_within(&receiver, 50),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
}

#[test]
fn a_block_written_while_waiting_is_received() {
    let (sender, receiver) = std::sync::mpsc::channel::<u32>();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(5));
        sender.send(7).unwrap();
        sender
    });
    assert_eq!(recv_within(&receiver, 1000), Ok(7));
    drop(writer.join().unwrap());
}

/// The wait is counted in sleeps, not read from a clock: the function reads no Instant.
#[test]
fn the_wait_reads_no_instant() {
    let src = include_str!("wave.rs");
    let start = src.find("fn recv_within(").unwrap();
    let body = &src[start..start + src[start..].find("\n}\n").unwrap()];
    assert!(!body.contains("Instant"));
    assert!(!body.contains("recv_timeout("));
}
