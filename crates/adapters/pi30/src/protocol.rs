//! Codec PI30: CRC, comandos, respuestas y decodificación de campos.

use solarhub_core::MetricValue;
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Pi30Error {
    #[error("respuesta PI30 vacía o sin '('")]
    InvalidPrefix,
    #[error("respuesta PI30 demasiado corta")]
    TooShort,
    #[error("CRC PI30 inválido")]
    BadCrc,
    #[error("respuesta PI30 no UTF-8")]
    NotUtf8,
}

/// CRC-16/XMODEM (poly 0x1021, init 0x0000).
pub fn crc16_xmodem(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn adjust_crc_byte(byte: u8) -> u8 {
    if matches!(byte, b'(' | b'\r' | b'\n') {
        byte.wrapping_add(1)
    } else {
        byte
    }
}

fn crc_bytes(data: &[u8]) -> [u8; 2] {
    let crc = crc16_xmodem(data);
    [
        adjust_crc_byte((crc >> 8) as u8),
        adjust_crc_byte((crc & 0xff) as u8),
    ]
}

/// Codifica un comando PI30 con CRC y `\r` final.
pub fn encode_command(command: &str) -> Vec<u8> {
    let mut out = command.as_bytes().to_vec();
    let [hi, lo] = crc_bytes(&out);
    out.push(hi);
    out.push(lo);
    out.push(b'\r');
    out
}

/// Construye una respuesta PI30 válida `(payload + CRC + \r` (útil en tests).
pub fn build_response(payload: &str) -> Vec<u8> {
    let mut out = vec![b'('];
    out.extend_from_slice(payload.as_bytes());
    let [hi, lo] = crc_bytes(&out);
    out.push(hi);
    out.push(lo);
    out.push(b'\r');
    out
}

/// Valida la respuesta completa (incluido `\r` opcional) y devuelve el payload
/// sin el `(` inicial ni el CRC.
pub fn decode_response(raw: &[u8]) -> Result<String, Pi30Error> {
    let mut line = raw;
    while matches!(line.last(), Some(b'\r' | b'\n')) {
        line = &line[..line.len() - 1];
    }
    if line.len() < 4 || line[0] != b'(' {
        return Err(Pi30Error::InvalidPrefix);
    }
    if line.len() < 4 {
        return Err(Pi30Error::TooShort);
    }
    let body = &line[..line.len() - 2];
    let [hi, lo] = crc_bytes(body);
    if line[line.len() - 2] != hi || line[line.len() - 1] != lo {
        return Err(Pi30Error::BadCrc);
    }
    std::str::from_utf8(&body[1..])
        .map(|s| s.to_string())
        .map_err(|_| Pi30Error::NotUtf8)
}

/// Decodifica el payload de `QPIGS` (estado general) a métricas canónicas.
pub fn decode_qpigs(payload: &str) -> BTreeMap<String, MetricValue> {
    let fields: Vec<&str> = payload.split_whitespace().collect();
    let mut metrics = BTreeMap::new();
    let get = |i: usize| -> Option<f64> { fields.get(i).and_then(|s| s.parse::<f64>().ok()) };

    let mut put = |key: &str, idx: usize, scale: f64| {
        if let Some(v) = get(idx) {
            metrics.insert(key.to_string(), MetricValue::Number(v / scale));
        }
    };
    put("grid_voltage_v", 0, 10.0);
    put("grid_frequency_hz", 1, 10.0);
    put("ac_output_voltage_v", 2, 10.0);
    put("ac_output_frequency_hz", 3, 10.0);
    put("load_apparent_power_va", 4, 1.0);
    put("load_power_w", 5, 1.0);
    put("load_percent", 6, 1.0);
    put("inverter_bus_voltage_v", 7, 10.0);
    put("battery_voltage_v", 8, 10.0);
    put("battery_charge_current_a", 9, 1.0);
    put("battery_soc_pct", 10, 1.0);
    put("temperature_c", 11, 1.0);
    put("pv1_current_a", 12, 10.0);
    put("pv1_voltage_v", 13, 10.0);
    put("battery_voltage_scc_v", 14, 10.0);
    put("battery_discharge_current_a", 15, 1.0);

    if let (Some(v), Some(i)) = (get(13), get(12)) {
        metrics.insert(
            "pv1_power_w".to_string(),
            MetricValue::Number((v / 10.0) * (i / 10.0)),
        );
    }
    // Convención común con MUST: corriente/potencia positiva = descarga.
    if let (Some(c), Some(d)) = (get(9), get(15)) {
        metrics.insert(
            "battery_current_a".to_string(),
            MetricValue::Number(d - c),
        );
        if let Some(v) = get(8) {
            metrics.insert(
                "battery_power_w".to_string(),
                MetricValue::Number((v / 10.0) * (d - c)),
            );
        }
    }
    metrics
}

/// Traduce la respuesta de `QMOD` a un nombre de modo.
pub fn decode_qmod(payload: &str) -> Option<&'static str> {
    match payload.trim().chars().next()? {
        'P' => Some("power_on"),
        'B' => Some("bypass"),
        'L' => Some("line"),
        'S' => Some("standby"),
        'C' => Some("charge"),
        'F' => Some("fault"),
        'H' => Some("power_saving"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comando_qpigs_tiene_crc_conocido() {
        let cmd = encode_command("QPIGS");
        assert_eq!(cmd, [b'Q', b'P', b'I', b'G', b'S', 0xb7, 0xa9, b'\r']);
    }

    #[test]
    fn respuesta_roundtrip() {
        let raw = build_response("123");
        assert_eq!(decode_response(&raw).unwrap(), "123");
        let mut bad = raw.clone();
        bad[1] = b'9';
        assert_eq!(decode_response(&bad), Err(Pi30Error::BadCrc));
    }

    #[test]
    fn decodifica_qpigs() {
        let payload = "2300 500 2300 500 800 750 10 3800 519 10 80 35 50 1200 520 5 00000000 000 000";
        let metrics = decode_qpigs(payload);
        assert_eq!(metrics.get("grid_voltage_v"), Some(&MetricValue::Number(230.0)));
        assert_eq!(metrics.get("grid_frequency_hz"), Some(&MetricValue::Number(50.0)));
        assert_eq!(metrics.get("load_power_w"), Some(&MetricValue::Number(750.0)));
        assert_eq!(metrics.get("battery_voltage_v"), Some(&MetricValue::Number(51.9)));
        assert_eq!(metrics.get("battery_soc_pct"), Some(&MetricValue::Number(80.0)));
        assert_eq!(metrics.get("pv1_voltage_v"), Some(&MetricValue::Number(120.0)));
        assert_eq!(metrics.get("pv1_current_a"), Some(&MetricValue::Number(5.0)));
        assert_eq!(metrics.get("pv1_power_w"), Some(&MetricValue::Number(600.0)));
        assert_eq!(metrics.get("battery_current_a"), Some(&MetricValue::Number(-5.0)));
        assert_eq!(metrics.get("battery_power_w"), Some(&MetricValue::Number(-259.5)));
    }

    #[test]
    fn decodifica_qmod() {
        assert_eq!(decode_qmod("B"), Some("bypass"));
        assert_eq!(decode_qmod("S"), Some("standby"));
    }
}
