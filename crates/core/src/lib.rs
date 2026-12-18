//! Núcleo agnóstico de marca: modelo canónico y contrato de adaptadores.

pub mod adapter;
pub mod model;
pub mod store;

pub use adapter::{Adapter, Capabilities};
pub use model::{Measurement, MetricValue, RawInfo};
pub use store::{DeviceInfo, EventRecord, Store};
