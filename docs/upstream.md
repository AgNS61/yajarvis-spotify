# Версии Soloist и YaJarvis

На чём проверен плагин и что смотреть при новых выпусках. Последняя сверка: 25.12.2026, плагин 0.3.4.

| Что | Проверено с плагином | Последняя на дату сверки |
|---|---|---|
| Пакет [soloist-station-lite](https://github.com/Horohi/soloist-station-lite/releases) | v1.6.2 | v1.6.2 |
| Плеер Soloist внутри пакета | 1.3.10 | [2.1.0](https://developer.spotify.com/documentation/soloist/reference/changelog) |
| [YaJarvis](https://github.com/newfpv/YaJarvis/releases) | 0.11.2 | 0.11.4 (совместимость проверена только по коду) |

## Срок годности Soloist

Сборка Soloist [работает 90 дней](https://developer.spotify.com/documentation/soloist/reference/downloads-and-updates) от даты сборки, потом выходит с кодом 10. Обновить её может только новый выпуск пакета.

- В пакете v1.6.2 сборка от 23.10.2026 (метка `1792778483` в `bin/soloist`), она перестанет запускаться **21.01.2027**. Файл тот же, что был в октябре: новый номер пакета ещё не значит новый плеер.
- Проверить пакет, не запуская плеер: `strings -n 8 bin/soloist | grep -E '^1[789][0-9]{8}$'`, это время сборки в секундах Unix.
- Плагин узнаёт о сроке из `/tmp/soloist.log`: `client expired` и `update to continue using it`.

## Новый выпуск Soloist

- [ ] Дата сборки `bin/soloist` новая, срок пересчитан в этом файле.
- [ ] `install.sh`: `--linear -- <ключ> <имя>`, вопросы в том же порядке (Client ID, Client Secret, прокси), ошибки начинаются с `ERROR:`.
- [ ] `start.sh`: строка `API_KEY="…"` с начала строки, журнал в `/tmp/soloist.log`.
- [ ] `bin/soloist-cli update` сохраняет `start.sh` и `spotify_api.conf`, пишет `version`, ошибки начинаются с `Ошибка`.
- [ ] `uninstall.sh` на месте и ни о чём не спрашивает.
- [ ] `scripts/control.sh`: `play [uri]`, `pause`, `next`, `prev`, `shuffle`, `repeat`; код 124 значит «ответил поздно».
- [ ] `ctl now --json` и `ctl queue <n> --json` разбираются, `not logged in` даёт код 3. Плеер 2.x вживую ещё не проверялся.
- [ ] В релизе есть `soloist-station-lite.tar.gz` (до 60 МБ) и `SHA256SUMS`.

## Новый выпуск YaJarvis

- [ ] `api: 1` поддерживается, таймауты вызовов в `docs/PLUGIN-AGENT.md` не стали короче.
- [ ] `jarvis/core/src/music.rs`: новые операции, `pause_for_voice`, `pcm_released`.
- [ ] `jarvis/core/src/plugins/process.rs`: запуск, перезапуск и остановка плагина.
- [ ] Карточка плагина: `panel.action` и показ ответа.
- [ ] `pause_for_voice`: ставит ли ядро на паузу сторонние плагины-процессы. Пока ставит все, кроме YouTube.

## Почему музыка под разговор на паузе, а не тише

В YaJarvis 0.11.3 сторонним плагинам открыли `music.pcm` ([PR 157](https://github.com/newfpv/YaJarvis/pull/157)), но Spotify это не помогает:

- через `music.pcm` плагин отдаёт ядру готовый звук, а Soloist, включая 2.1.0, [выводит его только в звуковую систему устройства](https://developer.spotify.com/documentation/soloist/concepts/audio-output);
- на одной колонке ядро возвращает этот звук плагину (`null` или после эквалайзера), и выводить его всё равно должен плагин;
- сторонние плагины-процессы ядро под разговор ставит на паузу в любом случае.

Вернуться к этому, если Soloist научится отдавать звук или его вывод сможет смешиваться с голосом Джарвиса.

## Что проверено в YaJarvis 0.11.3 и 0.11.4

- Протокол `api: 1`, таймауты и SDK не изменились, `min_core` поднимать не нужно.
- В `play`, `play_liked` и `play_playlist` могут прийти `account` и `speaker` (аккаунты Яндекс Музыки). Плагин их не читает.
- «Выключи музыку через 30 минут» ядро выполняет само в срок, раньше выключало сразу.
- Ночное обслуживание, если его включить, поднимает упавшие плагины.
