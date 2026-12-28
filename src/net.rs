//! Дорога к Spotify: напрямую или через VPN Джарвиса.
//!
//! Решает хозяин колонки переключателем «Spotify» в настройках VPN, а ядро (с 0.11.8, право `network`)
//! отвечает, куда идти. Местный адрес VPN меняется вместе с сервером, поэтому спрашиваем всё время.

use jarvis_plugin_sdk::Value;
use jarvis_plugin_sdk::process::HostLink;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::watch;

const ASK_EVERY: Duration = Duration::from_secs(2);
/// Столько первый запрос ждёт, пока ядро скажет дорогу.
const FIRST_ANSWER: Duration = Duration::from_secs(4);
/// Начало ошибки, когда VPN включён, но не работает.
pub const VPN_DOWN: &str = "VPN Джарвиса не работает";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Route {
    #[default]
    Direct,
    Vpn { socks: String, user: String, pass: String },
    /// VPN включён, но не работает. Напрямую не идём: хозяин выбрал VPN.
    Blocked(String),
}

/// `None` — ядро ещё не ответило.
pub type Road = watch::Receiver<Option<Route>>;

impl Route {
    /// Ответ ядра: `{}` — напрямую, `{socks, user, pass}` — через VPN, `{error}` — VPN не работает.
    pub fn parse(v: &Value) -> Route {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        if !s("error").is_empty() {
            Route::Blocked(s("error"))
        } else if !s("socks").is_empty() {
            Route::Vpn { socks: s("socks"), user: s("user"), pass: s("pass") }
        } else {
            Route::Direct
        }
    }
}

static ROAD: LazyLock<watch::Sender<Option<Route>>> = LazyLock::new(|| watch::channel(Some(Route::Direct)).0);

pub fn road() -> Road {
    ROAD.subscribe()
}

/// Дорога на сейчас; пока ядро молчит, недолго ждём.
pub async fn known(road: &mut Road) -> Route {
    match tokio::time::timeout(FIRST_ANSWER, road.wait_for(Option::is_some)).await {
        Ok(Ok(route)) => route.clone().unwrap_or_default(),
        _ => Route::Direct,
    }
}

/// Спрашивает ядро, пока жив плагин. Ядро старше 0.11.8 вызова не знает: тогда всегда напрямую.
pub async fn follow(core: HostLink) {
    ROAD.send_replace(None);
    loop {
        let next = match core.network().await {
            Ok(v) => Route::parse(&v),
            Err(e) if e.contains("недоступен") => {
                ROAD.send_replace(Some(Route::Direct));
                return;
            }
            Err(_) => {
                tokio::time::sleep(ASK_EVERY).await;
                continue;
            }
        };
        ROAD.send_if_modified(|now| {
            if now.as_ref() == Some(&next) {
                return false;
            }
            match &next {
                Route::Vpn { .. } => eprintln!("spotify-плагин: Spotify идёт через VPN Джарвиса"),
                Route::Blocked(why) => eprintln!("spotify-плагин: {VPN_DOWN}: {why}"),
                Route::Direct if now.is_some() => eprintln!("spotify-плагин: Spotify идёт напрямую"),
                Route::Direct => {}
            }
            *now = Some(next);
            true
        });
        tokio::time::sleep(ASK_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarvis_plugin_sdk::json;

    #[test]
    fn answer_of_the_core() {
        assert_eq!(Route::parse(&json!({})), Route::Direct);
        assert_eq!(Route::parse(&json!(null)), Route::Direct);
        let vpn = Route::Vpn { socks: "127.0.0.1:1080".into(), user: "u".into(), pass: "p".into() };
        assert_eq!(Route::parse(&json!({"socks": "127.0.0.1:1080", "user": "u", "pass": "p", "udp": true})), vpn);
        assert_eq!(Route::parse(&json!({"error": "плагин VPN запускается"})), Route::Blocked("плагин VPN запускается".into()));
    }
}
