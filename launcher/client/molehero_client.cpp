// WebView2 desktop shell and embedded native game surface.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <windowsx.h>
#include <bcrypt.h>
#include <commdlg.h>
#include <shellapi.h>
#include <shlobj.h>
#include <wrl.h>
#include <WebView2.h>

#include <algorithm>
#include <cmath>
#include <locale>
#include <memory>
#include <sstream>
#include <array>
#include <cstdint>
#include <filesystem>
#include <limits>
#include <string>
#include <string_view>
#include <vector>

#include "client_embedded.h"
#include "shell_navigation.h"

namespace fs = std::filesystem;

namespace {
constexpr wchar_t kTitle[] = L"摩尔勇士";
constexpr wchar_t kWindowClass[] = L"MoleHero.WebViewDesktop";
constexpr UINT_PTR kTimer = 1;
constexpr UINT kInitialNavigationRejected = WM_APP + 1;
constexpr UINT kResizeRuntime = WM_APP + 0x431;

class Handle {
public:
    Handle() = default;
    explicit Handle(HANDLE handle) : handle_(handle) {}
    ~Handle() { reset(); }
    Handle(const Handle&) = delete;
    Handle& operator=(const Handle&) = delete;
    HANDLE get() const { return handle_; }
    explicit operator bool() const { return handle_ && handle_ != INVALID_HANDLE_VALUE; }
    HANDLE release() { HANDLE value = handle_; handle_ = nullptr; return value; }
    void reset(HANDLE handle = nullptr) {
        if (*this) CloseHandle(handle_);
        handle_ = handle;
    }
private:
    HANDLE handle_ = nullptr;
};

std::wstring SystemMessage(DWORD error) {
    wchar_t* buffer = nullptr;
    const DWORD flags = FORMAT_MESSAGE_ALLOCATE_BUFFER | FORMAT_MESSAGE_FROM_SYSTEM |
                        FORMAT_MESSAGE_IGNORE_INSERTS;
    const DWORD count = FormatMessageW(flags, nullptr, error, 0,
        reinterpret_cast<wchar_t*>(&buffer), 0, nullptr);
    std::wstring text = count && buffer ? std::wstring(buffer, count) : L"错误代码 " + std::to_wstring(error);
    if (buffer) LocalFree(buffer);
    while (!text.empty() && (text.back() == L'\r' || text.back() == L'\n' || text.back() == L' ')) text.pop_back();
    return text;
}

class Sha256 {
public:
    Sha256() {
        DWORD objectLength = 0, returned = 0;
        if (BCryptOpenAlgorithmProvider(&algorithm_, BCRYPT_SHA256_ALGORITHM, nullptr, 0) < 0) return;
        if (BCryptGetProperty(algorithm_, BCRYPT_OBJECT_LENGTH, reinterpret_cast<PUCHAR>(&objectLength),
                              sizeof(objectLength), &returned, 0) < 0) return;
        object_.resize(objectLength);
        if (BCryptCreateHash(algorithm_, &hash_, object_.data(), objectLength, nullptr, 0, 0) < 0) return;
        ready_ = true;
    }
    ~Sha256() {
        if (hash_) BCryptDestroyHash(hash_);
        if (algorithm_) BCryptCloseAlgorithmProvider(algorithm_, 0);
    }
    bool add(const void* bytes, DWORD length) {
        return ready_ && BCryptHashData(hash_, const_cast<PUCHAR>(static_cast<const UCHAR*>(bytes)), length, 0) >= 0;
    }
    bool finish(std::wstring_view expected) {
        std::array<UCHAR, 32> digest{};
        if (!ready_ || BCryptFinishHash(hash_, digest.data(), static_cast<ULONG>(digest.size()), 0) < 0) return false;
        static constexpr wchar_t hex[] = L"0123456789abcdef";
        std::wstring result;
        result.reserve(64);
        for (UCHAR byte : digest) {
            result.push_back(hex[byte >> 4]);
            result.push_back(hex[byte & 15]);
        }
        return result == expected;
    }
private:
    BCRYPT_ALG_HANDLE algorithm_ = nullptr;
    BCRYPT_HASH_HANDLE hash_ = nullptr;
    std::vector<UCHAR> object_;
    bool ready_ = false;
};

bool HashFile(const fs::path& path, std::wstring_view expected) {
    Handle file(CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                            nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr));
    if (!file) return false;
    Sha256 hash;
    std::array<BYTE, 64 * 1024> buffer{};
    DWORD count = 0;
    for (;;) {
        if (!ReadFile(file.get(), buffer.data(), static_cast<DWORD>(buffer.size()), &count, nullptr)) return false;
        if (!count) break;
        if (!hash.add(buffer.data(), count)) return false;
    }
    return hash.finish(expected);
}

bool EnsureDirectory(const fs::path& path, std::wstring& error) {
    std::error_code ec;
    fs::create_directories(path, ec);
    if (ec || !fs::is_directory(path, ec) || ec) {
        error = L"无法创建程序数据目录：\n" + path.wstring();
        return false;
    }
    return true;
}

bool ExtractResource(WORD id, const fs::path& destination, std::wstring_view expected, std::wstring& error) {
    const HRSRC resource = FindResourceW(nullptr, MAKEINTRESOURCEW(id), RT_RCDATA);
    const DWORD length = resource ? SizeofResource(nullptr, resource) : 0;
    const HGLOBAL loaded = resource ? LoadResource(nullptr, resource) : nullptr;
    const void* bytes = loaded ? LockResource(loaded) : nullptr;
    Sha256 sourceHash;
    if (!bytes || !length || !sourceHash.add(bytes, length) || !sourceHash.finish(expected)) {
        error = L"程序内置组件校验失败，请重新获取完整文件。";
        return false;
    }
    if (!EnsureDirectory(destination.parent_path(), error)) return false;
    if (HashFile(destination, expected)) return true;

    // A unique temporary sibling and a final digest check avoid starting a partial file.
    const fs::path temporary = destination.wstring() + L"." + std::to_wstring(GetCurrentProcessId()) + L"." +
                               std::to_wstring(GetTickCount64()) + L".tmp";
    Handle file(CreateFileW(temporary.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr));
    if (!file) {
        error = L"无法写入程序组件：" + SystemMessage(GetLastError());
        return false;
    }
    DWORD written = 0;
    const bool writeOk = WriteFile(file.get(), bytes, length, &written, nullptr) && written == length &&
                         FlushFileBuffers(file.get());
    file.reset();
    if (!writeOk || !HashFile(temporary, expected)) {
        DeleteFileW(temporary.c_str());
        error = L"写入组件后校验失败，请检查磁盘和访问权限。";
        return false;
    }
    if (!MoveFileExW(temporary.c_str(), destination.c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) {
        const DWORD failure = GetLastError();
        DeleteFileW(temporary.c_str());
        if (HashFile(destination, expected)) return true; // Another instance installed identical bytes.
        error = L"无法安装程序组件：" + SystemMessage(failure);
        return false;
    }
    if (!HashFile(destination, expected)) {
        error = L"已安装组件的校验结果不匹配。";
        return false;
    }
    return true;
}

std::wstring QuoteArgument(std::wstring_view argument) {
    std::wstring result(1, L'"');
    size_t backslashes = 0;
    for (wchar_t c : argument) {
        if (c == L'\\') {
            ++backslashes;
        } else if (c == L'"') {
            result.append(backslashes * 2 + 1, L'\\');
            result.push_back(c);
            backslashes = 0;
        } else {
            result.append(backslashes, L'\\');
            backslashes = 0;
            result.push_back(c);
        }
    }
    result.append(backslashes * 2, L'\\');
    result.push_back(L'"');
    return result;
}

std::vector<wchar_t> ChildEnvironment(HWND parent, const fs::path& panicLog) {
    std::vector<std::wstring> entries;
    LPWCH block = GetEnvironmentStringsW();
    if (!block) return {};
    for (const wchar_t* p = block; *p; p += wcslen(p) + 1) {
        std::wstring entry(p);
        constexpr wchar_t key[] = L"MOLEHERO_PARENT_HWND=";
        constexpr wchar_t panicKey[] = L"MOLEHERO_PANIC_LOG=";
        constexpr wchar_t logKey[] = L"RUST_LOG=";
        if (_wcsnicmp(entry.c_str(), key, std::size(key) - 1) != 0 &&
            _wcsnicmp(entry.c_str(), panicKey, std::size(panicKey) - 1) != 0 &&
            _wcsnicmp(entry.c_str(), logKey, std::size(logKey) - 1) != 0) entries.push_back(std::move(entry));
    }
    FreeEnvironmentStringsW(block);
    entries.push_back(L"MOLEHERO_PARENT_HWND=" + std::to_wstring(reinterpret_cast<intptr_t>(parent)));
    entries.push_back(L"MOLEHERO_PANIC_LOG=" + panicLog.wstring());
    // The game's SWF can trace login packet bytes. Keep host/runtime diagnostics,
    // but do not record ActionScript trace output by default.
    // The runtime reports its own bitmap texture counters every few hundred frames, so the
    // per-call wgpu-core API log used for the allocation diagnosis stays off: it added about
    // a megabyte of log per minute of play.
    entries.push_back(L"RUST_LOG=warn,ruffle=info,avm_trace=off");
    std::sort(entries.begin(), entries.end(), [](const auto& a, const auto& b) {
        return _wcsicmp(a.c_str(), b.c_str()) < 0;
    });
    std::vector<wchar_t> result;
    for (const auto& entry : entries) {
        result.insert(result.end(), entry.begin(), entry.end());
        result.push_back(L'\0');
    }
    result.push_back(L'\0');
    return result;
}

bool IsFile(const fs::path& path) {
    const DWORD attributes = GetFileAttributesW(path.c_str());
    return attributes != INVALID_FILE_ATTRIBUTES && !(attributes & FILE_ATTRIBUTE_DIRECTORY);
}

bool ValidateMovie(const fs::path& movie, std::wstring& error) {
    if (!IsFile(movie)) {
        error = L"未找到 Client.swf。请将本程序放在游戏客户端目录中。";
        return false;
    }
    if (_wcsicmp(movie.filename().c_str(), L"Client.swf") != 0) return true;
    constexpr const wchar_t* required[] = {
        L"config\\System.xml", L"config\\IP.xml", L"config\\dll.xml", L"login\\Login.swf",
        L"dll\\FontDLL.swf", L"dll\\HeroLibraryDLL.swf", L"res\\UI\\BaseUI.swf",
        L"dll\\NewDLL.swf", L"dll\\TaomeeLibraryDLL.swf", L"dll\\ClientCoreDLL.swf", L"dll\\ClientAppDLL.swf"
    };
    std::wstring missing;
    for (const wchar_t* relative : required) {
        if (!IsFile(movie.parent_path() / relative)) missing += L"\n" + std::wstring(relative);
    }
    if (!missing.empty()) {
        error = L"当前客户端目录缺少以下文件：" + missing + L"\n\n请将本程序放在完整客户端目录中。";
        return false;
    }
    return true;
}

bool SameOrInside(std::wstring_view path, std::wstring_view parent) {
    if (path.size() < parent.size() || _wcsnicmp(path.data(), parent.data(), parent.size()) != 0) return false;
    return path.size() == parent.size() || parent.back() == L'\\' || path[parent.size()] == L'\\';
}

bool SeparateGameAndState(const fs::path& movie, const fs::path& state, std::wstring& error) {
    std::error_code ec;
    const fs::path gameDir = fs::canonical(movie.parent_path(), ec);
    if (ec) { error = L"无法确定所选 SWF 的所在目录。"; return false; }
    const fs::path stateDir = fs::weakly_canonical(state, ec);
    if (ec) { error = L"无法确定程序数据目录。"; return false; }
    const std::wstring game = gameDir.wstring();
    const std::wstring data = stateDir.wstring();
    if (SameOrInside(game, data) || SameOrInside(data, game)) {
        error = L"客户端目录与程序数据目录重叠，请将本程序放在独立的游戏客户端目录。";
        return false;
    }
    return true;
}

struct Directories {
    fs::path state;
    fs::path saves;
};

Directories UserDirectories() {
    PWSTR raw = nullptr;
    if (FAILED(SHGetKnownFolderPath(FOLDERID_LocalAppData, KF_FLAG_DEFAULT, nullptr, &raw)) || !raw) return {};
    const fs::path local(raw);
    CoTaskMemFree(raw);
    return {local / L"MoleHeroRuffle" / L"Desktop", local / L"ruffle" / L"SharedObjects"};
}

fs::path MovieBesideExecutable() {
    std::vector<wchar_t> buffer(32768, L'\0');
    const DWORD size = GetModuleFileNameW(nullptr, buffer.data(), static_cast<DWORD>(buffer.size()));
    if (!size || size >= buffer.size()) return {};
    return fs::path(std::wstring(buffer.data(), size)).parent_path() / L"Client.swf";
}

// Every delivered build shares one log directory, so a session report cannot be
// attributed to an exact host and runtime pair without a line like this one.
void WriteSessionBanner(const fs::path& logDirectory) {
    std::vector<wchar_t> host(32768, L'\0');
    const DWORD hostSize = GetModuleFileNameW(nullptr, host.data(), static_cast<DWORD>(host.size()));
    SYSTEMTIME now{};
    GetLocalTime(&now);
    const auto two = [](WORD value) {
        return value < 10 ? L"0" + std::to_wstring(value) : std::to_wstring(value);
    };
    const std::wstring line = L"[" + std::to_wstring(now.wYear) + L"-" + two(now.wMonth) + L"-" +
        two(now.wDay) + L" " + two(now.wHour) + L":" + two(now.wMinute) + L":" + two(now.wSecond) +
        L"] runtime-sha256=" + kRuntimeSha + L" host=" +
        (hostSize && hostSize < host.size() ? std::wstring(host.data(), hostSize) : std::wstring(L"?")) +
        L"\n";
    Handle file(CreateFileW((logDirectory / L"host.log").c_str(), FILE_APPEND_DATA,
                            FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr, OPEN_ALWAYS,
                            FILE_ATTRIBUTE_NORMAL, nullptr));
    if (!file) return;
    DWORD written = 0;
    WriteFile(file.get(), line.data(), static_cast<DWORD>(line.size() * sizeof(wchar_t)), &written, nullptr);
}

bool PreparePreferences(const fs::path& directory, std::wstring& error) {
    if (!EnsureDirectory(directory, error)) return false;
    const fs::path filePath = directory / L"preferences.toml";
    Handle file(CreateFileW(filePath.c_str(), GENERIC_WRITE, FILE_SHARE_READ, nullptr,
                            CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr));
    if (!file) {
        const DWORD failure = GetLastError();
        if ((failure == ERROR_FILE_EXISTS || failure == ERROR_ALREADY_EXISTS) && IsFile(filePath)) return true;
        error = L"无法准备输入法设置：" + SystemMessage(failure);
        return false;
    }
    constexpr char contents[] = "[ime]\nenabled = true\n";
    DWORD written = 0;
    const bool ok = WriteFile(file.get(), contents, static_cast<DWORD>(sizeof(contents) - 1), &written, nullptr) &&
                    written == sizeof(contents) - 1 && FlushFileBuffers(file.get());
    file.reset();
    if (!ok) {
        DeleteFileW(filePath.c_str());
        error = L"无法保存输入法设置。";
    }
    return ok;
}

std::wstring ResourceText(WORD id) {
    const HRSRC resource = FindResourceW(nullptr, MAKEINTRESOURCEW(id), RT_RCDATA);
    const DWORD length = resource ? SizeofResource(nullptr, resource) : 0;
    const HGLOBAL loaded = resource ? LoadResource(nullptr, resource) : nullptr;
    const char* data = loaded ? static_cast<const char*>(LockResource(loaded)) : nullptr;
    if (!data || !length || length > 2 * 1024 * 1024 || length > INT_MAX) return {};
    const int count = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, data, static_cast<int>(length), nullptr, 0);
    if (!count) return {};
    std::wstring result(static_cast<size_t>(count), L'\0');
    if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, data, static_cast<int>(length), result.data(), count) != count) return {};
    return result;
}

std::wstring JsonString(std::wstring_view text) {
    std::wstring result = L"\"";
    for (wchar_t c : text) {
        switch (c) {
        case L'"': result += L"\\\""; break;
        case L'\\': result += L"\\\\"; break;
        case L'\n': result += L"\\n"; break;
        case L'\r': result += L"\\r"; break;
        case L'\t': result += L"\\t"; break;
        default: if (c >= 0x20) result.push_back(c); break;
        }
    }
    result.push_back(L'"');
    return result;
}

struct ChildSearch { DWORD processId; HWND parent; HWND found; };
BOOL CALLBACK FindRuntimeChild(HWND window, LPARAM parameter) {
    auto& search = *reinterpret_cast<ChildSearch*>(parameter);
    DWORD process = 0;
    GetWindowThreadProcessId(window, &process);
    if (process == search.processId && GetParent(window) == search.parent) {
        search.found = window;
        return FALSE;
    }
    return TRUE;
}

using Microsoft::WRL::Callback;
using Microsoft::WRL::ComPtr;

class Application : public std::enable_shared_from_this<Application> {
public:
    bool Create(HINSTANCE instance, int show) {
        const Directories directories = UserDirectories();
        state_ = directories.state;
        saves_ = directories.saves;
        movie_ = MovieBesideExecutable();
        if (state_.empty() || saves_.empty() || movie_.empty()) {
            MessageBoxW(nullptr, L"无法确定客户端或本地数据目录。", kTitle, MB_OK | MB_ICONERROR);
            return false;
        }
        std::wstring error;
        if (!EnsureDirectory(state_ / L"webview2", error)) {
            MessageBoxW(nullptr, error.c_str(), kTitle, MB_OK | MB_ICONERROR);
            return false;
        }
        WNDCLASSEXW cls{sizeof(cls)};
        cls.hInstance = instance;
        cls.lpfnWndProc = WindowProc;
        cls.lpszClassName = kWindowClass;
        cls.hCursor = LoadCursorW(nullptr, IDC_ARROW);
        cls.hIcon = LoadIconW(nullptr, IDI_APPLICATION);
        cls.hIconSm = cls.hIcon;
        cls.hbrBackground = reinterpret_cast<HBRUSH>(COLOR_WINDOW + 1);
        if (!RegisterClassExW(&cls)) return false;
        HWND window = CreateWindowExW(0, kWindowClass, kTitle, WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT, CW_USEDEFAULT, 1160, 860, nullptr, nullptr, instance, this);
        if (!window) return false;
        ShowWindow(window, show);
        UpdateWindow(window);

        auto ready = Callback<ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler>(
            [weak = weak_from_this()](HRESULT hr, ICoreWebView2Environment* environment) -> HRESULT {
                if (auto app = weak.lock()) app->OnEnvironment(hr, environment);
                return S_OK;
            });
        if (!ready) {
            DestroyWindow(window_);
            return false;
        }
        const fs::path profile = state_ / L"webview2";
        const HRESULT hr = CreateCoreWebView2EnvironmentWithOptions(nullptr, profile.c_str(), nullptr, ready.Get());
        if (FAILED(hr)) {
            MessageBoxW(window_, L"无法初始化桌面界面。请检查 Microsoft Edge WebView2 Runtime 是否可用。",
                        kTitle, MB_OK | MB_ICONERROR);
            DestroyWindow(window_);
            return false;
        }
        return true;
    }

private:
    HWND window_ = nullptr;
    HWND viewport_ = nullptr;
    HWND child_ = nullptr;
    fs::path state_;
    fs::path saves_;
    fs::path movie_;
    Handle process_;
    Handle job_;
    DWORD processId_ = 0;
    ShellNavigationGuard shellNavigation_;
    bool navigationReady_ = false;
    bool viewportReady_ = false;
    bool stopping_ = false;
    bool closing_ = false;
    bool restart_ = false;
    bool launchAttempted_ = false;
    ULONGLONG stopTime_ = 0;
    RECT viewportRect_{};
    RECT webBounds_{};
    RECT placedViewport_{};
    SIZE requestedRuntimeSize_{};
    std::wstring statusState_ = L"loading";
    std::wstring statusMessage_ = L"正在准备客户端";
    ComPtr<ICoreWebView2Environment> environment_;
    ComPtr<ICoreWebView2Controller> controller_;
    ComPtr<ICoreWebView2> webview_;

    static LRESULT CALLBACK WindowProc(HWND window, UINT message, WPARAM wParam, LPARAM lParam) {
        Application* app = reinterpret_cast<Application*>(GetWindowLongPtrW(window, GWLP_USERDATA));
        if (message == WM_NCCREATE) {
            const auto* creation = reinterpret_cast<CREATESTRUCTW*>(lParam);
            app = static_cast<Application*>(creation->lpCreateParams);
            app->window_ = window;
            SetWindowLongPtrW(window, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(app));
        }
        return app ? app->OnMessage(message, wParam, lParam) : DefWindowProcW(window, message, wParam, lParam);
    }
    int Scale(int value) const {
        const UINT dpi = GetDpiForWindow(window_);
        return MulDiv(value, dpi ? static_cast<int>(dpi) : 96, 96);
    }

    void SendWindowState() {
        if (webview_ && navigationReady_) {
            webview_->PostWebMessageAsJson(IsZoomed(window_) ?
                LR"({"type":"windowState","maximized":true})" :
                LR"({"type":"windowState","maximized":false})");
        }
    }

    void FatalWebView(const wchar_t* text) {
        if (!IsWindow(window_)) return;
        MessageBoxW(window_, text, kTitle, MB_OK | MB_ICONERROR);
        StopMovie(true);
    }
    void OnEnvironment(HRESULT hr, ICoreWebView2Environment* environment) {
        if (closing_ || !IsWindow(window_)) return;
        if (FAILED(hr) || !environment) {
            FatalWebView(L"无法初始化桌面界面。请检查 Microsoft Edge WebView2 Runtime 是否可用。");
            return;
        }
        environment_ = environment;
        auto ready = Callback<ICoreWebView2CreateCoreWebView2ControllerCompletedHandler>(
            [weak = weak_from_this()](HRESULT result, ICoreWebView2Controller* controller) -> HRESULT {
                if (auto app = weak.lock()) app->OnController(result, controller);
                return S_OK;
            });
        if (!ready || FAILED(environment_->CreateCoreWebView2Controller(window_, ready.Get()))) {
            FatalWebView(L"无法创建桌面界面。");
        }
    }
    void OnController(HRESULT hr, ICoreWebView2Controller* controller) {
        if (closing_ || !IsWindow(window_)) return;
        if (FAILED(hr) || !controller) { FatalWebView(L"无法创建桌面界面。"); return; }
        controller_ = controller;
        ComPtr<ICoreWebView2Controller3> controller3;
        if (SUCCEEDED(controller_.As(&controller3)) &&
            FAILED(controller3->put_BoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS))) {
            FatalWebView(L"无法配置桌面界面尺寸。");
            return;
        }
        if (FAILED(controller_->get_CoreWebView2(webview_.GetAddressOf())) || !webview_) {
            FatalWebView(L"无法打开桌面界面。");
            return;
        }
        ComPtr<ICoreWebView2Settings> settings;
        if (FAILED(webview_->get_Settings(settings.GetAddressOf())) || !settings ||
            FAILED(settings->put_IsScriptEnabled(TRUE)) || FAILED(settings->put_IsWebMessageEnabled(TRUE)) ||
            FAILED(settings->put_AreDefaultContextMenusEnabled(FALSE)) || FAILED(settings->put_AreDevToolsEnabled(FALSE)) ||
            FAILED(settings->put_IsStatusBarEnabled(FALSE)) || FAILED(settings->put_IsZoomControlEnabled(FALSE))) {
            FatalWebView(L"无法配置桌面界面。");
            return;
        }
        ComPtr<ICoreWebView2Settings9> settings9;
        if (FAILED(settings.As(&settings9)) || FAILED(settings9->put_IsNonClientRegionSupportEnabled(TRUE))) {
            FatalWebView(L"当前 WebView2 Runtime 无法支持自定义标题栏。");
            return;
        }

        EventRegistrationToken token{};
        auto messages = Callback<ICoreWebView2WebMessageReceivedEventHandler>(
            [weak = weak_from_this()](ICoreWebView2*, ICoreWebView2WebMessageReceivedEventArgs* args) -> HRESULT {
                if (auto app = weak.lock()) app->OnWebMessage(args);
                return S_OK;
            });
        auto navigation = Callback<ICoreWebView2NavigationStartingEventHandler>(
            [weak = weak_from_this()](ICoreWebView2*, ICoreWebView2NavigationStartingEventArgs* args) -> HRESULT {
                if (auto app = weak.lock()) app->OnNavigationStarting(args);
                else if (args) args->put_Cancel(TRUE);
                return S_OK;
            });
        auto completed = Callback<ICoreWebView2NavigationCompletedEventHandler>(
            [weak = weak_from_this()](ICoreWebView2*, ICoreWebView2NavigationCompletedEventArgs* args) -> HRESULT {
                if (auto app = weak.lock()) app->OnNavigationCompleted(args);
                return S_OK;
            });
        auto newWindow = Callback<ICoreWebView2NewWindowRequestedEventHandler>(
            [](ICoreWebView2*, ICoreWebView2NewWindowRequestedEventArgs* args) -> HRESULT {
                args->put_Handled(TRUE);
                return S_OK;
            });
        auto permission = Callback<ICoreWebView2PermissionRequestedEventHandler>(
            [](ICoreWebView2*, ICoreWebView2PermissionRequestedEventArgs* args) -> HRESULT {
                args->put_State(COREWEBVIEW2_PERMISSION_STATE_DENY);
                return S_OK;
            });
        if (!messages || !navigation || !completed || !newWindow || !permission ||
            FAILED(webview_->add_WebMessageReceived(messages.Get(), &token)) ||
            FAILED(webview_->add_NavigationStarting(navigation.Get(), &token)) ||
            FAILED(webview_->add_NavigationCompleted(completed.Get(), &token)) ||
            FAILED(webview_->add_NewWindowRequested(newWindow.Get(), &token)) ||
            FAILED(webview_->add_PermissionRequested(permission.Get(), &token))) {
            FatalWebView(L"无法连接桌面界面。");
            return;
        }
        // This sibling must be created after the WebView controller, and kept
        // above it, so the game receives mouse and keyboard events directly.
        viewport_ = CreateWindowExW(0, L"STATIC", L"", WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS | SS_WHITERECT,
            0, 0, 1, 1, window_, nullptr, GetModuleHandleW(nullptr), nullptr);
        if (!viewport_) { FatalWebView(L"无法创建游戏画面区域。"); return; }
        ResizeWebView();
        const std::wstring html = ResourceText(1003);
        if (html.empty()) {
            FatalWebView(L"桌面界面资源无效。请重新获取客户端。");
            return;
        }
        shellNavigation_.Arm();
        if (FAILED(webview_->NavigateToString(html.c_str()))) {
            shellNavigation_.Abort();
            FatalWebView(L"无法启动桌面界面加载。");
        }
    }

    void OnNavigationStarting(ICoreWebView2NavigationStartingEventArgs* args) {
        const auto decision = shellNavigation_.Starting(args);
        if (decision == ShellNavigationGuard::Decision::Allow) return;
        const bool cancelled = args && SUCCEEDED(args->put_Cancel(TRUE));
        if (!cancelled) shellNavigation_.Abort();
        if ((!cancelled || decision == ShellNavigationGuard::Decision::RejectInitial) && IsWindow(window_)) {
            // Avoid showing a modal dialog inside the WebView navigation callback.
            PostMessageW(window_, kInitialNavigationRejected, cancelled ? 0 : 1, 0);
        }
    }
    void OnNavigationCompleted(ICoreWebView2NavigationCompletedEventArgs* args) {
        const auto completion = shellNavigation_.ClassifyCompletion(args);
        if (completion == ShellNavigationGuard::Completion::Other) return;
        if (completion == ShellNavigationGuard::Completion::QueryFailed) {
            shellNavigation_.Finish(false);
            FatalWebView(L"无法确认桌面界面的加载状态。");
            return;
        }
        BOOL success = FALSE;
        if (FAILED(args->get_IsSuccess(&success)) || !success) {
            shellNavigation_.Finish(false);
            COREWEBVIEW2_WEB_ERROR_STATUS status{};
            std::wstring text = L"无法加载桌面界面。";
            if (SUCCEEDED(args->get_WebErrorStatus(&status))) {
                text += L"\n错误状态：" + std::to_wstring(static_cast<int>(status));
            }
            FatalWebView(text.c_str());
            return;
        }
        shellNavigation_.Finish(true);
        navigationReady_ = true;
        SendStatus();
        SendWindowState();
        RequestViewport();
        MaybeStart();
    }
    void OnWebMessage(ICoreWebView2WebMessageReceivedEventArgs* args) {
        if (!args || closing_ || !shellNavigation_.AllowsMessages()) return;
        LPWSTR rawSource = nullptr;
        if (FAILED(args->get_Source(&rawSource)) || !rawSource) return;
        const bool fromShell = _wcsicmp(rawSource, L"about:blank") == 0;
        CoTaskMemFree(rawSource);
        if (!fromShell) return;
        LPWSTR rawMessage = nullptr;
        if (FAILED(args->TryGetWebMessageAsString(&rawMessage)) || !rawMessage) return;
        const std::wstring message(rawMessage);
        CoTaskMemFree(rawMessage);
        if (message.size() > 512) return;
        std::wistringstream input(message);
        input.imbue(std::locale::classic());
        std::wstring kind;
        input >> kind;
        if (kind == L"viewport") {
            double x = 0, y = 0, width = 0, height = 0, dpr = 0;
            if (!(input >> x >> y >> width >> height >> dpr)) return;
            input >> std::ws;
            if (!input.eof() || !std::isfinite(x) || !std::isfinite(y) || !std::isfinite(width) ||
                !std::isfinite(height) || !std::isfinite(dpr) || x < 0 || y < 0 || width < 16 || height < 16 ||
                dpr < 0.5 || dpr > 8 || x > 10000 || y > 10000 || width > 10000 || height > 10000) return;
            const auto coordinate = [](double value) { return static_cast<LONG>(std::lround(value)); };
            const LONG left = std::clamp(webBounds_.left + coordinate(x * dpr), webBounds_.left, webBounds_.right);
            const LONG top = std::clamp(webBounds_.top + coordinate(y * dpr), webBounds_.top, webBounds_.bottom);
            const LONG right = std::clamp(webBounds_.left + coordinate((x + width) * dpr), left, webBounds_.right);
            const LONG bottom = std::clamp(webBounds_.top + coordinate((y + height) * dpr), top, webBounds_.bottom);
            if (right - left < 16 || bottom - top < 16) return;
            viewportRect_ = RECT{left, top, right, bottom};
            viewportReady_ = true;
            LayoutViewport();
            MaybeStart();
        } else if (kind == L"command") {
            std::wstring command;
            input >> command;
            input >> std::ws;
            if (!input.eof()) return;
            if (command == L"restart") {
                if (process_) { restart_ = true; StopMovie(false); }
                else { launchAttempted_ = false; MaybeStart(); }
            } else if (command == L"logs") ShowLogs();
            else if (command == L"licenses") ShowLicenses();
            else if (command == L"minimize") PostMessageW(window_, WM_SYSCOMMAND, SC_MINIMIZE, 0);
            else if (command == L"maximize") PostMessageW(window_, WM_SYSCOMMAND, IsZoomed(window_) ? SC_RESTORE : SC_MAXIMIZE, 0);
            else if (command == L"close") PostMessageW(window_, WM_CLOSE, 0, 0);
        }
    }
    void PostStatus(std::wstring state, std::wstring message) {
        statusState_ = std::move(state);
        statusMessage_ = std::move(message);
        SendStatus();
    }
    void SendStatus() {
        if (!webview_ || !navigationReady_) return;
        const std::wstring json = L"{\"type\":\"status\",\"state\":" + JsonString(statusState_) +
                                  L",\"message\":" + JsonString(statusMessage_) + L"}";
        webview_->PostWebMessageAsJson(json.c_str());
    }
    void RequestViewport() {
        if (webview_ && navigationReady_) webview_->PostWebMessageAsJson(L"{\"type\":\"requestViewport\"}");
    }
    void ResizeWebView() {
        if (!controller_) return;
        if (IsIconic(window_)) return;
        GetClientRect(window_, &webBounds_);
        if (!IsZoomed(window_)) InflateRect(&webBounds_, -Scale(6), -Scale(6));
        if (webBounds_.right <= webBounds_.left || webBounds_.bottom <= webBounds_.top) return;
        controller_->put_Bounds(webBounds_);
        SendWindowState();
        RequestViewport();
    }
    void LayoutViewport() {
        if (!viewport_ || !viewportReady_) return;
        if (!process_) {
            ShowWindow(viewport_, SW_HIDE);
            SetRectEmpty(&placedViewport_);
        } else if (!EqualRect(&placedViewport_, &viewportRect_) &&
            SetWindowPos(viewport_, HWND_TOP, viewportRect_.left, viewportRect_.top,
                viewportRect_.right - viewportRect_.left, viewportRect_.bottom - viewportRect_.top,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSENDCHANGING | SWP_SHOWWINDOW)) {
            placedViewport_ = viewportRect_;
        }
    }
    void ResizeChild() {
        if (!child_ || !IsWindow(child_) || !viewport_) return;
        const long width = placedViewport_.right - placedViewport_.left;
        const long height = placedViewport_.bottom - placedViewport_.top;
        if (width <= 0 || height <= 0 || (width == requestedRuntimeSize_.cx && height == requestedRuntimeSize_.cy)) return;
        if (PostMessageW(child_, kResizeRuntime, static_cast<WPARAM>(width), static_cast<LPARAM>(height))) {
            requestedRuntimeSize_ = SIZE{width, height};
        }
    }
    void MaybeStart() {
        if (!navigationReady_ || !viewportReady_ || launchAttempted_ || process_ || closing_) return;
        launchAttempted_ = true;
        StartMovie();
    }
    void ShowLogs() {
        std::wstring error;
        const fs::path logs = state_ / L"cache" / L"log";
        if (!EnsureDirectory(logs, error)) { PostStatus(L"error", error); return; }
        if (reinterpret_cast<INT_PTR>(ShellExecuteW(window_, L"open", logs.c_str(), nullptr, nullptr, SW_SHOWNORMAL)) <= 32) {
            MessageBoxW(window_, (L"日志目录：\n" + logs.wstring()).c_str(), kTitle, MB_OK | MB_ICONINFORMATION);
        }
    }
    void ShowLicenses() {
        std::wstring error;
        const fs::path directory = state_ / L"licenses";
        if (!ExtractResource(1002, directory / L"runtime-license.md", kRuntimeLicenseSha, error) ||
            !ExtractResource(1004, directory / L"webview2-license.txt", kWebLicenseSha, error) ||
            !ExtractResource(1005, directory / L"webview2-notice.txt", kWebNoticeSha, error)) {
            PostStatus(L"error", error);
            return;
        }
        if (reinterpret_cast<INT_PTR>(ShellExecuteW(window_, L"open", directory.c_str(), nullptr, nullptr, SW_SHOWNORMAL)) <= 32) {
            MessageBoxW(window_, (L"许可证目录：\n" + directory.wstring()).c_str(), kTitle, MB_OK | MB_ICONINFORMATION);
        }
    }
    void StartMovie() {
        if (process_ || closing_) return;
        std::wstring error;
        if (!ValidateMovie(movie_, error) || !SeparateGameAndState(movie_, state_, error) ||
            !SeparateGameAndState(movie_, saves_, error)) {
            PostStatus(L"error", error);
            return;
        }
        PostStatus(L"loading", L"正在准备游戏组件");
        const fs::path runtime = state_ / L"runtime" / kRuntimeSha / L"runtime.exe";
        const fs::path config = state_ / L"config";
        const fs::path cache = state_ / L"cache";
        if (!ExtractResource(1001, runtime, kRuntimeSha, error) || !PreparePreferences(config, error) ||
            !EnsureDirectory(cache / L"log", error) || !EnsureDirectory(saves_, error)) {
            PostStatus(L"error", error);
            return;
        }
        WriteSessionBanner(cache / L"log");
        Handle job(CreateJobObjectW(nullptr, nullptr));
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits{};
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if (!job || !SetInformationJobObject(job.get(), JobObjectExtendedLimitInformation, &limits, sizeof(limits))) {
            PostStatus(L"error", L"无法创建游戏运行环境：" + SystemMessage(GetLastError()));
            return;
        }
        // D3D12 instead of wgpu's default pick (Vulkan on this machine). Ruffle still
        // reports "Out of Memory" from Device::create_texture on Vulkan after the
        // multisample budget fix, so this build compares the two backends with
        // wgpu-core's API log enabled. A diagnostic comparison, not a permanent choice.
        std::wstring command = QuoteArgument(runtime.wstring()) + L" --no-gui --graphics dx12 --storage disk --config " +
            QuoteArgument(config.wstring()) + L" --cache-directory " + QuoteArgument(cache.wstring()) +
            L" --save-directory " + QuoteArgument(saves_.wstring()) +
            L" --tcp-connections allow --filesystem-access-mode deny " + QuoteArgument(movie_.wstring());
        auto environment = ChildEnvironment(viewport_, cache / L"log" / L"runtime-panic.log");
        if (environment.empty()) { PostStatus(L"error", L"无法准备游戏运行环境。"); return; }
        STARTUPINFOW startup{sizeof(startup)};
        PROCESS_INFORMATION info{};
        if (!CreateProcessW(runtime.c_str(), command.data(), nullptr, nullptr, FALSE,
                CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT, environment.data(), movie_.parent_path().c_str(), &startup, &info)) {
            PostStatus(L"error", L"无法启动游戏组件：" + SystemMessage(GetLastError()));
            return;
        }
        Handle process(info.hProcess);
        Handle thread(info.hThread);
        if (!AssignProcessToJobObject(job.get(), process.get())) {
            const DWORD failure = GetLastError();
            TerminateProcess(process.get(), 1);
            PostStatus(L"error", L"无法管理游戏组件：" + SystemMessage(failure));
            return;
        }
        if (ResumeThread(thread.get()) == static_cast<DWORD>(-1)) {
            const DWORD failure = GetLastError();
            TerminateJobObject(job.get(), 1);
            PostStatus(L"error", L"无法启动游戏组件：" + SystemMessage(failure));
            return;
        }
        process_.reset(process.release());
        job_.reset(job.release());
        processId_ = info.dwProcessId;
        child_ = nullptr;
        requestedRuntimeSize_ = {};
        stopping_ = false;
        if (!SetTimer(window_, kTimer, 100, nullptr)) {
            TerminateJobObject(job_.get(), 1);
            process_.reset();
            job_.reset();
            PostStatus(L"error", L"无法监测游戏组件，请重新加载。");
            return;
        }
        LayoutViewport();
        PostStatus(L"loading", L"正在载入游戏画面　运行时 " + std::wstring(kRuntimeSha, 8));
    }
    void StopMovie(bool closeAfter) {
        closing_ = closing_ || closeAfter;
        if (!process_) {
            if (closing_ && IsWindow(window_)) DestroyWindow(window_);
            return;
        }
        if (!stopping_) {
            stopping_ = true;
            stopTime_ = GetTickCount64();
            if (child_ && IsWindow(child_)) PostMessageW(child_, WM_CLOSE, 0, 0);
            PostStatus(L"loading", L"正在关闭游戏画面");
        }
    }
    void PollProcess() {
        if (!process_) return;
        if (WaitForSingleObject(process_.get(), 0) == WAIT_OBJECT_0) {
            DWORD exitCode = 0;
            GetExitCodeProcess(process_.get(), &exitCode);
            process_.reset();
            job_.reset();
            child_ = nullptr;
            KillTimer(window_, kTimer);
            LayoutViewport();
            if (closing_) { DestroyWindow(window_); return; }
            const bool requestedRestart = restart_;
            restart_ = false;
            if (requestedRestart) {
                stopping_ = false;
                launchAttempted_ = false;
                MaybeStart();
            } else {
                if (stopping_ || exitCode == 0) PostStatus(L"stopped", L"游戏画面已关闭");
                else if (exitCode == 101) PostStatus(L"error", L"游戏组件发生异常，可重新加载或查看日志。");
                else PostStatus(L"error", L"游戏组件已退出（代码 " + std::to_wstring(exitCode) + L"），可查看日志。");
                stopping_ = false;
            }
            return;
        }
        if (!child_) {
            ChildSearch search{processId_, viewport_, nullptr};
            EnumChildWindows(viewport_, FindRuntimeChild, reinterpret_cast<LPARAM>(&search));
            if (search.found) {
                child_ = search.found;
                if (stopping_) PostMessageW(child_, WM_CLOSE, 0, 0);
                else PostStatus(L"running", L"游戏画面已打开");
            }
        }
        if (!stopping_ && !IsIconic(window_)) ResizeChild();
        if (stopping_ && GetTickCount64() - stopTime_ > 1000) TerminateJobObject(job_.get(), 1);
    }
    LRESULT OnMessage(UINT message, WPARAM wParam, LPARAM lParam) {
        switch (message) {
        case WM_NCCALCSIZE:
            if (wParam && IsZoomed(window_)) {
                auto* bounds = reinterpret_cast<NCCALCSIZE_PARAMS*>(lParam);
                MONITORINFO monitor{sizeof(monitor)};
                // Keep the maximized client within the monitor work area.
                if (GetMonitorInfoW(MonitorFromRect(&bounds->rgrc[0], MONITOR_DEFAULTTONEAREST), &monitor)) {
                    IntersectRect(&bounds->rgrc[0], &bounds->rgrc[0], &monitor.rcWork);
                }
            }
            return 0;
        case WM_NCHITTEST: {
            if (IsZoomed(window_)) return HTCLIENT;
            POINT point{GET_X_LPARAM(lParam), GET_Y_LPARAM(lParam)};
            ScreenToClient(window_, &point);
            RECT bounds{};
            GetClientRect(window_, &bounds);
            const int border = Scale(6);
            const bool left = point.x < border;
            const bool right = point.x >= bounds.right - border;
            if (point.y < border) return left ? HTTOPLEFT : right ? HTTOPRIGHT : HTTOP;
            if (point.y >= bounds.bottom - border) return left ? HTBOTTOMLEFT : right ? HTBOTTOMRIGHT : HTBOTTOM;
            return left ? HTLEFT : right ? HTRIGHT : HTCLIENT;
        }
        case WM_SIZE: ResizeWebView(); return 0;
        case WM_MOVE:
            if (controller_) controller_->NotifyParentWindowPositionChanged();
            return 0;
        case WM_GETMINMAXINFO: {
            auto* info = reinterpret_cast<MINMAXINFO*>(lParam);
            info->ptMinTrackSize = POINT{Scale(650), Scale(560)};
            return 0;
        }
        case WM_DPICHANGED: {
            const auto* rect = reinterpret_cast<RECT*>(lParam);
            SetWindowPos(window_, nullptr, rect->left, rect->top, rect->right - rect->left,
                         rect->bottom - rect->top, SWP_NOZORDER | SWP_NOACTIVATE);
            ResizeWebView();
            return 0;
        }
        case WM_TIMER: if (wParam == kTimer) { PollProcess(); return 0; } break;
        case kInitialNavigationRejected:
            if (!closing_) FatalWebView(wParam ? L"无法阻止桌面界面的意外导航。" :
                                                 L"无法加载桌面界面：首屏导航未通过校验。");
            return 0;
        case WM_CLOSE: restart_ = false; StopMovie(true); return 0;
        case WM_DESTROY:
            closing_ = true;
            if (controller_) controller_->Close();
            webview_.Reset();
            controller_.Reset();
            environment_.Reset();
            PostQuitMessage(0);
            return 0;
        default: break;
        }
        return DefWindowProcW(window_, message, wParam, lParam);
    }
};
} // namespace

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int show) {
    if (!SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)) {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE);
    }
    const HRESULT com = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    if (FAILED(com)) return 1;
    auto app = std::make_shared<Application>();
    if (!app->Create(instance, show)) {
        app.reset();
        CoUninitialize();
        return 1;
    }
    MSG message{};
    while (GetMessageW(&message, nullptr, 0, 0) > 0) {
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    app.reset();
    CoUninitialize();
    return static_cast<int>(message.wParam);
}
