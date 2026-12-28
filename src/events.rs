//! События Soloist по его WebSocket: о смене состояния узнаём сразу и без опроса.
//! `soloist ctl trace` не подходит: в канал он пишет с буфером, и событие приходит вместе со следующим.

use crate::soloist::{Op, SpotState, parse_state};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const OPEN_WAIT: Duration = Duration::from_secs(5);
/// Обычно Soloist выполняет команду за 0,1–0,3 с.
const COMMAND_WAIT: Duration = Duration::from_secs(1);
/// Длиннее бывает только мусор: очередь занимает около 10 КБ.
const MAX_EVENT: usize = 1 << 20;

pub struct Events {
    stream: BufReader<TcpStream>,
}

impl Events {
    /// Подключиться. `None` — Soloist не запущен.
    pub async fn open(addr: &str) -> Option<Events> {
        tokio::time::timeout(OPEN_WAIT, Self::handshake(addr)).await.ok()?
    }

    async fn handshake(addr: &str) -> Option<Events> {
        let mut stream = BufReader::new(TcpStream::connect(addr).await.ok()?);
        // Ключ нужен только протоколу: соединение своё, внутри колонки.
        let hello = format!(
            "GET / HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: c3BvdGlmeS1wbHVnaW4tMQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(hello.as_bytes()).await.ok()?;
        let mut line = String::new();
        stream.read_line(&mut line).await.ok()?;
        if line.split(' ').nth(1) != Some("101") {
            return None;
        }
        while line != "\r\n" {
            line.clear();
            if stream.read_line(&mut line).await.ok()? == 0 {
                return None;
            }
        }
        Some(Events { stream })
    }

    /// Дождаться, когда Soloist заиграет. `None` — соединение закрылось.
    pub async fn playing(&mut self) -> Option<SpotState> {
        loop {
            let text = self.message().await?;
            if back_here(&text) {
                // Музыку вернули с другого устройства. Для Soloist она и так играла: состояние он сам не пришлёт.
                self.send("get_state").await?;
            }
            if let Some(sp) = parse(&text).filter(|sp| sp.status == "playing" && !sp.elsewhere) {
                return Some(sp);
            }
        }
    }

    async fn send(&mut self, command: &str) -> Option<()> {
        let text = json!({"type": "command", "command": command}).to_string();
        // Маска обязательна, нулевая данных не меняет. Команды короче 126 байт: длина в одном байте.
        let mut frame = vec![0x81, 0x80 | text.len() as u8, 0, 0, 0, 0];
        frame.extend(text.as_bytes());
        self.stream.write_all(&frame).await.ok()
    }

    /// Одно сообщение целиком: длинные Soloist делит на части.
    async fn message(&mut self) -> Option<Vec<u8>> {
        let mut text = Vec::new();
        loop {
            let (first, second) = (self.stream.read_u8().await.ok()?, self.stream.read_u8().await.ok()?);
            let len = match second & 0x7f {
                126 => self.stream.read_u16().await.ok()? as usize,
                127 => usize::try_from(self.stream.read_u64().await.ok()?).ok()?,
                n => n as usize,
            };
            // Сервер кадры не маскирует.
            if second & 0x80 != 0 || text.len().saturating_add(len) > MAX_EVENT {
                return None;
            }
            let mut part = vec![0; len];
            self.stream.read_exact(&mut part).await.ok()?;
            match first & 0x0f {
                0x0..=0x2 => text.append(&mut part),
                0x8 => return None,
                0x9 => {
                    // Ответ на ping: маска обязательна, нулевая данных не меняет.
                    let mut pong = vec![0x8a, 0x80 | len as u8, 0, 0, 0, 0];
                    pong.append(&mut part);
                    self.stream.write_all(&pong).await.ok()?;
                    continue;
                }
                _ => continue,
            }
            if first & 0x80 != 0 {
                return Some(text);
            }
        }
    }
}

/// Выполнить команду сразу. `control.sh` ради неё запускает десяток процессов: это 0,4–0,9 с, а под
/// нагрузкой больше секунды. `None` — команда не для этого пути или не вышло: нужен `control.sh`.
/// Ответ на паузу значит, что динамик свободен: Soloist закрывает его вместе с событием `paused`.
pub async fn command(addr: &str, op: &Op) -> Option<()> {
    let name = match op {
        Op::Pause => "pause",
        Op::Resume => "play",
        Op::Next => "skip_next",
        _ => return None,
    };
    let mut sent = false;
    match tokio::time::timeout(COMMAND_WAIT, dispatch(addr, name, &mut sent)).await {
        Ok(done) => done,
        // Ответ опоздал, но трек, скорее всего, уже сменился: повтор перескочил бы ещё один.
        Err(_) => (sent && *op == Op::Next).then_some(()),
    }
}

async fn dispatch(addr: &str, name: &str, sent: &mut bool) -> Option<()> {
    let mut ws = Events::handshake(addr).await?;
    let (mut accepted, mut sounding) = (false, false);
    loop {
        let v: Value = serde_json::from_slice(&ws.message().await?).ok()?;
        match v["type"].as_str()? {
            kind @ ("playback_state" | "playback_changed") => {
                sounding = matches!(v["status"].as_str(), Some("playing" | "buffering"));
                // Первое состояние Soloist присылает сам. Играет другое устройство — его команда не для нас.
                if kind == "playback_state" && !*sent {
                    if v["is_active"] == false {
                        return None;
                    }
                    ws.send(name).await?;
                    *sent = true;
                }
            }
            "command_result" => accepted |= v["command"] == name,
            "error" => return None,
            _ => {}
        }
        if accepted && !(name == "pause" && sounding) {
            return Some(());
        }
    }
}

/// Колонка снова стала активным устройством Spotify.
fn back_here(text: &[u8]) -> bool {
    text.len() < 1024
        && serde_json::from_slice::<Value>(text).is_ok_and(|v| v["type"] == "device_changed" && v["is_active"] == true)
}

/// Состояние целиком несёт только `playback_state`.
fn parse(text: &[u8]) -> Option<SpotState> {
    let text = std::str::from_utf8(text).ok()?;
    // Очередь приходит часто и весит в разы больше: её не разбираем.
    if !text.contains("\"playback_state\"") {
        return None;
    }
    let v: Value = serde_json::from_str(text).ok()?;
    if v["type"] == "playback_state" { parse_state(&v) } else { None }
}
