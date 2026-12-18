use chrono::Utc;
use solarhub_adapter_eybond::{
    parse_frame, EyebondSniffer, ModbusRtuFrame, MustSession, StreamKind,
};
use solarhub_core::{Measurement, MetricValue};

fn hex_decode(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn num(m: &Measurement, key: &str) -> f64 {
    match m.metrics.get(key) {
        Some(MetricValue::Number(v)) => *v,
        other => panic!("métrica {key} no numérica: {other:?}"),
    }
}

fn text(m: &Measurement, key: &str) -> String {
    match m.metrics.get(key) {
        Some(MetricValue::Text(v)) => v.clone(),
        other => panic!("métrica {key} no textual: {other:?}"),
    }
}

#[test]
fn decodifica_sesion_completa_de_fixture() {
    let raw = include_str!("fixtures/must_pv3900_binary.hex");
    let mut session = MustSession::new();
    let mut last: Option<Measurement> = None;
    let mut decoded_blocks = 0usize;

    // El sniffer separa las líneas AT de los bloques binarios; después se
    // reensamblan las tramas Modbus RTU y se correlacionan petición/respuesta.
    let mut sniffer_s2c = EyebondSniffer::new();
    let mut sniffer_c2s = EyebondSniffer::new();

    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (dir, hex) = line.split_once(' ').expect("dir hex");
        let bytes = hex_decode(hex);
        let (sniffer, is_s2c) = if dir == "s2c" {
            (&mut sniffer_s2c, true)
        } else {
            (&mut sniffer_c2s, false)
        };
        for chunk in sniffer.feed(&bytes) {
            if chunk.stream != StreamKind::Binary {
                continue;
            }
            let frame_bytes = chunk.payload.to_vec();
            let frame = parse_frame(&frame_bytes).expect("frame válido");
            if is_s2c {
                if matches!(frame, ModbusRtuFrame::Request { .. }) {
                    session.on_request(&frame);
                }
            } else if matches!(frame, ModbusRtuFrame::Response { .. }) {
                let frame_hex = hex_encode(&frame_bytes);
                if let Some(m) = session.on_response(&frame, &frame_hex, Utc::now(), "test") {
                    decoded_blocks += 1;
                    last = Some(m);
                }
            }
        }
    }

    assert!(decoded_blocks >= 5, "bloques decodificados: {decoded_blocks}");
    let m = last.expect("última medida");

    assert_eq!(m.brand, "MUST");
    assert_eq!(m.model, "PV3900");
    assert_eq!(m.adapter, "eybond");
    assert_eq!(m.source, "relay");
    assert_eq!(text(&m, "inverter_mode"), "off_grid");
    assert_eq!(num(&m, "battery_voltage_v"), 51.9);
    assert_eq!(num(&m, "ac_output_voltage_v"), 219.9);
    assert_eq!(num(&m, "load_power_w"), 752.0);
    assert_eq!(num(&m, "inverter_power_w"), 773.0);
    assert_eq!(num(&m, "load_percent"), 8.0);
    assert_eq!(num(&m, "ac_output_frequency_hz"), 60.0);
    assert_eq!(num(&m, "temperature_c"), 28.0);
    assert_eq!(num(&m, "battery_power_w"), 780.0);
    assert_eq!(num(&m, "battery_current_a"), 15.0);
    assert_eq!(num(&m, "battery_soc_pct"), 45.0);
    assert_eq!(num(&m, "float_voltage_v"), 57.4);
    assert_eq!(num(&m, "absorption_voltage_v"), 57.5);
    assert_eq!(text(&m, "battery_type"), "lithium");
    assert_eq!(num(&m, "energy_battery_discharge_kwh"), 308.9);
    assert_eq!(num(&m, "energy_load_total_kwh"), 457.1);
    assert_eq!(num(&m, "energy_grid_charge_total_kwh"), 138.2);
    assert!(m.raw.as_ref().expect("raw").frame_hex.starts_with("0403"));
}

fn hex_encode(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        let _ = write!(s, "{b:02x}");
    }
    s
}
