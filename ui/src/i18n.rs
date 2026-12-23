use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    English,
    Russian,
}
impl Language {
    pub const ALL: [Self; 2] = [Self::English, Self::Russian];
    pub fn label(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Russian => "Русский",
        }
    }
    pub fn text(self, english: &str) -> &str {
        if self == Self::English {
            return english;
        }
        match english {
            "System" => "Система",
            "Light" => "Светлая",
            "Dark" => "Тёмная",
            "Language" => "Язык",
            "Language saved." => "Язык сохранён.",
            "Settings" => "Настройки",
            "Home" => "Главная",
            "Appearance" => "Оформление",
            "Agent desktops" => "Рабочие столы агента",
            "Refresh" => "Обновить",
            "Refreshing…" => "Обновление…",
            "Interface refreshed." => "Интерфейс обновлён.",
            "No bound desktops." => "Нет привязанных столов.",
            "Bound desktops" => "Привязанные столы",
            "Desktop" => "Стол",
            "Bound" => "Привязан",
            "Reserved" => "Зарезервирован",
            "Bind" => "Привязать",
            "Unbind" => "Отвязать",
            "Desktop 1 is reserved for the user." => {
                "Стол 1 зарезервирован. Переключитесь на другой стол."
            }
            "This desktop is already bound." => "Этот стол уже привязан.",
            "The active desktop changed. Try again." => {
                "Активный стол изменился. Нажмите «Привязать» ещё раз."
            }
            "Could not identify the active desktop. Try again." => {
                "Не удалось определить активный стол. Попробуйте снова."
            }
            "Desktop is no longer available for binding." => "Стол больше недоступен для привязки.",
            "On" => "Вкл.",
            "Off" => "Выкл.",
            "Browser" => "Браузер",
            "Activity HUD" => "Панель активности",
            "HUD preference saved." => "Настройка панели сохранена.",
            "Browser access" => "Доступ к браузеру",
            "Choose browser" => "Выбрать браузер",
            "Browser executable" => "Исполняемый файл браузера",
            "Connection" => "Подключение",
            "Gateway" => "Шлюз",
            "Tunnel" => "Туннель",
            "Running" => "Работает",
            "Ready" => "Готов",
            "Tunnel authentication failed (401). Check the API key." => {
                "Ошибка авторизации туннеля (401). Проверьте API-ключ."
            }
            "Tunnel access denied (403). Check permissions." => {
                "Доступ к туннелю запрещён (403). Проверьте права."
            }
            "Tunnel rate limit reached (429). Try again later." => {
                "Превышен лимит запросов туннеля (429). Повторите позже."
            }
            "Tunnel connection lost." => "Соединение с туннелем потеряно.",
            "Gateway connection lost." => "Соединение со шлюзом потеряно.",
            "Stopped" => "Остановлен",
            "Error" => "Ошибка",
            "Connect" => "Подключиться",
            "Bundled tunnel client integrity check failed. Reinstall locMCP." => {
                "Проверка целостности клиента туннеля не пройдена. Переустановите locMCP."
            }
            "Open" => "Открыть",
            "Open Tunnel UI" => "Открыть панель туннеля",
            "Open logs" => "Открыть логи",
            "Could not open the workspace folder." => "Не удалось открыть рабочую папку.",
            "Could not open the Logs folder." => "Не удалось открыть папку с логами.",
            "Tunnel UI is starting. Try again shortly." => {
                "Панель туннеля запускается. Повторите попытку чуть позже."
            }
            "Tunnel is stopping." => "Туннель останавливается.",
            "Connect the tunnel first." => "Сначала подключите туннель.",
            "Close app" => "Закрыть приложение",
            "Windows notification area unavailable; X will close safely instead" => {
                "Область уведомлений недоступна; крестик безопасно завершит приложение."
            }
            "Disconnect" => "Отключиться",
            "Disconnected." => "Отключено.",
            "Connecting…" => "Подключение…",
            "Tunnel ready" => "Туннель готов",
            "Ready to connect" => "Готово к подключению",
            "Use your configured connector." => "Используйте настроенный коннектор.",
            "Waiting for tunnel readiness." => "Ожидание готовности туннеля.",
            "Connection stopped. Access reset to Read." => {
                "Подключение завершено. Доступ сброшен до чтения."
            }
            "Bundled tunnel client is missing. Reinstall locMCP." => {
                "Компонент туннеля отсутствует. Переустановите locMCP."
            }
            "Save, then connect from Home. The local server and tunnel start together in Read mode." => {
                "Сохраните данные и подключитесь на главной странице. Локальный сервер и туннель запустятся вместе в режиме чтения."
            }
            "MCP tunnel" => "MCP-туннель",
            "Add" => "Добавить",
            "Edit" => "Изменить",
            "Updates" => "Обновления",
            "Version" => "Версия",
            "Check" => "Проверить",
            "Back" => "Назад",
            "Save" => "Сохранить",
            "Choose" => "Выбрать",
            "Start" => "Запустить",
            "Stop" => "Остановить",
            "Check status" => "Проверить статус",
            "Tunnel executable" => "Файл туннеля",
            "Not selected" => "Не выбран",
            "Not detected" => "Не найден",
            "Tunnel ID" => "ID туннеля",
            "API key" => "Ключ API",
            "Saved key · type to replace" => "Ключ сохранён · введите новый",
            "Enter or paste API key" => "Введите или вставьте ключ API",
            "Enter tunnel ID" => "Введите ID туннеля",
            "Configure the Secure MCP Tunnel. Credentials stay on this device." => {
                "Настройте Secure MCP Tunnel. Учётные данные остаются на этом устройстве."
            }
            "API key is masked and protected by Windows DPAPI." => {
                "Ключ API скрыт и защищён средствами Windows DPAPI."
            }
            "The tunnel starts in Read. Home access modes apply to the active connection. All callers share its permissions. Stop to revoke." => {
                "Туннель запускается в режиме чтения. Режим на главной странице действует для активного подключения и всех его клиентов. Остановите туннель, чтобы отозвать доступ."
            }
            "Local server active" => "Локальный сервер запущен",
            "Disconnected" => "Не подключено",
            "Connected" => "Подключено",
            "Connection error" => "Ошибка подключения",
            "Stopping…" => "Остановка…",
            "Retry stop" => "Повторить остановку",
            "No remote connection" => "Нет удалённого подключения",
            "Stop local server" => "Остановить сервер",
            "Start local server" => "Запустить сервер",
            "Remote access mode · tunnel" => "Удалённый доступ · туннель",
            "Local access mode" => "Режим локального доступа",
            "Workspace" => "Рабочая папка",
            "Read" => "Чтение",
            "Write" => "Запись",
            "Full" => "Полный",
            "Unlock" => "Без огранич.",
            "Read-only access to workspace files" => "Только чтение файлов рабочей папки",
            "Read, create and edit workspace files" => {
                "Чтение, создание и изменение файлов рабочей папки"
            }
            "Workspace files + shell + Agent Desktop + enabled browser" => {
                "Файлы рабочей папки, терминал, рабочий стол агента и браузер"
            }
            "Local files + unrestricted shell + Agent Desktop" => {
                "Локальные файлы, команды без ограничений и рабочий стол агента"
            }
            "Client running · readiness not verified" => {
                "Клиент запущен · готовность не проверена"
            }
            "Client exited · stop to reset" => "Клиент завершён · остановите туннель",
            "Not configured" => "Не настроен",
            "Offline" => "Не подключён",
            "Files" => "Файлы",
            "Terminal" => "Терминал",
            "Agent Desktop" => "Рабочий стол агента",
            "Unavailable" => "Недоступно",
            "Read and edit files outside the selected workspace." => {
                "Чтение и изменение файлов за пределами рабочей папки."
            }
            "Read and edit files within the selected workspace." => {
                "Чтение и изменение файлов в выбранной рабочей папке."
            }
            "Run arbitrary PowerShell or CMD commands; elevated PowerShell via Windows UAC." => {
                "Любые команды PowerShell и CMD; повышение прав PowerShell через Windows UAC."
            }
            "Run arbitrary PowerShell or CMD as your Windows user, including outside the workspace." => {
                "Любые команды PowerShell и CMD с правами пользователя Windows, в том числе вне рабочей папки."
            }
            "Use the selected browser if enabled; dedicated profiles." => {
                "Выбранный браузер, если включён; отдельные профили."
            }
            "Control visible windows and the desktop mouse, capture entire monitors, and launch apps." => {
                "Управление окнами и мышью на рабочем столе, снимки мониторов и запуск приложений."
            }
            "Full desktop control plus clipboard, Windows panels, window shortcuts, drag between windows, and closing other apps." => {
                "Всё из Full, а также буфер обмена, панели Windows, сочетания клавиш в окне, перенос между окнами и закрытие сторонних приложений."
            }
            "All callers of this tunnel receive the selected access. Only enable for a trusted private connector." => {
                "Все клиенты туннеля получают выбранные права. Разрешайте доступ только доверенному приватному подключению."
            }
            "Extended access beyond the workspace." => {
                "Расширенный доступ за пределами рабочей папки."
            }
            "Extended control with workspace-scoped file tools." => {
                "Расширенное управление с доступом к файлам рабочей папки."
            }
            "Broad system access" => "Широкий доступ к системе",
            "Current build" => "Текущая версия",
            "Broad file and command access. Elevated launch uses Windows UAC; elevated processes may outlive Stop. All visible window actions are authorized. Not a sandbox." => {
                "Широкий доступ к файлам и командам. Повышение прав через Windows UAC; такие процессы могут продолжать работу после остановки. Разрешены действия с видимыми окнами. Не песочница."
            }
            "The remote connector can create and modify files in this workspace. No terminal, browser or desktop access." => {
                "Удалённый клиент может создавать и изменять файлы рабочей папки. Без доступа к терминалу, браузеру и рабочему столу."
            }
            "File tools stay inside the workspace. Shell commands have your Windows user rights, including outside it. Full is not a sandbox. Trust the agent." => {
                "Файловые инструменты ограничены рабочей папкой. Терминал имеет права пользователя Windows и вне неё. Full — не песочница. Доверяйте агенту."
            }
            "Cancel" => "Отмена",
            "Enable" => "Разрешить",
            "Tunnel stopped or local server unavailable. Access reset to Read." => {
                "Туннель остановлен или сервер недоступен. Доступ сброшен до чтения."
            }
            "Local server stopped." => "Локальный сервер остановлен.",
            "Local server active." => "Локальный сервер запущен.",
            "Choose a browser in Settings" => "Выберите браузер в настройках.",
            "Stop tunnel first." => "Сначала остановите туннель.",
            "Choose the official tunnel-client.exe" => "Выберите официальный tunnel-client.exe",
            "Windows executable" => "Исполняемый файл Windows",
            "Select tunnel-client.exe from the trusted official release." => {
                "Выберите tunnel-client.exe из доверенного официального выпуска."
            }
            "Tunnel executable selected. Verify its official source." => {
                "Файл туннеля выбран. Убедитесь в его официальном происхождении."
            }
            "Tunnel stopped. Access reset to Read." => {
                "Туннель остановлен. Доступ сброшен до чтения."
            }
            "Start local server in Read mode first." => {
                "Сначала запустите локальный сервер в режиме чтения."
            }
            "Switch to Read before starting tunnel." => {
                "Перед запуском туннеля включите режим чтения."
            }
            "Choose the official tunnel client first." => {
                "Сначала выберите официальный клиент туннеля."
            }
            "Client launched. Check readiness before connecting your MCP client." => {
                "Клиент запущен. Проверьте готовность перед подключением MCP-клиента."
            }
            "Client reports ready. MCP tool call not yet verified." => {
                "Клиент готов. Вызов инструмента MCP ещё не проверен."
            }
            "Client not ready." => "Клиент не готов.",
            "Start tunnel first." => "Сначала запустите туннель.",
            "Stop local server before changing tunnel settings." => {
                "Остановите локальный сервер перед изменением настроек туннеля."
            }
            "Enter a valid tunnel ID from OpenAI." => "Введите действительный ID туннеля OpenAI.",
            "Enter an API key." => "Введите ключ API.",
            "Tunnel settings saved securely." => "Настройки туннеля безопасно сохранены.",
            "Stop local server before changing workspace." => {
                "Остановите сервер перед сменой рабочей папки."
            }
            "Choose a path in the open dialog." => "Выберите путь в открытом диалоге.",
            "Close the file dialog before connecting." => {
                "Закройте диалог выбора перед подключением."
            }
            "File dialog unavailable." => "Не удалось открыть диалог выбора.",
            "Workspace saved." => "Рабочая папка сохранена.",
            "Theme saved." => "Тема сохранена.",
            "Browser preference saved." => "Настройка браузера сохранена.",
            "Browser saved." => "Браузер сохранён.",
            "Choose Edge, Chrome, Chromium or Brave." => {
                "Выберите Edge, Chrome, Chromium или Brave."
            }
            "Update" => "Обновить",
            "Available:" => "Доступна версия",
            "Update available:" => "Доступно обновление",
            "Release notes" => "Что нового",
            "Install and restart" => "Установить и перезапустить",
            "Check on startup" => "Проверять при запуске",
            "Checking…" => "Проверка…",
            "Downloading…" => "Загрузка…",
            "Restarting…" => "Перезапуск…",
            "After verification, locMCP will disconnect and restart. Install the update?" => {
                "После проверки locMCP отключится и перезапустится. Установить обновление?"
            }
            "You are up to date." => "Установлена последняя версия.",
            "No public stable release found." => "Релизов пока нет.",
            "Cannot reach GitHub. Try again." => {
                "Не удалось связаться с GitHub. Повторите попытку."
            }
            "Release files could not be verified." => "Не удалось проверить файлы релиза.",
            "Cannot prepare the update. Check folder permissions and disk space." => {
                "Не удалось подготовить обновление. Проверьте права на папку и место на диске."
            }
            "Install updates from an extracted portable release." => {
                "Для обновления запустите locMCP из распакованной папки релиза."
            }
            "GitHub request limit reached. Try later." => {
                "Лимит запросов GitHub исчерпан. Попробуйте позже."
            }
            "The release changed. Check again." => "Релиз изменился. Повторите проверку.",
            "Update canceled. Check again." => "Обновление отменено. Повторите проверку.",
            "Update installed." => "Обновление установлено.",
            "Update failed. Previous version restored." => {
                "Обновление не удалось. Восстановлена предыдущая версия."
            }
            "Could not save settings." => "Не удалось сохранить настройки.",
            "Settings file is invalid" => "Файл настроек повреждён",
            "Windows could not protect the API key" => "Windows не удалось защитить ключ API",
            "No valid protected runtime key" => "Нет действительного защищённого ключа",
            "Windows could not unlock the runtime API key" => {
                "Windows не удалось расшифровать ключ API"
            }
            "Invalid tunnel ID or local endpoint" => {
                "Недействительный ID туннеля или локальный адрес"
            }
            "Tunnel client is missing" => "Клиент туннеля отсутствует",
            "Choose the official tunnel-client.exe release binary" => {
                "Выберите официальный файл tunnel-client.exe"
            }
            "Tunnel client exited" => "Клиент туннеля завершился",
            "Invalid tunnel health file" => "Недействительный файл состояния туннеля",
            "Invalid loopback health address" => "Недействительный локальный адрес проверки",
            "Tunnel health endpoint unavailable" => "Адрес проверки туннеля недоступен",
            "Health request failed" => "Не удалось отправить запрос проверки",
            "Health response unavailable" => "Ответ проверки недоступен",
            "Invalid runtime credentials" => "Недействительные учётные данные",
            "Invalid runtime key encoding" => "Недействительная кодировка ключа",
            "Redirected tunnel directory refused" => "Перенаправленная папка туннеля запрещена",
            "Workspace is not a directory" => "Рабочая папка не является каталогом",
            "Symbolic links are not allowed" => "Символические ссылки запрещены",
            "Reparse points are not allowed" => "Точки повторной обработки запрещены",
            _ => english,
        }
    }
    pub fn message(self, english: &str) -> String {
        if self == Self::Russian {
            for (prefix, translated) in [
                (
                    "Could not save settings: ",
                    "Не удалось сохранить настройки: ",
                ),
                ("Save failed: ", "Ошибка сохранения: "),
                (
                    "Could not initialize workspace: ",
                    "Не удалось создать рабочую папку: ",
                ),
            ] {
                if let Some(detail) = english.strip_prefix(prefix) {
                    return format!("{translated}{}", self.text(detail));
                }
            }
        }
        self.text(english).to_owned()
    }
    pub fn permission_title(self, mode: &str, remote: bool) -> String {
        match self {
            Self::English => format!("Enable {}{mode}?", if remote { "remote " } else { "" }),
            Self::Russian => {
                if remote {
                    format!("Удалённый доступ: {}?", self.text(mode))
                } else {
                    format!("Разрешить режим «{}»?", self.text(mode))
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translations_and_diagnostic_fallback() {
        assert_eq!(Language::English.text("Settings"), "Settings");
        assert_eq!(Language::Russian.text("Settings"), "Настройки");
        assert_eq!(
            Language::Russian.message("Save failed: detail"),
            "Ошибка сохранения: detail"
        );
        assert_eq!(
            Language::Russian.text("unknown diagnostic"),
            "unknown diagnostic"
        );
        assert_eq!(
            Language::Russian.permission_title("Full", true),
            "Удалённый доступ: Полный?"
        );
        for key in [
            "Read",
            "Write",
            "Full",
            "Unlock",
            "Local server active",
            "Gateway",
            "Tunnel",
            "Running",
            "Ready",
            "Stopped",
            "Error",
            "Home",
            "Cancel",
            "Enable",
            "Open",
            "Close app",
        ] {
            assert_ne!(Language::Russian.text(key), key);
        }
    }
}
