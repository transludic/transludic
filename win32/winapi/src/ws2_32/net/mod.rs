//! Winsock on the host's sockets (THESEUS_NET=loopback or host; deusex-web plans/NETWORK.md).

pub mod addr;
pub mod bcast;
pub mod calls;
pub mod errors;
pub mod names;
pub mod options;
pub mod select;
pub mod sock;
pub mod sys;
mod tcp;
mod thread;
mod udp;
pub mod wait;
pub mod wsa;
