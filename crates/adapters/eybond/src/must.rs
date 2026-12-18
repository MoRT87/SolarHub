//! Decodificación de los registros MUST PV/PH18 (familia PV3900).
//!
//! El mapa se basa en el protocolo del fabricante MUST RS485 Modbus RTU
//! (1.4.15) y en el esquema `must_pv_ph18` / variante `pv3900` de la comunidad.
//! Se decodifica en modo solo lectura y de forma tolerante: cada bloque aporta
//! las métricas reconocidas que contenga.

use crate::modbus::ModbusRtuFrame;
use chrono::{DateTime, Utc};
use solarhub_core::{Measurement, MetricValue, RawInfo};
use std::collections::{BTreeMap, VecDeque};

pub const DECODER_NAME: &str = "must-pv-ph18-v1";

/// Petición Modbus pendiente de respuesta (para conocer la dirección inicial).
#[derive(Debug, Clone, Copy)]
struct PendingRequest {
    slave: u8,
    function: u8,
    start: u16,
    count: u16,
}

/// Sesión de decodificación por conexión: correlaciona peticiones con
/// respuestas y va acumulando la última foto de métricas conocidas.
#[derive(Debug, Default)]
pub struct MustSession {
    pending: VecDeque<PendingRequest>,
    model: Option<String>,
    metrics: BTreeMap<String, MetricValue>,
}

impl MustSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub fn metrics(&self) -> &BTreeMap<String, MetricValue> {
        &self.metrics
    }

    /// Registra una petición de lectura del servidor hacia el inversor.
    pub fn on_request(&mut self, frame: &ModbusRtuFrame) {
        if let ModbusRtuFrame::Request {
            slave,
            function,
            start,
            count,
        } = *frame
        {
            self.pending.push_back(PendingRequest {
                slave,
                function,
                start,
                count,
            });
        }
    }

    /// Procesa una respuesta del dongle y devuelve una `Measurement` con la
    /// foto acumulada si el bloque contenía registros conocidos.
    pub fn on_response(
        &mut self,
        frame: &ModbusRtuFrame,
        frame_hex: &str,
        ts: DateTime<Utc>,
        device_id: &str,
    ) -> Option<Measurement> {
        let ModbusRtuFrame::Response {
            slave,
            function,
            data,
        } = frame
        else {
            return None;
        };
        if data.len() % 2 != 0 {
            return None;
        }

        let pos = self
            .pending
            .iter()
            .position(|p| p.slave == *slave && p.function == *function)?;
        let req = self.pending.remove(pos)?;
        if req.count == 0 {
            return None;
        }

        let words: Vec<u16> = data
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();

        let touched = decode_registers(req.start, &words, &mut self.metrics, &mut self.model);
        if touched == 0 {
            // Un bloque sin campos conocidos (p. ej. reservado/calibración)
            // no produce medida.
            return None;
        }

        let model = self
            .model
            .clone()
            .unwrap_or_else(|| "desconocido".to_string());
        let mut m = Measurement::new(device_id, "MUST", model, "eybond", "relay");
        m.ts = ts;
        m.metrics = self.metrics.clone();
        m.raw = Some(RawInfo {
            decoder: DECODER_NAME.to_string(),
            frame_hex: frame_hex.to_string(),
        });
        Some(m)
    }
}

struct Block<'a> {
    start: u16,
    words: &'a [u16],
}

impl<'a> Block<'a> {
    fn get(&self, reg: u16) -> Option<u16> {
        let idx = usize::from(reg.checked_sub(self.start)?);
        self.words.get(idx).copied()
    }
}

fn put_num(
    metrics: &mut BTreeMap<String, MetricValue>,
    b: &Block,
    reg: u16,
    key: &str,
    divisor: f64,
    signed: bool,
) -> usize {
    if let Some(raw) = b.get(reg) {
        let mut value = raw as f64;
        if signed && raw >= 0x8000 {
            value = (raw as i16) as f64;
        }
        metrics.insert(key.to_string(), MetricValue::Number(value / divisor));
        1
    } else {
        0
    }
}

fn put_num_negated(
    metrics: &mut BTreeMap<String, MetricValue>,
    b: &Block,
    reg: u16,
    key: &str,
    divisor: f64,
    signed: bool,
) -> usize {
    if let Some(raw) = b.get(reg) {
        let mut value = raw as f64;
        if signed && raw >= 0x8000 {
            value = (raw as i16) as f64;
        }
        metrics.insert(
            key.to_string(),
            MetricValue::Number(-(value / divisor)),
        );
        1
    } else {
        0
    }
}

fn put_bool(
    metrics: &mut BTreeMap<String, MetricValue>,
    b: &Block,
    reg: u16,
    key: &str,
) -> usize {
    if let Some(raw) = b.get(reg) {
        metrics.insert(key.to_string(), MetricValue::Bool(raw != 0));
        1
    } else {
        0
    }
}

fn put_enum(
    metrics: &mut BTreeMap<String, MetricValue>,
    b: &Block,
    reg: u16,
    key: &str,
    map: fn(u16) -> Option<&'static str>,
) -> usize {
    if let Some(raw) = b.get(reg) {
        if let Some(label) = map(raw) {
            metrics.insert(key.to_string(), MetricValue::Text(label.to_string()));
            return 1;
        }
    }
    0
}

fn put_energy_pair(
    metrics: &mut BTreeMap<String, MetricValue>,
    b: &Block,
    high_reg: u16,
    key: &str,
) -> usize {
    match (b.get(high_reg), b.get(high_reg + 1)) {
        (Some(high), Some(low)) => {
            // Alto en 1000 kWh y bajo en 0,1 kWh → (alto*10000 + bajo)/10 kWh.
            let value = f64::from(u32::from(high) * 10_000 + u32::from(low)) / 10.0;
            metrics.insert(key.to_string(), MetricValue::Number(value));
            1
        }
        _ => 0,
    }
}

fn ascii_word(word: u16) -> Option<String> {
    let bytes = [(word >> 8) as u8, (word & 0xff) as u8];
    if bytes.iter().all(|b| b.is_ascii_alphanumeric()) {
        Some(String::from_utf8_lossy(&bytes).into_owned())
    } else {
        None
    }
}

fn format_version(raw: u16) -> String {
    format!("{}.{:02}.{:02}", raw / 10000, (raw / 100) % 100, raw % 100)
}

fn inverter_mode(v: u16) -> Option<&'static str> {
    match v {
        0 => Some("power_on"),
        1 => Some("self_test"),
        2 => Some("off_grid"),
        3 => Some("grid_tie"),
        4 => Some("bypass"),
        5 => Some("stop"),
        6 => Some("grid_charging"),
        _ => None,
    }
}

fn pv_charger_workstate(v: u16) -> Option<&'static str> {
    match v {
        0 => Some("initialization"),
        1 => Some("self_test"),
        2 => Some("work"),
        3 => Some("stop"),
        _ => None,
    }
}

fn mppt_state(v: u16) -> Option<&'static str> {
    match v {
        0 => Some("stop"),
        1 => Some("mppt"),
        2 => Some("current_limit"),
        _ => None,
    }
}

fn charge_state(v: u16) -> Option<&'static str> {
    match v {
        0 => Some("stop"),
        1 => Some("absorb"),
        2 => Some("float"),
        3 => Some("eq"),
        _ => None,
    }
}

fn battery_type(v: u16) -> Option<&'static str> {
    match v {
        0 => Some("no_choose"),
        1 => Some("user_defined"),
        2 => Some("lithium"),
        3 => Some("sealed_lead"),
        4 => Some("agm"),
        5 => Some("gel"),
        6 => Some("flooded"),
        _ => None,
    }
}

fn charge_source_priority(v: u16) -> Option<&'static str> {
    match v {
        0 => Some("solar_first"),
        2 => Some("solar_and_utility"),
        3 => Some("only_solar"),
        _ => None,
    }
}

fn energy_use_mode(v: u16) -> Option<&'static str> {
    match v {
        1 => Some("SBU"),
        2 => Some("SUB"),
        3 => Some("UTI"),
        4 => Some("SOL"),
        _ => None,
    }
}

fn grid_protect_standard(v: u16) -> Option<&'static str> {
    match v {
        0 => Some("VDE4105"),
        1 => Some("UPS"),
        2 => Some("Home"),
        3 => Some("GEN"),
        _ => None,
    }
}

fn solar_use_aim(v: u16) -> Option<&'static str> {
    match v {
        0 => Some("LBU"),
        1 => Some("BLU"),
        _ => None,
    }
}

/// Decodifica un bloque de registros y actualiza `metrics`/`model`.
/// Devuelve el número de campos reconocidos (0 = bloque ignorado).
pub fn decode_registers(
    start: u16,
    words: &[u16],
    metrics: &mut BTreeMap<String, MetricValue>,
    model: &mut Option<String>,
) -> usize {
    let b = Block { start, words };
    let mut touched = 0usize;

    // --- Identidad (20000..20016) ---
    if let Some(low) = b.get(20001) {
        let prefix = b.get(20000).and_then(ascii_word);
        let inferred = match prefix.as_deref() {
            Some(p) if matches!(p, "PH" | "EP" | "PV") => Some(format!("{p}{low}")),
            _ if (1000..=12000).contains(&low) => Some(format!("PV{low}")),
            _ => None,
        };
        if let Some(name) = inferred {
            *model = Some(name);
            touched += 1;
        }
    }
    for (reg, key) in [
        (20004, "hardware_version"),
        (20005, "software_version"),
        (20006, "protocol_version"),
    ] {
        if let Some(raw) = b.get(reg) {
            if raw != 0 && raw != 0xffff {
                metrics.insert(
                    key.to_string(),
                    MetricValue::Text(format_version(raw)),
                );
                touched += 1;
            }
        }
    }

    // --- Estado del cargador PV (15201..15221 y PV2 16205..16208) ---
    touched += put_enum(metrics, &b, 15201, "pv_charger_state", pv_charger_workstate);
    touched += put_enum(metrics, &b, 15202, "mppt_state", mppt_state);
    touched += put_enum(metrics, &b, 15203, "pv_charge_state", charge_state);
    touched += put_num(metrics, &b, 15205, "pv1_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 15206, "charger_battery_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 15207, "pv1_current_a", 10.0, false);
    touched += put_num(metrics, &b, 15208, "pv1_power_w", 1.0, false);
    touched += put_num(metrics, &b, 15209, "mppt_temperature_c", 1.0, false);
    touched += put_bool(metrics, &b, 15212, "pv_relay");
    touched += put_num(metrics, &b, 15213, "pv_error_code", 1.0, false);
    touched += put_num(metrics, &b, 15214, "pv_warning_code", 1.0, false);
    touched += put_energy_pair(metrics, &b, 15217, "energy_pv_total_kwh");
    touched += put_num(metrics, &b, 15219, "pv_operating_days", 1.0, false);

    // Segunda entrada PV (presente en algunos bloques de 4 palabras).
    touched += put_num(metrics, &b, 16205, "pv2_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 16207, "pv2_current_a", 10.0, false);
    touched += put_num(metrics, &b, 16208, "pv2_power_w", 1.0, false);

    // --- Estado del inversor (25201..25274) ---
    touched += put_enum(metrics, &b, 25201, "inverter_mode", inverter_mode);
    touched += put_num(metrics, &b, 25202, "ac_voltage_grade_v", 1.0, false);
    touched += put_num(metrics, &b, 25203, "rated_power_va", 1.0, false);
    touched += put_num(metrics, &b, 25205, "battery_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 25206, "ac_output_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 25207, "grid_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 25208, "inverter_bus_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 25209, "inverter_control_current_a", 10.0, false);
    touched += put_num(metrics, &b, 25210, "inverter_current_a", 10.0, false);
    touched += put_num(metrics, &b, 25211, "grid_current_a", 10.0, false);
    touched += put_num(metrics, &b, 25212, "load_current_a", 10.0, false);
    touched += put_num(metrics, &b, 25213, "inverter_power_w", 1.0, true);
    // El MUST reporta PGrid con signo negativo cuando importa de la red.
    // Convención canónica: positivo = importación de red, negativo = exportación.
    touched += put_num_negated(metrics, &b, 25214, "grid_power_w", 1.0, true);
    touched += put_num(metrics, &b, 25215, "load_power_w", 1.0, false);
    // Nota: el protocolo 1.4.15 documenta `load percent` en 1 %; alguna
    // integración de HA aplica /100 a otras variantes. Se deja en % entero.
    touched += put_num(metrics, &b, 25216, "load_percent", 1.0, false);
    touched += put_num(metrics, &b, 25217, "inverter_apparent_power_va", 1.0, false);
    touched += put_num(metrics, &b, 25218, "grid_apparent_power_va", 1.0, false);
    touched += put_num(metrics, &b, 25219, "load_apparent_power_va", 1.0, false);
    touched += put_num(metrics, &b, 25225, "ac_output_frequency_hz", 100.0, false);
    touched += put_num(metrics, &b, 25226, "grid_frequency_hz", 100.0, false);
    touched += put_num(metrics, &b, 25233, "temperature_c", 1.0, false);
    touched += put_num(metrics, &b, 25234, "transformer_temperature_c", 1.0, false);
    touched += put_num(metrics, &b, 25235, "dc_radiator_temperature_c", 1.0, false);

    // Contadores de energía: par alto (1000 kWh) + bajo (0,1 kWh).
    for (high_reg, key) in [
        (25245, "energy_inverter_charger_total_kwh"),
        (25247, "energy_battery_discharge_kwh"),
        (25249, "energy_grid_buy_total_kwh"),
        (25251, "energy_grid_sell_total_kwh"),
        (25253, "energy_load_total_kwh"),
        (25255, "energy_self_use_total_kwh"),
        (25257, "energy_pv_sell_total_kwh"),
        (25259, "energy_grid_charge_total_kwh"),
    ] {
        touched += put_energy_pair(metrics, &b, high_reg, key);
    }

    touched += put_num(metrics, &b, 25273, "battery_power_w", 1.0, true);
    touched += put_num(metrics, &b, 25274, "battery_current_a", 1.0, true);

    // --- Configuración del cargador (10101..10123) ---
    touched += put_num(metrics, &b, 10103, "float_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 10104, "absorption_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 10108, "pv_max_charge_current_a", 10.0, false);
    if let Some(raw) = b.get(10110) {
        if let Some(label) = battery_type(raw) {
            metrics.insert(
                "battery_type".to_string(),
                MetricValue::Text(label.to_string()),
            );
            touched += 1;
        }
    }
    touched += put_num(metrics, &b, 10111, "battery_capacity_ah", 1.0, false);
    touched += put_bool(metrics, &b, 10118, "battery_equalization_enable");
    touched += put_num(metrics, &b, 10119, "battery_equalization_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 10121, "battery_equalization_time_min", 1.0, false);
    touched += put_num(metrics, &b, 10122, "battery_equalization_timeout_min", 1.0, false);
    touched += put_num(metrics, &b, 10123, "battery_equalization_interval_days", 1.0, false);

    // --- Configuración del inversor (20101..20143) ---
    touched += put_bool(metrics, &b, 20101, "offgrid_output_enable");
    touched += put_num(metrics, &b, 20102, "inverter_output_voltage_set_v", 10.0, false);
    touched += put_num(metrics, &b, 20103, "inverter_output_frequency_set_hz", 100.0, false);
    touched += put_bool(metrics, &b, 20104, "power_save_mode");
    touched += put_bool(metrics, &b, 20106, "grid_charge_enable");
    touched += put_bool(metrics, &b, 20108, "discharge_to_grid_enable");
    touched += put_enum(metrics, &b, 20109, "energy_use_mode", energy_use_mode);
    touched += put_enum(metrics, &b, 20111, "grid_protect_standard", grid_protect_standard);
    touched += put_enum(metrics, &b, 20112, "solar_use_aim", solar_use_aim);
    touched += put_num(metrics, &b, 20113, "max_discharge_current_a", 10.0, false);
    touched += put_num(metrics, &b, 20118, "battery_stop_discharge_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 20119, "battery_stop_charge_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 20125, "grid_max_charge_current_a", 10.0, false);
    touched += put_num(metrics, &b, 20127, "battery_low_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 20128, "battery_high_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 20132, "max_combined_charge_current_a", 10.0, false);
    touched += put_num(metrics, &b, 20142, "system_settings_bitmask", 1.0, false);
    touched += put_enum(metrics, &b, 20143, "charge_source_priority", charge_source_priority);

    // --- Bloque BMS opcional (109..113; PV3300/PV3900 con BMS) ---
    touched += put_num(metrics, &b, 109, "bms_battery_voltage_v", 10.0, false);
    touched += put_num(metrics, &b, 110, "bms_battery_current_a", 10.0, true);
    touched += put_num(metrics, &b, 111, "bms_battery_temperature_c", 1.0, false);
    if let Some(raw) = b.get(113) {
        let soc = (raw as i16) as i32;
        if (0..=100).contains(&soc) {
            metrics.insert("battery_soc_pct".to_string(), MetricValue::Number(soc as f64));
            touched += 1;
        }
    }

    touched
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(bytes: &[u8]) -> Vec<u16> {
        bytes
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect()
    }

    fn num(m: &Measurement, key: &str) -> Option<f64> {
        match m.metrics.get(key) {
            Some(MetricValue::Number(v)) => Some(*v),
            _ => None,
        }
    }

    fn text<'a>(m: &'a Measurement, key: &str) -> Option<&'a str> {
        match m.metrics.get(key) {
            Some(MetricValue::Text(v)) => Some(v.as_str()),
            _ => None,
        }
    }

    #[test]
    fn decodifica_bloque_identidad() {
        let mut metrics = BTreeMap::new();
        let mut model = None;
        let w = [
            3900, 0xffff, 0xffff, 10005, 10005, 10417, 0xffff, 0xffff, 16384, 16384,
        ];
        let n = decode_registers(20001, &w, &mut metrics, &mut model);
        assert!(n >= 4);
        assert_eq!(model.as_deref(), Some("PV3900"));
        assert_eq!(
            metrics.get("software_version"),
            Some(&MetricValue::Text("1.00.05".into()))
        );
        assert_eq!(
            metrics.get("protocol_version"),
            Some(&MetricValue::Text("1.04.17".into()))
        );
    }

    #[test]
    fn decodifica_bloque_inversor() {
        let words_inv = [
            2u16, 230, 12000, 1, 519, 2199, 0, 0, 0, 76, 0, 85, 773, 0, 752, 8, 883, 0, 1036,
            699, 425, 0, 734, 52, 6000, 0, 2254, 0, 0, 0, 0, 0, 28, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 3089, 0, 4678, 0, 0, 0, 4571, 0, 3097, 0, 0, 0, 1382, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 780, 15,
        ];
        let mut metrics = BTreeMap::new();
        let mut model = None;
        decode_registers(25201, &words_inv, &mut metrics, &mut model);

        let m = Measurement {
            ts: Utc::now(),
            device_id: "test".into(),
            brand: "MUST".into(),
            model: "PV3900".into(),
            adapter: "eybond".into(),
            source: "relay".into(),
            quality: "ok".into(),
            metrics,
            raw: None,
        };
        assert_eq!(text(&m, "inverter_mode"), Some("off_grid"));
        assert_eq!(num(&m, "battery_voltage_v"), Some(51.9));
        assert_eq!(num(&m, "ac_output_voltage_v"), Some(219.9));
        assert_eq!(num(&m, "load_power_w"), Some(752.0));
        assert_eq!(num(&m, "inverter_power_w"), Some(773.0));
        assert_eq!(num(&m, "load_percent"), Some(8.0));
        assert_eq!(num(&m, "ac_output_frequency_hz"), Some(60.0));
        assert_eq!(num(&m, "temperature_c"), Some(28.0));
        assert_eq!(num(&m, "battery_power_w"), Some(780.0));
        assert_eq!(num(&m, "battery_current_a"), Some(15.0));
        assert_eq!(num(&m, "energy_battery_discharge_kwh"), Some(308.9));
        assert_eq!(num(&m, "energy_grid_buy_total_kwh"), Some(467.8));
        assert_eq!(num(&m, "energy_load_total_kwh"), Some(457.1));
        assert_eq!(num(&m, "energy_self_use_total_kwh"), Some(309.7));
        assert_eq!(num(&m, "energy_grid_charge_total_kwh"), Some(138.2));
    }

    #[test]
    fn normaliza_signo_potencia_red() {
        let mut metrics = BTreeMap::new();
        let mut model = None;
        // El inversor reporta -1252 cuando importa 1252 W de la red.
        decode_registers(25214, &[(-1252i16) as u16], &mut metrics, &mut model);
        assert_eq!(
            metrics.get("grid_power_w"),
            Some(&MetricValue::Number(1252.0))
        );
        // Y positivo cuando exporta: se normaliza a negativo.
        decode_registers(25214, &[500], &mut metrics, &mut model);
        assert_eq!(
            metrics.get("grid_power_w"),
            Some(&MetricValue::Number(-500.0))
        );
    }

    #[test]
    fn decodifica_config_y_bms() {
        let mut metrics = BTreeMap::new();
        let mut model = None;

        // 20101..20132 (32 palabras)
        let cfg = [
            1u16, 2200, 6000, 0, 1, 1, 1, 0, 3, 0, 1, 1, 217, 217, 217, 217, 495, 500, 536, 1,
            0, 0, 0, 0, 590, 100, 480, 600, 2, 200, 500, 2000,
        ];
        decode_registers(20101, &cfg, &mut metrics, &mut model);
        // 20142..20143
        decode_registers(20142, &[523, 2], &mut metrics, &mut model);
        // 10101..10112
        let chg = [1u16, 500, 574, 575, 340, 360, 600, 1000, 100, 2, 200, 0];
        decode_registers(10101, &chg, &mut metrics, &mut model);
        // BMS 109..113
        decode_registers(109, &[523, 65057, 24, 0, 45], &mut metrics, &mut model);

        assert_eq!(metrics.get("offgrid_output_enable"), Some(&MetricValue::Bool(true)));
        assert_eq!(metrics.get("inverter_output_voltage_set_v"), Some(&MetricValue::Number(220.0)));
        assert_eq!(metrics.get("inverter_output_frequency_set_hz"), Some(&MetricValue::Number(60.0)));
        assert_eq!(metrics.get("energy_use_mode"), Some(&MetricValue::Text("UTI".into())));
        assert_eq!(metrics.get("charge_source_priority"), Some(&MetricValue::Text("solar_and_utility".into())));
        assert_eq!(metrics.get("battery_type"), Some(&MetricValue::Text("lithium".into())));
        assert_eq!(metrics.get("battery_capacity_ah"), Some(&MetricValue::Number(200.0)));
        assert_eq!(metrics.get("float_voltage_v"), Some(&MetricValue::Number(57.4)));
        assert_eq!(metrics.get("absorption_voltage_v"), Some(&MetricValue::Number(57.5)));
        assert_eq!(metrics.get("pv_max_charge_current_a"), Some(&MetricValue::Number(100.0)));
        assert_eq!(metrics.get("max_combined_charge_current_a"), Some(&MetricValue::Number(200.0)));
        assert_eq!(metrics.get("bms_battery_voltage_v"), Some(&MetricValue::Number(52.3)));
        assert_eq!(metrics.get("bms_battery_current_a"), Some(&MetricValue::Number(-47.9)));
        assert_eq!(metrics.get("bms_battery_temperature_c"), Some(&MetricValue::Number(24.0)));
        assert_eq!(metrics.get("battery_soc_pct"), Some(&MetricValue::Number(45.0)));
    }

    #[test]
    fn respuesta_sin_peticion_se_ignora() {
        let mut session = MustSession::new();
        let frame = ModbusRtuFrame::Response {
            slave: 4,
            function: 3,
            data: bytes::Bytes::from_static(&[0xff, 0xff]),
        };
        assert!(session.on_response(&frame, "040302ffff75f4", Utc::now(), "test").is_none());
    }

    #[test]
    fn correlaciona_peticion_y_respuesta() {
        let mut session = MustSession::new();
        let req = ModbusRtuFrame::Request {
            slave: 4,
            function: 3,
            start: 20001,
            count: 16,
        };
        let data = words(&[
            0x0f, 0x3c, 0xff, 0xff, 0xff, 0xff, 0x27, 0x15, 0x27, 0x15, 0x28, 0xb1, 0xff, 0xff,
            0xff, 0xff, 0x40, 0x00, 0x40, 0x00, 0x40, 0x00, 0x40, 0x00, 0x40, 0x00, 0x40, 0x00,
            0x40, 0x00, 0x40, 0x00,
        ]);
        let resp = ModbusRtuFrame::Response {
            slave: 4,
            function: 3,
            data: bytes::Bytes::from(
                data.iter()
                    .flat_map(|w| w.to_be_bytes())
                    .collect::<Vec<u8>>(),
            ),
        };
        session.on_request(&req);
        let m = session.on_response(&resp, "hex", Utc::now(), "test").expect("medida");
        assert_eq!(m.model, "PV3900");
        assert_eq!(m.brand, "MUST");
        assert_eq!(m.raw.as_ref().unwrap().decoder, DECODER_NAME);
    }
}
