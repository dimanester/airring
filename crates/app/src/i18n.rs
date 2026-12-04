//! All user-visible text, in Ukrainian and English (RingScan's pattern, as
//! in LanRing).
//!
//! Every string lives in one [`Strings`] table per language. A struct (not
//! a key → string map) makes a missing translation a compile error, so the
//! Ukrainian UI can never leak an English string. Text with numbers goes
//! through the helper methods on [`Tr`], which pick the right plural form
//! (Ukrainian has three: 1 мережа, 2 мережі, 5 мереж, via
//! `airring_core::format::uk_plural`) and the number formatting of
//! `airring_core::format` (no-break space thousands, decimal comma). The
//! engine's data enums (`advice::Reason`, `Note`) become words here.
//!
//! The UI reads the active table through [`Tr`], a `Copy` handle created
//! once per frame from the language setting.

use airring_core::advice::Reason;
use airring_core::types::{Auth, Band, ChannelWidth, Security, WifiGen};
use airring_core::{Lang, format};
use airring_engine::Note;

use crate::colors::SecClass;

/// The text of one language.
pub struct Strings {
    pub app_name: &'static str,
    /// A hidden network's SSID in the table, the ring and the cards.
    pub hidden_ssid: &'static str,
    /// The vendor cell of a locally administered BSSID.
    pub randomized: &'static str,

    // Toolbar.
    pub panel_toggle_tip: &'static str,
    pub iface_tip: &'static str,
    pub iface_none: &'static str,
    pub iface_menu_title: &'static str,
    pub pause: &'static str,
    pub resume: &'static str,
    pub pause_tip: &'static str,
    pub resume_tip: &'static str,
    pub scan_now: &'static str,
    pub scan_now_tip: &'static str,
    pub interval_tip: &'static str,
    pub band_all: &'static str,
    pub band_tip: &'static str,
    pub search_hint: &'static str,
    pub search_tip: &'static str,
    pub clear_search_tip: &'static str,
    pub colors_ssid: &'static str,
    pub colors_security: &'static str,
    pub colors_generation: &'static str,
    pub color_mode_tip: &'static str,
    pub export: &'static str,
    pub export_tip: &'static str,
    pub export_csv: &'static str,
    pub export_json: &'static str,

    // Settings.
    pub settings: &'static str,
    pub language: &'static str,
    pub lang_auto: &'static str,
    pub theme: &'static str,
    pub theme_system: &'static str,
    pub theme_light: &'static str,
    pub theme_dark: &'static str,
    pub sec_scanning: &'static str,
    pub interval: &'static str,
    pub pause_on_start: &'static str,
    pub pause_on_start_tip: &'static str,
    pub stale_age: &'static str,
    pub stale_age_tip: &'static str,
    pub show_stale: &'static str,
    pub sec_view: &'static str,
    pub history_window: &'static str,
    pub six_ghz: &'static str,
    pub six_auto: &'static str,
    pub six_always: &'static str,
    pub six_never: &'static str,
    pub six_tip: &'static str,
    pub group_by_ssid: &'static str,
    pub group_by_ssid_tip: &'static str,
    pub sec_pins: &'static str,
    pub clear_labels: &'static str,
    pub unhide_all: &'static str,
    pub support_menu: &'static str,
    pub about_menu: &'static str,

    // Left panel.
    pub card_adapter: &'static str,
    pub no_adapter_card: &'static str,
    pub six_possible: &'static str,
    pub six_no: &'static str,
    pub card_connected: &'static str,
    pub not_connected: &'static str,
    /// The connected network card while Windows withholds the list.
    pub conn_unknown: &'static str,
    pub card_signal: &'static str,
    pub card_channel: &'static str,
    pub card_rate: &'static str,
    pub card_security: &'static str,
    pub card_standard: &'static str,
    pub bands: &'static str,
    pub legend: &'static str,
    pub legend_hidden: &'static str,
    pub sec_insecure: &'static str,
    pub sec_weak: &'static str,
    pub sec_wpa2: &'static str,
    pub sec_wpa3: &'static str,
    pub sec_unknown: &'static str,
    pub advice: &'static str,
    pub advice_empty: &'static str,
    pub advice_yours: &'static str,
    pub advice_dfs_tip: &'static str,
    // Advice card (M3).
    pub advice_dfs_wait: &'static str,
    pub advice_limited: &'static str,
    pub advice_limited_tip: &'static str,
    pub advice_plan_tip: &'static str,
    pub advice_fine_sub: &'static str,
    pub advice_better_sub: &'static str,
    pub advice_not_connected: &'static str,
    pub advice_not_connected_sub: &'static str,
    pub advice_unknown: &'static str,
    pub advice_unknown_sub: &'static str,
    pub advice_estimate: &'static str,
    pub advice_show_less: &'static str,
    pub advice_other_widths: &'static str,
    pub advice_score_tip: &'static str,
    pub support: &'static str,

    // Status bar.
    pub st_starting: &'static str,
    pub st_waiting: &'static str,
    pub st_paused: &'static str,
    pub st_from_cache: &'static str,
    pub st_from_cache_tip: &'static str,
    pub st_consent: &'static str,
    pub st_no_adapter: &'static str,
    pub st_gone: &'static str,
    pub notes: &'static str,
    pub toggle_left_tip: &'static str,
    pub toggle_table_tip: &'static str,
    pub toggle_history_tip: &'static str,
    pub toggle_advice_tip: &'static str,

    // Ring.
    pub ring_empty: &'static str,
    pub ring_not_connected: &'static str,
    pub ring_better: &'static str,
    /// Short "channel" in the ring's center line ("5 GHz · ch 44 · 80 MHz").
    pub ring_ch: &'static str,
    /// The center disc's verdict when the own channel is fine.
    pub ring_fine: &'static str,

    // Table.
    pub columns: &'static str,
    /// After a column's name in the header menu: it is on, but the table
    /// is too narrow to show it.
    pub column_no_room: &'static str,
    pub col_marker: &'static str,
    pub col_ssid: &'static str,
    pub col_bssid: &'static str,
    pub col_vendor: &'static str,
    pub col_band: &'static str,
    pub col_channel: &'static str,
    pub col_width: &'static str,
    pub col_signal: &'static str,
    pub col_security: &'static str,
    pub col_generation: &'static str,
    pub col_load: &'static str,
    pub col_last_seen: &'static str,
    pub table_empty: &'static str,
    pub table_no_match: &'static str,
    pub connected_tip: &'static str,
    pub pinned_tip: &'static str,
    pub stale_tip: &'static str,

    // Context menu.
    pub menu_copy: &'static str,
    pub menu_copy_ssid: &'static str,
    pub menu_copy_bssid: &'static str,
    pub menu_copy_row: &'static str,
    pub menu_pin: &'static str,
    pub menu_unpin: &'static str,
    pub menu_label: &'static str,
    pub menu_hide: &'static str,

    // History graph.
    pub history: &'static str,
    pub history_empty: &'static str,
    pub history_connected: &'static str,
    // History graph (M3).
    pub history_walk: &'static str,
    pub history_walk_tip: &'static str,
    pub history_walk_none: &'static str,
    pub history_no_samples: &'static str,
    pub history_waiting: &'static str,
    pub quality_excellent: &'static str,
    pub quality_good: &'static str,
    pub quality_fair: &'static str,
    pub quality_weak: &'static str,
    pub quality_poor: &'static str,

    // Tooltip.
    pub tip_center: &'static str,
    pub tip_quality: &'static str,
    pub tip_load: &'static str,
    pub tip_stations: &'static str,
    pub tip_country: &'static str,
    pub tip_streams: &'static str,
    pub tip_wps: &'static str,
    pub tip_seen: &'static str,
    pub tip_pmf_required: &'static str,
    pub tip_pmf_capable: &'static str,
    pub tip_transition: &'static str,
    pub tip_randomized: &'static str,
    pub tip_first_seen: &'static str,
    pub tip_stale: &'static str,
    /// After a short duration in the tooltip: "12 s ago" / "12 с тому".
    pub tip_ago: &'static str,

    // Consent and adapter screens.
    pub consent_title: &'static str,
    pub consent_what: &'static str,
    pub consent_why: &'static str,
    pub consent_steps: &'static str,
    pub consent_step1: &'static str,
    pub consent_step2: &'static str,
    pub consent_promise: &'static str,
    pub consent_open: &'static str,
    pub consent_retry: &'static str,
    pub consent_learn: &'static str,
    pub no_adapter_title: &'static str,
    pub no_adapter_text: &'static str,
    pub gone_title: &'static str,
    pub gone_text: &'static str,
    pub retry: &'static str,

    // Dialogs.
    pub cancel: &'static str,
    pub close: &'static str,
    pub btn_forget: &'static str,
    pub btn_save: &'static str,
    pub dlg_clear_labels_title: &'static str,
    pub dlg_label_title: &'static str,
    pub label_hint: &'static str,
    pub about_text: &'static str,
    pub about_licenses: &'static str,

    // Support dialog.
    pub support_title: &'static str,
    pub support_text: &'static str,
    pub support_jar: &'static str,
    pub support_jar_sub: &'static str,
    pub support_usdt_warn: &'static str,
    pub support_btc_warn: &'static str,
    pub support_copy: &'static str,
    pub support_all: &'static str,

    // Toasts.
    pub toast_copied: &'static str,
    pub toast_script_skipped: &'static str,
    pub toast_export_failed: &'static str,
    pub toast_open_link_failed: &'static str,
    pub toast_pins_full: &'static str,
    pub toast_labels_full: &'static str,
    pub toast_nothing_to_export: &'static str,
}

pub static UK: Strings = Strings {
    app_name: "AirRing",
    hidden_ssid: "‹прихована›",
    randomized: "випадкова",

    panel_toggle_tip: "Показати або сховати панель",
    iface_tip: "Wi-Fi-адаптер, який слухає ефір",
    iface_none: "Немає адаптера",
    iface_menu_title: "Wi-Fi-адаптери",
    pause: "Пауза",
    resume: "Продовжити",
    pause_tip: "Зупинити оновлення (пробіл)",
    resume_tip: "Знову оновлювати список (пробіл)",
    scan_now: "Сканувати",
    scan_now_tip: "Попросити Windows просканувати ефір зараз (F5)",
    interval_tip: "Як часто просити Windows сканувати",
    band_all: "Усі",
    band_tip: "Показати лише один діапазон",
    search_hint: "Пошук мереж",
    search_tip: "Назва, BSSID, виробник, канал, захист (Ctrl+F)",
    clear_search_tip: "Очистити пошук (Esc)",
    colors_ssid: "Мережа",
    colors_security: "Захист",
    colors_generation: "Покоління",
    color_mode_tip: "Чим розфарбувати кільце й таблицю",
    export: "Експорт",
    export_tip: "Зберегти список точок доступу у файл",
    export_csv: "CSV (таблиця)",
    export_json: "JSON",

    settings: "Налаштування",
    language: "Мова",
    lang_auto: "Як у Windows",
    theme: "Тема",
    theme_system: "Як у Windows",
    theme_light: "Світла",
    theme_dark: "Темна",
    sec_scanning: "Сканування",
    interval: "Інтервал сканування",
    pause_on_start: "Запускатися на паузі",
    pause_on_start_tip: "Після запуску нічого не читати, доки ви не натиснете «Продовжити»",
    stale_age: "Тримати зниклі точки в списку",
    stale_age_tip: "Скільки часу точка доступу, яку більше не чути, лишається в списку",
    show_stale: "Показувати точки, яких зараз не чути",
    sec_view: "Вигляд",
    history_window: "Вікно історії",
    six_ghz: "Сектор 6 ГГц",
    six_auto: "Автоматично",
    six_always: "Завжди",
    six_never: "Ніколи",
    six_tip: "Автоматично: коли адаптер може працювати на 6 ГГц або в ефірі є точка на 6 ГГц",
    group_by_ssid: "Групувати за назвою мережі",
    group_by_ssid_tip: "Точки доступу однієї мережі під одним рядком, який можна розгорнути",
    sec_pins: "Мітки й закріплення",
    clear_labels: "Забути мітки й закріплення…",
    unhide_all: "Знову показати сховані точки",
    support_menu: "Підтримати AirRing",
    about_menu: "Про програму",

    card_adapter: "Wi-Fi-адаптер",
    no_adapter_card: "Wi-Fi-адаптер не знайдено",
    six_possible: "6 ГГц: можливо",
    six_no: "без 6 ГГц",
    card_connected: "Ваша мережа",
    not_connected: "Не підключено до Wi-Fi",
    conn_unknown: "Невідомо без доступу до розташування",
    card_signal: "Сигнал",
    card_channel: "Канал",
    card_rate: "Швидкість",
    card_security: "Захист",
    card_standard: "Стандарт",
    bands: "Діапазони",
    legend: "Легенда",
    legend_hidden: "Прихована мережа",
    sec_insecure: "Відкрита / WEP",
    sec_weak: "WPA",
    sec_wpa2: "WPA2 / OWE",
    sec_wpa3: "WPA3",
    sec_unknown: "Невідомо",
    advice: "Найкращі канали",
    advice_empty: "Порад ще немає: ефір не прослухано",
    advice_yours: "ваш",
    advice_dfs_tip: "DFS: роутер може тимчасово перейти на інший канал, якщо почує радар",
    advice_dfs_wait: "Перш ніж увімкнути DFS-канал, роутер близько хвилини слухає ефір",
    advice_limited: "не всі пристрої",
    advice_limited_tip: "Канали 12–13 бачать не всі пристрої: ті, що налаштовані за правилами США, їх не знайдуть",
    advice_plan_tip: "Схема 1/5/9/13 має сенс, лише якщо сусіди теж на ній",
    advice_fine_sub: "Помітно тихішого каналу немає",
    advice_better_sub: "Змініть його в налаштуваннях Wi-Fi роутера",
    advice_not_connected: "Ви не підключені до Wi-Fi",
    advice_not_connected_sub: "Нижче найтихіші канали для нової мережі",
    advice_unknown: "Вашої мережі немає в списку",
    advice_unknown_sub: "Порада з'явиться, коли адаптер її почує",
    advice_estimate: "Це оцінка за тим, що чує цей ПК; роутер може чути інші мережі",
    advice_show_less: "Згорнути",
    advice_other_widths: "Інші ширини",
    advice_score_tip: "Оцінка завад порівняно з іншими каналами діапазону: що довша смуга, то більше заважатимуть сусіди",
    support: "Підтримати",

    st_starting: "Запуск…",
    st_waiting: "Чекаю на перше сканування…",
    st_paused: "Пауза",
    st_from_cache: "з кешу",
    st_from_cache_tip: "Windows не завершила сканування вчасно: показано список, який вона пам'ятає з попереднього",
    st_consent: "Немає доступу до розташування",
    st_no_adapter: "Немає Wi-Fi-адаптера",
    st_gone: "Адаптер зник",
    notes: "Примітки",
    toggle_left_tip: "Ліва панель",
    toggle_table_tip: "Таблиця",
    toggle_history_tip: "Історія сигналу",
    toggle_advice_tip: "Поради щодо каналів",

    ring_empty: "Ще нічого не чути",
    ring_not_connected: "Не підключено",
    ring_better: "Краще",
    ring_ch: "кан.",
    ring_fine: "Ваш канал підходить",

    columns: "Стовпці",
    column_no_room: "не вміщається",
    col_marker: "Позначка",
    col_ssid: "Мережа",
    col_bssid: "BSSID",
    col_vendor: "Виробник",
    col_band: "Діапазон",
    col_channel: "Канал",
    col_width: "Ширина",
    col_signal: "Сигнал",
    col_security: "Захист",
    col_generation: "Покоління",
    col_load: "Зайнято",
    col_last_seen: "Востаннє",
    table_empty: "Ще нічого не чути",
    table_no_match: "Жодна точка доступу не підходить",
    connected_tip: "Ви підключені до цієї точки",
    pinned_tip: "Закріплена в історії",
    stale_tip: "Не почута останнім скануванням",

    menu_copy: "Копіювати",
    menu_copy_ssid: "Назву мережі",
    menu_copy_bssid: "BSSID",
    menu_copy_row: "Рядок",
    menu_pin: "Закріпити в історії",
    menu_unpin: "Відкріпити з історії",
    menu_label: "Задати мітку…",
    menu_hide: "Сховати",

    history: "Історія сигналу",
    history_empty: "Закріпіть точки доступу (права кнопка → «Закріпити в історії»), щоб стежити за їхнім сигналом",
    history_connected: "ваша",
    history_walk: "Обхід",
    history_walk_tip: "Режим обходу: великий показник сигналу, щоб ходити з ноутбуком і шукати краще місце",
    history_walk_none: "Виберіть або закріпіть точку доступу",
    history_no_samples: "За цей проміжок нічого не почуто",
    history_waiting: "Чекаємо на перше сканування…",
    quality_excellent: "відмінний",
    quality_good: "добрий",
    quality_fair: "задовільний",
    quality_weak: "слабкий",
    quality_poor: "поганий",

    tip_center: "Центр",
    tip_quality: "Якість",
    tip_load: "Канал зайнятий",
    tip_stations: "Клієнтів",
    tip_country: "Країна",
    tip_streams: "Потоків",
    tip_wps: "WPS",
    tip_seen: "Почута",
    tip_pmf_required: "PMF обов'язковий",
    tip_pmf_capable: "PMF підтримується",
    tip_transition: "перехідний режим",
    tip_randomized: "випадкова адреса",
    tip_first_seen: "Уперше почута",
    tip_stale: "Останнє сканування її не почуло",
    tip_ago: "тому",

    consent_title: "Windows не дає читати список Wi-Fi-мереж",
    consent_what: "AirRing показує мережі, які чує ваш Wi-Fi-адаптер. Для цього потрібен доступ до розташування.",
    consent_why: "Сусідні мережі можуть видати, де ви перебуваєте, тому з Windows 11 24H2 список Wi-Fi-мереж доступний програмам лише з дозволом на розташування.",
    consent_steps: "У параметрах «Розташування» увімкніть:",
    consent_step1: "Служби визначення розташування",
    consent_step2: "Дозволити класичним програмам доступ до вашого розташування",
    consent_promise: "AirRing нікуди не надсилає дані й не визначає ваше розташування: він лише читає список мереж.",
    consent_open: "Відкрити параметри розташування",
    consent_retry: "Спробувати ще раз",
    consent_learn: "Чому Windows питає?",
    no_adapter_title: "Wi-Fi-адаптер не знайдено",
    no_adapter_text: "Windows не бачить жодного Wi-Fi-адаптера. Можливо, він вимкнений у диспетчері пристроїв або це комп'ютер без Wi-Fi.",
    gone_title: "Wi-Fi-адаптер зник",
    gone_text: "Адаптер вимкнули, від'єднали або перевели в режим «У літаку». Увімкніть Wi-Fi і спробуйте ще раз.",
    retry: "Спробувати ще раз",

    cancel: "Скасувати",
    close: "Закрити",
    btn_forget: "Забути",
    btn_save: "Зберегти",
    dlg_clear_labels_title: "Забути мітки й закріплення?",
    dlg_label_title: "Мітка точки доступу",
    label_hint: "Наприклад, «Кухня» або «Сусіди згори»",
    about_text: "Wi-Fi-аналізатор, який малює ефір кільцем каналів. Лише читає те, що чує адаптер: без мережевих запитів, без прав адміністратора.",
    about_licenses: "Ліцензія MIT. Використано eframe/egui, wgpu, windows-sys, serde, qrcodegen, png, rfd (ліцензії MIT / Apache-2.0).",

    support_title: "Підтримати AirRing",
    support_text: "AirRing безкоштовний і без реклами. Якщо він вам знадобився, можна підтримати розробку:",
    support_jar: "Банка Monobank",
    support_jar_sub: "Картка, Apple Pay або Google Pay з будь-якої країни",
    support_usdt_warn: "Лише мережа TRON (TRC-20)",
    support_btc_warn: "Лише мережа Bitcoin",
    support_copy: "Копіювати адресу",
    support_all: "Усі способи",

    toast_copied: "Скопійовано",
    toast_script_skipped: "У сценарії посилання не відкриваються",
    toast_export_failed: "Не вдалося зберегти файл",
    toast_open_link_failed: "Не вдалося відкрити посилання",
    toast_pins_full: "Закріпити можна щонайбільше 8 точок доступу",
    toast_labels_full: "Забагато міток: спершу видаліть кілька",
    toast_nothing_to_export: "Немає чого експортувати",
};

pub static EN: Strings = Strings {
    app_name: "AirRing",
    hidden_ssid: "‹hidden›",
    randomized: "randomized",

    panel_toggle_tip: "Show or hide the panel",
    iface_tip: "The Wi-Fi adapter that listens",
    iface_none: "No adapter",
    iface_menu_title: "Wi-Fi adapters",
    pause: "Pause",
    resume: "Resume",
    pause_tip: "Stop updating (Space)",
    resume_tip: "Update the list again (Space)",
    scan_now: "Scan now",
    scan_now_tip: "Ask Windows to scan the air now (F5)",
    interval_tip: "How often to ask Windows for a scan",
    band_all: "All",
    band_tip: "Show one band only",
    search_hint: "Search networks",
    search_tip: "Name, BSSID, vendor, channel, security (Ctrl+F)",
    clear_search_tip: "Clear the search (Esc)",
    colors_ssid: "Network",
    colors_security: "Security",
    colors_generation: "Generation",
    color_mode_tip: "What colors the ring and the table",
    export: "Export",
    export_tip: "Save the access point list to a file",
    export_csv: "CSV (spreadsheet)",
    export_json: "JSON",

    settings: "Settings",
    language: "Language",
    lang_auto: "Same as Windows",
    theme: "Theme",
    theme_system: "Same as Windows",
    theme_light: "Light",
    theme_dark: "Dark",
    sec_scanning: "Scanning",
    interval: "Scan interval",
    pause_on_start: "Start paused",
    pause_on_start_tip: "Read nothing after the start until you press Resume",
    stale_age: "Keep unheard access points",
    stale_age_tip: "How long an access point that is no longer heard stays in the list",
    show_stale: "Show access points the last scan did not hear",
    sec_view: "View",
    history_window: "History window",
    six_ghz: "6 GHz sector",
    six_auto: "Automatic",
    six_always: "Always",
    six_never: "Never",
    six_tip: "Automatic: when the adapter may support 6 GHz or a 6 GHz access point is heard",
    group_by_ssid: "Group by network name",
    group_by_ssid_tip: "The access points of one network under one row you can expand",
    sec_pins: "Labels and pins",
    clear_labels: "Forget labels and pins…",
    unhide_all: "Show hidden access points again",
    support_menu: "Support AirRing",
    about_menu: "About",

    card_adapter: "Wi-Fi adapter",
    no_adapter_card: "No Wi-Fi adapter found",
    six_possible: "6 GHz: possible",
    six_no: "no 6 GHz",
    card_connected: "Your network",
    not_connected: "Not connected to Wi-Fi",
    conn_unknown: "Unknown without location access",
    card_signal: "Signal",
    card_channel: "Channel",
    card_rate: "Rate",
    card_security: "Security",
    card_standard: "Standard",
    bands: "Bands",
    legend: "Legend",
    legend_hidden: "Hidden network",
    sec_insecure: "Open / WEP",
    sec_weak: "WPA",
    sec_wpa2: "WPA2 / OWE",
    sec_wpa3: "WPA3",
    sec_unknown: "Unknown",
    advice: "Best channels",
    advice_empty: "No advice yet: nothing heard",
    advice_yours: "yours",
    advice_dfs_tip: "DFS: the router may have to move to another channel when it hears a radar",
    advice_dfs_wait: "Before it uses a DFS channel, the router listens for about a minute",
    advice_limited: "not all devices",
    advice_limited_tip: "Not every device sees channels 12–13: those set to US rules will not find the network",
    advice_plan_tip: "The 1/5/9/13 plan only helps if the neighbors use it too",
    advice_fine_sub: "No other channel is clearly quieter",
    advice_better_sub: "Switch it in your router's Wi-Fi settings",
    advice_not_connected: "Not connected to Wi-Fi",
    advice_not_connected_sub: "Below are the quietest channels for a new network",
    advice_unknown: "Your network is not in the list",
    advice_unknown_sub: "The advice shows up once the adapter hears it",
    advice_estimate: "An estimate from what this PC hears; your router may hear other networks",
    advice_show_less: "Show less",
    advice_other_widths: "Other widths",
    advice_score_tip: "Interference estimate next to the other channels of the band: the longer the bar, the more the neighbors get in the way",
    support: "Support",

    st_starting: "Starting…",
    st_waiting: "Waiting for the first scan…",
    st_paused: "Paused",
    st_from_cache: "from the cache",
    st_from_cache_tip: "Windows did not finish the scan in time: this is the list it remembers from the previous one",
    st_consent: "No location access",
    st_no_adapter: "No Wi-Fi adapter",
    st_gone: "Adapter gone",
    notes: "Notes",
    toggle_left_tip: "Left panel",
    toggle_table_tip: "Table",
    toggle_history_tip: "Signal history",
    toggle_advice_tip: "Channel advice",

    ring_empty: "Nothing heard yet",
    ring_not_connected: "Not connected",
    ring_better: "Better",
    ring_ch: "ch",
    ring_fine: "Your channel is fine",

    columns: "Columns",
    column_no_room: "no room",
    col_marker: "Marker",
    col_ssid: "Network",
    col_bssid: "BSSID",
    col_vendor: "Vendor",
    col_band: "Band",
    col_channel: "Channel",
    col_width: "Width",
    col_signal: "Signal",
    col_security: "Security",
    col_generation: "Generation",
    col_load: "Load",
    col_last_seen: "Last seen",
    table_empty: "Nothing heard yet",
    table_no_match: "No access point matches",
    connected_tip: "You are connected to this access point",
    pinned_tip: "Pinned to the history",
    stale_tip: "Not heard by the last scan",

    menu_copy: "Copy",
    menu_copy_ssid: "Network name",
    menu_copy_bssid: "BSSID",
    menu_copy_row: "Row",
    menu_pin: "Pin to history",
    menu_unpin: "Unpin from history",
    menu_label: "Set label…",
    menu_hide: "Hide",

    history: "Signal history",
    history_empty: "Pin access points (right click → Pin to history) to follow their signal",
    history_connected: "yours",
    history_walk: "Walk",
    history_walk_tip: "Walk mode: a large signal readout for walking around with a laptop to find a better spot",
    history_walk_none: "Select or pin an access point",
    history_no_samples: "Nothing heard in this window",
    history_waiting: "Waiting for the first scan…",
    quality_excellent: "excellent",
    quality_good: "good",
    quality_fair: "fair",
    quality_weak: "weak",
    quality_poor: "poor",

    tip_center: "Center",
    tip_quality: "Quality",
    tip_load: "Channel busy",
    tip_stations: "Clients",
    tip_country: "Country",
    tip_streams: "Streams",
    tip_wps: "WPS",
    tip_seen: "Heard",
    tip_pmf_required: "PMF required",
    tip_pmf_capable: "PMF capable",
    tip_transition: "transition mode",
    tip_randomized: "randomized address",
    tip_first_seen: "First heard",
    tip_stale: "Not heard by the last scan",
    tip_ago: "ago",

    consent_title: "Windows does not let AirRing read the Wi-Fi list",
    consent_what: "AirRing shows the networks your Wi-Fi adapter hears. That needs location access.",
    consent_why: "Nearby networks can tell where you are, so since Windows 11 24H2 apps get the Wi-Fi list only with location permission.",
    consent_steps: "In the Location settings, turn on:",
    consent_step1: "Location services",
    consent_step2: "Let desktop apps access your location",
    consent_promise: "AirRing sends nothing anywhere and does not look up your location: it only reads the network list.",
    consent_open: "Open location settings",
    consent_retry: "Try again",
    consent_learn: "Why does Windows ask?",
    no_adapter_title: "No Wi-Fi adapter found",
    no_adapter_text: "Windows reports no Wi-Fi adapter. It may be disabled in Device Manager, or this computer has no Wi-Fi.",
    gone_title: "The Wi-Fi adapter is gone",
    gone_text: "The adapter was turned off, unplugged or put into airplane mode. Turn Wi-Fi on and try again.",
    retry: "Try again",

    cancel: "Cancel",
    close: "Close",
    btn_forget: "Forget",
    btn_save: "Save",
    dlg_clear_labels_title: "Forget labels and pins?",
    dlg_label_title: "Access point label",
    label_hint: "For example \"Kitchen\" or \"Upstairs neighbors\"",
    about_text: "A Wi-Fi analyzer that draws the air as a ring of channels. It only reads what the adapter hears: no network requests, no administrator rights.",
    about_licenses: "MIT license. Uses eframe/egui, wgpu, windows-sys, serde, qrcodegen, png, rfd (MIT / Apache-2.0 licenses).",

    support_title: "Support AirRing",
    support_text: "AirRing is free and has no ads. If it helped you, you can support its development:",
    support_jar: "Monobank jar",
    support_jar_sub: "Card, Apple Pay or Google Pay from any country",
    support_usdt_warn: "TRON network (TRC-20) only",
    support_btc_warn: "Bitcoin network only",
    support_copy: "Copy address",
    support_all: "All options",

    toast_copied: "Copied",
    toast_script_skipped: "Scripts do not open links",
    toast_export_failed: "Could not save the file",
    toast_open_link_failed: "Could not open the link",
    toast_pins_full: "At most 8 access points can be pinned",
    toast_labels_full: "Too many labels: remove some first",
    toast_nothing_to_export: "Nothing to export",
};

/// Handle to the active language: the string table plus number helpers.
/// Seconds until the text of [`Tr::last_scan`] changes, for a scan
/// `age` seconds old: "just now" holds for 5 s, then the seconds count up
/// to a minute, then the minutes and hours (the status bar asks for a frame only
/// then, so a resting window draws nothing in between).
pub fn next_change_of_ago(age: f64) -> f64 {
    let age = age.max(0.0);
    let next = if age < 5.0 {
        5.0 - age
    } else if age < 60.0 {
        1.0 - age.fract()
    } else if age < 3_600.0 {
        60.0 - age % 60.0
    } else {
        3_600.0 - age % 3_600.0
    };
    next.max(0.05)
}

/// How the first channel of a busy band relates to the quietest option
/// ([`Tr::advice_all_busy`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusyPick {
    /// It is the quietest option.
    Quietest,
    /// Quieter options carry caveats (DFS, channels 12–13, the 1/5/9/13
    /// plan); it is the quietest without one.
    QuietestPlain,
    /// Ranked first for another reason.
    Best,
}

#[derive(Clone, Copy)]
pub struct Tr {
    pub lang: Lang,
    pub s: &'static Strings,
}

impl Tr {
    pub fn new(lang: Lang) -> Tr {
        Tr {
            lang,
            s: match lang {
                Lang::Uk => &UK,
                Lang::En => &EN,
            },
        }
    }

    fn uk(&self) -> bool {
        self.lang == Lang::Uk
    }

    /// `1 234` (no-break space) / `1,234`.
    pub fn count(&self, n: u64) -> String {
        format::count(n, self.lang)
    }

    /// The plural form of `n`: Ukrainian one of three, English one of two.
    fn word<'a>(&self, n: u64, uk: [&'a str; 3], en: [&'a str; 2]) -> &'a str {
        match self.lang {
            Lang::Uk => uk[format::uk_plural(n)],
            Lang::En => en[usize::from(n != 1)],
        }
    }

    /// "N noun" with the right plural form.
    fn counted(&self, n: u64, uk: [&str; 3], en: [&str; 2]) -> String {
        format!("{} {}", self.count(n), self.word(n, uk, en))
    }

    pub fn n_networks(&self, n: u64) -> String {
        self.counted(n, ["мережа", "мережі", "мереж"], ["network", "networks"])
    }

    pub fn n_aps(&self, n: u64) -> String {
        self.counted(
            n,
            ["точка доступу", "точки доступу", "точок доступу"],
            ["access point", "access points"],
        )
    }

    pub fn n_notes(&self, n: u64) -> String {
        self.counted(n, ["примітка", "примітки", "приміток"], ["note", "notes"])
    }

    pub fn n_hidden(&self, n: u64) -> String {
        self.counted(n, ["схована", "сховані", "схованих"], ["hidden", "hidden"])
    }

    /// "-67 dBm" / "-67 дБм".
    pub fn dbm(&self, v: i32) -> String {
        format::dbm(v, self.lang)
    }

    /// "80 MHz" / "80 МГц", "?" when unknown.
    pub fn width(&self, w: ChannelWidth, known: bool) -> String {
        format::width(w, known, self.lang)
    }

    /// "5180 MHz" / "5180 МГц".
    pub fn mhz(&self, v: u32) -> String {
        format::mhz(v, self.lang)
    }

    /// "866 Mbit/s" / "866 Мбіт/с" from kbit/s.
    pub fn rate(&self, kbps: u32) -> String {
        let mbps = kbps / 1000;
        if self.uk() {
            format!("{} Мбіт/с", self.count(u64::from(mbps)))
        } else {
            format!("{} Mbit/s", self.count(u64::from(mbps)))
        }
    }

    /// "42%" / "42 %".
    pub fn pct(&self, p: u8) -> String {
        if self.uk() {
            format!("{p} %")
        } else {
            format!("{p}%")
        }
    }

    /// "now", "12 s", "3 min" / "зараз", "12 с", "3 хв".
    pub fn ago_short(&self, seconds: i64) -> String {
        format::ago_short(seconds, self.lang)
    }

    /// "5 s" / "5 с" (the interval segments).
    pub fn secs(&self, s: u32) -> String {
        if self.uk() {
            format!("{s} с")
        } else {
            format!("{s} s")
        }
    }

    /// "5 min" / "5 хв" (the history window).
    pub fn minutes(&self, m: u32) -> String {
        if self.uk() {
            format!("{m} хв")
        } else {
            format!("{m} min")
        }
    }

    /// "2.4 GHz" / "2,4 ГГц".
    pub fn band(&self, b: Band) -> &'static str {
        match (b, self.uk()) {
            (Band::G2_4, false) => "2.4 GHz",
            (Band::G5, false) => "5 GHz",
            (Band::G6, false) => "6 GHz",
            (Band::G2_4, true) => "2,4 ГГц",
            (Band::G5, true) => "5 ГГц",
            (Band::G6, true) => "6 ГГц",
        }
    }

    /// The band chip label without the unit: "2.4" / "2,4".
    pub fn band_short(&self, b: Band) -> &'static str {
        match (b, self.uk()) {
            (Band::G2_4, false) => "2.4",
            (Band::G2_4, true) => "2,4",
            (Band::G5, _) => "5",
            (Band::G6, _) => "6",
        }
    }

    /// The security family: "WPA2-Personal", "Open" / "Відкрита".
    pub fn auth(&self, a: Auth) -> &'static str {
        match (a, self.uk()) {
            (Auth::Open, false) => "Open",
            (Auth::Open, true) => "Відкрита",
            (Auth::Owe, false) => "Enhanced Open",
            (Auth::Owe, true) => "Enhanced Open (OWE)",
            (Auth::Wep, _) => "WEP",
            (Auth::Wpa, _) => "WPA",
            (Auth::Wpa2Personal, _) => "WPA2-Personal",
            (Auth::Wpa2Enterprise, _) => "WPA2-Enterprise",
            (Auth::Wpa3Personal, _) => "WPA3-Personal",
            (Auth::Wpa3Enterprise, _) => "WPA3-Enterprise",
            (Auth::Unknown, false) => "Unknown",
            (Auth::Unknown, true) => "Невідомо",
        }
    }

    /// A compact security cell: "WPA2", "WPA3", "WPA2/3", "Open".
    pub fn security_short(&self, sec: Security) -> String {
        let base = match sec.auth {
            Auth::Wpa2Personal | Auth::Wpa2Enterprise if sec.transition => "WPA/WPA2",
            Auth::Wpa3Personal | Auth::Wpa3Enterprise if sec.transition => "WPA2/WPA3",
            Auth::Wpa2Personal => "WPA2",
            Auth::Wpa2Enterprise => "WPA2-E",
            Auth::Wpa3Personal => "WPA3",
            Auth::Wpa3Enterprise => "WPA3-E",
            Auth::Owe => "OWE",
            other => self.auth(other),
        };
        base.to_string()
    }

    /// The security with its details for the tooltip and the card:
    /// "WPA3-Personal · transition mode · PMF required".
    pub fn security_long(&self, sec: Security) -> String {
        let mut parts = vec![self.auth(sec.auth).to_string()];
        if sec.transition {
            parts.push(self.s.tip_transition.to_string());
        }
        match sec.pmf {
            airring_core::types::Pmf::Required => parts.push(self.s.tip_pmf_required.into()),
            airring_core::types::Pmf::Capable => parts.push(self.s.tip_pmf_capable.into()),
            airring_core::types::Pmf::None => {}
        }
        parts.join(" · ")
    }

    /// "Wi-Fi 6", "Legacy" / "Застаріле".
    pub fn generation(&self, g: WifiGen) -> &'static str {
        match (g, self.uk()) {
            (WifiGen::Legacy, false) => "Legacy (a/b/g)",
            (WifiGen::Legacy, true) => "Застаріле (a/b/g)",
            (other, _) => other.label(),
        }
    }

    /// The Security legend's group names.
    pub fn sec_class(&self, c: SecClass) -> &'static str {
        let s = self.s;
        match c {
            SecClass::Insecure => s.sec_insecure,
            SecClass::Weak => s.sec_weak,
            SecClass::Wpa2 => s.sec_wpa2,
            SecClass::Wpa3 => s.sec_wpa3,
            SecClass::Unknown => s.sec_unknown,
        }
    }

    /// "Channel 44" / "Канал 44" (a line of the advice card).
    pub fn channel_title(&self, ch: u16) -> String {
        if self.uk() {
            format!("Канал {ch}")
        } else {
            format!("Channel {ch}")
        }
    }

    /// "channel 44" / "канал 44" (inside a sentence: "Better: channel 44").
    pub fn channel(&self, ch: u16) -> String {
        if self.uk() {
            format!("канал {ch}")
        } else {
            format!("channel {ch}")
        }
    }

    /// "Better: channel 44" / "Краще: канал 44".
    pub fn better(&self, ch: u16) -> String {
        format!("{}: {}", self.s.ring_better, self.channel(ch))
    }

    /// The advice verdict when the own channel is fine: "Your channel 44
    /// is fine" / "Ваш канал 44 підходить" (without the number when it
    /// is unknown).
    pub fn advice_fine(&self, ch: Option<u16>) -> String {
        match (ch, self.uk()) {
            (Some(c), true) => format!("Ваш канал {c} підходить"),
            (Some(c), false) => format!("Your channel {c} is fine"),
            (None, true) => "Ваш канал підходить".into(),
            (None, false) => "Your channel is fine".into(),
        }
    }

    /// The advice verdict for a quieter channel: "Channel 36 (80 MHz)
    /// would be quieter" / "Канал 36 (80 МГц) був би тихішим".
    pub fn advice_better(&self, ch: u16, width: ChannelWidth) -> String {
        let w = self.width(width, true);
        if self.uk() {
            format!("Канал {ch} ({w}) був би тихішим")
        } else {
            format!("Channel {ch} ({w}) would be quieter")
        }
    }

    /// The estimated gain of a move: "About 62% less interference" /
    /// "Завад приблизно на 62 % менше".
    pub fn advice_gain(&self, pct: u8) -> String {
        if self.uk() {
            format!("Завад приблизно на {} менше", self.pct(pct))
        } else {
            format!("About {} less interference", self.pct(pct))
        }
    }

    /// The note of a band where every option is busy: "Every channel in
    /// this band is busy. Channel 11 is the least crowded." `which` says how the
    /// first option relates to the quietest one.
    pub fn advice_all_busy(&self, ch: u16, which: BusyPick) -> String {
        match (which, self.uk()) {
            (BusyPick::Quietest, false) => {
                format!("Every channel in this band is busy. Channel {ch} is the least crowded.")
            }
            (BusyPick::Quietest, true) => {
                format!("У цьому діапазоні всі канали зайняті. Найменше завантажений — канал {ch}.")
            }
            (BusyPick::QuietestPlain, false) => format!(
                "Every channel in this band is busy. Channel {ch} is the least crowded of those without caveats."
            ),
            (BusyPick::QuietestPlain, true) => format!(
                "У цьому діапазоні всі канали зайняті. Серед каналів без застережень найменше завантажений — канал {ch}."
            ),
            (BusyPick::Best, false) => {
                format!("Every channel in this band is busy. Channel {ch} is the best choice.")
            }
            (BusyPick::Best, true) => {
                format!("У цьому діапазоні всі канали зайняті. Найкращий вибір — канал {ch}.")
            }
        }
    }

    /// "Show all (42)" / "Показати всі (42)".
    pub fn show_all(&self, n: usize) -> String {
        let n = self.count(n as u64);
        if self.uk() {
            format!("Показати всі ({n})")
        } else {
            format!("Show all ({n})")
        }
    }

    /// A score with two decimals: "0.72" / "0,72".
    pub fn score(&self, v: f32) -> String {
        let t = format!("{v:.2}");
        if self.uk() { t.replace('.', ",") } else { t }
    }

    /// How long an access point has not been heard: "not heard for 12 s" /
    /// "не чути вже 12 с".
    pub fn not_heard_for(&self, seconds: i64) -> String {
        let t = self.ago_short(seconds);
        if self.uk() {
            format!("не чути вже {t}")
        } else {
            format!("not heard for {t}")
        }
    }

    /// The walk readout's spread: "min −72 · avg −66 · max −61" / "мін …
    /// · сер … · макс …" (the values already formatted).
    pub fn spread(&self, min: &str, avg: &str, max: &str) -> String {
        if self.uk() {
            format!("мін {min} · сер {avg} · макс {max}")
        } else {
            format!("min {min} · avg {avg} · max {max}")
        }
    }

    /// The status bar's scan time: "Scanned 5 s ago" / "Скановано 5 с тому".
    pub fn last_scan(&self, seconds: i64) -> String {
        // `ago_short` says "now" below 5 s.
        if seconds < 5 {
            return if self.uk() {
                "Скановано щойно".into()
            } else {
                "Scanned just now".into()
            };
        }
        let short = self.ago_short(seconds);
        if self.uk() {
            format!("Скановано {short} тому")
        } else {
            format!("Scanned {short} ago")
        }
    }

    /// "23 networks · 41 access points" (+ " · 3 hidden").
    pub fn counts_line(&self, networks: usize, aps: usize, hidden: usize) -> String {
        let mut s = format!(
            "{} · {}",
            self.n_networks(networks as u64),
            self.n_aps(aps as u64)
        );
        if hidden > 0 {
            s.push_str(" · ");
            s.push_str(&self.n_hidden(hidden as u64));
        }
        s
    }

    /// "Showing 3 of 39" / "Показано 3 з 39" (while a filter is active).
    pub fn shown_of(&self, n: u64, total: u64) -> String {
        if self.uk() {
            format!("Показано {} з {}", self.count(n), self.count(total))
        } else {
            format!("Showing {} of {}", self.count(n), self.count(total))
        }
    }

    /// The reason of a channel advice, in words that never claim more than
    /// the counts say.
    pub fn reason(&self, r: Reason) -> String {
        match r {
            Reason::Free => if self.uk() {
                "тут нікого не чути"
            } else {
                "nothing heard here"
            }
            .to_string(),
            Reason::OnlyWeak { count } => {
                let n = u64::from(count);
                if self.uk() {
                    format!(
                        "лише {}",
                        self.counted(
                            n,
                            ["слабка точка", "слабкі точки", "слабких точок"],
                            ["", ""]
                        )
                    )
                } else {
                    format!(
                        "only {}",
                        self.counted(n, ["", "", ""], ["weak AP", "weak APs"])
                    )
                }
            }
            Reason::Strong { strong, total } => {
                let (s, t) = (u64::from(strong), u64::from(total));
                if self.uk() {
                    // "перекриваються 6 точок, 1 сильна / 2 сильні / 5 сильних".
                    format!(
                        "{}, {}",
                        self.overlap_uk(t),
                        self.counted(s, ["сильна", "сильні", "сильних"], ["", ""])
                    )
                } else {
                    format!(
                        "{} overlapping, {} strong",
                        self.counted(t, ["", "", ""], ["AP", "APs"]),
                        self.count(s)
                    )
                }
            }
            Reason::Busy { utilization_pct } => {
                if self.uk() {
                    format!("канал зайнятий на {}", self.pct(utilization_pct))
                } else {
                    format!("channel {} busy", self.pct(utilization_pct))
                }
            }
            Reason::Overlap { total } => {
                let t = u64::from(total);
                if self.uk() {
                    self.overlap_uk(t)
                } else {
                    format!(
                        "{} overlapping",
                        self.counted(t, ["", "", ""], ["AP", "APs"])
                    )
                }
            }
        }
    }

    /// "перекривається 1 точка" / "перекриваються 3 точки" / "… 5 точок".
    fn overlap_uk(&self, n: u64) -> String {
        let verb = if format::uk_plural(n) == 0 {
            "перекривається"
        } else {
            "перекриваються"
        };
        format!(
            "{verb} {}",
            self.counted(n, ["точка", "точки", "точок"], ["", ""])
        )
    }

    /// An engine note for the status bar's notes list.
    pub fn note(&self, n: &Note) -> String {
        match (n, self.uk()) {
            (Note::ScanFailed(code), false) => {
                format!(
                    "Windows could not finish a scan (reason {code}); the list is from the cache"
                )
            }
            (Note::ScanFailed(code), true) => {
                format!("Windows не змогла завершити сканування (причина {code}); список із кешу")
            }
            (Note::ScanTimedOut, false) => {
                "A scan did not finish in time; the list is from the cache".into()
            }
            (Note::ScanTimedOut, true) => "Сканування не завершилося вчасно; список із кешу".into(),
            (Note::ListReadFailed(e), false) => format!("Could not read the network list: {e}"),
            (Note::ListReadFailed(e), true) => {
                format!("Не вдалося прочитати список мереж: {e}")
            }
            (Note::InterfaceChanged, false) => "The Wi-Fi adapter changed".into(),
            (Note::InterfaceChanged, true) => "Wi-Fi-адаптер змінився".into(),
        }
    }

    /// The interface state label the engine gives (English, from
    /// `airring-win`), translated.
    pub fn iface_state(&self, state: &str) -> String {
        if !self.uk() {
            return state.to_string();
        }
        match state {
            "connected" => "підключено",
            "disconnected" => "не підключено",
            "not ready" => "не готовий",
            "disconnecting" => "відключається",
            "associating" | "authenticating" => "підключається",
            "discovering" => "шукає мережі",
            "ad hoc network formed" => "мережа ad hoc",
            _ => "інший стан",
        }
        .to_string()
    }

    /// "Forget 3 labels and pins? …" (the confirmation's text).
    pub fn clear_labels_text(&self, n: usize) -> String {
        let n = n as u64;
        if self.uk() {
            format!(
                "Буде забуто {} (мітки й закріплення). Сховані точки доступу лишаться схованими.",
                self.counted(n, ["запис", "записи", "записів"], ["", ""])
            )
        } else {
            format!(
                "{} (labels and pins) will be forgotten. Hidden access points stay hidden.",
                self.counted(n, ["", "", ""], ["entry", "entries"])
            )
        }
    }

    /// "Show hidden access points again (3)".
    pub fn unhide_all(&self, n: usize) -> String {
        format!("{} ({})", self.s.unhide_all, self.count(n as u64))
    }

    /// "+3 more" in a legend.
    pub fn more(&self, n: usize) -> String {
        if self.uk() {
            format!("ще {}", self.count(n as u64))
        } else {
            format!("+{} more", self.count(n as u64))
        }
    }

    /// "Saved airring-2026-12-04.csv" (export toast).
    pub fn exported(&self, file: &str) -> String {
        if self.uk() {
            format!("Збережено {file}")
        } else {
            format!("Saved {file}")
        }
    }

    /// The About dialog's line about the vendor table.
    pub fn oui_data(&self, date: &str) -> String {
        if self.uk() {
            format!("Дані про виробників: IEEE, {date}")
        } else {
            format!("Vendor data: IEEE, {date}")
        }
    }

    /// "Could not open the link (code 2)".
    pub fn open_link_failed(&self, code: Option<i32>) -> String {
        match code {
            Some(c) if self.uk() => format!("{} (код {c})", self.s.toast_open_link_failed),
            Some(c) => format!("{} (code {c})", self.s.toast_open_link_failed),
            None => self.s.toast_open_link_failed.to_string(),
        }
    }

    /// The table's group row: "HomeNet · 3 access points".
    pub fn group_row(&self, name: &str, n: usize) -> String {
        format!("{name} · {}", self.n_aps(n as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cyrillic(s: &str) -> bool {
        s.chars()
            .any(|c| ('а'..='я').contains(&c) || matches!(c, 'і' | 'ї' | 'є' | 'ґ'))
    }

    #[test]
    fn the_scan_age_changes_when_its_text_does() {
        let tr = Tr::new(Lang::En);
        for age in [0.0, 1.3, 4.99, 5.0, 7.4, 59.9, 60.0, 61.5, 3_599.0, 4_000.0] {
            let next = next_change_of_ago(age);
            assert!(next > 0.0 && next <= 3_600.0, "{age}: {next}");
            let now = tr.last_scan(age as i64);
            // No change before the moment given, a change right after it.
            let before = tr.last_scan((age + next - 0.06).max(age) as i64);
            let after = tr.last_scan((age + next + 0.001) as i64);
            assert_eq!(now, before, "{age}");
            assert_ne!(now, after, "{age}: {next}");
        }
        assert_eq!(next_change_of_ago(-3.0), 5.0);
    }

    #[test]
    fn plurals() {
        let (uk, en) = (Tr::new(Lang::Uk), Tr::new(Lang::En));
        let cases: [(u64, &str, &str); 10] = [
            (0, "мереж", "networks"),
            (1, "мережа", "network"),
            (2, "мережі", "networks"),
            (4, "мережі", "networks"),
            (5, "мереж", "networks"),
            (11, "мереж", "networks"),
            (14, "мереж", "networks"),
            (21, "мережа", "networks"),
            (22, "мережі", "networks"),
            (111, "мереж", "networks"),
        ];
        for (n, u, e) in cases {
            assert_eq!(uk.n_networks(n), format!("{n} {u}"));
            assert_eq!(en.n_networks(n), format!("{n} {e}"));
        }
        assert_eq!(uk.n_aps(1), "1 точка доступу");
        assert_eq!(uk.n_aps(3), "3 точки доступу");
        assert_eq!(uk.n_aps(41), "41 точка доступу");
        assert_eq!(uk.n_aps(12), "12 точок доступу");
        assert_eq!(en.n_aps(1), "1 access point");
        assert_eq!(uk.n_notes(2), "2 примітки");
        assert_eq!(uk.n_hidden(5), "5 схованих");
        assert_eq!(en.counts_line(23, 41, 0), "23 networks · 41 access points");
        assert_eq!(
            uk.counts_line(23, 41, 2),
            "23 мережі · 41 точка доступу · 2 сховані"
        );
        assert_eq!(uk.shown_of(3, 1_250), "Показано 3 з 1\u{a0}250");
        assert_eq!(en.shown_of(3, 1_250), "Showing 3 of 1,250");
    }

    #[test]
    fn reasons_read_naturally() {
        let (uk, en) = (Tr::new(Lang::Uk), Tr::new(Lang::En));
        assert_eq!(en.reason(Reason::Free), "nothing heard here");
        assert_eq!(
            uk.reason(Reason::OnlyWeak { count: 1 }),
            "лише 1 слабка точка"
        );
        assert_eq!(
            uk.reason(Reason::OnlyWeak { count: 3 }),
            "лише 3 слабкі точки"
        );
        assert_eq!(
            uk.reason(Reason::OnlyWeak { count: 7 }),
            "лише 7 слабких точок"
        );
        assert_eq!(en.reason(Reason::OnlyWeak { count: 1 }), "only 1 weak AP");
        assert_eq!(
            uk.reason(Reason::Strong {
                strong: 2,
                total: 5
            }),
            "перекриваються 5 точок, 2 сильні"
        );
        assert_eq!(
            uk.reason(Reason::Strong {
                strong: 1,
                total: 1
            }),
            "перекривається 1 точка, 1 сильна"
        );
        assert_eq!(
            en.reason(Reason::Strong {
                strong: 2,
                total: 5
            }),
            "5 APs overlapping, 2 strong"
        );
        assert_eq!(
            uk.reason(Reason::Busy {
                utilization_pct: 62
            }),
            "канал зайнятий на 62 %"
        );
        assert_eq!(
            en.reason(Reason::Busy {
                utilization_pct: 62
            }),
            "channel 62% busy"
        );
        assert_eq!(
            uk.reason(Reason::Overlap { total: 2 }),
            "перекриваються 2 точки"
        );
        assert_eq!(en.reason(Reason::Overlap { total: 1 }), "1 AP overlapping");
    }

    /// Every note, reason, state and label reads in Ukrainian (no English
    /// leaks through a fallback).
    #[test]
    fn everything_is_translated() {
        let (uk, en) = (Tr::new(Lang::Uk), Tr::new(Lang::En));
        for n in [
            Note::ScanFailed(2),
            Note::ScanTimedOut,
            Note::ListReadFailed("x".into()),
            Note::InterfaceChanged,
        ] {
            assert!(cyrillic(&uk.note(&n)), "{n:?}");
            assert_ne!(uk.note(&n), en.note(&n));
            assert!(!cyrillic(&en.note(&n)));
        }
        for r in [
            Reason::Free,
            Reason::OnlyWeak { count: 2 },
            Reason::Strong {
                strong: 1,
                total: 2,
            },
            Reason::Busy {
                utilization_pct: 50,
            },
            Reason::Overlap { total: 3 },
        ] {
            assert!(cyrillic(&uk.reason(r)), "{r:?}");
            assert!(!cyrillic(&en.reason(r)), "{r:?}");
        }
        for st in [
            "connected",
            "disconnected",
            "not ready",
            "disconnecting",
            "associating",
            "authenticating",
            "discovering",
            "ad hoc network formed",
            "other",
        ] {
            assert!(cyrillic(&uk.iface_state(st)), "{st}");
            assert_eq!(en.iface_state(st), st);
        }
        for c in SecClass::ALL {
            assert!(!uk.sec_class(c).is_empty());
        }
        assert!(cyrillic(uk.sec_class(SecClass::Insecure)));
        assert!(cyrillic(uk.auth(Auth::Open)) && cyrillic(uk.auth(Auth::Unknown)));
        assert!(cyrillic(uk.generation(WifiGen::Legacy)));
        assert_eq!(uk.generation(WifiGen::Wifi6E), "Wi-Fi 6E");
        assert!(cyrillic(&uk.clear_labels_text(3)));
        assert!(cyrillic(&uk.last_scan(12)) && cyrillic(&uk.last_scan(0)));
        assert_eq!(en.last_scan(12), "Scanned 12 s ago");
        assert_eq!(uk.last_scan(125), "Скановано 2 хв тому");
        assert_eq!(uk.band(Band::G2_4), "2,4 ГГц");
        assert_eq!(en.band(Band::G2_4), "2.4 GHz");
        assert_eq!(en.better(44), "Better: channel 44");
        assert_eq!(uk.better(44), "Краще: канал 44");
        assert_eq!(en.rate(866_700), "866 Mbit/s");
        assert_eq!(uk.rate(1_201_000), "1\u{a0}201 Мбіт/с");
        assert_eq!(uk.dbm(-67), "-67 дБм");
        assert_eq!(en.width(ChannelWidth::W80, false), "?");
    }

    #[test]
    fn security_cells() {
        use airring_core::types::Pmf;
        let en = Tr::new(Lang::En);
        let sec = |auth, transition, pmf| Security {
            auth,
            transition,
            pmf,
        };
        assert_eq!(
            en.security_short(sec(Auth::Wpa2Personal, false, Pmf::None)),
            "WPA2"
        );
        assert_eq!(
            en.security_short(sec(Auth::Wpa3Personal, true, Pmf::Capable)),
            "WPA2/WPA3"
        );
        assert_eq!(en.security_short(sec(Auth::Open, false, Pmf::None)), "Open");
        assert_eq!(
            en.security_long(sec(Auth::Wpa3Personal, true, Pmf::Required)),
            "WPA3-Personal · transition mode · PMF required"
        );
        let uk = Tr::new(Lang::Uk);
        assert_eq!(
            uk.security_short(sec(Auth::Open, false, Pmf::None)),
            "Відкрита"
        );
    }
}
