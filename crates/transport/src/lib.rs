//! Transportes reutilizables. En F1: relay TCP transparente con sniffing.

pub mod tcp_relay;

pub use tcp_relay::{run_relay, Direction, RawEvent, RelayEndpoint};
