//! Динамик колонки по `/proc/asound`. Он общий, и Soloist зависает без звука, если открывает его в тот миг,
//! когда его закрывает чужой звук: ответ Алисы, голос Джарвиса.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const ASOUND: &str = "/proc/asound";
/// Пока этот файл есть, Soloist уступает динамик Алисе и молчит нарочно.
const YIELD: &str = "/tmp/soloist.yield";
/// Столько динамик должен быть свободен, прежде чем его открывать.
const FREE_FOR: Duration = Duration::from_millis(300);
/// Дольше не ждём: чужой звук может быть долгим, а вместе с ним Soloist играет нормально.
const FREE_WAIT: Duration = Duration::from_millis(1200);

pub struct Speaker {
    asound: PathBuf,
    yielded: PathBuf,
}

impl Speaker {
    pub fn new(asound: &str) -> Speaker {
        Speaker { asound: asound.into(), yielded: YIELD.into() }
    }

    /// Первые строки `card*/pcm*p/sub0/status`: `closed`, `state: RUNNING`, `state: PREPARED`…
    fn states(&self) -> Vec<String> {
        let inside = |dir: &Path, prefix: &str, suffix: &str| -> Vec<PathBuf> {
            let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
            let named = |p: &PathBuf| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(prefix) && n.ends_with(suffix));
            entries.map(|e| e.path()).filter(named).collect()
        };
        let outputs = inside(&self.asound, "card", "").into_iter().flat_map(|card| inside(&card, "pcm", "p"));
        let status = outputs.filter_map(|pcm| std::fs::read_to_string(pcm.join("sub0/status")).ok());
        status.map(|s| s.lines().next().unwrap_or("").trim().to_string()).collect()
    }

    /// Дождаться, когда динамик освободится. Где его не видно, не ждём.
    pub async fn free(&self) {
        let began = Instant::now();
        let mut since = began;
        while began.elapsed() < FREE_WAIT {
            let states = self.states();
            if states.is_empty() {
                return;
            }
            if states.iter().any(|s| s != "closed") {
                since = Instant::now();
            } else if since.elapsed() >= FREE_FOR {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Из динамика ничего не идёт, и Soloist его не уступал.
    pub fn is_silent(&self) -> bool {
        let states = self.states();
        !states.is_empty() && !states.iter().any(|s| s == "state: RUNNING") && !self.yielded.exists()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_read_from_all_outputs() {
        let root = std::env::temp_dir().join(format!("spotify-speaker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let speaker = Speaker { asound: root.join("asound"), yielded: root.join("yield") };
        assert!(!speaker.is_silent(), "динамика не видно — судить не о чем");
        let set = |pcm: &str, state: &str| {
            let dir = root.join("asound/card0").join(pcm).join("sub0");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("status"), format!("{state}\nowner_pid: 1\n")).unwrap();
        };
        set("pcm0c", "state: RUNNING"); // микрофон
        set("pcm0p", "state: PREPARED");
        set("pcm1p", "closed");
        assert!(speaker.is_silent());
        std::fs::write(root.join("yield"), "").unwrap();
        assert!(!speaker.is_silent(), "говорит Алиса");
        std::fs::remove_file(root.join("yield")).unwrap();
        set("pcm1p", "state: RUNNING");
        assert!(!speaker.is_silent());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
