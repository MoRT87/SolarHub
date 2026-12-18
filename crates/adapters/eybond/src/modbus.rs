//! Modbus RTU sobre el canal binario del dongle EyBond.
//!
//! Las capturas reales muestran que, tras el handshake AT, el servidor EyBond
//! consulta al inversor con tramas Modbus RTU normales:
//!
//! - Petición: `slave fn start_hi start_lo count_hi count_lo crc_lo crc_hi`
//! - Respuesta: `slave fn byte_count data... crc_lo crc_hi`
//!
//! El dongle actúa como puente TCP ↔ Modbus RTU (UART del inversor).

use bytes::Bytes;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModbusRtuFrame {
    /// Petición de lectura (funciones 0x03/0x04).
    Request {
        slave: u8,
        function: u8,
        start: u16,
        count: u16,
    },
    /// Respuesta de lectura (funciones 0x03/0x04).
    Response {
        slave: u8,
        function: u8,
        data: Bytes,
    },
    /// Cualquier otra función: se conserva el payload sin interpretar.
    Other {
        slave: u8,
        function: u8,
        data: Bytes,
    },
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ModbusError {
    #[error("trama Modbus demasiado corta: {0} bytes")]
    TooShort(usize),
    #[error("CRC inválido: esperado 0x{expected:04x}, calculado 0x{actual:04x}")]
    CrcMismatch { expected: u16, actual: u16 },
    #[error("respuesta incoherente: byte_count={byte_count}, datos={actual}")]
    LengthMismatch { byte_count: usize, actual: usize },
    #[error("trama Modbus no reconocida: {0}")]
    InvalidFrame(&'static str),
}

/// CRC-16/MODBUS (polinomio 0xA001, valor inicial 0xFFFF).
pub fn crc16_modbus(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &byte in data {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

/// Valida el CRC y decodifica una trama Modbus RTU completa.
pub fn parse_frame(frame: &[u8]) -> Result<ModbusRtuFrame, ModbusError> {
    if frame.len() < 5 {
        return Err(ModbusError::TooShort(frame.len()));
    }

    let (body, crc_bytes) = frame.split_at(frame.len() - 2);
    let expected = u16::from_le_bytes([crc_bytes[0], crc_bytes[1]]);
    let actual = crc16_modbus(body);
    if expected != actual {
        return Err(ModbusError::CrcMismatch { expected, actual });
    }
    validate_and_decode(body)
}

fn validate_and_decode(body: &[u8]) -> Result<ModbusRtuFrame, ModbusError> {
    if body.len() < 2 {
        return Err(ModbusError::TooShort(body.len() + 2));
    }
    let slave = body[0];
    let function = body[1];

    match function {
        0x03 | 0x04 => {
            // Petición de lectura: 6 bytes de cuerpo (sin CRC).
            if body.len() == 6 {
                let start = u16::from_be_bytes([body[2], body[3]]);
                let count = u16::from_be_bytes([body[4], body[5]]);
                return Ok(ModbusRtuFrame::Request {
                    slave,
                    function,
                    start,
                    count,
                });
            }

            // Respuesta de lectura: byte_count + datos.
            if body.len() < 3 {
                return Err(ModbusError::TooShort(body.len() + 2));
            }
            let byte_count = usize::from(body[2]);
            let actual_data = body.len() - 3;
            if actual_data != byte_count {
                return Err(ModbusError::LengthMismatch {
                    byte_count,
                    actual: actual_data,
                });
            }
            Ok(ModbusRtuFrame::Response {
                slave,
                function,
                data: Bytes::copy_from_slice(&body[3..]),
            })
        }
        _ => Ok(ModbusRtuFrame::Other {
            slave,
            function,
            data: Bytes::copy_from_slice(&body[2..]),
        }),
    }
}

/// Construye una petición Modbus RTU de lectura (FC03/FC04) con su CRC.
pub fn build_read_request(slave: u8, function: u8, start: u16, count: u16) -> Vec<u8> {
    let mut frame = Vec::with_capacity(8);
    frame.push(slave);
    frame.push(function);
    frame.extend_from_slice(&start.to_be_bytes());
    frame.extend_from_slice(&count.to_be_bytes());
    let crc = crc16_modbus(&frame);
    frame.extend_from_slice(&crc.to_le_bytes());
    frame
}

/// Intenta extraer una **petición** Modbus RTU completa del principio de `buf`.
///
/// `Ok(None)` indica que faltan bytes; `Err` indica que el inicio no es una
/// trama válida (el llamador puede descartar un byte y resincronizar).
pub fn try_take_request(buf: &[u8]) -> Result<Option<(ModbusRtuFrame, usize)>, ModbusError> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let function = buf[1];
    let expected = match function {
        0x03 | 0x04 | 0x06 => 8,
        0x10 => {
            if buf.len() < 7 {
                return Ok(None);
            }
            let byte_count = usize::from(buf[6]);
            9 + byte_count
        }
        _ => return Err(ModbusError::InvalidFrame("función de petición desconocida")),
    };
    if buf.len() < expected {
        return Ok(None);
    }
    let frame = parse_frame(&buf[..expected])?;
    Ok(Some((frame, expected)))
}

/// Intenta extraer una **respuesta** Modbus RTU completa del principio de `buf`.
pub fn try_take_response(buf: &[u8]) -> Result<Option<(ModbusRtuFrame, usize)>, ModbusError> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let function = buf[1];
    let expected = if function & 0x80 != 0 {
        // Respuesta de excepción: slave, fn|0x80, código, CRC16.
        5
    } else {
        match function {
            0x03 | 0x04 => {
                if buf.len() < 3 {
                    return Ok(None);
                }
                let byte_count = usize::from(buf[2]);
                5 + byte_count
            }
            0x06 | 0x10 => 8,
            _ => return Err(ModbusError::InvalidFrame("función de respuesta desconocida")),
        }
    };
    if buf.len() < expected {
        return Ok(None);
    }
    let frame = parse_frame(&buf[..expected])?;
    Ok(Some((frame, expected)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
            .collect()
    }

    #[test]
    fn construye_peticion() {
        let frame = build_read_request(4, 3, 20007, 1);
        assert_eq!(frame, hex("04034e270001237c"));
        assert_eq!(parse_frame(&frame).unwrap(), ModbusRtuFrame::Request {
            slave: 4,
            function: 3,
            start: 20007,
            count: 1
        });
    }

    #[test]
    fn crc_conocido() {
        // Petición Modbus RTU de ejemplo: slave 4, fn 3, 20007, 1.
        assert_eq!(crc16_modbus(&hex("04034e270001")), 0x7c23);
    }

    #[test]
    fn decodifica_peticion() {
        let frame = parse_frame(&hex("04034e270001237c")).unwrap();
        assert_eq!(
            frame,
            ModbusRtuFrame::Request {
                slave: 4,
                function: 3,
                start: 20007,
                count: 1,
            }
        );
    }

    #[test]
    fn decodifica_respuesta() {
        let frame = parse_frame(&hex("040302ffff75f4")).unwrap();
        match frame {
            ModbusRtuFrame::Response {
                slave,
                function,
                data,
            } => {
                assert_eq!(slave, 4);
                assert_eq!(function, 3);
                assert_eq!(&data[..], &[0xff, 0xff]);
            }
            other => panic!("se esperaba respuesta, llegó {other:?}"),
        }
    }

    #[test]
    fn rechaza_crc_invalido() {
        let err = parse_frame(&hex("040302ffff75f5")).unwrap_err();
        assert!(matches!(err, ModbusError::CrcMismatch { .. }));
    }

    #[test]
    fn rechaza_longitud_incoherente() {
        // byte_count=4 pero solo hay 2 bytes de datos (CRC recalculado aparte).
        let mut frame = hex("0403040000");
        let crc = crc16_modbus(&frame);
        frame.extend_from_slice(&crc.to_le_bytes());
        let err = parse_frame(&frame).unwrap_err();
        assert!(matches!(
            err,
            ModbusError::LengthMismatch {
                byte_count: 4,
                actual: 2
            }
        ));
    }

    #[test]
    fn reensambla_peticion_partida() {
        let full = hex("04034e270001237c");
        assert!(try_take_request(&full[..3]).unwrap().is_none());
        assert!(try_take_request(&full[..7]).unwrap().is_none());
        let (frame, n) = try_take_request(&full).unwrap().expect("trama completa");
        assert_eq!(n, full.len());
        assert_eq!(
            frame,
            ModbusRtuFrame::Request {
                slave: 4,
                function: 3,
                start: 20007,
                count: 1
            }
        );
    }

    #[test]
    fn reensambla_respuesta_partida() {
        let full = hex("040302ffff75f4");
        assert!(try_take_response(&full[..2]).unwrap().is_none());
        assert!(try_take_response(&full[..4]).unwrap().is_none());
        let (frame, n) = try_take_response(&full).unwrap().expect("trama completa");
        assert_eq!(n, full.len());
        assert!(matches!(frame, ModbusRtuFrame::Response { .. }));
    }

    #[test]
    fn extrae_dos_tramas_concatenadas() {
        let mut stream = hex("04034e270001237c04034e2100100371");
        let (f1, n1) = try_take_request(&stream).unwrap().expect("primera");
        stream.drain(..n1);
        let (f2, n2) = try_take_request(&stream).unwrap().expect("segunda");
        assert_eq!(n1, 8);
        assert_eq!(n2, 8);
        match (f1, f2) {
            (
                ModbusRtuFrame::Request { start: s1, .. },
                ModbusRtuFrame::Request { start: s2, .. },
            ) => {
                assert_eq!(s1, 20007);
                assert_eq!(s2, 20001);
            }
            other => panic!("se esperaban dos peticiones, llegó {other:?}"),
        }
    }
}
