use inversor_adapter_eybond::{EyebondSniffer, StreamKind};

fn hex_decode(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

#[test]
fn fixture_sesion_real_must() {
    let raw = include_str!("fixtures/session_01.hex");
    let mut s2c = EyebondSniffer::new();
    let mut c2s = EyebondSniffer::new();

    let mut at_s2c = Vec::new();
    let mut at_c2s = Vec::new();
    let mut bin_s2c = Vec::new();
    let mut bin_c2s = Vec::new();

    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (dir, hex) = line.split_once(' ').expect("dir hex");
        let bytes = hex_decode(hex);
        let (sniffer, ats, bins) = if dir == "s2c" {
            (&mut s2c, &mut at_s2c, &mut bin_s2c)
        } else {
            (&mut c2s, &mut at_c2s, &mut bin_c2s)
        };
        for chunk in sniffer.feed(&bytes) {
            match chunk.stream {
                StreamKind::At => ats.push(String::from_utf8(chunk.payload.to_vec()).unwrap()),
                StreamKind::Binary => bins.push(chunk.payload.to_vec()),
            }
        }
    }

    assert_eq!(
        at_s2c,
        vec![
            "AT+DTUPN?\r\n",
            "AT+ATVER?\r\n",
            "AT+FWVER?\r\n",
            "AT+WFSS?\r\n",
            "AT+CLDSRVHOST1?\r\n",
        ]
    );
    assert_eq!(
        at_c2s,
        vec![
            "AT+DTUPN:I20000251693468976\r\n",
            "AT+ATVER:1.14\r\n",
            "AT+FWVER:8.50.18.3\r\n",
            "AT+WFSS:-59\r\n",
            "AT+CLDSRVHOST1:iot.eybond.com,18899,TCP\r\n",
        ]
    );
    assert_eq!(bin_s2c.len(), 3);
    assert_eq!(bin_s2c[0], hex_decode("04034e270001237c"));
    assert_eq!(bin_c2s.len(), 2);
    assert!(bin_c2s[1].starts_with(&[0x04, 0x03, 0x20, 0x0f]));
    assert!(s2c.flush().is_none());
    assert!(c2s.flush().is_none());
}
