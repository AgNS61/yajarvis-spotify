//! Местный прокси, через который ходит Soloist.

mod vpn;

use spotify_core::net::{Road, Route};
use spotify_core::proxy::Proxy;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use vpn::Vpn;

fn file(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("spotify-proxy-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("proxy.json")
}

/// Сервер, который возвращает всё, что ему прислали.
async fn echo() -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    at
}

/// Соединение, как его открывает плеер по `ALL_PROXY`: имя сервера не разбирает, а отдаёт прокси.
async fn dial(url: &str, host: &str, port: u16) -> Result<TcpStream, &'static str> {
    let (login, at) = url.strip_prefix("socks5h://").unwrap().split_once('@').unwrap();
    let (user, pass) = login.split_once(':').unwrap();
    let mut s = TcpStream::connect(at).await.map_err(|_| "нет прокси")?;
    s.write_all(&[5, 2, 0, 2]).await.unwrap();
    let mut b = [0; 2];
    s.read_exact(&mut b).await.map_err(|_| "закрыл")?;
    assert_eq!(b, [5, 2], "без пароля не пускаем");
    let mut hello = vec![1, user.len() as u8];
    hello.extend(user.as_bytes());
    hello.push(pass.len() as u8);
    hello.extend(pass.as_bytes());
    s.write_all(&hello).await.unwrap();
    s.read_exact(&mut b).await.map_err(|_| "закрыл")?;
    if b != [1, 0] {
        return Err("пароль не подошёл");
    }
    let mut ask = vec![5, 1, 0, 3, host.len() as u8];
    ask.extend(host.as_bytes());
    ask.extend(port.to_be_bytes());
    s.write_all(&ask).await.unwrap();
    let mut r = [0; 10];
    s.read_exact(&mut r).await.map_err(|_| "закрыл")?;
    if r[1] == 0 { Ok(s) } else { Err("отказ") }
}

async fn says(s: &mut TcpStream) -> bool {
    s.write_all(b"hi").await.unwrap();
    let mut b = [0; 2];
    s.read_exact(&mut b).await.is_ok() && &b == b"hi"
}

fn road(route: Route) -> (watch::Sender<Option<Route>>, Road) {
    watch::channel(Some(route))
}

#[tokio::test(flavor = "current_thread")]
async fn goes_straight_without_the_vpn() {
    let echo = echo().await;
    let port = echo.rsplit(':').next().unwrap().parse().unwrap();
    let (_tx, rx) = road(Route::Direct);
    let r = Proxy::open(&file("direct"), rx).await.unwrap();
    assert!(says(&mut dial(&r.url, "localhost", port).await.unwrap()).await);
    assert!(says(&mut dial(&r.url, "127.0.0.1", port).await.unwrap()).await);
}

/// Имя сервера уходит в VPN как есть: искать его адрес из страны колонки нельзя.
#[tokio::test(flavor = "current_thread")]
async fn goes_through_the_vpn_by_name() {
    let vpn = Vpn::start(echo().await).await;
    let (_tx, rx) = road(Route::parse(&vpn.route()));
    let r = Proxy::open(&file("vpn"), rx).await.unwrap();
    assert!(says(&mut dial(&r.url, "audio.spotify.test", 443).await.unwrap()).await);
    assert_eq!(vpn.asked(), ["audio.spotify.test:443"]);
}

/// VPN включён, но не работает: в обход него Soloist не пускаем.
#[tokio::test(flavor = "current_thread")]
async fn broken_vpn_is_not_bypassed() {
    let port = echo().await.rsplit(':').next().unwrap().parse().unwrap();
    let (_tx, rx) = road(Route::Blocked("плагин VPN запускается".into()));
    let r = Proxy::open(&file("blocked"), rx).await.unwrap();
    assert_eq!(dial(&r.url, "localhost", port).await.err(), Some("отказ"));
}

#[tokio::test(flavor = "current_thread")]
async fn stranger_without_the_password_is_refused() {
    let port = echo().await.rsplit(':').next().unwrap().parse().unwrap();
    let (_tx, rx) = road(Route::Direct);
    let r = Proxy::open(&file("stranger"), rx).await.unwrap();
    let at = r.url.split_once('@').unwrap().1;
    assert_eq!(dial(&format!("socks5h://soloist:guess@{at}"), "localhost", port).await.err(), Some("пароль не подошёл"));
}

/// Сменили сервер или выключили VPN: старые соединения закрываются, и Soloist открывает новые уже по новой дороге.
#[tokio::test(flavor = "current_thread")]
async fn new_road_closes_old_connections() {
    let to = echo().await;
    let port = to.rsplit(':').next().unwrap().parse().unwrap();
    let vpn = Vpn::start(to).await;
    let (tx, rx) = road(Route::Direct);
    let r = Proxy::open(&file("switch"), rx).await.unwrap();
    let mut old = dial(&r.url, "localhost", port).await.unwrap();
    assert!(says(&mut old).await);
    // Ядро повторило то же самое: рвать нечего.
    tx.send_replace(Some(Route::Direct));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(says(&mut old).await);
    tx.send_replace(Some(Route::parse(&vpn.route())));
    let end = tokio::time::timeout(Duration::from_secs(2), old.read_u8()).await;
    assert!(end.expect("закрылось").is_err());
    assert!(says(&mut dial(&r.url, "localhost", port).await.unwrap()).await);
    assert_eq!(vpn.asked().len(), 1);
}

/// Плагин обновили: Soloist продолжает ходить по прежнему адресу.
#[tokio::test(flavor = "current_thread")]
async fn address_survives_a_restart() {
    let f = file("restart");
    assert_eq!(spotify_core::proxy::saved(&f), None);
    let (_tx, rx) = road(Route::Direct);
    let first = Proxy::open(&f, rx.clone()).await.unwrap();
    let url = first.url.clone();
    drop(first);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(spotify_core::proxy::saved(&f), Some(url.clone()));
    let second = Proxy::open(&f, rx.clone()).await.unwrap();
    assert_eq!(second.url, url);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
    // Порт занял кто-то другой: берём новый.
    let third = Proxy::open(&f, rx).await.unwrap();
    assert_ne!(third.url, url);
}
