use spotify_core::soloist::{Op, SpotState};
use spotify_core::start::{Player, run_start, run_start_with};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Stub {
    state: Mutex<SpotState>,
    ops: Mutex<Vec<Op>>,
}

impl Stub {
    fn new(status: &str) -> Arc<Stub> {
        Arc::new(Stub {
            state: Mutex::new(SpotState { status: status.into(), uri: "u1".into(), title: "Песня".into(), ..Default::default() }),
            ops: Mutex::new(vec![]),
        })
    }
    fn ops(&self) -> Vec<Op> {
        self.ops.lock().unwrap().clone()
    }
}

impl Player for Stub {
    fn now(&self) -> Pin<Box<dyn Future<Output = Option<SpotState>> + Send + '_>> {
        Box::pin(async move { Some(self.state.lock().unwrap().clone()) })
    }
    fn cmd(&self, op: Op) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async move {
            match op {
                Op::Pause => self.state.lock().unwrap().status = "paused".into(),
                Op::Resume => self.state.lock().unwrap().status = "playing".into(),
                _ => {}
            }
            self.ops.lock().unwrap().push(op);
            Ok(())
        })
    }
}

/// Заглушка: после Play показывает перемешивание `after_play`; Shuffle(on) его выставляет.
struct ShuffleStub {
    inner: Arc<Stub>,
    after_play: bool,
}
impl Player for ShuffleStub {
    fn now(&self) -> Pin<Box<dyn Future<Output = Option<SpotState>> + Send + '_>> {
        self.inner.now()
    }
    fn cmd(&self, op: Op) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        match &op {
            Op::Play(_) => self.inner.state.lock().unwrap().shuffle = self.after_play,
            Op::Shuffle(on) => self.inner.state.lock().unwrap().shuffle = *on,
            _ => {}
        }
        self.inner.cmd(op)
    }
}

async fn started_with_shuffle(ops: Vec<Op>, want: bool, sticky: bool) -> Vec<Op> {
    let s = Stub::new("playing");
    let p = Arc::new(ShuffleStub { inner: s.clone(), after_play: sticky });
    run_start(p, ops, Some(want)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    s.ops()
}

#[tokio::test(flavor = "current_thread")]
async fn liked_rechecks_shuffle_off() {
    let ops = started_with_shuffle(vec![Op::Shuffle(false), Op::Play(Some("c".into()))], false, true).await;
    let tail: Vec<Op> = ops.into_iter().skip_while(|o| *o != Op::Shuffle(false)).collect();
    assert_eq!(tail, vec![Op::Shuffle(false), Op::Play(Some("c".into())), Op::Shuffle(false)]);
}

#[tokio::test(flavor = "current_thread")]
async fn liked_shuffle_rechecks_shuffle_on_and_next() {
    let ops = started_with_shuffle(vec![Op::Shuffle(true), Op::Play(Some("c".into()))], true, false).await;
    let tail: Vec<Op> = ops.into_iter().skip_while(|o| *o != Op::Shuffle(true)).collect();
    assert_eq!(tail, vec![Op::Shuffle(true), Op::Play(Some("c".into())), Op::Shuffle(true), Op::Next]);
}

/// Заглушка: после Play перемешивание выключено, но перед второй сверкой само возвращается в `true`.
struct FlipStub {
    inner: Arc<Stub>,
    reads: Mutex<u32>,
}
impl Player for FlipStub {
    fn now(&self) -> Pin<Box<dyn Future<Output = Option<SpotState>> + Send + '_>> {
        let n = {
            let mut r = self.reads.lock().unwrap();
            *r += 1;
            *r
        };
        if n == 2 {
            self.inner.state.lock().unwrap().shuffle = true;
        }
        self.inner.now()
    }
    fn cmd(&self, op: Op) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        match &op {
            Op::Play(_) => self.inner.state.lock().unwrap().shuffle = false,
            Op::Shuffle(on) => self.inner.state.lock().unwrap().shuffle = *on,
            _ => {}
        }
        self.inner.cmd(op)
    }
}

#[tokio::test(flavor = "current_thread")]
async fn liked_shuffle_flip_back_is_corrected_without_next() {
    let s = Stub::new("playing");
    let p = Arc::new(FlipStub { inner: s.clone(), reads: Mutex::new(0) });
    let ms = Duration::from_millis;
    let ops = vec![Op::Shuffle(false), Op::Play(Some("c".into()))];
    run_start_with(p, ops, Some(false), &[ms(20), ms(60), ms(100), ms(140)]).await.unwrap();
    tokio::time::sleep(ms(400)).await;
    let ops = s.ops();
    assert_eq!(
        ops,
        vec![Op::Shuffle(false), Op::Play(Some("c".into())), Op::Shuffle(false)],
        "{ops:?}"
    );
    assert!(!s.state.lock().unwrap().shuffle);
    assert!(!ops.contains(&Op::Next));
}

/// Soloist, который применяет перемешивание не сразу: Play раньше времени идёт в прежнем режиме.
struct SlowStub {
    inner: Arc<Stub>,
    set_at: Mutex<Option<tokio::time::Instant>>,
    played: Mutex<Vec<bool>>,
}
impl Player for SlowStub {
    fn now(&self) -> Pin<Box<dyn Future<Output = Option<SpotState>> + Send + '_>> {
        self.inner.now()
    }
    fn cmd(&self, op: Op) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        match &op {
            Op::Shuffle(on) => {
                self.inner.state.lock().unwrap().shuffle = *on;
                *self.set_at.lock().unwrap() = Some(tokio::time::Instant::now());
            }
            Op::Play(_) => {
                let late = self.set_at.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_millis(140));
                self.played.lock().unwrap().push(late);
            }
            _ => {}
        }
        self.inner.cmd(op)
    }
}

#[tokio::test(flavor = "current_thread")]
async fn play_waits_until_the_new_shuffle_mode_settles() {
    for (was, too_early) in [(true, false), (false, true)] {
        let s = Stub::new("playing");
        s.state.lock().unwrap().shuffle = was;
        let p = Arc::new(SlowStub { inner: s, set_at: Mutex::new(None), played: Mutex::new(vec![]) });
        run_start(p.clone(), vec![Op::Shuffle(false), Op::Play(Some("c".into()))], Some(false)).await.unwrap();
        // Режим не менялся — ждать нечего.
        assert_eq!(*p.played.lock().unwrap(), [too_early], "было {was}");
    }
}

/// Spotify помнит перемешивание каждого артиста: вернул его — включаем популярное заново.
#[tokio::test(flavor = "current_thread")]
async fn artist_restarts_when_spotify_brings_shuffle_back() {
    let a = Op::Play(Some("spotify:artist:x".into()));
    let s = Stub::new("playing");
    let p = Arc::new(ShuffleStub { inner: s.clone(), after_play: true });
    run_start(p, vec![Op::Shuffle(false), a.clone()], Some(false)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(2300)).await;
    let ops = s.ops();
    assert_eq!(ops[..4], [Op::Shuffle(false), a.clone(), Op::Shuffle(false), a.clone()]);
    assert_eq!(ops.iter().filter(|o| **o == a).count(), 2, "перезапуск только один: {ops:?}");
}

/// Ассистент ещё говорит, музыка на паузе: не перебиваем его, включаем популярное потом.
#[tokio::test(flavor = "current_thread")]
async fn artist_restart_waits_for_the_assistant() {
    let a = Op::Play(Some("spotify:artist:x".into()));
    let s = Stub::new("paused");
    let p = Arc::new(ShuffleStub { inner: s.clone(), after_play: true });
    run_start(p, vec![Op::Shuffle(false), a.clone()], Some(false)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert_eq!(s.ops(), vec![Op::Shuffle(false), a.clone(), Op::Shuffle(false)]);
    s.state.lock().unwrap().status = "playing".into();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(s.ops().iter().filter(|o| **o == a).count(), 2);
}

/// Пока сверяли, попросили другое: не возвращаем артиста.
#[tokio::test(flavor = "current_thread")]
async fn artist_restart_gives_way_to_another_song() {
    let a = Op::Play(Some("spotify:artist:x".into()));
    let s = Stub::new("paused");
    let p = Arc::new(ShuffleStub { inner: s.clone(), after_play: true });
    run_start(p, vec![Op::Shuffle(false), a.clone()], Some(false)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1300)).await;
    *s.state.lock().unwrap() = SpotState { status: "playing".into(), uri: "u2".into(), title: "Другая".into(), ..Default::default() };
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(s.ops(), vec![Op::Shuffle(false), a, Op::Shuffle(false)]);
}

/// Лог 25.12: «мои лайки вперемешку» начинали играть и через 2 секунды перескакивали. Spotify помнит
/// режим лайков и возвращает его; это видно ещё до звука, тогда и надо переключать.
#[tokio::test(flavor = "current_thread")]
async fn liked_shuffle_is_corrected_before_the_song_is_heard() {
    let s = Stub::new("buffering");
    let p = Arc::new(ShuffleStub { inner: s.clone(), after_play: false });
    run_start(p, vec![Op::Shuffle(true), Op::Play(Some("c".into()))], Some(true)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(s.ops()[2..], [Op::Shuffle(true), Op::Next]);
}

/// Пока трек не назван или играет ещё прежний список, режиму верить нельзя: лишний Next — это скип.
#[tokio::test(flavor = "current_thread")]
async fn shuffle_is_not_judged_by_a_stale_state() {
    for stale in [
        SpotState { status: "playing".into(), uri: "u1".into(), ..Default::default() },
        SpotState { status: "playing".into(), uri: "u1".into(), title: "Песня".into(), context: "прежний".into(), ..Default::default() },
    ] {
        let s = Stub::new("playing");
        *s.state.lock().unwrap() = stale;
        run_start(s.clone(), vec![Op::Shuffle(true), Op::Play(Some("c".into()))], Some(true)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(s.ops(), [Op::Shuffle(true), Op::Play(Some("c".into()))]);
    }
}

/// Музыку поставили на паузу, чтобы ответить: `next` включил бы её поверх голоса.
#[tokio::test(flavor = "current_thread")]
async fn shuffle_correction_does_not_wake_paused_music() {
    let s = Stub::new("paused");
    let p = Arc::new(ShuffleStub { inner: s.clone(), after_play: false });
    run_start(p, vec![Op::Shuffle(true), Op::Play(Some("c".into()))], Some(true)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(s.ops()[2..], [Op::Shuffle(true)]);
}
