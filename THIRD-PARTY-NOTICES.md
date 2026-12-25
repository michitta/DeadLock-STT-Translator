# Сторонние компоненты Deadlock Voice

Лицензия [GPL-3.0-only](LICENSE) относится к коду проекта. Сторонние библиотеки, модели, шрифт и игровые материалы сохраняют собственные условия использования. Изменения интеграции чата перечислены в [NOTICE](NOTICE).

## Интерфейс игры

Для интеграции с чатом используются следующие ресурсы Panorama версии 0.7.7 (GPL-3.0-only). Авторство и изменения указаны в [NOTICE](NOTICE).

- `panorama/layout/chat.vxml_c` — скомпилированная разметка чата.
- `panorama/styles/dlt_chat.vcss_c`, `dlt_toast.vcss_c`, `dlt_native_bubble.vcss_c` — стили чата.
- `panorama/scripts/dlt_chat.vjs_c` — заголовок ресурса. При сборке блок данных заменяется содержимым адаптированного `team.js`; длины и контрольные суммы пересчитываются.

В `DeadlockVoice-source.zip` папка `third-party/panorama/` содержит исходники этих ресурсов, скрипты подготовки и оригинальные уведомления. Состав мода определён в `tools/panorama.py`.

Разметка основана на интерфейсе Deadlock. Словарь `data/deadlock-ru.tsv` содержит имена и термины из локализации игры. Права на исходные игровые материалы и товарные знаки принадлежат Valve и соответствующим правообладателям. Лицензия кода не даёт разрешения на их распространение. Перед публикацией словаря и пакета мода необходимо отдельно проверить условия распространения этих материалов.

## Звук и перевод

| Компонент | Использование | Условия |
| --- | --- | --- |
| Whisper | Веса ggml Small Q5_1 и Large v3 Q5_0 | [MIT, OpenAI](licenses/MIT.txt) |
| whisper.cpp 1.8.5 и ggml | Распознавание и перевод через нативный ABI, вычисления Vulkan | [MIT, The ggml authors](licenses/MIT.txt) |
| Whisper.net.Runtime.Vulkan 1.9.1 | Источник сборки пяти нативных DLL Windows x64 | [MIT, sandrohanea](licenses/MIT.txt) |
| Silero VAD | Определение речи, модель v6.2.0 в формате ggml | [MIT, Silero Team](licenses/MIT.txt) |

Упаковщик берёт `whisper.dll`, `ggml-whisper.dll`, `ggml-base-whisper.dll`, `ggml-cpu-whisper.dll` и `ggml-vulkan-whisper.dll` из `voice/runtimes/vulkan/win-x64` того же архива, что и ресурсы Panorama. Их содержимое совпадает с файлами соответствующего пакета NuGet. Адреса загрузки и SHA-256 перечислены в `tools/package.py`.

## Приложение и установщик

- GPUI 0.2.2 — графический интерфейс обоих окон, [Apache-2.0](licenses/Apache-2.0.txt).
- Vollkorn — встроенный шрифт заголовков, Copyright 2017 The Vollkorn Project Authors, [SIL Open Font License 1.1](VC3/assets/OFL.txt). Segoe UI используется из системы Windows и не поставляется с приложением.
- Версии Rust-зависимостей закреплены в `VC3/Cargo.lock`. При упаковке `tools/notices.py` собирает для Windows x64 перечень обычных зависимостей, их лицензии и доступные уведомления в `THIRD-PARTY-RUST.txt` рядом с `Calls.exe`.
