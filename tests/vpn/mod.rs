//! Поддельный VPN Джарвиса: локальный SOCKS5 с паролем, как у плагина `vpn`. Помнит, куда просили соединение.

use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub struct Vpn {
    socks: String,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Vpn {
    /// Все соединения ведёт на `to`: имена вроде `spotify.test` настоящими быть не обязаны.
    pub async fn start(to: String) -> Vpn {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (socks, asked) = (l.local_addr().unwrap().to_string(), Arc::new(Mutex::new(Vec::new())));
        let seen = asked.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                tokio::spawn(client(s, to.clone(), seen.clone()));
            }
        });
        Vpn { socks, asked }
    }

    /// Ответ ядра на `network`.
    pub fn route(&self) -> Value {
        json!({"socks": self.socks, "user": "u", "pass": "p", "udp": false})
    }

    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

async fn client(mut s: TcpStream, to: String, asked: Arc<Mutex<Vec<String>>>) -> Option<()> {
    let [_, n] = read::<2>(&mut s).await?;
    s.read_exact(&mut vec![0; n as usize]).await.ok()?;
    s.write_all(&[5, 2]).await.ok()?;
    let login = read::<5>(&mut s).await?;
    assert_eq!(&login, b"\x01\x01u\x01p", "имя и пароль VPN");
    s.write_all(&[1, 0]).await.ok()?;
    let [_, cmd, _, kind] = read::<4>(&mut s).await?;
    assert_eq!(cmd, 1);
    let host = match kind {
        1 => std::net::Ipv4Addr::from(read::<4>(&mut s).await?).to_string(),
        3 => {
            let mut name = vec![0; s.read_u8().await.ok()? as usize];
            s.read_exact(&mut name).await.ok()?;
            String::from_utf8(name).unwrap()
        }
        k => panic!("адрес вида {k}"),
    };
    let port = s.read_u16().await.ok()?;
    asked.lock().unwrap().push(format!("{host}:{port}"));
    let mut far = TcpStream::connect(to).await.unwrap();
    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.ok()?;
    tokio::io::copy_bidirectional(&mut s, &mut far).await.ok()?;
    Some(())
}

async fn read<const N: usize>(s: &mut TcpStream) -> Option<[u8; N]> {
    let mut b = [0; N];
    s.read_exact(&mut b).await.ok()?;
    Some(b)
}
