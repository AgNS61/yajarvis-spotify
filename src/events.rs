//! События Soloist по его WebSocket: о смене состояния узнаём сразу и без опроса.
//! `soloist ctl trace` не подходит: в канал он пишет с буфером, и событие приходит вместе со следующим.

use crate::soloist::{SpotState, parse_state};
use serde_json::Value;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const OPEN_WAIT: Duration = Duration::from_secs(5);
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
            if let Some(sp) = parse(&text).filter(|sp| sp.status == "playing" && !sp.elsewhere) {
                return Some(sp);
            }
        }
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
