// A small Win32 shell around the separately built, embedded native runtime.
// The shell owns all normal application chrome and never writes to the game.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <bcrypt.h>
#include <commdlg.h>
#include <shellapi.h>
#include <shlobj.h>

#include <algorithm>
#include <array>
#include <cstdint>
#include <filesystem>
#include <limits>
#include <string>
#include <string_view>
#include <vector>

#include "embedded.h"

namespace fs = std::filesystem;

namespace {
constexpr wchar_t kTitle[] = L"摩尔勇士";
constexpr wchar_t kWindowClass[] = L"MoleHero.CustomWindow";
constexpr UINT_PTR kTimer = 1;
constexpr int kChoose = 101;
constexpr int kStart = 102;
constexpr int kStop = 103;
constexpr int kLicenses = 104;
constexpr int kLogs = 105;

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

std::vector<wchar_t> ChildEnvironment(HWND parent) {
    std::vector<std::wstring> entries;
    LPWCH block = GetEnvironmentStringsW();
    if (!block) return {};
    for (const wchar_t* p = block; *p; p += wcslen(p) + 1) {
        std::wstring entry(p);
        constexpr wchar_t key[] = L"MOLEHERO_PARENT_HWND=";
        constexpr wchar_t logKey[] = L"RUST_LOG=";
        if (_wcsnicmp(entry.c_str(), key, std::size(key) - 1) != 0 &&
            _wcsnicmp(entry.c_str(), logKey, std::size(logKey) - 1) != 0) entries.push_back(std::move(entry));
    }
    FreeEnvironmentStringsW(block);
    entries.push_back(L"MOLEHERO_PARENT_HWND=" + std::to_wstring(reinterpret_cast<intptr_t>(parent)));
    // The game's SWF can trace login packet bytes. Keep host/runtime diagnostics,
    // but do not record ActionScript trace output by default.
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
        error = L"找不到选择的 SWF 文件，请重新选择。";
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
        error = L"选择的客户端目录缺少以下文件：" + missing + L"\n\n请选择完整客户端中的 Client.swf。";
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
        error = L"所选 SWF 的目录与程序数据目录重叠，请选择独立的游戏客户端目录。";
        return false;
    }
    return true;
}

fs::path StateDirectory() {
    PWSTR raw = nullptr;
    if (FAILED(SHGetKnownFolderPath(FOLDERID_LocalAppData, KF_FLAG_DEFAULT, nullptr, &raw)) || !raw) return {};
    fs::path path = fs::path(raw) / L"MoleHeroRuffle" / L"CustomUI";
    CoTaskMemFree(raw);
    return path;
}

fs::path ReadLastMovie(const fs::path& state) {
    Handle file(CreateFileW((state / L"last-swf.utf16").c_str(), GENERIC_READ, FILE_SHARE_READ,
                            nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr));
    if (!file) return {};
    LARGE_INTEGER size{};
    if (!GetFileSizeEx(file.get(), &size) || size.QuadPart < 2 || size.QuadPart > 65534 || size.QuadPart % 2) return {};
    std::wstring value(static_cast<size_t>(size.QuadPart / sizeof(wchar_t)), L'\0');
    DWORD count = 0;
    if (!ReadFile(file.get(), value.data(), static_cast<DWORD>(size.QuadPart), &count, nullptr) ||
        count != size.QuadPart || value.find(L'\0') != std::wstring::npos) return {};
    return fs::path(value);
}

void SaveLastMovie(const fs::path& state, const fs::path& movie) {
    std::wstring ignored;
    if (!EnsureDirectory(state, ignored)) return;
    const fs::path target = state / L"last-swf.utf16";
    const fs::path temp = target.wstring() + L"." + std::to_wstring(GetCurrentProcessId()) + L".tmp";
    Handle file(CreateFileW(temp.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr));
    if (!file) return;
    const std::wstring value = movie.wstring();
    if (value.size() > 32767) { file.reset(); DeleteFileW(temp.c_str()); return; }
    const DWORD length = static_cast<DWORD>(value.size() * sizeof(wchar_t));
    DWORD written = 0;
    const bool ok = WriteFile(file.get(), value.data(), length, &written, nullptr) && written == length;
    file.reset();
    if (!ok || !MoveFileExW(temp.c_str(), target.c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) {
        DeleteFileW(temp.c_str());
    }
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

class Application {
public:
    bool Create(HINSTANCE instance, int show) {
        state_ = StateDirectory();
        if (state_.empty()) {
            MessageBoxW(nullptr, L"无法获取本地用户数据目录。", kTitle, MB_OK | MB_ICONERROR);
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
        HWND window = CreateWindowExW(0, kWindowClass, kTitle,
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, CW_USEDEFAULT, CW_USEDEFAULT, 1100, 760,
            nullptr, nullptr, instance, this);
        if (!window) return false;
        ShowWindow(window, show);
        UpdateWindow(window);
        return true;
    }
private:
    HWND window_ = nullptr;
    HWND choose_ = nullptr;
    HWND start_ = nullptr;
    HWND stop_ = nullptr;
    HWND logs_ = nullptr;
    HWND licenses_ = nullptr;
    HWND pathLabel_ = nullptr;
    HWND status_ = nullptr;
    HWND viewport_ = nullptr;
    HWND child_ = nullptr;
    fs::path state_;
    fs::path movie_;
    Handle process_;
    Handle job_;
    DWORD processId_ = 0;
    bool stopping_ = false;
    bool closing_ = false;
    ULONGLONG stopTime_ = 0;

    static LRESULT CALLBACK WindowProc(HWND window, UINT message, WPARAM wParam, LPARAM lParam) {
        Application* app = reinterpret_cast<Application*>(GetWindowLongPtrW(window, GWLP_USERDATA));
        if (message == WM_NCCREATE) {
            auto* creation = reinterpret_cast<CREATESTRUCTW*>(lParam);
            app = static_cast<Application*>(creation->lpCreateParams);
            app->window_ = window;
            SetWindowLongPtrW(window, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(app));
        }
        return app ? app->OnMessage(message, wParam, lParam) : DefWindowProcW(window, message, wParam, lParam);
    }

    int Scale(int value) const { return MulDiv(value, static_cast<int>(GetDpiForWindow(window_)), 96); }
    HWND Control(const wchar_t* type, const wchar_t* text, DWORD style, int id) {
        HWND control = CreateWindowExW(0, type, text, WS_CHILD | WS_VISIBLE | style,
            0, 0, 0, 0, window_, reinterpret_cast<HMENU>(static_cast<INT_PTR>(id)),
            GetModuleHandleW(nullptr), nullptr);
        if (control) SendMessageW(control, WM_SETFONT, reinterpret_cast<WPARAM>(GetStockObject(DEFAULT_GUI_FONT)), TRUE);
        return control;
    }
    void SetStatus(const std::wstring& text) { SetWindowTextW(status_, text.c_str()); }
    void SetMovie(const fs::path& movie) {
        movie_ = movie;
        const std::wstring label = movie.empty() ? L"尚未选择 SWF" : L"已选择：" + movie.wstring();
        SetWindowTextW(pathLabel_, label.c_str());
    }
    void RefreshControls() {
        const bool active = static_cast<bool>(process_);
        EnableWindow(choose_, !active && !closing_);
        EnableWindow(start_, !active && !closing_);
        EnableWindow(stop_, active && !stopping_ && !closing_);
        EnableWindow(logs_, !closing_);
        EnableWindow(licenses_, !closing_);
    }
    void Layout() {
        if (!viewport_) return;
        RECT client{};
        GetClientRect(window_, &client);
        const int w = client.right, h = client.bottom;
        const int margin = Scale(12), gap = Scale(8), height = Scale(30);
        int x = margin;
        MoveWindow(choose_, x, margin, Scale(102), height, TRUE); x += Scale(102) + gap;
        MoveWindow(start_, x, margin, Scale(72), height, TRUE); x += Scale(72) + gap;
        MoveWindow(stop_, x, margin, Scale(72), height, TRUE); x += Scale(72) + gap;
        MoveWindow(logs_, x, margin, Scale(82), height, TRUE);
        MoveWindow(licenses_, std::max(x + Scale(82) + gap, w - margin - Scale(76)), margin, Scale(76), height, TRUE);
        const int pathY = margin + height + Scale(7);
        MoveWindow(pathLabel_, margin, pathY, std::max(0, w - 2 * margin), Scale(22), TRUE);
        const int contentY = pathY + Scale(25);
        const int statusHeight = Scale(25);
        MoveWindow(viewport_, margin, contentY, std::max(1, w - 2 * margin),
                   std::max(1, h - contentY - statusHeight - margin), TRUE);
        MoveWindow(status_, margin, std::max(contentY, h - statusHeight - Scale(2)),
                   std::max(0, w - 2 * margin), statusHeight, TRUE);
        ResizeChild();
    }
    void ResizeChild() {
        if (!child_ || !IsWindow(child_)) return;
        RECT rect{};
        GetClientRect(viewport_, &rect);
        SetWindowPos(child_, nullptr, 0, 0, std::max(1L, rect.right), std::max(1L, rect.bottom),
                     SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS);
    }
    void ChooseMovie() {
        std::vector<wchar_t> filename(32768, L'\0');
        const std::wstring previous = movie_.wstring();
        if (!previous.empty() && previous.size() < filename.size()) {
            std::copy(previous.begin(), previous.end(), filename.begin());
        }
        static constexpr wchar_t filter[] = L"Flash 文件 (*.swf)\0*.swf\0所有文件 (*.*)\0*.*\0\0";
        OPENFILENAMEW dialog{sizeof(dialog)};
        dialog.hwndOwner = window_;
        dialog.lpstrFilter = filter;
        dialog.lpstrFile = filename.data();
        dialog.nMaxFile = static_cast<DWORD>(filename.size());
        dialog.lpstrTitle = L"选择本地 SWF 文件";
        dialog.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
        if (!GetOpenFileNameW(&dialog)) return;
        SetMovie(fs::path(filename.data()));
        SaveLastMovie(state_, movie_);
        SetStatus(L"已选择文件，点击“启动”开始。");
    }
    void ShowLicenses() {
        std::wstring error;
        const fs::path license = state_ / L"licenses.txt";
        if (!ExtractResource(1002, license, kLicenseSha, error)) {
            MessageBoxW(window_, error.c_str(), kTitle, MB_OK | MB_ICONERROR);
            return;
        }
        if (reinterpret_cast<INT_PTR>(ShellExecuteW(window_, L"open", license.c_str(), nullptr, nullptr, SW_SHOWNORMAL)) <= 32) {
            MessageBoxW(window_, (L"许可证已保存至：\n" + license.wstring()).c_str(), kTitle, MB_OK | MB_ICONINFORMATION);
        }
    }
    void ShowLogs() {
        std::wstring error;
        const fs::path logs = state_ / L"cache" / L"log";
        if (!EnsureDirectory(logs, error)) {
            MessageBoxW(window_, error.c_str(), kTitle, MB_OK | MB_ICONERROR);
            return;
        }
        if (reinterpret_cast<INT_PTR>(ShellExecuteW(window_, L"open", logs.c_str(), nullptr, nullptr, SW_SHOWNORMAL)) <= 32) {
            MessageBoxW(window_, (L"日志目录：\n" + logs.wstring()).c_str(), kTitle, MB_OK | MB_ICONINFORMATION);
        }
    }
    void StartMovie() {
        if (process_) return;
        std::wstring error;
        if (!ValidateMovie(movie_, error) || !SeparateGameAndState(movie_, state_, error)) {
            MessageBoxW(window_, error.c_str(), kTitle, MB_OK | MB_ICONWARNING);
            return;
        }
        SetStatus(L"正在准备运行组件，请稍候……");
        UpdateWindow(window_);
        const fs::path runtime = state_ / L"runtime" / kRuffleSha / L"runtime.exe";
        const fs::path config = state_ / L"config";
        const fs::path cache = state_ / L"cache";
        const fs::path saves = state_ / L"saves";
        if (!ExtractResource(1001, runtime, kRuffleSha, error) || !EnsureDirectory(config, error) ||
            !EnsureDirectory(cache, error) || !EnsureDirectory(saves, error)) {
            SetStatus(L"准备失败，请检查提示。");
            MessageBoxW(window_, error.c_str(), kTitle, MB_OK | MB_ICONERROR);
            return;
        }
        Handle job(CreateJobObjectW(nullptr, nullptr));
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits{};
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if (!job || !SetInformationJobObject(job.get(), JobObjectExtendedLimitInformation, &limits, sizeof(limits))) {
            SetStatus(L"无法创建运行环境。");
            MessageBoxW(window_, (L"无法创建运行环境：" + SystemMessage(GetLastError())).c_str(), kTitle, MB_OK | MB_ICONERROR);
            return;
        }
        std::wstring command = QuoteArgument(runtime.wstring()) + L" --no-gui --storage disk --config " +
            QuoteArgument(config.wstring()) + L" --cache-directory " + QuoteArgument(cache.wstring()) +
            L" --save-directory " + QuoteArgument(saves.wstring()) +
            L" --tcp-connections allow --filesystem-access-mode deny " + QuoteArgument(movie_.wstring());
        auto environment = ChildEnvironment(viewport_);
        if (environment.empty()) {
            SetStatus(L"无法准备运行环境。");
            return;
        }
        STARTUPINFOW startup{sizeof(startup)};
        PROCESS_INFORMATION info{};
        if (!CreateProcessW(runtime.c_str(), command.data(), nullptr, nullptr, FALSE,
                CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT, environment.data(), movie_.parent_path().c_str(), &startup, &info)) {
            SetStatus(L"无法启动，请检查提示。");
            MessageBoxW(window_, (L"无法启动运行组件：" + SystemMessage(GetLastError())).c_str(), kTitle, MB_OK | MB_ICONERROR);
            return;
        }
        Handle process(info.hProcess);
        Handle thread(info.hThread);
        if (!AssignProcessToJobObject(job.get(), process.get())) {
            const DWORD failure = GetLastError();
            TerminateProcess(process.get(), 1);
            SetStatus(L"无法管理运行组件。");
            MessageBoxW(window_, (L"无法管理运行组件：" + SystemMessage(failure)).c_str(), kTitle, MB_OK | MB_ICONERROR);
            return;
        }
        if (ResumeThread(thread.get()) == static_cast<DWORD>(-1)) {
            const DWORD failure = GetLastError();
            TerminateJobObject(job.get(), 1);
            SetStatus(L"无法启动运行组件。");
            MessageBoxW(window_, (L"无法启动运行组件：" + SystemMessage(failure)).c_str(), kTitle, MB_OK | MB_ICONERROR);
            return;
        }
        process_.reset(process.release());
        job_.reset(job.release());
        processId_ = info.dwProcessId;
        child_ = nullptr;
        stopping_ = false;
        if (!SetTimer(window_, kTimer, 100, nullptr)) {
            TerminateJobObject(job_.get(), 1);
            process_.reset();
            job_.reset();
            SetStatus(L"无法监测运行组件，请重试。");
            MessageBoxW(window_, L"无法创建运行状态监测，请重试。", kTitle, MB_OK | MB_ICONERROR);
            return;
        }
        RefreshControls();
        SetStatus(L"正在启动游戏画面……");
    }
    void StopMovie(bool closeAfter) {
        closing_ = closing_ || closeAfter;
        if (!process_) {
            if (closing_) DestroyWindow(window_);
            return;
        }
        if (!stopping_) {
            stopping_ = true;
            stopTime_ = GetTickCount64();
            if (child_ && IsWindow(child_)) PostMessageW(child_, WM_CLOSE, 0, 0);
            SetStatus(L"正在停止……");
        }
        RefreshControls();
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
            if (closing_) { DestroyWindow(window_); return; }
            if (stopping_ || exitCode == 0) SetStatus(L"已停止。可以重新选择并启动。");
            else SetStatus(L"运行组件已退出（代码 " + std::to_wstring(exitCode) + L"）。日志位于本地程序数据目录。");
            stopping_ = false;
            RefreshControls();
            return;
        }
        if (!child_) {
            ChildSearch search{processId_, viewport_, nullptr};
            EnumChildWindows(viewport_, FindRuntimeChild, reinterpret_cast<LPARAM>(&search));
            if (search.found) {
                child_ = search.found;
                ResizeChild();
                if (stopping_) PostMessageW(child_, WM_CLOSE, 0, 0);
                else SetStatus(L"已启动运行组件，等待本地游戏画面。");
            }
        }
        if (stopping_ && GetTickCount64() - stopTime_ > 5000) TerminateJobObject(job_.get(), 1);
    }
    LRESULT OnMessage(UINT message, WPARAM wParam, LPARAM lParam) {
        switch (message) {
        case WM_CREATE:
            choose_ = Control(L"BUTTON", L"选择 SWF", BS_PUSHBUTTON, kChoose);
            start_ = Control(L"BUTTON", L"启动", BS_PUSHBUTTON, kStart);
            stop_ = Control(L"BUTTON", L"停止", BS_PUSHBUTTON, kStop);
            logs_ = Control(L"BUTTON", L"查看日志", BS_PUSHBUTTON, kLogs);
            licenses_ = Control(L"BUTTON", L"许可证", BS_PUSHBUTTON, kLicenses);
            pathLabel_ = Control(L"STATIC", L"", SS_ENDELLIPSIS, 0);
            status_ = Control(L"STATIC", L"", SS_LEFT, 0);
            viewport_ = Control(L"STATIC", L"", SS_BLACKRECT | WS_CLIPCHILDREN, 0);
            if (!choose_ || !start_ || !stop_ || !logs_ || !licenses_ || !pathLabel_ || !status_ || !viewport_) return -1;
            SetMovie(ReadLastMovie(state_));
            if (!IsFile(movie_)) {
                const fs::path known = LR"(D:\new-molehero\Client\Client.swf)";
                SetMovie(IsFile(known) ? known : fs::path{});
            }
            SetStatus(L"请选择本地 SWF，点击“启动”。");
            RefreshControls();
            Layout();
            return 0;
        case WM_SIZE: Layout(); return 0;
        case WM_GETMINMAXINFO: {
            auto* info = reinterpret_cast<MINMAXINFO*>(lParam);
            info->ptMinTrackSize = POINT{Scale(500), Scale(350)};
            return 0;
        }
        case WM_DPICHANGED: {
            const auto* rect = reinterpret_cast<RECT*>(lParam);
            SetWindowPos(window_, nullptr, rect->left, rect->top, rect->right - rect->left,
                         rect->bottom - rect->top, SWP_NOZORDER | SWP_NOACTIVATE);
            Layout();
            return 0;
        }
        case WM_COMMAND:
            switch (LOWORD(wParam)) {
            case kChoose: ChooseMovie(); return 0;
            case kStart: StartMovie(); return 0;
            case kStop: StopMovie(false); return 0;
            case kLogs: ShowLogs(); return 0;
            case kLicenses: ShowLicenses(); return 0;
            default: break;
            }
            break;
        case WM_TIMER: if (wParam == kTimer) { PollProcess(); return 0; } break;
        case WM_CLOSE: StopMovie(true); return 0;
        case WM_DESTROY: PostQuitMessage(0); return 0;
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
    Application app;
    if (!app.Create(instance, show)) {
        if (SUCCEEDED(com)) CoUninitialize();
        return 1;
    }
    MSG message{};
    while (GetMessageW(&message, nullptr, 0, 0) > 0) {
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    if (SUCCEEDED(com)) CoUninitialize();
    return static_cast<int>(message.wParam);
}
