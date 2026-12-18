//! Adaptador EyBond: separación de flujo AT (texto) y binario.
//!
//! Tras el handshake AT, el canal binario transporta **Modbus RTU** estándar
//! entre el servidor EyBond y el inversor (el dongle hace de puente TCP ↔ UART).
//! En F1 separamos líneas AT y volcamos el resto como binario; en F2 se
//! decodifican las tramas Modbus (`modbus`).

pub mod local;
pub mod modbus;
pub mod must;
pub mod parser;

pub use local::{run_local_server, LocalServerConfig, POLL_BLOCKS};
pub use modbus::{
    build_read_request, crc16_modbus, parse_frame, try_take_request, try_take_response,
    ModbusError, ModbusRtuFrame,
};
pub use must::{decode_registers, MustSession, DECODER_NAME};
pub use parser::{EyebondSniffer, ParsedChunk, StreamKind};
