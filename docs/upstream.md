# Версии Soloist и YaJarvis

На чём проверен плагин и что смотреть при новых выпусках. Последняя сверка: 23.12.2026, плагин 0.3.4.

| Что | Проверено с плагином | Последняя на дату сверки |
|---|---|---|
| Пакет [soloist-station-lite](https://github.com/Horohi/soloist-station-lite/releases) | v1.6.2 | v1.6.2 |
| Плеер Soloist внутри пакета | 1.3.10 | [2.1.0](https://developer.spotify.com/documentation/soloist/reference/changelog) |
| [YaJarvis](https://github.com/newfpv/YaJarvis/releases) | 0.11.2 | 0.11.2 |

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
- [ ] [PR 157](https://github.com/newfpv/YaJarvis/pull/157) (`music.pcm` для сторонних плагинов): на дату сверки открыт. Если примут, музыку можно будет приглушать под разговор вместо паузы; понадобится `api: 2`.
