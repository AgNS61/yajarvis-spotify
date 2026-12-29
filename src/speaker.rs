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

/// `ipc_key` микшера (dmix) в `/etc/asound.conf` Станций.
const MIXER_KEY: &str = "1024";
/// `sizeof(snd_pcm_direct_share_t)` в ALSA 1.2.14 из пакета Soloist. Размер входит в метку буфера: с чужим размером
/// ALSA не подключается и отвечает «Invalid argument». В прошивках Яндекса структура своя, 496 байт (Issue #13).
const MIXER: u64 = 488;

pub struct Speaker {
    proc: PathBuf,
    asound: PathBuf,
    /// Пока этот файл есть, Soloist уступает динамик Алисе и молчит нарочно.
    yielded: PathBuf,
    duck: PathBuf,
    /// Звук Soloist идёт через плагин, и динамик у него общий со всеми: ждать, пока он освободится, незачем.
    pub shared: std::sync::atomic::AtomicBool,
}

impl Speaker {
    /// `root` пуст везде, кроме тестов.
    pub fn new(root: &str) -> Speaker {
        let at = |path: &str| PathBuf::from(format!("{root}{path}"));
        Speaker { proc: at("/proc"), asound: at("/proc/asound"), yielded: at("/tmp/soloist.yield"), duck: at("/tmp/soloist_duck"), shared: Default::default() }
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
        if self.shared.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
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

    /// Что видно, когда музыка идёт без звука, одной строкой для журнала. `env` — окружение Soloist.
    pub fn fault(&self, env: Option<&[u8]>) -> String {
        let states = self.states();
        let states: Vec<&str> = states.iter().map(|s| s.trim_start_matches("state: ")).collect();
        let mut said = format!("выход: {}", if states.is_empty() { "не виден".into() } else { states.join(", ") });
        if let Some(env) = env {
            let fix = env.split(|b| *b == 0).find_map(|v| v.strip_prefix(b"SOLOIST_DMIX_FIX="));
            said += &format!("; SOLOIST_DMIX_FIX: {}", fix.filter(|v| !v.is_empty()).map_or("нет".into(), String::from_utf8_lossy));
        }
        if let Some(size) = self.foreign_mixer() {
            said += &format!("; общий микшер занят другим процессом, и Soloist к нему не подключится: в этой прошивке он другого формата ({size} байт, а Soloist знает {MIXER})");
        }
        said
    }

    /// Окружение процесса.
    pub fn env_of(&self, pid: &str) -> Option<Vec<u8>> {
        std::fs::read(self.proc.join(pid.trim()).join("environ")).ok()
    }

    /// Общий микшер: его размер и сколько процессов к нему подключено. `None` — его никто не держит.
    fn mixer(&self) -> Option<(u64, u64)> {
        let table = std::fs::read_to_string(self.proc.join("sysvipc/shm")).ok()?;
        // key shmid perms size cpid lpid nattch …
        let row = table.lines().map(|l| l.split_whitespace().collect::<Vec<_>>()).find(|r| r.first() == Some(&MIXER_KEY))?;
        let (size, users): (u64, u64) = (row.get(3)?.parse().ok()?, row.get(6)?.parse().ok()?);
        (users > 0).then_some((size, users))
    }

    /// Размер общего микшера, если его кто-то держит, а формат у него не тот, что у ALSA внутри Soloist.
    fn foreign_mixer(&self) -> Option<u64> {
        self.mixer().map(|(size, _)| size).filter(|size| *size != MIXER)
    }

    /// Вместе с музыкой, которую играет плагин, звучит кто-то ещё.
    pub fn someone_else_plays(&self) -> bool {
        self.mixer().is_some_and(|(_, users)| users > 1)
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
    fn silence_is_explained() {
        let root = std::env::temp_dir().join(format!("spotify-fault-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let speaker = Speaker::new(root.to_str().unwrap());
        let put = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        assert_eq!(speaker.fault(None), "выход: не виден");
        put("proc/asound/card0/pcm0p/sub0/status", "state: PREPARED\nowner_pid: 1\n");
        assert_eq!(speaker.fault(Some(b"PATH=/bin\0")), "выход: PREPARED; SOLOIST_DMIX_FIX: нет");
        put("proc/77/environ", "A=1\0SOLOIST_DMIX_FIX=1\0");
        assert_eq!(speaker.env_of("77\n").as_deref(), Some(&b"A=1\0SOLOIST_DMIX_FIX=1\0"[..]));
        // Снято с Миди 29.12.2026, прошивка от 17.12.2026: микшер держит `maind --mediad`.
        let table = |size: u32, users: u32| format!("       key      shmid perms                  size  cpid  lpid nattch   uid\n      1024         31   600                   {size}  1423  1423      {users}     0\n      1025         32   600                245760  1423   560      1     0\n");
        put("proc/sysvipc/shm", &table(496, 1));
        let fault = speaker.fault(speaker.env_of("77").as_deref());
        assert!(fault.starts_with("выход: PREPARED; SOLOIST_DMIX_FIX: 1; ") && fault.contains("496") && fault.contains("488"), "{fault}");
        for fine in [table(488, 2), table(496, 0)] {
            put("proc/sysvipc/shm", &fine);
            assert_eq!(speaker.fault(None), "выход: PREPARED");
        }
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
