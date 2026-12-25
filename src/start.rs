//! Запуск музыки в Soloist: команды по порядку и сверка перемешивания после Play.

use crate::soloist::{Op, Soloist, SpotState};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// Потолок сверки перемешивания от Play.
pub const MAX_RECHECK: Duration = Duration::from_secs(6);
/// Моменты сверки перемешивания (от Play): Spotify может вернуть прежнее позже.
pub const RECHECKS: [Duration; 3] = [Duration::from_millis(1000), Duration::from_millis(2500), Duration::from_millis(5000)];
/// Soloist меняет режим не сразу: Play следом за Shuffle ещё идёт в прежнем.
const SETTLE: Duration = Duration::from_millis(300);
/// Сверка для артиста: Spotify возвращает перемешивание вместе с первым треком, через 1–1,5 с.
/// Ловим сразу, чтобы случайный трек не успел поиграть.
const ARTIST_RECHECKS: [Duration; 7] = [
    Duration::from_millis(700),
    Duration::from_millis(1100),
    Duration::from_millis(1500),
    Duration::from_millis(1900),
    Duration::from_millis(2500),
    Duration::from_millis(4000),
    Duration::from_millis(5500),
];
/// Раньше этого прежний режим ещё может вернуться.
const CALM_AFTER: Duration = Duration::from_millis(1900);

type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// То, что от Soloist нужно запуску; в тестах подменяется заглушкой.
pub trait Player: Send + Sync + 'static {
    fn now(&self) -> Fut<'_, Option<SpotState>>;
    fn cmd(&self, op: Op) -> Fut<'_, Result<(), String>>;
}

impl Player for Soloist {
    fn now(&self) -> Fut<'_, Option<SpotState>> {
        Box::pin(Soloist::now(self))
    }
    fn cmd(&self, op: Op) -> Fut<'_, Result<(), String>> {
        Box::pin(Soloist::cmd(self, op))
    }
}

/// Запуск: команды по порядку (сбой не-Play
/// игнорируется, сбой Play — ошибка), затем в фоне сверка перемешивания, т.к. Spotify может вернуть прежнее.
pub async fn run_start(p: Arc<dyn Player>, ops: Vec<Op>, want_shuffle: Option<bool>) -> Result<(), String> {
    let checks: &[Duration] = if artist_play(&ops).is_some() { &ARTIST_RECHECKS } else { &RECHECKS };
    run_start_with(p, ops, want_shuffle, checks).await
}

/// Запуск артиста среди команд.
fn artist_play(ops: &[Op]) -> Option<Op> {
    ops.iter().find(|o| matches!(o, Op::Play(Some(u)) if u.starts_with("spotify:artist:"))).cloned()
}

/// Как `run_start`, но с заданными моментами сверки (от Play, по возрастанию; не дольше 6 с).
pub async fn run_start_with(
    p: Arc<dyn Player>,
    ops: Vec<Op>,
    want_shuffle: Option<bool>,
    checks: &[Duration],
) -> Result<(), String> {
    // Артиста включают ради популярных треков: случайный первый трек надо переиграть.
    let artist = artist_play(&ops);
    let mut settle = false;
    for op in ops {
        let is_play = matches!(op, Op::Play(_));
        if let Op::Shuffle(on) = op {
            settle = p.now().await.is_some_and(|s| s.shuffle != on);
        } else if is_play && settle {
            tokio::time::sleep(SETTLE).await;
        }
        if let Err(e) = p.cmd(op).await {
            if is_play {
                return Err(e);
            }
        }
    }
    if let Some(want) = want_shuffle {
        let checks: Vec<Duration> = checks.iter().copied().filter(|d| *d <= MAX_RECHECK).collect();
        tokio::spawn(async move {
            let began = tokio::time::Instant::now();
            let (mut first, mut good) = (true, 0);
            // Случайный трек, вместо которого надо включить популярное.
            let mut wrong: Option<String> = None;
            for at in checks {
                tokio::time::sleep_until(began + at).await;
                let Some(s) = p.now().await.filter(|s| !s.status.is_empty()) else {
                    good = 0;
                    continue;
                };
                if s.shuffle != want {
                    good = 0;
                    let _ = p.cmd(Op::Shuffle(want)).await;
                    if want && first {
                        let _ = p.cmd(Op::Next).await;
                    }
                    if !want && first && artist.is_some() {
                        tokio::time::sleep(SETTLE).await;
                        wrong = Some(s.uri);
                    }
                    first = false;
                } else {
                    good += 1;
                }
                if let (Some(uri), Some(play)) = (&wrong, &artist) {
                    match p.now().await {
                        Some(n) if n.uri != *uri => wrong = None,
                        // На паузе ждём: музыку остановил ассистент, запуск перебил бы его.
                        Some(n) if n.status == "playing" => {
                            let _ = p.cmd(play.clone()).await;
                            wrong = None;
                        }
                        _ => {}
                    }
                } else if good >= 2 && at >= CALM_AFTER {
                    return;
                }
            }
        });
    }
    Ok(())
}
