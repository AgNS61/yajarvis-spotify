//! Чем занята колонка помимо Soloist.
//!
//! Динамик виден в `/proc/asound`. Он общий, и Soloist зависает без звука, если открывает его в тот миг,
//! когда его закрывает чужой звук: ответ Алисы, голос Джарвиса. Про Алису рассказывает мост Soloist.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Столько динамик должен быть свободен, прежде чем его открывать.
const FREE_FOR: Duration = Duration::from_millis(300);
/// Дольше не ждём: чужой звук может быть долгим, а вместе с ним Soloist играет нормально.
const FREE_WAIT: Duration = Duration::from_millis(1200);

/// Начало `/tmp/soloist_duck` (`duck_shm.h` пакета): метка, позвали ли Алису и до какого времени этому верить.
const DUCK_MAGIC: u32 = 0x5344_554b;

pub struct Speaker {
    asound: PathBuf,
    /// Пока этот файл есть, Soloist уступает динамик Алисе и молчит нарочно.
    yielded: PathBuf,
    duck: PathBuf,
}

impl Speaker {
    /// `root` пуст везде, кроме тестов.
    pub fn new(root: &str) -> Speaker {
        let at = |path: &str| PathBuf::from(format!("{root}{path}"));
        Speaker { asound: at("/proc/asound"), yielded: at("/tmp/soloist.yield"), duck: at("/tmp/soloist_duck") }
    }

    /// Алису позвали, и она слушает, думает или отвечает. Её команды выполняет мост Soloist.
    pub fn alice_is_busy(&self) -> bool {
        let Ok(shm) = std::fs::read(&self.duck) else { return false };
        let Some((magic, rest)) = shm.split_first_chunk::<4>() else { return false };
        let Some((active, rest)) = rest.split_first_chunk::<4>() else { return false };
        let Some((until, _)) = rest.split_first_chunk::<8>() else { return false };
        u32::from_le_bytes(*magic) == DUCK_MAGIC && u32::from_le_bytes(*active) != 0 && uptime_ms() < i64::from_le_bytes(*until)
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

fn uptime_ms() -> i64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: обычный системный вызов, пишет только в `ts`.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    #[allow(clippy::unnecessary_cast)] // ширина полей зависит от платформы
    let ms = ts.tv_sec as i64 * 1000 + ts.tv_nsec as i64 / 1_000_000;
    ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_read_from_all_outputs() {
        let root = std::env::temp_dir().join(format!("spotify-speaker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let speaker = Speaker::new(root.to_str().unwrap());
        assert!(!speaker.is_silent(), "динамика не видно — судить не о чем");
        let set = |pcm: &str, state: &str| {
            let dir = root.join("proc/asound/card0").join(pcm).join("sub0");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("status"), format!("{state}\nowner_pid: 1\n")).unwrap();
        };
        set("pcm0c", "state: RUNNING"); // микрофон
        set("pcm0p", "state: PREPARED");
        set("pcm1p", "closed");
        assert!(speaker.is_silent());
        std::fs::create_dir_all(root.join("tmp")).unwrap();
        std::fs::write(root.join("tmp/soloist.yield"), "").unwrap();
        assert!(!speaker.is_silent(), "говорит Алиса");
        std::fs::remove_file(root.join("tmp/soloist.yield")).unwrap();
        set("pcm1p", "state: RUNNING");
        assert!(!speaker.is_silent());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn alice_is_busy_only_while_the_bridge_says_so() {
        let root = std::env::temp_dir().join(format!("spotify-alice-{}", std::process::id()));
        std::fs::create_dir_all(root.join("tmp")).unwrap();
        let speaker = Speaker::new(root.to_str().unwrap());
        assert!(!speaker.alice_is_busy(), "моста нет");
        let busy = |magic: u32, active: u32, until: i64| {
            let shm = [&magic.to_le_bytes()[..], &active.to_le_bytes(), &until.to_le_bytes(), &[0; 48]].concat();
            std::fs::write(root.join("tmp/soloist_duck"), shm).unwrap();
            speaker.alice_is_busy()
        };
        assert!(busy(DUCK_MAGIC, 1, uptime_ms() + 60_000));
        assert!(!busy(DUCK_MAGIC, 0, uptime_ms() + 60_000));
        assert!(!busy(DUCK_MAGIC, 1, uptime_ms() - 1), "мост завис и отметку не снял");
        assert!(!busy(7, 1, uptime_ms() + 60_000), "чужой файл");
        std::fs::write(root.join("tmp/soloist_duck"), "KUDS").unwrap();
        assert!(!speaker.alice_is_busy());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
