use solarhub_transport::{run_relay, Direction, RelayEndpoint};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

/// Reserva un puerto libre y lo libera (pequeña carrera aceptable en test).
async fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    l.local_addr().unwrap().port()
}

#[tokio::test]
async fn relay_reenvia_bytes_y_emite_eventos() {
    // Upstream de prueba: echo.
    let up = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = up.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                loop {
                    match sock.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if sock.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });

    let listen: SocketAddr = format!("127.0.0.1:{}", free_port().await).parse().unwrap();
    let (tx, mut rx) = mpsc::channel(32);
    let ep = RelayEndpoint {
        listen,
        upstream: up_addr.to_string(),
    };
    tokio::spawn(async move {
        let _ = run_relay(ep, tx).await;
    });
    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut client = TcpStream::connect(listen).await.unwrap();
    client.write_all(b"AT+DTUPN?\r\n").await.unwrap();

    let mut echoed = [0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(2), client.read(&mut echoed))
        .await
        .expect("timeout esperando eco")
        .unwrap();
    assert_eq!(&echoed[..n], b"AT+DTUPN?\r\n");

    let mut saw_c2s = false;
    let mut saw_s2c = false;
    for _ in 0..2 {
        let ev = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("timeout esperando evento")
            .expect("canal cerrado");
        match ev.direction {
            Direction::ClientToServer => {
                assert_eq!(&ev.data[..], b"AT+DTUPN?\r\n");
                saw_c2s = true;
            }
            Direction::ServerToClient => {
                assert_eq!(&ev.data[..], b"AT+DTUPN?\r\n");
                saw_s2c = true;
            }
        }
    }
    assert!(saw_c2s && saw_s2c);
}
