use bytes::Bytes;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamKind {
    At,
    Binary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedChunk {
    pub stream: StreamKind,
    pub payload: Bytes,
}

/// Estado por conexión+dirección: acumula bytes parciales y emite trozos
/// clasificados.
///
/// Regla F1:
/// - Si lo pendiente empieza por `AT`, se espera a `\r\n` y se emite una línea
///   AT completa (puede quedar retenida entre lecturas).
/// - Cualquier otro byte se emite como bloque binario sin reinterpretar.
#[derive(Debug, Default)]
pub struct EyebondSniffer {
    buf: Vec<u8>,
}

impl EyebondSniffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, data: &[u8]) -> Vec<ParsedChunk> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            if self.buf.is_empty() {
                break;
            }
            if self.buf.starts_with(b"AT") {
                if let Some(pos) = find_crlf(&self.buf) {
                    let line: Vec<u8> = self.buf.drain(..pos + 2).collect();
                    out.push(ParsedChunk {
                        stream: StreamKind::At,
                        payload: Bytes::from(line),
                    });
                    continue;
                }
                // Línea incompleta: esperar más bytes.
                break;
            }
            // Binario: emitir todo lo pendiente (el framing fino es F2).
            let raw: Vec<u8> = std::mem::take(&mut self.buf);
            out.push(ParsedChunk {
                stream: StreamKind::Binary,
                payload: Bytes::from(raw),
            });
        }
        out
    }

    /// Vacía lo que quede pendiente (p. ej. al cerrar la conexión).
    pub fn flush(&mut self) -> Option<ParsedChunk> {
        if self.buf.is_empty() {
            return None;
        }
        let raw = std::mem::take(&mut self.buf);
        let stream = if raw.starts_with(b"AT") {
            StreamKind::At
        } else {
            StreamKind::Binary
        };
        Some(ParsedChunk {
            stream,
            payload: Bytes::from(raw),
        })
    }
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separa_lineas_at() {
        let mut s = EyebondSniffer::new();
        let chunks = s.feed(b"AT+DTUPN?\r\nAT+ATVER?\r\n");
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].stream, StreamKind::At);
        assert_eq!(&chunks[0].payload[..], b"AT+DTUPN?\r\n");
        assert_eq!(&chunks[1].payload[..], b"AT+ATVER?\r\n");
    }

    #[test]
    fn linea_at_partida_entre_lecturas() {
        let mut s = EyebondSniffer::new();
        assert!(s.feed(b"AT+DTUP").is_empty());
        let chunks = s.feed(b"N?\r\n");
        assert_eq!(chunks.len(), 1);
        assert_eq!(&chunks[0].payload[..], b"AT+DTUPN?\r\n");
    }

    #[test]
    fn binario_pasa_intacto() {
        let mut s = EyebondSniffer::new();
        let frame = b"\x04\x03\x4e\x27\x00\x01\x23\x7c";
        let chunks = s.feed(frame);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].stream, StreamKind::Binary);
        assert_eq!(&chunks[0].payload[..], frame);
    }

    #[test]
    fn flush_emite_resto() {
        let mut s = EyebondSniffer::new();
        assert!(s.feed(b"AT+PARCIAL").is_empty());
        let c = s.flush().expect("resto");
        assert_eq!(c.stream, StreamKind::At);
    }
}
