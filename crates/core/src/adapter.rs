use crate::model::Measurement;
use async_trait::async_trait;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub read: bool,
    pub control: bool,
}

/// Contrato que implementa cada marca/protocolo en su crate de adaptador.
#[async_trait]
pub trait Adapter: Send + Sync {
    fn name(&self) -> &'static str;
    fn brands(&self) -> &'static [&'static str];
    fn capabilities(&self) -> Capabilities;

    /// Bucle principal: emite medidas por `emit` hasta cancelación o error.
    async fn run(&self, emit: mpsc::Sender<Measurement>) -> anyhow::Result<()>;

    /// Escritura de parámetros; solo adaptadores con `control`.
    async fn write(&self, key: &str, _value: &str) -> anyhow::Result<()> {
        anyhow::bail!("control no soportado por {} (clave {key})", self.name())
    }
}
