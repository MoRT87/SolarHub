//! Adaptador EyBond: separación de flujo AT (texto) y binario.
//!
//! Tras el handshake AT, el canal binario transporta **Modbus RTU** estándar
//! entre el servidor EyBond y el inversor (el dongle hace de puente TCP ↔ UART).
//! En F1 separamos líneas AT y volcamos el resto como binario; en F2 se
//! decodifican las tramas Modbus (`modbus`).

pub mod modbus;
pub mod parser;

pub use modbus::{crc16_modbus, parse_frame, ModbusError, ModbusRtuFrame};
pub use parser::{EyebondSniffer, ParsedChunk, StreamKind};
