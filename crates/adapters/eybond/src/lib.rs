//! Adaptador EyBond: separación de flujo AT (texto) y binario.
//!
//! En F1 solo hacemos separación fiable de líneas AT (`AT...\r\n`) y volcado
//! del resto como binario. La decodificación de las tramas binarias es F2.

pub mod parser;

pub use parser::{EyebondSniffer, ParsedChunk, StreamKind};
