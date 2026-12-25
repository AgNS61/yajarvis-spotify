//! Сверка запроса с результатами поиска Spotify (порт из форка).

use serde_json::Value;

const ACCEPT_SCORE: f32 = 0.6;
/// Сколько слов считаем строчкой из песни: без артиста и вместе с ним.
const LINE_WORDS: usize = 5;
const LINE_WORDS_WITH_ARTIST: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Any,
    Track,
    Artist,
    Album,
    Playlist,
    Podcast,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    pub uri: String,
    pub label: String,
}

const STOP_WORDS: &[&str] = &[
    "песню", "песня", "трек", "альбом", "группы", "группу", "исполнителя", "плейлист", "подкаст", "выпуск", "эпизод", "the",
];

fn norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars().flat_map(|c| c.to_lowercase()) {
        let ch = if ch == 'ё' { 'е' } else { ch };
        out.push(if ch.is_alphanumeric() { ch } else { ' ' });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Кириллица → латиница: «Кино» в запросе должно совпасть с артистом Kino.
fn translit(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let t = match ch {
            'а' => "a", 'б' => "b", 'в' => "v", 'г' => "g", 'д' => "d", 'е' => "e", 'ж' => "zh", 'з' => "z",
            'и' => "i", 'й' => "y", 'к' => "k", 'л' => "l", 'м' => "m", 'н' => "n", 'о' => "o", 'п' => "p",
            'р' => "r", 'с' => "s", 'т' => "t", 'у' => "u", 'ф' => "f", 'х' => "h", 'ц' => "ts", 'ч' => "ch",
            'ш' => "sh", 'щ' => "sch", 'ъ' | 'ь' => "", 'ы' => "y", 'э' => "e", 'ю' => "yu", 'я' => "ya",
            _ => {
                out.push(ch);
                continue;
            }
        };
        out.push_str(t);
    }
    out
}

/// Как слово звучит: «Скриптонит» и Skryptonite, «Макс» и Max, «Рианна» и Rihanna.
fn sound(s: &str) -> String {
    let t = translit(s).replace('x', "ks").replace("ck", "k").replace('w', "v").replace('y', "i");
    let mut out = String::with_capacity(t.len());
    let mut it = t.chars().peekable();
    while let Some(ch) = it.next() {
        let ch = match ch {
            // Немая «e» на конце слова: Billie, Skryptonite.
            'e' if it.peek().is_none_or(|n| *n == ' ') && out.ends_with(char::is_alphanumeric) => continue,
            'h' if !out.ends_with(['s', 'c', 'z', 'k']) => continue,
            'c' if it.peek() != Some(&'h') => 'k',
            c => c,
        };
        if !out.ends_with(ch) {
            out.push(ch);
        }
    }
    out
}

/// Имена звучат одинаково; в длинном прощаем одну букву.
fn sounds_same(a: &str, b: &str) -> bool {
    let (a, b) = (sound(a), sound(b));
    a == b || (a.chars().count() >= 6 && distance(&a, &b) <= 1)
}

/// Запрос — имя артиста целиком или его фамилия: «Меладзе» — это Valery Meladze, но «Время» — не «Время и Стекло».
fn names_whole_artist(words: &[String], name: &str) -> bool {
    let name = norm(name);
    let known = |w: &String| w.chars().count() >= 4 && name.split(' ').any(|n| sounds_same(w, n));
    let surname = || words.last().zip(name.split(' ').next_back()).is_some_and(|(w, n)| sounds_same(w, n));
    sounds_same(&words.join(" "), &name) || (words.iter().all(known) && surname())
}

fn query_words(query: &str) -> Vec<String> {
    norm(query).split(' ').filter(|w| !w.is_empty() && !STOP_WORDS.contains(w)).map(str::to_string).collect()
}

fn word_hit(word: &str, hay: &str) -> bool {
    if word.chars().count() >= 3 {
        hay.contains(word)
    } else {
        hay.split(' ').any(|t| t == word)
    }
}

fn score(words: &[String], hay: &str) -> f32 {
    if words.is_empty() {
        return 0.0;
    }
    let plain = norm(hay);
    let plain_hits = words.iter().filter(|w| word_hit(w, &plain)).count();
    let tr_hay = sound(&plain);
    let tr_hits = words.iter().filter(|w| word_hit(&sound(w), &tr_hay)).count();
    plain_hits.max(tr_hits) as f32 / words.len() as f32
}

fn s<'a>(v: &'a Value, path: &str) -> &'a str {
    v.pointer(path).and_then(Value::as_str).unwrap_or("")
}

fn artist_names(v: &Value) -> String {
    v.get("artists")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.get("name").and_then(Value::as_str)).collect::<Vec<_>>().join(", "))
        .unwrap_or_default()
}

/// Расстояние Левенштейна: сколько букв отличается.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let cost = if x == *y { diag } else { diag + 1 };
            diag = row[j + 1];
            row[j + 1] = cost.min(diag + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// Слово запроса — имя артиста, возможно расслышанное с ошибкой: «Миладзе» и Meladze.
fn names_artist(word: &str, artists: &str) -> bool {
    let w = translit(word);
    let slips = match w.chars().count() {
        0..=4 => return false,
        5..=7 => 1,
        _ => 2,
    };
    translit(&norm(artists)).split(' ').any(|a| a.chars().count() >= 5 && distance(&w, a) <= slips)
}

/// Песню просят строчкой из текста. Spotify ищет и по тексту, но в ответе его нет, поэтому
/// названию верить нельзя: нужен артист из запроса или одна песня в выдаче дважды.
fn by_line(words: &[String], search: &Value) -> Option<Pick> {
    let tracks: Vec<&Value> = search.pointer("/tracks/items")?.as_array()?.iter().filter(|t| !s(t, "/uri").is_empty() && !s(t, "/name").is_empty()).collect();
    let named = tracks.iter().find(|t| {
        let artists = artist_names(t);
        let rest = words.iter().filter(|w| !names_artist(w, &artists)).count();
        rest < words.len() && rest >= LINE_WORDS_WITH_ARTIST
    });
    let found = named.or_else(|| {
        let top = tracks.first()?;
        let again = tracks[1..].iter().any(|t| norm(s(t, "/name")) == norm(s(top, "/name")));
        (words.len() >= LINE_WORDS && again).then_some(top)
    })?;
    Some(Pick { uri: s(found, "/uri").to_string(), label: format!("{} — {}", artist_names(found), s(found, "/name")) })
}

/// Сколько из найденных песен должны быть его, чтобы поверить похожему имени и чтобы поверить без имени.
const LEADER_SONGS: usize = 2;
const LEADER_SONGS_UNNAMED: usize = 3;

/// Запрос — артист, которого Spotify пишет иначе. Сам поиск его узнаёт: ставит первым и отдаёт
/// его песни. Чужой трек с этим словом в названии артиста не заменяет.
fn leader(words: &[String], search: &Value) -> Option<Pick> {
    let first = search.pointer("/artists/items")?.as_array()?.iter().find(|a| !a.is_null())?;
    let (uri, name) = (s(first, "/uri"), s(first, "/name"));
    if uri.is_empty() || name.is_empty() {
        return None;
    }
    let by_him = |t: &&Value| t.get("artists").and_then(Value::as_array).is_some_and(|a| a.iter().any(|x| s(x, "/name") == name));
    let tracks = search.pointer("/tracks/items")?.as_array()?;
    let songs: Vec<&Value> = tracks.iter().filter(by_him).collect();
    let named = names_whole_artist(words, name);
    // «Тупак» и 2Pac по буквам не сверить: верим поиску, если это не название песни и не «артист + что-то».
    let unnamed = || {
        words.len() <= 2
            && songs.len() >= LEADER_SONGS_UNNAMED
            && tracks.first().is_some_and(|t| norm(s(t, "/name")) != words.join(" "))
            && !words.iter().any(|w| names_whole_artist(std::slice::from_ref(w), name))
            && !songs.iter().any(|t| score(words, s(t, "/name")) > 0.0)
    };
    ((named && songs.len() >= LEADER_SONGS) || unnamed()).then(|| Pick { uri: uri.to_string(), label: name.to_string() })
}

struct Cand {
    uri: String,
    label: String,
    hay: String,
    is_artist: bool,
    is_track: bool,
    name: String,
}

fn candidates(kind: Kind, search: &Value) -> Vec<Cand> {
    let sections: &[&str] = match kind {
        Kind::Any => &["tracks", "artists", "albums", "playlists"],
        Kind::Track => &["tracks"],
        Kind::Artist => &["artists"],
        Kind::Album => &["albums"],
        Kind::Playlist => &["playlists"],
        Kind::Podcast => &["shows", "episodes"],
    };
    let mut out = Vec::new();
    for sec in sections {
        let Some(items) = search.pointer(&format!("/{sec}/items")).and_then(Value::as_array) else { continue };
        for it in items {
            if it.is_null() {
                continue;
            }
            let uri = s(it, "/uri");
            let name = s(it, "/name");
            if uri.is_empty() || name.is_empty() {
                continue;
            }
            let (label, hay, is_artist) = match *sec {
                "tracks" | "albums" => {
                    let a = artist_names(it);
                    let label = if a.is_empty() { name.to_string() } else { format!("{a} — {name}") };
                    (label, format!("{name} {a}"), false)
                }
                "artists" => (name.to_string(), name.to_string(), true),
                "playlists" => (name.to_string(), format!("{name} {}", s(it, "/owner/display_name")), false),
                "shows" => (name.to_string(), format!("{name} {}", s(it, "/publisher")), false),
                _ => (name.to_string(), format!("{name} {} {}", s(it, "/show/name"), s(it, "/show/publisher")), false),
            };
            out.push(Cand { uri: uri.to_string(), label, hay, is_artist, is_track: *sec == "tracks", name: name.to_string() });
        }
    }
    out
}

/// Сверка: берём первый результат Spotify, в котором узнаётся запрос (≥ 0.6 слов),
/// иначе пробуем узнать песню по строчке из текста.
pub fn pick(query: &str, kind: Kind, search: &Value) -> Option<Pick> {
    let words = query_words(query);
    if words.is_empty() {
        return None;
    }
    let cands = candidates(kind, search);
    let q_full = words.join(" ");
    if kind == Kind::Artist
        && let Some(c) = cands.iter().find(|c| names_whole_artist(&words, &c.name))
    {
        return Some(Pick { uri: c.uri.clone(), label: c.label.clone() });
    }
    if kind == Kind::Any {
        if let Some(p) = leader(&words, search) {
            return Some(p);
        }
        let q_tr = translit(&q_full);
        let exact = cands.iter().find(|c| {
            c.is_artist && {
                let n = norm(&c.name);
                n == q_full || translit(&n) == q_tr
            }
        });
        // Тёзка песни: группа «Группа крови» есть, но просят песню Кино.
        let song = cands.iter().find(|c| c.is_track && norm(&c.name) == q_full);
        let sings = |c: &Cand| cands.iter().any(|t| t.is_track && t.label.starts_with(&c.name));
        if let Some(c) = exact.map(|a| if sings(a) { a } else { song.unwrap_or(a) }) {
            return Some(Pick { uri: c.uri.clone(), label: c.label.clone() });
        }
    }
    // «Скриптонит 104» — два артиста: подборка с ними лучше одного их трека.
    let titled = |c: &&Cand| score(&words, &c.name) > 0.0;
    let fits = |c: &&Cand| score(&words, &c.hay) >= ACCEPT_SCORE;
    cands
        .iter()
        .find(|c| fits(c) && titled(c))
        .or_else(|| cands.iter().find(fits))
        .map(|c| Pick { uri: c.uri.clone(), label: c.label.clone() })
        .or_else(|| matches!(kind, Kind::Any | Kind::Track).then(|| by_line(&words, search)).flatten())
}

#[cfg(test)]
fn fixture(name: &str) -> Value {
    let text = match name {
        "search_kino.json" => include_str!("../tests/fixtures/search_kino.json"),
        "search_obzor.json" => include_str!("../tests/fixtures/search_obzor.json"),
        "search_podcast.json" => include_str!("../tests/fixtures/search_podcast.json"),
        "search_line_artist.json" => include_str!("../tests/fixtures/search_line_artist.json"),
        "search_line.json" => include_str!("../tests/fixtures/search_line.json"),
        "search_artists.json" => include_str!("../tests/fixtures/search_artists.json"),
        "search_recipe.json" => include_str!("../tests/fixtures/search_recipe.json"),
        _ => panic!("unknown fixture {name}"),
    };
    serde_json::from_str(text).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn pick_artist_for_band_name() { let v = fixture("search_kino.json"); assert!(pick("кино", Kind::Any, &v).unwrap().uri.starts_with("spotify:artist:")); }
    #[test] fn pick_rejects_video_like_query() { let v = fixture("search_obzor.json"); assert!(pick("обзор айфона 17", Kind::Any, &v).is_none()); }
    #[test] fn pick_podcast_show() { let v = fixture("search_podcast.json"); assert!(pick("Lex Fridman Podcast", Kind::Podcast, &v).unwrap().uri.starts_with("spotify:show:")); }
    /// Лог 25.12: песню просят строчкой из текста, артист распознан с опечаткой.
    #[test] fn pick_song_by_line_and_misheard_artist() {
        let v = fixture("search_line_artist.json");
        let p = pick("Миладзе Откуда ты на мою голову взялась", Kind::Any, &v).unwrap();
        assert_eq!(p.label, "Valery Meladze, Вахтанг — Свет уходящего солнца");
        assert!(p.uri.starts_with("spotify:track:"));
    }
    #[test] fn pick_song_by_line_alone() {
        let v = fixture("search_line.json");
        let p = pick("Откуда ты на мою голову взялась", Kind::Any, &v).unwrap();
        assert_eq!(p.label, "Valery Meladze, Вахтанг — Свет уходящего солнца");
    }
    #[test] fn pick_line_needs_enough_words() {
        let v = fixture("search_line_artist.json");
        assert!(pick("Миладзе новый клип", Kind::Any, &v).is_none());
        assert!(pick("рецепт борща с говядиной", Kind::Any, &fixture("search_recipe.json")).is_none());
    }
    #[test] fn pick_line_is_only_for_songs() {
        assert!(pick("Миладзе Откуда ты на мою голову взялась", Kind::Album, &fixture("search_line_artist.json")).is_none());
    }
    /// Лог 25.12: «включи Скриптонита» включало чужой ремикс с этим словом в названии,
    /// потому что в Spotify артист записан латиницей: Skryptonite.
    #[test] fn pick_artist_spelled_differently() {
        let v = fixture("search_artists.json");
        for (q, name) in [
            ("Скриптонит", "Skryptonite"), ("Рианна", "Rihanna"), ("Металлика", "Metallica"), ("Макс Корж", "Max Korzh"),
            ("Меладзе", "Valery Meladze"), ("Билли Айлиш", "Billie Eilish"), ("Тупак", "2Pac"), ("Оксимирон", "Oxxxymiron"), ("Баста", "Basta"),
        ] {
            let p = pick(q, Kind::Any, &v[q]).unwrap_or_else(|| panic!("{q}"));
            assert_eq!(p.label, name, "{q}");
            assert!(p.uri.starts_with("spotify:artist:"), "{q}");
        }
        assert_eq!(pick("Скриптонит", Kind::Artist, &v["Скриптонит"]).unwrap().label, "Skryptonite");
    }
    #[test] fn pick_two_artists_prefer_a_collection() {
        let v = fixture("search_artists.json");
        assert!(pick("Скриптонит 104", Kind::Any, &v["Скриптонит 104"]).unwrap().uri.starts_with("spotify:playlist:"));
    }
    #[test] fn pick_song_stays_a_song() {
        let v = fixture("search_artists.json");
        for (q, label) in [
            ("Скриптонит Это любовь", "Skryptonite — Это любовь"), ("Скриптонит Цепи", "Skryptonite, 104 — Цепи"),
            ("Пачка сигарет", "Kino — Пачка сигарет"), ("Группа крови", "Kino — Группа крови"), ("Криптонит", "Ksenia Buzina — Криптонит"),
            ("Время", "Max Korzh — Время"),
        ] {
            assert_eq!(pick(q, Kind::Any, &v[q]).unwrap().label, label, "{q}");
        }
    }
    #[test] fn pick_skips_nulls() { let v = serde_json::json!({"tracks":{"items":[null]}}); assert!(pick("что угодно", Kind::Any, &v).is_none()); }
}
