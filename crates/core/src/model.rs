use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Valor de una métrica normalizada.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MetricValue {
    Number(f64),
    Text(String),
    Bool(bool),
}

impl From<f64> for MetricValue {
    fn from(v: f64) -> Self {
        MetricValue::Number(v)
    }
}

impl From<i64> for MetricValue {
    fn from(v: i64) -> Self {
        MetricValue::Number(v as f64)
    }
}

impl From<String> for MetricValue {
    fn from(v: String) -> Self {
        MetricValue::Text(v)
    }
}

impl From<&str> for MetricValue {
    fn from(v: &str) -> Self {
        MetricValue::Text(v.to_string())
    }
}

impl From<bool> for MetricValue {
    fn from(v: bool) -> Self {
        MetricValue::Bool(v)
    }
}

/// Información de la trama original de la que sale la medida.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawInfo {
    pub decoder: String,
    pub frame_hex: String,
}

/// Medida normalizada, común a todas las marcas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measurement {
    pub ts: DateTime<Utc>,
    pub device_id: String,
    pub brand: String,
    pub model: String,
    pub adapter: String,
    /// relay | local | serial | cloud
    pub source: String,
    /// ok | partial | raw
    pub quality: String,
    pub metrics: BTreeMap<String, MetricValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<RawInfo>,
}

impl Measurement {
    pub fn new(
        device_id: impl Into<String>,
        brand: impl Into<String>,
        model: impl Into<String>,
        adapter: impl Into<String>,
        source: impl Into<String>,
    ) -> Self {
        Self {
            ts: Utc::now(),
            device_id: device_id.into(),
            brand: brand.into(),
            model: model.into(),
            adapter: adapter.into(),
            source: source.into(),
            quality: "ok".to_string(),
            metrics: BTreeMap::new(),
            raw: None,
        }
    }

    pub fn with_metric(mut self, key: impl Into<String>, value: impl Into<MetricValue>) -> Self {
        self.metrics.insert(key.into(), value.into());
        self
    }
}
