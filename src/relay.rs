//! Местный прокси, через который ходит Soloist, когда для Spotify включён VPN.
//!
//! Плеер сам качает музыку и умеет `ALL_PROXY`, но узнаёт его только при запуске, а адрес VPN
//! меняется вместе с сервером. Поэтому Soloist знает один постоянный адрес, а куда вести
//! соединение, решаем здесь: через VPN или напрямую. Слушаем только саму колонку и только с паролем.

use crate::net::{self, Road, Route};
use serde_json::{Value, json};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const USER: &str = "soloist";
/// Столько даём на знакомство и на соединение с сервером.
const HELLO: Duration = Duration::from_secs(10);
const REACH: Duration = Duration::from_secs(20);

pub struct Relay {
    /// Для `ALL_PROXY`. `socks5h`: имена серверов разбирает прокси, а не плеер.
    pub url: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn url(port: u64, pass: &str) -> String {
    format!("socks5h://{USER}:{pass}@127.0.0.1:{port}")
}

fn read(file: &Path) -> Option<(u64, String)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    Some((v["port"].as_u64()?, v["pass"].as_str()?.to_string()))
}

/// Адрес, который Soloist мог получить в прошлый раз.
pub fn saved(file: &Path) -> Option<String> {
    read(file).map(|(port, pass)| url(port, &pass))
}

impl Relay {
    /// Порт и пароль прежние: Soloist работает дольше плагина и помнит старый адрес.
    pub async fn open(file: &Path, road: Road) -> io::Result<Relay> {
        let (port, pass) = read(file).unwrap_or_else(|| (0, crate::login::random_hex(16)));
        let listener = match TcpListener::bind(("127.0.0.1", port as u16)).await {
            Ok(l) => l,
            Err(_) => TcpListener::bind("127.0.0.1:0").await?,
        };
        let port = u64::from(listener.local_addr()?.port());
        crate::keys::write_private(file, &json!({"port": port, "pass": pass}).to_string())?;
        let url = url(port, &pass);
        let pass: Arc<str> = pass.into();
        let task = tokio::spawn(async move {
            // Вместе с прокси закрываются и его соединения.
            let mut open = tokio::task::JoinSet::new();
            loop {
                while open.try_join_next().is_some() {}
                match listener.accept().await {
                    Ok((s, _)) => drop(open.spawn(client(s, pass.clone(), road.clone()))),
                    Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                }
            }
        });
        Ok(Relay { url, task })
    }
}

async fn client(mut near: TcpStream, pass: Arc<str>, mut road: Road) {
    let Ok(Ok(target)) = tokio::time::timeout(HELLO, greet(&mut near, &pass)).await else { return };
    let route = net::known(&mut road).await;
    let far = tokio::time::timeout(REACH, reach(&route, &target)).await;
    let far = far.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
    let code = if far.is_ok() { 0 } else { 1 };
    if near.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await.is_err() {
        return;
    }
    let Ok(mut far) = far else { return };
    tokio::select! {
        _ = tokio::io::copy_bidirectional(&mut near, &mut far) => {}
        // Дорога другая: Soloist откроет соединение заново, уже по ней.
        _ = road.wait_for(|now| now.as_ref() != Some(&route)) => {}
    }
}

/// Куда просят соединить, как это записано в SOCKS5: вид адреса, адрес и порт.
type Target = Vec<u8>;

async fn array<const N: usize>(s: &mut TcpStream) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    s.read_exact(&mut b).await?;
    Ok(b)
}

/// Строка с длиной в первом байте.
async fn text(s: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut b = vec![0; s.read_u8().await? as usize];
    s.read_exact(&mut b).await?;
    Ok(b)
}

/// Адрес и порт из сообщения SOCKS5.
async fn address(s: &mut TcpStream) -> io::Result<Target> {
    let kind = s.read_u8().await?;
    let mut to = vec![kind];
    let len = match kind {
        1 => 4,
        4 => 16,
        3 => {
            let n = s.read_u8().await?;
            to.push(n);
            n as usize
        }
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    let head = to.len();
    to.resize(head + len + 2, 0);
    s.read_exact(&mut to[head..]).await?;
    Ok(to)
}

async fn greet(s: &mut TcpStream, pass: &str) -> io::Result<Target> {
    let refuse = || io::Error::from(io::ErrorKind::PermissionDenied);
    if s.read_u8().await? != 5 {
        return Err(refuse());
    }
    let ways = text(s).await?;
    if !ways.contains(&2) {
        s.write_all(&[5, 0xff]).await?;
        return Err(refuse());
    }
    s.write_all(&[5, 2]).await?;
    s.read_u8().await?;
    let (user, got) = (text(s).await?, text(s).await?);
    let ok = user == USER.as_bytes() && crate::login::same(&got, pass.as_bytes());
    s.write_all(&[1, u8::from(!ok)]).await?;
    if !ok {
        return Err(refuse());
    }
    let [_, command, _] = array::<3>(s).await?;
    let to = address(s).await?;
    // Только обычные соединения: других Soloist не просит.
    if command != 1 {
        s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(refuse());
    }
    Ok(to)
}

async fn reach(route: &Route, to: &Target) -> io::Result<TcpStream> {
    match route {
        Route::Direct => {
            let (host, port) = split(to)?;
            TcpStream::connect((host.as_str(), port)).await
        }
        Route::Vpn { socks, user, pass } => through(socks, user, pass, to).await,
        Route::Blocked(why) => Err(io::Error::other(why.clone())),
    }
}

/// Имя или адрес сервера и порт.
fn split(to: &Target) -> io::Result<(String, u16)> {
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let (body, port) = to.split_last_chunk::<2>().ok_or_else(bad)?;
    let host = match body {
        [1, ip @ ..] => std::net::Ipv4Addr::from(<[u8; 4]>::try_from(ip).map_err(|_| bad())?).to_string(),
        [4, ip @ ..] => std::net::Ipv6Addr::from(<[u8; 16]>::try_from(ip).map_err(|_| bad())?).to_string(),
        [3, _, name @ ..] => String::from_utf8(name.to_vec()).map_err(|_| bad())?,
        _ => return Err(bad()),
    };
    Ok((host, u16::from_be_bytes(*port)))
}

/// Соединение через SOCKS5 плагина VPN. Адрес передаём как есть: имена разбирает он.
async fn through(socks: &str, user: &str, pass: &str, to: &Target) -> io::Result<TcpStream> {
    let no = |what: &'static str| io::Error::other(what);
    let len = |s: &str| u8::try_from(s.len()).map_err(|_| no("длинный пароль VPN"));
    let mut s = TcpStream::connect(socks).await?;
    s.write_all(&[5, 1, 2]).await?;
    if array(&mut s).await? != [5, 2] {
        return Err(no("VPN не спросил пароль"));
    }
    let login = [&[1, len(user)?], user.as_bytes(), &[len(pass)?], pass.as_bytes()].concat();
    s.write_all(&login).await?;
    if array(&mut s).await? != [1, 0] {
        return Err(no("VPN не принял пароль"));
    }
    s.write_all(&[&[5, 1, 0], to.as_slice()].concat()).await?;
    let [_, code, _] = array::<3>(&mut s).await?;
    if code != 0 {
        return Err(no("VPN не соединил"));
    }
    address(&mut s).await?;
    Ok(s)
}
