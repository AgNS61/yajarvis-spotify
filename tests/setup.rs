//! Установка Soloist из мастера: поддельный релиз по HTTP и поддельный установщик.

use sha2::{Digest, Sha256};
use spotify_core::login::{self, Login};
use spotify_core::setup::{Env, Order, Setup, Stage};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const KEY: &str = "spak_TESTKEY-1234567890";

/// Архив с `install.sh` внутри папки, как в настоящем пакете.
fn package(dir: &std::path::Path, script: &str) -> Vec<u8> {
    let inner = dir.join("soloist-station-lite");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(inner.join("install.sh"), script).unwrap();
    let out = dir.join("p.tar.gz");
    assert!(std::process::Command::new("tar").arg("czf").arg(&out).arg("-C").arg(dir).arg("soloist-station-lite").status().unwrap().success());
    std::fs::read(out).unwrap()
}

/// Поддельный GitHub: `/latest` ведёт на страницу версии `tag`, остальное — сумма и пакет.
async fn release(body: Vec<u8>, sum: String, tag: &'static str) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = s.read(&mut buf).await.unwrap_or(0);
            let sums = format!("{sum}  soloist-station-lite.tar.gz\n").into_bytes();
            let ask = String::from_utf8_lossy(&buf[..n]).into_owned();
            if ask.starts_with("GET /latest ") {
                let _ = s.write_all(format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/tag/{tag}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await;
                continue;
            }
            let data = if ask.contains("SHA256SUMS") { &sums } else { &body };
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len()).as_bytes()).await;
            let _ = s.write_all(data).await;
        }
    });
    format!("http://127.0.0.1:{port}/latest/download")
}

async fn setup(tag: &str, script: &str, sum: Option<String>) -> (Setup, PathBuf) {
    let dir = std::env::temp_dir().join(format!("spotify-setup-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let body = package(&dir, &script.replace("@DIR@", &dir.display().to_string()));
    let sum = sum.unwrap_or_else(|| Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect());
    let env = Env { release: release(body, sum, "v0").await, work: dir.join("work"), disk: dir.clone(), check_memory: false, settle: Duration::from_millis(300), log: dir.join("soloist.log") };
    (Setup::new(env), dir)
}

async fn finish(s: &Setup) -> Stage {
    for _ in 0..200 {
        let st = s.stage();
        if !matches!(st, Stage::Running(_)) {
            return st;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("не закончилась: {:?}", s.stage())
}

#[tokio::test(flavor = "current_thread")]
async fn installs_with_key_name_and_answers() {
    // Как настоящий: задаёт вопросы и оставляет работать фоновый процесс с тем же выводом.
    let script = "#!/bin/sh\nset -e\nprintf '%s\\n' \"$@\" > @DIR@/args\nread A; read B; read C; echo \"$A|$B|$C|\" > @DIR@/answers\nsleep 20 &\necho ok\n";
    let (s, dir) = setup("ok", script, None).await;
    let t = std::time::Instant::now();
    s.start(Order::new(KEY, "Кухня", Some(("ID1".into(), "SEC1".into()))).ok().unwrap());
    assert_eq!(finish(&s).await, Stage::Done);
    assert!(t.elapsed().as_secs() < 10, "не ждём оставшийся Soloist");
    assert_eq!(std::fs::read_to_string(dir.join("args")).unwrap(), format!("--linear\n--\n{KEY}\nКухня\n"));
    assert_eq!(std::fs::read_to_string(dir.join("answers")).unwrap(), "ID1|SEC1||\n");
    assert!(!dir.join("work").exists(), "временные файлы убраны");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(s.stage(), Stage::Idle, "если Soloist потом удалили, страница снова предложит установку");
}

#[tokio::test(flavor = "current_thread")]
async fn wrong_checksum_is_never_run() {
    let (s, dir) = setup("sum", "#!/bin/sh\ntouch @DIR@/ran\n", Some("0".repeat(64))).await;
    s.start(Order::new(KEY, "", None).ok().unwrap());
    let Stage::Failed(why, _) = finish(&s).await else { panic!() };
    assert!(why.contains("контрольная сумма"), "{why}");
    assert!(!dir.join("ran").exists() && !dir.join("work").exists());
}

#[tokio::test(flavor = "current_thread")]
async fn page_starts_install_and_shows_the_reason_without_the_key() {
    let (s, dir) = setup("page", "#!/bin/sh\necho \"ключ $3\"\necho 'ERROR: Архитектура не поддерживается.' >&2\nexit 1\n", None).await;
    let settings = serde_json::from_value(serde_json::json!({"soloist_dir": dir.join("none").display().to_string()})).unwrap();
    let l = Arc::new(Login::new(dir.clone(), settings, Default::default(), Box::new(|_| {})).with_setup(s.clone()));
    l.set_player(login::Player::Missing);
    let (addr, _h) = login::serve(l.clone(), login::bind("127.0.0.1:0".parse().unwrap()).unwrap()).unwrap();
    let send = async |req: String| {
        let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
        c.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        let _ = c.read_to_end(&mut out).await;
        String::from_utf8_lossy(&out).into_owned()
    };
    let get = "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n".to_string();
    let post = |csrf: &str, key: &str| {
        let body = format!("csrf={csrf}&key={key}&name=");
        format!("POST /soloist HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://127.0.0.1\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}", body.len())
    };
    assert!(send(post("чужой", KEY)).await.starts_with("HTTP/1.1 403"));
    assert!(send(post(l.csrf(), "short")).await.starts_with("HTTP/1.1 303"));
    assert!(send(get.clone()).await.contains("Это не похоже на ключ Soloist"));
    assert_eq!(s.stage(), Stage::Idle);
    assert!(send(post(l.csrf(), KEY)).await.starts_with("HTTP/1.1 303"));
    finish(&s).await;
    let page = send(get).await;
    assert!(page.contains("Не получилось: Архитектура не поддерживается.") && page.contains("Установить Soloist"), "{page}");
    assert!(!page.contains(KEY) && page.contains("ключ …"), "ключ на страницу не попадает");
}

#[tokio::test(flavor = "current_thread")]
async fn wrong_key_is_replaced_without_installing_again() {
    use std::os::unix::fs::PermissionsExt;
    let (s, dir) = setup("rekey", "#!/bin/sh\ntouch @DIR@/ran\n", None).await;
    let solo = dir.join("solo");
    std::fs::create_dir_all(&solo).unwrap();
    let start = solo.join("start.sh");
    std::fs::write(&start, format!("#!/bin/sh\nAPI_KEY=\"spak_old-old-old-old\"\necho \"$API_KEY\" > {}/started\nsleep 20 &\n", dir.display())).unwrap();
    let settings = serde_json::from_value(serde_json::json!({"soloist_dir": solo.display().to_string()})).unwrap();
    let l = Arc::new(Login::new(dir.clone(), settings, Default::default(), Box::new(|_| {})).with_setup(s.clone()));
    let (addr, _h) = login::serve(l.clone(), login::bind("127.0.0.1:0".parse().unwrap()).unwrap()).unwrap();
    let body = format!("csrf={}&key={KEY}", l.csrf());
    let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
    let head = "POST /soloist HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://127.0.0.1\r\nContent-Type: application/x-www-form-urlencoded";
    c.write_all(format!("{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
    let _ = c.read_to_end(&mut Vec::new()).await;
    assert_eq!(finish(&s).await, Stage::Done);
    assert_eq!(std::fs::read_to_string(dir.join("started")).unwrap(), format!("{KEY}\n"));
    assert_eq!(std::fs::metadata(&start).unwrap().permissions().mode() & 0o777, 0o700);
    assert!(!dir.join("ran").exists() && !solo.join("start.sh.new").exists());
}

#[tokio::test(flavor = "current_thread")]
async fn removal_needs_confirmation_and_clears_what_was_ticked() {
    let (s, dir) = setup("remove", "", None).await;
    let (solo, data) = (dir.join("solo"), dir.join("data"));
    std::fs::create_dir_all(&solo).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(solo.join("start.sh"), "").unwrap();
    // Как настоящий: удаляет папку, в которой лежит сам.
    std::fs::write(solo.join("uninstall.sh"), format!("set -e\nrm -rf {}\necho ok\n", solo.display())).unwrap();
    spotify_core::keys::save_creds(&data, "ID1", "SEC1").unwrap();
    let settings = serde_json::from_value(serde_json::json!({"soloist_dir": solo.display().to_string()})).unwrap();
    let l = Arc::new(Login::new(data.clone(), settings, Default::default(), Box::new(|_| {})).with_setup(s.clone()));
    let (addr, _h) = login::serve(l.clone(), login::bind("127.0.0.1:0".parse().unwrap()).unwrap()).unwrap();
    let send = async |req: String| {
        let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
        c.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        let _ = c.read_to_end(&mut out).await;
        String::from_utf8_lossy(&out).into_owned()
    };
    let remove = async |csrf: &str, what: &str| {
        let body = format!("csrf={csrf}&{what}");
        let r = send(format!("POST /remove HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://127.0.0.1\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}", body.len())).await;
        (r, send("GET /?step=manage HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n".into()).await)
    };
    assert!(remove("чужой", "soloist=1&keys=1&sure=1").await.0.starts_with("HTTP/1.1 403"));
    assert!(remove(l.csrf(), "soloist=1&keys=1").await.1.contains("Подтвердите удаление"));
    assert!(remove(l.csrf(), "sure=1").await.1.contains("Отметьте, что удалить"));
    assert!(solo.exists());
    assert!(std::fs::read_dir(&data).unwrap().count() > 0, "без подтверждения ничего не тронуто");

    let (r, _) = remove(l.csrf(), "soloist=1&keys=1&sure=1").await;
    assert!(r.starts_with("HTTP/1.1 303") && r.contains("Location: /?step=manage\r\n"), "{r}");
    assert_eq!(finish(&s).await, Stage::Removed);
    assert!(!solo.exists() && std::fs::read_dir(&data).unwrap().count() == 0);
    // Чужая установка без своего скрипта удаления: не ломаем её и ключи не трогаем.
    std::fs::create_dir_all(&solo).unwrap();
    std::fs::write(solo.join("start.sh"), "").unwrap();
    assert!(remove(l.csrf(), "soloist=1&sure=1").await.1.contains("другим способом"));
    assert!(solo.join("start.sh").exists());
}

/// Что лежит в новом пакете и чем он отвечает; `None` в `sum` — верная контрольная сумма.
struct New {
    tag: &'static str,
    player: &'static str,
    sum: Option<String>,
}

/// Как `migrate-standalone-start.sh` пакета 1.6.3 на Миди: узнаёт запуск, только если `nohup` и плеер в одной строке.
const MIGRATE: &str = "s=$1/start.sh\ngrep -q 'SOLOIST_DMIX_FIX=' \"$s\" && exit 0\ngrep -Eq '^nohup[[:space:]].*/bin/soloist([[:space:]]|$)' \"$s\" || exit 0\n\
awk '/^nohup[[:space:]].*\\/bin\\/soloist/{print \"export SOLOIST_DMIX_FIX=1\"} {print}' \"$s\" > \"$s.m\" && mv \"$s.m\" \"$s\"\n";
/// Запуск, каким его оставлял плагин 0.3.5 и 0.3.6, и каким он должен быть.
const SPLIT: &str = "nohup env LD_LIBRARY_PATH=\"/x/lib64\" \\\nLD_PRELOAD=\"$DUCK_PRELOAD\" \\\n/x/bin/soloist \\\n    -n \"Кухня\" &\n";
const JOINED: &str = "export SOLOIST_DMIX_FIX=1\nnohup env LD_LIBRARY_PATH=\"/x/lib64\" LD_PRELOAD=\"$DUCK_PRELOAD\" /x/bin/soloist \\\n    -n \"Кухня\" &\n";

const JANUARY: New = New { tag: "v1.7.0", player: "january", sum: None };

/// Стоящий Soloist 1.6.2 с плеером october; что с ним делали, пишется в `log`.
async fn installed(name: &str, new: New) -> (Arc<Login>, Setup, PathBuf) {
    let dir = std::env::temp_dir().join(format!("spotify-update-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let put = |path: String, text: &str| {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let log = dir.join("log").display().to_string();
    for (file, text) in [("bin/soloist", new.player), ("scripts/stop.sh", "echo new-stop"), ("scripts/status.sh", ""), ("scripts/soloist-cli", "new-cli"), ("scripts/migrate-standalone-start.sh", &format!("echo \"migrate $1\" >> {log}\n{MIGRATE}")), ("start.sh", "чужой"), ("spotify_api.conf", "чужой"), ("data/x", "чужой"), ("version", new.tag), ("tests/t.py", ""), ("install.sh", "")] {
        put(format!("pkg/{file}"), text);
    }
    let pkg = dir.join("p.tar.gz");
    assert!(std::process::Command::new("tar").env("COPYFILE_DISABLE", "1").arg("czf").arg(&pkg).arg("-C").arg(dir.join("pkg")).arg(".").status().unwrap().success());
    let body = std::fs::read(pkg).unwrap();
    let sum = new.sum.unwrap_or_else(|| Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect());
    put("solo/start.sh".into(), &format!("API_KEY=\"{KEY}\"\necho \"start $(cat {0}/solo/bin/soloist) $(ls {0}/work)\" >> {log}\nsleep 20 &\n", dir.display()));
    put("solo/stop.sh".into(), &format!("echo \"stop $(ls {}/work)\" >> {log}\n", dir.display()));
    put("solo/version".into(), "v1.6.2\n");
    put("solo/bin/soloist".into(), "october");
    put("solo/bin/soloist-cli".into(), "old-cli");
    put("solo/spotify_api.conf".into(), "мои ключи");
    let env = Env { release: release(body, sum, new.tag).await, work: dir.join("work"), disk: dir.clone(), check_memory: false, settle: Duration::from_millis(300), log: dir.join("soloist.log") };
    let s = Setup::new(env);
    let settings = serde_json::from_value(serde_json::json!({"soloist_dir": dir.join("solo").display().to_string()})).unwrap();
    let l = Arc::new(Login::new(dir.clone(), settings, Default::default(), Box::new(|_| {})).with_setup(s.clone()));
    l.set_player(login::Player::Ready);
    (l, s, dir)
}

fn log_of(dir: &std::path::Path) -> String {
    std::fs::read_to_string(dir.join("log")).unwrap_or_default()
}

async fn ask(l: &Arc<Login>, method: &str, path: &str, csrf: &str) -> String {
    let (addr, h) = login::serve(l.clone(), login::bind("127.0.0.1:0".parse().unwrap()).unwrap()).unwrap();
    let body = format!("csrf={csrf}");
    let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
    let head = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://127.0.0.1\r\nContent-Type: application/x-www-form-urlencoded");
    c.write_all(format!("{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
    let mut out = Vec::new();
    let _ = c.read_to_end(&mut out).await;
    h.abort();
    String::from_utf8_lossy(&out).into_owned()
}

/// Пакет качается в память уже после остановки Soloist: на диске колонки для него нет места.
#[tokio::test(flavor = "current_thread")]
async fn update_replaces_the_player_and_keeps_its_settings() {
    let (l, s, dir) = installed("ok", JANUARY).await;
    let page = ask(&l, "GET", "/?step=soloist", "").await;
    assert!(page.contains("v1.6.2") && page.contains("action=\"/update\""), "{page}");
    assert!(ask(&l, "POST", "/update", "чужой").await.starts_with("HTTP/1.1 403"));
    assert!(ask(&l, "GET", "/update", "").await.starts_with("HTTP/1.1 405"));
    assert_eq!(s.stage(), Stage::Idle);
    let r = ask(&l, "POST", "/update", l.csrf()).await;
    assert!(r.starts_with("HTTP/1.1 303") && r.contains("Location: /?step=soloist\r\n"), "{r}");
    assert_eq!(finish(&s).await, Stage::Updated { to: "v1.7.0".into(), same_player: false });
    let solo = dir.join("solo");
    let read = |f: &str| std::fs::read_to_string(solo.join(f)).unwrap();
    // Остановлен до скачивания, запущен новым, пакет из памяти к этому времени убран.
    assert_eq!(log_of(&dir), format!("stop install.log\nmigrate {}\nstart january install.log\n", solo.display()));
    assert_eq!((read("version").trim(), read("stop.sh").as_str(), read("bin/soloist-cli").as_str()), ("v1.7.0", "echo new-stop", "new-cli"));
    assert!(read("start.sh").contains(KEY) && read("spotify_api.conf") == "мои ключи", "настройки не тронуты");
    assert!(!solo.join("data/x").exists() && !solo.join("tests").exists() && !solo.join("install.sh").exists() && !dir.join("work").exists());
    // Пока новый Soloist запускается, страница ждёт, а не предлагает поставить его заново.
    l.set_player(login::Player::Missing);
    let page = ask(&l, "GET", "/?step=soloist", "").await;
    assert!(page.contains("обновлён до v1.7.0") && page.contains("http-equiv=refresh") && !page.contains("Установить Soloist"), "{page}");
}

#[tokio::test(flavor = "current_thread")]
async fn update_says_when_the_new_package_carries_the_same_player() {
    let same = "но сам плеер в нём прежний";
    for (name, tag, player) in [("sameplayer", "v1.6.3", "october"), ("newplayer", "v1.7.0", "january")] {
        let (l, s, _) = installed(name, New { tag, player, sum: None }).await;
        ask(&l, "POST", "/update", l.csrf()).await;
        finish(&s).await;
        let page = ask(&l, "GET", "/?step=soloist", "").await;
        assert!(page.contains(&format!("обновлён до {tag}")) && page.contains(same) == (player == "october"), "{page}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn update_leaves_the_music_alone_when_there_is_nothing_newer() {
    let (l, s, dir) = installed("newest", New { tag: "v1.6.2", ..JANUARY }).await;
    ask(&l, "POST", "/update", l.csrf()).await;
    assert_eq!(finish(&s).await, Stage::Newest);
    assert!(ask(&l, "GET", "/?step=soloist", "").await.contains("Новее v1.6.2 пока нет"));
    assert_eq!(log_of(&dir), "", "Soloist не останавливали");

    // GitHub ответил чем-то непонятным: тоже не трогаем.
    let (l, s, dir) = installed("badtag", New { tag: "", ..JANUARY }).await;
    ask(&l, "POST", "/update", l.csrf()).await;
    let Stage::Failed(why, _) = finish(&s).await else { panic!() };
    assert!(why.contains("GitHub"), "{why}");
    assert_eq!(log_of(&dir), "");
}

#[tokio::test(flavor = "current_thread")]
async fn broken_download_brings_the_old_player_back() {
    let (l, s, dir) = installed("badsum", New { sum: Some("0".repeat(64)), ..JANUARY }).await;
    ask(&l, "POST", "/update", l.csrf()).await;
    let Stage::Failed(why, _) = finish(&s).await else { panic!() };
    assert!(why.contains("контрольная сумма"), "{why}");
    assert_eq!(log_of(&dir), "stop install.log\nstart october install.log\n");
    assert_eq!(std::fs::read_to_string(dir.join("solo/version")).unwrap(), "v1.6.2\n");
}

/// Место кончилось посреди замены: версия остаётся старой, и обновление можно повторить без ключа.
#[tokio::test(flavor = "current_thread")]
async fn half_replaced_player_can_be_updated_again() {
    use std::os::unix::fs::PermissionsExt;
    let (l, s, dir) = installed("half", JANUARY).await;
    let bin = dir.join("solo/bin");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o500)).unwrap();
    ask(&l, "POST", "/update", l.csrf()).await;
    let Stage::Failed(why, _) = finish(&s).await else { panic!("{:?}", s.stage()) };
    assert!(why.contains("новые файлы не записались"), "{why}");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
    l.set_player(login::Player::Missing);
    let page = ask(&l, "GET", "/?step=soloist", "").await;
    assert!(page.contains("action=\"/update\""), "{page}");
    ask(&l, "POST", "/update", l.csrf()).await;
    assert_eq!(finish(&s).await, Stage::Updated { to: "v1.7.0".into(), same_player: false });
}

#[tokio::test(flavor = "current_thread")]
async fn soloist_installed_another_way_is_left_alone() {
    let (l, s, dir) = installed("old", JANUARY).await;
    std::fs::remove_file(dir.join("solo/stop.sh")).unwrap();
    ask(&l, "POST", "/update", l.csrf()).await;
    assert_eq!(s.stage(), Stage::Idle);
    assert!(ask(&l, "GET", "/?step=soloist", "").await.contains("не умеет обновляться"));
}

#[tokio::test(flavor = "current_thread")]
async fn expired_build_is_named_instead_of_a_missing_player() {
    let (l, _, dir) = installed("expired", JANUARY).await;
    let log = dir.join("soloist.log");
    l.set_player(login::Player::Missing);
    let page = ask(&l, "GET", "/", "").await;
    assert!(page.contains("Поставьте плеер") && !page.contains("истёк"), "{page}");

    std::fs::write(&log, "client expired, please update to a newer version. Exiting with exit code 10\n").unwrap();
    let page = ask(&l, "GET", "/", "").await;
    assert!(page.contains("Срок плеера истёк") && page.contains("action=\"/update\"") && !page.contains("Поставьте плеер"), "{page}");
    assert!(l.card_action("status", None).await.contains("срок"), "и кнопка «Проверить вход» называет причину");

    // Работает, но сам предупреждает; старая запись о конце срока работающему плееру не мешает.
    l.set_player(login::Player::Ready);
    assert!(!ask(&l, "GET", "/?step=soloist", "").await.contains("истёк"));
    std::fs::write(&log, "client expires in 5 days, update to continue using it\n").unwrap();
    let page = ask(&l, "GET", "/?step=soloist", "").await;
    assert!(page.contains("скоро перестанет работать") && page.contains("Плеер работает"), "{page}");
}

/// Запуск из `start.sh` пакета 1.6.3. `nohup` здесь капризный, как на Станции Миди с GLIBC 2.30 (Issue #10):
/// с библиотеками Soloist не работает.
const MIDI_START: &str = "#!/bin/sh\nset -e\nAPI_KEY=\"spak_old-old-old-old\"\nDUCK_PRELOAD=\"\"\n\
nohup() { [ -z \"$LD_LIBRARY_PATH\" ] || { echo \"nohup: /lib/ld-linux-aarch64.so.1: version \\`GLIBC_2.35' not found (required by /data/opt/soloist/lib64/libc.so.6)\"; return 1; }; \"$@\"; }\n\
LD_LIBRARY_PATH=\"@DIR@/lib64\" \\\nLD_PRELOAD=\"$DUCK_PRELOAD\" \\\nnohup @DIR@/player \\\n    -n \"Кухня\" \\\n    -k \"$API_KEY\" > @DIR@/soloist.log 2>&1 &\nwait $!\n";

fn midi(dir: &std::path::Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let solo = dir.join("solo");
    std::fs::create_dir_all(&solo).unwrap();
    let here = dir.display().to_string();
    std::fs::write(solo.join("start.sh"), MIDI_START.replace("@DIR@", &here)).unwrap();
    std::fs::write(dir.join("player"), format!("#!/bin/sh\necho \"играет $2 $4 $LD_LIBRARY_PATH\" > {here}/plays\n")).unwrap();
    std::fs::set_permissions(dir.join("player"), std::fs::Permissions::from_mode(0o755)).unwrap();
    solo
}

#[tokio::test(flavor = "current_thread")]
async fn soloist_that_cannot_start_on_midi_is_mended() {
    let (s, dir) = setup("midi", "#!/bin/sh\n", None).await;
    let solo = midi(&dir);
    s.mend(&solo);
    assert_eq!(s.stage(), Stage::Idle, "журнала с этой ошибкой нет: ничего не трогаем");
    assert!(!std::process::Command::new("sh").arg(solo.join("start.sh")).status().unwrap().success(), "поломка повторяется");
    assert!(!dir.join("plays").exists());
    s.mend(&solo);
    assert_eq!(finish(&s).await, Stage::Done);
    assert_eq!(std::fs::read_to_string(dir.join("plays")).unwrap(), format!("играет Кухня spak_old-old-old-old {}/lib64\n", dir.display()));
    let fixed = std::fs::read_to_string(solo.join("start.sh")).unwrap();
    // Ошибка в журнале осталась, а чинить уже нечего: по кругу не запускаем.
    std::fs::write(dir.join("soloist.log"), "nohup: ld: version `GLIBC_2.35' not found (required by libc.so.6)\n").unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    s.mend(&solo);
    assert_eq!(s.stage(), Stage::Idle);
    assert_eq!(std::fs::read_to_string(solo.join("start.sh")).unwrap(), fixed);
}

/// Установщик пишет `start.sh` сам и сразу запускает: чиним его ещё до запуска.
#[tokio::test(flavor = "current_thread")]
async fn installer_is_mended_before_it_runs() {
    let script = "#!/bin/sh\ncat > @DIR@/start.sh << START_EOF\nLD_LIBRARY_PATH=\"/data/opt/soloist/lib64\" \\\\\nLD_PRELOAD=\"\\$DUCK_PRELOAD\" \\\\\nnohup /data/opt/soloist/bin/soloist \\\\\n    -n \"$2\" &\nSTART_EOF\n";
    let (s, dir) = setup("installer", script, None).await;
    s.start(Order::new(KEY, "", None).ok().unwrap());
    assert_eq!(finish(&s).await, Stage::Done);
    let start = std::fs::read_to_string(dir.join("start.sh")).unwrap();
    assert!(start.starts_with("nohup env LD_LIBRARY_PATH=\"/data/opt/soloist/lib64\" LD_PRELOAD=\"$DUCK_PRELOAD\" /data/opt/soloist/bin/soloist \\\n    -n"), "{start}");
}

/// Issue #13: плагин разносил `nohup` и плеер по строкам, миграция пакета не узнавала запуск, и на Миди не было звука.
#[tokio::test(flavor = "current_thread")]
async fn update_brings_the_midi_sound_fix_to_a_mended_start_script() {
    let (l, s, dir) = installed("midifix", JANUARY).await;
    let start = dir.join("solo/start.sh");
    // Запускать нечего: тест смотрит только на сам файл.
    std::fs::write(&start, format!("exit 0\n{SPLIT}")).unwrap();
    ask(&l, "POST", "/update", l.csrf()).await;
    assert!(matches!(finish(&s).await, Stage::Updated { .. }));
    assert_eq!(std::fs::read_to_string(start).unwrap(), format!("exit 0\n{JOINED}"));
}

/// То же у тех, кто уже обновился: версия последняя, и обновление ничего не исправит.
#[tokio::test(flavor = "current_thread")]
async fn split_start_script_is_healed_without_an_update() {
    let (s, dir) = setup("heal", "#!/bin/sh\n", None).await;
    let solo = dir.join("solo");
    std::fs::create_dir_all(solo.join("scripts")).unwrap();
    std::fs::write(solo.join("scripts/migrate-standalone-start.sh"), MIGRATE).unwrap();
    let start = solo.join("start.sh");
    let ran = format!("touch {}\n", dir.join("ran").display());
    std::fs::write(&start, format!("{ran}{SPLIT}")).unwrap();
    s.heal(&solo.join(""));
    assert_eq!(finish(&s).await, Stage::Idle);
    assert_eq!(std::fs::read_to_string(&start).unwrap(), format!("{ran}{JOINED}"));
    assert!(!dir.join("ran").exists(), "музыка может играть: перезапуск не здесь");
    s.heal(&solo);
    assert_eq!(s.stage(), Stage::Idle, "второй раз чинить нечего");
    // Запуск самого пакета работает и так: чужой файл не трогаем.
    let own = "LD_LIBRARY_PATH=\"/x/lib64\" \\\nLD_PRELOAD=\"\" \\\nnohup /x/bin/soloist &\n";
    std::fs::write(&start, own).unwrap();
    s.heal(&solo);
    assert_eq!((s.stage(), std::fs::read_to_string(&start).unwrap().as_str()), (Stage::Idle, own));
}
